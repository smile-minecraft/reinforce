use rusqlite::Connection;

use crate::db::{content as store, quiz as quiz_store};
use crate::primitives::{Error, Result, SessionMode};
use crate::quiz::grade::{GradingConfig, pin_resource, validate_config};
use crate::quiz::session::{QuizSession, is_practical_question};
use crate::weakness;
use crate::{ExamSetId, KnowledgeCardId, QuestionCard, QuestionCardId, Timestamp, UserId};

#[derive(Debug, Clone, PartialEq)]
pub struct BuildOptions {
    pub question_limit: usize,
    pub new_card_limit: usize,
    pub total_time_secs: Option<u32>,
    pub seconds_per_question: u16,
    pub affects_scheduling: bool,
    pub pin_radius: f64,
    pub pin_aspect_ratio: Option<f64>,
    /// Optional subject scope. `None` keeps every published question; `Some`
    /// restricts every mode to the listed subjects, and an empty list is an
    /// empty scope rather than "no filter".
    pub subjects: Option<Vec<String>>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            question_limit: 50,
            new_card_limit: 20,
            total_time_secs: None,
            seconds_per_question: 30,
            affects_scheduling: true,
            pin_radius: 0.05,
            pin_aspect_ratio: None,
            subjects: None,
        }
    }
}

impl BuildOptions {
    fn grading(&self) -> GradingConfig {
        GradingConfig {
            pin_radius: self.pin_radius,
            pin_aspect_ratio: self.pin_aspect_ratio,
        }
    }

    fn subject_scope(&self) -> Option<&[String]> {
        self.subjects.as_deref()
    }

    fn has_empty_subject_scope(&self) -> bool {
        self.subjects
            .as_ref()
            .is_some_and(|subjects| subjects.is_empty())
    }
}

fn validate(options: &BuildOptions) -> Result<()> {
    if options.question_limit == 0 {
        return Err(Error::InvalidValue(
            "question limit",
            "must be greater than zero".to_owned(),
        ));
    }
    validate_config(&options.grading())
}

/// Reads the aspect ratio of the image that carries the graded pins, so each
/// question is measured against its own picture.
fn pin_aspect_ratio(connection: &Connection, question: &QuestionCard) -> Result<Option<f64>> {
    let Some(resource_id) = pin_resource(question) else {
        return Ok(None);
    };
    Ok(
        store::get_resource(connection, resource_id)?.and_then(|resource| {
            match (resource.width, resource.height) {
                (Some(width), Some(height)) if width > 0 && height > 0 => {
                    Some(width as f64 / height as f64)
                }
                _ => None,
            }
        }),
    )
}

fn session(
    connection: &Connection,
    mode: SessionMode,
    questions: Vec<QuestionCard>,
    options: &BuildOptions,
    total_time_secs: Option<u32>,
    seconds_per_question: Option<u16>,
    defer_grading: bool,
) -> Result<QuizSession> {
    let ratios = questions
        .iter()
        .map(|question| pin_aspect_ratio(connection, question))
        .collect::<Result<Vec<_>>>()?;
    QuizSession::new(
        mode,
        questions,
        total_time_secs,
        seconds_per_question,
        options.grading(),
        options.affects_scheduling,
        defer_grading,
    )?
    .with_pin_aspect_ratios(ratios)
}

fn load(
    connection: &Connection,
    ids: Vec<QuestionCardId>,
    subjects: Option<&[String]>,
) -> Result<Vec<QuestionCard>> {
    load_for(connection, ids, subjects, None)
}

/// Loads the questions of a built session, skipping rows the viewer may not
/// read and rows that stopped being published or fell out of the subject scope.
fn load_for(
    connection: &Connection,
    ids: Vec<QuestionCardId>,
    subjects: Option<&[String]>,
    viewer: Option<&UserId>,
) -> Result<Vec<QuestionCard>> {
    ids.into_iter()
        .filter_map(|id| match store::get_question_card(connection, &id) {
            Ok(Some(card))
                if card.status == crate::primitives::CardStatus::Published
                    && viewer.is_none_or(|viewer| {
                        card.visibility == crate::Visibility::Public
                            || &card.owner_user_id == viewer
                    })
                    && subjects.is_none_or(|subjects| {
                        subjects.iter().any(|subject| subject == &card.subject)
                    }) =>
            {
                Some(Ok(card))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// Overdue cards first (oldest due date first), then up to `new_card_limit`
/// cards without any scheduling row.
pub fn build_daily_due(
    connection: &Connection,
    user_id: &UserId,
    now: Timestamp,
    options: &BuildOptions,
) -> Result<QuizSession> {
    build_daily_due_for(connection, user_id, now, None, options)
}

/// The daily recall queue of the questions one viewer may read.
pub fn build_daily_due_for(
    connection: &Connection,
    user_id: &UserId,
    now: Timestamp,
    viewer: Option<&UserId>,
    options: &BuildOptions,
) -> Result<QuizSession> {
    validate(options)?;
    let ids = quiz_store::due_questions_for(
        connection,
        user_id,
        now,
        options.new_card_limit,
        options.question_limit,
        options.subject_scope(),
        viewer,
    )?
    .into_iter()
    .map(|due| due.id)
    .collect();
    session(
        connection,
        SessionMode::DailyDue,
        load_for(connection, ids, options.subject_scope(), viewer)?,
        options,
        None,
        None,
        false,
    )
}

/// Questions are ordered by `question_no`; grading is deferred until finish.
pub fn build_full_exam(
    connection: &Connection,
    exam_set_id: &ExamSetId,
    options: &BuildOptions,
) -> Result<QuizSession> {
    validate(options)?;
    let ids = quiz_store::exam_question_ids_scoped(
        connection,
        exam_set_id,
        options.question_limit,
        options.subject_scope(),
    )?;
    session(
        connection,
        SessionMode::FullExam,
        load(connection, ids, options.subject_scope())?,
        options,
        options.total_time_secs,
        None,
        true,
    )
}

/// A combined mock exam over every published question of the given subjects,
/// ordered by subject, exam set and question number, with grading deferred so
/// the whole paper is revealed at once.
pub fn build_subject_exam(
    connection: &Connection,
    subjects: &[String],
    options: &BuildOptions,
) -> Result<QuizSession> {
    build_subject_exam_for(connection, subjects, None, options)
}

/// The same paper, restricted to the questions one viewer may read.
///
/// `viewer: None` keeps every published question (CLI and desktop). A viewer
/// only gets public questions and its own private ones, so a shared subject
/// name never mixes two accounts' private questions in one session.
pub fn build_subject_exam_for(
    connection: &Connection,
    subjects: &[String],
    viewer: Option<&UserId>,
    options: &BuildOptions,
) -> Result<QuizSession> {
    validate(options)?;
    let ids = if subjects.is_empty() {
        Vec::new()
    } else {
        quiz_store::subject_question_ids_for(connection, subjects, options.question_limit, viewer)?
    };
    session(
        connection,
        SessionMode::FullExam,
        load_for(connection, ids, Some(subjects), viewer)?,
        options,
        options.total_time_secs,
        None,
        true,
    )
}

/// Follows `tests` edges from a question or one of its options to knowledge cards.
pub fn build_topic_drill(
    connection: &Connection,
    knowledge_card_ids: &[KnowledgeCardId],
    options: &BuildOptions,
) -> Result<QuizSession> {
    validate(options)?;
    let ids = quiz_store::topic_question_ids_scoped(
        connection,
        knowledge_card_ids,
        options.question_limit,
        options.subject_scope(),
    )?;
    session(
        connection,
        SessionMode::TopicDrill,
        load(connection, ids, options.subject_scope())?,
        options,
        None,
        None,
        false,
    )
}

/// Only image and pin questions are eligible; per-question time is 1–300 seconds.
pub fn build_practical_exam(
    connection: &Connection,
    question_ids: &[QuestionCardId],
    options: &BuildOptions,
) -> Result<QuizSession> {
    validate(options)?;
    let ids = if question_ids.is_empty() {
        quiz_store::practical_question_ids_scoped(
            connection,
            options.question_limit,
            options.subject_scope(),
        )?
    } else {
        question_ids.to_vec()
    };
    let questions = load(connection, ids, options.subject_scope())?
        .into_iter()
        .filter(is_practical_question)
        .take(options.question_limit)
        .collect();
    session(
        connection,
        SessionMode::PracticalExam,
        questions,
        options,
        None,
        Some(options.seconds_per_question),
        false,
    )
}

/// Highest-scoring weakness questions first, then questions linked to weak
/// knowledge cards through `tests` edges.
pub fn build_weakness_drill(
    connection: &Connection,
    user_id: &UserId,
    options: &BuildOptions,
) -> Result<QuizSession> {
    validate(options)?;
    if options.has_empty_subject_scope() {
        return session(
            connection,
            SessionMode::WeaknessDrill,
            Vec::new(),
            options,
            None,
            None,
            false,
        );
    }
    let report = weakness::build_report_scoped(
        connection,
        user_id,
        options.question_limit,
        options.subject_scope(),
    )?;
    let mut ids: Vec<QuestionCardId> = report
        .questions
        .iter()
        .map(|entry| entry.question_id.clone())
        .collect();
    if ids.len() < options.question_limit {
        for card in report.knowledge_cards {
            let linked = quiz_store::topic_question_ids_scoped(
                connection,
                std::slice::from_ref(&card.card_id),
                options.question_limit,
                options.subject_scope(),
            )?;
            for id in linked {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    ids.truncate(options.question_limit);
    session(
        connection,
        SessionMode::WeaknessDrill,
        load(connection, ids, options.subject_scope())?,
        options,
        None,
        None,
        false,
    )
}
