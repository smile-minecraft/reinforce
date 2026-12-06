use std::collections::HashSet;

use reinforce_core::content::{ContentBlock, Pin, QuestionOption};
use reinforce_core::db::{content as store, study as study_store};
use reinforce_core::fsrs::recompute_scheduling;
use reinforce_core::primitives::{
    AnswerSourceKind, AttemptDirection, AttemptId, CardStatus, Confidence, EdgeId, EdgeType,
    ExamSetId, ExportPolicy, GradingMode, KnowledgeCardId, QuestionCardId, QuestionType,
    ResourceId, ResourceKind, SchedulingState, Sensitivity, SessionMode, SourceKind, Verification,
};
use reinforce_core::quiz::{
    AnswerSubmission, BuildOptions, GradingConfig, NormalizedPoint, PinClick, QuizAnswer,
    SessionState, TickOutcome, build_daily_due, build_full_exam, build_practical_exam,
    build_subject_exam, build_topic_drill, build_weakness_drill, grade_question, normalize_term,
};
use reinforce_core::study::{AttemptLog, is_voided_attempt};
use reinforce_core::weakness::build_report;
use reinforce_core::{
    CardId, CardScheduling, ContentHash, Database, Edge, EdgeEndpoint, ExamSet, KnowledgeCard,
    QuestionCard, Resource, Timestamp, User, UserId,
};
use serde_json::{Value, json};

fn test_owner_id() -> reinforce_core::UserId {
    "01900000-0000-7000-8000-000000000901"
        .parse()
        .expect("static test owner id")
}

/// Test databases carry one admin account so owner-stamped writes satisfy
/// the v10 ownership foreign keys.
fn test_database() -> Database {
    let database = Database::open_in_memory().unwrap();
    let now = Timestamp::now();
    let owner = test_owner_id();
    reinforce_core::study_store::insert_user(
        database.connection(),
        &reinforce_core::User {
            id: owner.clone(),
            display_name: "owner".to_owned(),
            created_at: now,
        },
    )
    .unwrap();
    reinforce_core::auth::insert_credential(
        database.connection(),
        &owner,
        "owner",
        "hash",
        reinforce_core::auth::Role::Admin,
        now,
    )
    .unwrap();
    database
}

fn base() -> Timestamp {
    "2026-01-01T00:00:00.000000Z".parse().unwrap()
}

fn at(seconds: i64) -> Timestamp {
    base().plus_days(seconds as f64 / 86_400.0)
}

fn insert_user(connection: &rusqlite::Connection) -> User {
    let user = User {
        id: UserId::generate(),
        display_name: "learner".to_owned(),
        created_at: base(),
    };
    study_store::insert_user(connection, &user).unwrap();
    user
}

fn option(key: &str) -> QuestionOption {
    QuestionOption {
        key: key.to_owned(),
        content: format!("option {key}"),
        explanation: None,
        linked_card_ids: vec![],
    }
}

struct QuestionSpec {
    label: String,
    subject: String,
    exam_set_id: Option<ExamSetId>,
    question_no: Option<u32>,
    question_type: QuestionType,
    grading_mode: GradingMode,
    answer: Vec<String>,
    accepted_answers: Vec<Vec<String>>,
    options: Vec<QuestionOption>,
    stem_blocks: Vec<ContentBlock>,
}

impl QuestionSpec {
    fn new(
        label: &str,
        question_type: QuestionType,
        grading_mode: GradingMode,
        answer: Vec<String>,
    ) -> Self {
        Self {
            label: label.to_owned(),
            subject: "biology".to_owned(),
            exam_set_id: None,
            question_no: None,
            question_type,
            grading_mode,
            answer,
            accepted_answers: vec![],
            options: vec![],
            stem_blocks: vec![],
        }
    }

    fn subject(mut self, subject: &str) -> Self {
        self.subject = subject.to_owned();
        self
    }

    fn exam(mut self, exam_set_id: ExamSetId, question_no: u32) -> Self {
        self.exam_set_id = Some(exam_set_id);
        self.question_no = Some(question_no);
        self
    }

    fn accepted(mut self, accepted_answers: Vec<Vec<String>>) -> Self {
        self.accepted_answers = accepted_answers;
        self
    }

    fn options(mut self, options: Vec<QuestionOption>) -> Self {
        self.options = options;
        self
    }

    fn stem(mut self, stem_blocks: Vec<ContentBlock>) -> Self {
        self.stem_blocks = stem_blocks;
        self
    }

    fn build(self) -> QuestionCard {
        let stem_blocks = if self.stem_blocks.is_empty() {
            vec![ContentBlock::Markdown {
                text: self.label.clone(),
            }]
        } else {
            self.stem_blocks
        };
        QuestionCard {
            id: QuestionCardId::generate(),
            exam_set_id: self.exam_set_id,
            question_group_id: None,
            question_no: self.question_no,
            subject: self.subject,
            topics: vec![self.label],
            stem_blocks,
            explanation_blocks: vec![],
            anchor_ids: vec![],
            question_type: self.question_type,
            grading_mode: self.grading_mode,
            options: self.options,
            answer: self.answer,
            accepted_answers: self.accepted_answers,
            answer_source_kind: AnswerSourceKind::Official,
            answer_basis: None,
            duplicate_question_id: None,
            status: CardStatus::Published,
            verification: Verification::Verified,
            unsure_count: 0,
            metadata: json!({}),
            created_at: base(),
            updated_at: base(),

            owner_user_id: test_owner_id(),
            visibility: reinforce_core::Visibility::Public,
        }
    }
}

fn choice(label: &str, answer: &str) -> QuestionCard {
    QuestionSpec::new(
        label,
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec![answer.to_owned()],
    )
    .options(vec![option("A"), option("B"), option("C")])
    .build()
}

fn knowledge(title: &str) -> KnowledgeCard {
    KnowledgeCard {
        id: KnowledgeCardId::generate(),
        subject: "biology".to_owned(),
        topics: vec![],
        title: title.to_owned(),
        blocks: vec![],
        anchor_ids: vec![],
        status: CardStatus::Published,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: base(),
        updated_at: base(),

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

fn tests_edge(from: EdgeEndpoint, to: KnowledgeCardId) -> Edge {
    Edge {
        id: EdgeId::generate(),
        edge_type: EdgeType::Tests,
        from,
        to: EdgeEndpoint::Card { id: to },
        created_at: base(),
    }
}

fn attempt(
    user: &User,
    card_id: CardId,
    correct: bool,
    confidence: Confidence,
    duration_ms: i64,
    created_at: Timestamp,
    payload: Value,
) -> AttemptLog {
    AttemptLog {
        id: AttemptId::generate(),
        user_id: user.id.clone(),
        card_id,
        direction: AttemptDirection::Default,
        session_mode: SessionMode::DailyDue,
        submitted_payload: payload,
        is_correct: correct,
        duration_ms,
        confidence,
        error_tags: vec![],
        created_at,
        sync_cursor: 1,
        affects_scheduling: true,
    }
}

fn save_due(
    connection: &rusqlite::Connection,
    user: &User,
    card_id: CardId,
    due_at: Option<Timestamp>,
) {
    let scheduling = CardScheduling {
        user_id: user.id.clone(),
        card_id,
        direction: AttemptDirection::Default,
        stability: 1.0,
        difficulty: 5.0,
        reps: 1,
        lapses: 0,
        state: SchedulingState::Review,
        last_review_at: Some(base()),
        due_at,
        desired_retention: 0.9,
        updated_at: base(),
    };
    study_store::save_scheduling(connection, &scheduling).unwrap();
}

fn pin(term_primary: &str, term_secondary: Option<&str>) -> Pin {
    Pin {
        no: 1,
        x: 0.5,
        y: 0.5,
        label_x: 0.6,
        label_y: 0.6,
        term_primary: term_primary.to_owned(),
        term_secondary: term_secondary.map(str::to_owned),
        detail: None,
        hint: None,
        linked_card_id: None,
    }
}

fn pin_stem(pin: Pin) -> Vec<ContentBlock> {
    vec![ContentBlock::InteractivePins {
        resource_id: ResourceId::generate(),
        overlay_resource_id: None,
        pins: vec![pin],
    }]
}

#[test]
fn daily_due_orders_overdue_cards_and_caps_new_cards() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);
    let overdue = choice("overdue", "A");
    let future = choice("future", "A");
    let first_new = choice("new-first", "A");
    let second_new = choice("new-second", "A");
    for question in [&overdue, &future, &first_new, &second_new] {
        store::insert_question_card(connection, question).unwrap();
    }
    save_due(
        connection,
        &user,
        CardId::from(overdue.id.clone()),
        Some(at(-86_400)),
    );
    save_due(
        connection,
        &user,
        CardId::from(future.id.clone()),
        Some(at(86_400)),
    );
    let options = BuildOptions {
        new_card_limit: 1,
        question_limit: 10,
        ..BuildOptions::default()
    };

    let session = build_daily_due(connection, &user.id, base(), &options).unwrap();
    let ids: Vec<QuestionCardId> = session.questions().iter().map(|q| q.id.clone()).collect();
    assert_eq!(ids.first(), Some(&overdue.id));
    assert!(!ids.contains(&future.id));
    assert!(ids.contains(&first_new.id) || ids.contains(&second_new.id));
    assert_eq!(ids.len(), 2);
}

#[test]
fn full_exam_orders_by_number_defers_grading_and_excludes_voided_from_score() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);
    let exam_set = ExamSet {
        id: ExamSetId::generate(),
        subject: "biology".to_owned(),
        title: "mock".to_owned(),
        source_kind: SourceKind::PastExam,
        exam_year: Some(2025),
        source_resource_id: None,
        expected_questions: None,
        metadata: json!({}),
        is_complete: true,

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    };
    store::insert_exam_set(connection, &exam_set).unwrap();
    let third = QuestionSpec::new(
        "third",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .exam(exam_set.id.clone(), 3)
    .options(vec![option("A"), option("B")])
    .build();
    let first = QuestionSpec::new(
        "first",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .exam(exam_set.id.clone(), 1)
    .options(vec![option("A"), option("B")])
    .build();
    let second = QuestionSpec::new(
        "second",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["B".to_owned()],
    )
    .exam(exam_set.id.clone(), 2)
    .options(vec![option("A"), option("B")])
    .build();
    let voided = QuestionSpec::new(
        "voided",
        QuestionType::SingleChoice,
        GradingMode::Voided,
        vec![],
    )
    .exam(exam_set.id.clone(), 4)
    .options(vec![option("A")])
    .build();
    for question in [&third, &first, &second, &voided] {
        store::insert_question_card(connection, question).unwrap();
    }
    let options = BuildOptions {
        total_time_secs: Some(120),
        ..BuildOptions::default()
    };
    let mut session = build_full_exam(connection, &exam_set.id, &options).unwrap();
    assert_eq!(
        session
            .questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![
            first.id.clone(),
            second.id.clone(),
            third.id.clone(),
            voided.id.clone()
        ]
    );

    session.start(base());
    for keys in [vec!["A"], vec!["A"], vec!["A"], vec!["A"]] {
        let outcome = session
            .submit_answer(
                QuizAnswer {
                    submission: AnswerSubmission::Keys {
                        values: keys.into_iter().map(str::to_owned).collect(),
                    },
                    confidence: Confidence::Certain,
                    error_tags: vec![],
                },
                base(),
            )
            .unwrap();
        assert!(outcome.is_none());
    }
    assert!(session.graded().is_empty());
    assert!(session.attempts(&user.id, 1).is_empty());
    let graded = session.finish(base()).unwrap();
    assert_eq!(graded.len(), 4);
    assert_eq!(session.state(), SessionState::Submitted);
    assert!(graded[3].outcome.voided);
    let score = session.score().unwrap();
    assert_eq!((score.correct, score.scoreable, score.voided), (2, 3, 1));
    assert!((score.ratio - 2.0 / 3.0).abs() < f64::EPSILON);
}

#[test]
fn full_exam_total_timer_expires() {
    let database = test_database();
    let connection = database.connection();
    let exam_set = ExamSet {
        id: ExamSetId::generate(),
        subject: "biology".to_owned(),
        title: "short".to_owned(),
        source_kind: SourceKind::Custom,
        exam_year: None,
        source_resource_id: None,
        expected_questions: None,
        metadata: json!({}),
        is_complete: false,

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    };
    store::insert_exam_set(connection, &exam_set).unwrap();
    let question = QuestionSpec::new(
        "timed",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .exam(exam_set.id.clone(), 1)
    .options(vec![option("A")])
    .build();
    store::insert_question_card(connection, &question).unwrap();
    let options = BuildOptions {
        total_time_secs: Some(10),
        ..BuildOptions::default()
    };
    let mut session = build_full_exam(connection, &exam_set.id, &options).unwrap();
    session.start(base());
    assert_eq!(
        session.tick(at(11)).unwrap(),
        TickOutcome::SessionExpired { index: 0 }
    );
    assert_eq!(session.state(), SessionState::Expired { index: 0 });
}

#[test]
fn topic_drill_follows_question_and_option_tests_edges() {
    let database = test_database();
    let connection = database.connection();
    let direct = knowledge("direct");
    let via_option = knowledge("option");
    let question = choice("linked", "A");
    let unrelated = choice("unrelated", "A");
    for card in [&direct, &via_option] {
        store::insert_knowledge_card(connection, card).unwrap();
    }
    for item in [&question, &unrelated] {
        store::insert_question_card(connection, item).unwrap();
    }
    store::insert_edge(
        connection,
        &tests_edge(
            EdgeEndpoint::Question {
                id: question.id.clone(),
            },
            direct.id.clone(),
        ),
    )
    .unwrap();
    store::insert_edge(
        connection,
        &tests_edge(
            EdgeEndpoint::Option {
                id: question.id.clone(),
                key: "A".to_owned(),
            },
            via_option.id.clone(),
        ),
    )
    .unwrap();

    let options = BuildOptions::default();
    let from_question =
        build_topic_drill(connection, std::slice::from_ref(&direct.id), &options).unwrap();
    let ids: HashSet<QuestionCardId> = from_question
        .questions()
        .iter()
        .map(|q| q.id.clone())
        .collect();
    assert_eq!(ids, HashSet::from([question.id.clone()]));
    let from_option = build_topic_drill(connection, &[via_option.id], &options).unwrap();
    assert_eq!(from_option.questions()[0].id, question.id);
}

#[test]
fn practical_exam_filters_question_types_and_pauses_countdown() {
    let database = test_database();
    let connection = database.connection();
    let identify = QuestionSpec::new(
        "identify",
        QuestionType::PinIdentify,
        GradingMode::Exact,
        vec!["1".to_owned()],
    )
    .stem(pin_stem(pin("Na/K ATPase", Some("鈉幫浦"))))
    .build();
    let locate = QuestionSpec::new(
        "locate",
        QuestionType::PinLocate,
        GradingMode::Exact,
        vec!["1".to_owned()],
    )
    .stem(pin_stem(pin("target", None)))
    .build();
    let image = QuestionSpec::new(
        "image",
        QuestionType::ImageQa,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .options(vec![option("A")])
    .build();
    let ordinary = choice("ordinary", "A");
    let ids = [
        identify.id.clone(),
        locate.id.clone(),
        image.id.clone(),
        ordinary.id.clone(),
    ];
    for question in [&identify, &locate, &image, &ordinary] {
        store::insert_question_card(connection, question).unwrap();
    }
    let options = BuildOptions::default();
    assert_eq!(options.seconds_per_question, 30);
    let mut session = build_practical_exam(connection, &ids, &options).unwrap();
    assert_eq!(session.questions().len(), 3);
    assert!(!session.questions().iter().any(|q| q.id == ordinary.id));

    let mut invalid = options.clone();
    invalid.seconds_per_question = 0;
    assert!(build_practical_exam(connection, &ids, &invalid).is_err());
    invalid.seconds_per_question = 301;
    assert!(build_practical_exam(connection, &ids, &invalid).is_err());

    session.start(base());
    session.pause(at(10)).unwrap();
    session.resume(at(40)).unwrap();
    match session.tick(at(70)).unwrap() {
        TickOutcome::QuestionTimedOut { index, graded } => {
            assert_eq!(index, 0);
            assert!(graded.record.timed_out);
            assert_eq!(graded.record.duration_ms, 30_000);
        }
        other => panic!("unexpected tick outcome: {other:?}"),
    }
    assert_eq!(session.state(), SessionState::InProgress { index: 1 });
    assert_eq!(session.graded().len(), 1);
}

#[test]
fn weakness_drill_ranks_slow_hesitant_errors_first() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);
    let weak = choice("weak", "A");
    let strong = choice("strong", "A");
    for question in [&weak, &strong] {
        store::insert_question_card(connection, question).unwrap();
    }
    let logs = [
        attempt(
            &user,
            CardId::from(weak.id.clone()),
            false,
            Confidence::Guessed,
            60_000,
            base(),
            json!({"answer": {"kind": "keys", "values": ["B"]}}),
        ),
        attempt(
            &user,
            CardId::from(strong.id.clone()),
            true,
            Confidence::Certain,
            500,
            base(),
            json!({"answer": {"kind": "keys", "values": ["A"]}}),
        ),
    ];
    for log in &logs {
        study_store::append_attempt(connection, log).unwrap();
    }

    let session = build_weakness_drill(connection, &user.id, &BuildOptions::default()).unwrap();
    assert_eq!(session.questions()[0].id, weak.id);
    assert_eq!(session.questions()[1].id, strong.id);
    assert_eq!(session.state(), SessionState::NotStarted);
}

#[test]
fn accepted_answers_are_order_independent_and_exact_stays_strict() {
    let disputed = QuestionSpec::new(
        "disputed",
        QuestionType::SingleChoice,
        GradingMode::AnyAccepted,
        vec!["A".to_owned()],
    )
    .accepted(vec![
        vec!["B".to_owned()],
        vec!["A".to_owned(), "C".to_owned()],
    ])
    .options(vec![option("A"), option("B"), option("C")])
    .build();
    let config = GradingConfig::default();
    for keys in [vec!["A"], vec!["B"], vec!["C", "A"]] {
        let outcome = grade_question(
            &disputed,
            &AnswerSubmission::Keys {
                values: keys.iter().map(|key| (*key).to_owned()).collect(),
            },
            &config,
            true,
        )
        .unwrap();
        assert!(outcome.is_correct, "{keys:?} should be accepted");
    }
    let wrong = grade_question(
        &disputed,
        &AnswerSubmission::Keys {
            values: vec!["A".to_owned(), "B".to_owned()],
        },
        &config,
        true,
    )
    .unwrap();
    assert!(!wrong.is_correct);
    let exact = choice("exact", "A");
    let outcome = grade_question(
        &exact,
        &AnswerSubmission::Keys {
            values: vec!["B".to_owned()],
        },
        &config,
        true,
    )
    .unwrap();
    assert!(!outcome.is_correct);
}

#[test]
fn pin_terms_normalize_case_space_and_full_width_characters() {
    assert_eq!(normalize_term(" Ｎａ／Ｋ　ＡＴＰase "), "na/k atpase");
    let question = QuestionSpec::new(
        "identify",
        QuestionType::PinIdentify,
        GradingMode::Exact,
        vec!["1".to_owned()],
    )
    .stem(pin_stem(pin("Na/K ATPase", Some("鈉幫浦"))))
    .build();
    let config = GradingConfig::default();
    let full_width = grade_question(
        &question,
        &AnswerSubmission::Text {
            value: " Ｎａ／Ｋ　ＡＴＰase ".to_owned(),
        },
        &config,
        true,
    )
    .unwrap();
    assert!(full_width.is_correct);
    let secondary = grade_question(
        &question,
        &AnswerSubmission::Text {
            value: "鈉幫浦".to_owned(),
        },
        &config,
        true,
    )
    .unwrap();
    assert!(secondary.is_correct);
    let wrong = grade_question(
        &question,
        &AnswerSubmission::Text {
            value: "wrong".to_owned(),
        },
        &config,
        true,
    )
    .unwrap();
    assert!(!wrong.is_correct);
}

#[test]
fn pin_locate_distance_accounts_for_aspect_ratio() {
    let question = QuestionSpec::new(
        "locate",
        QuestionType::PinLocate,
        GradingMode::Exact,
        vec!["1".to_owned()],
    )
    .stem(pin_stem(pin("target", None)))
    .build();
    let click = |x: f64| AnswerSubmission::PinClicks {
        clicks: vec![PinClick {
            no: 1,
            point: NormalizedPoint { x, y: 0.5 },
        }],
    };
    let wide = GradingConfig {
        pin_radius: 0.1,
        pin_aspect_ratio: Some(2.0),
    };
    assert!(
        grade_question(&question, &click(0.54), &wide, true)
            .unwrap()
            .is_correct
    );
    assert!(
        !grade_question(&question, &click(0.60), &wide, true)
            .unwrap()
            .is_correct
    );
    let square = GradingConfig {
        pin_radius: 0.1,
        pin_aspect_ratio: None,
    };
    assert!(
        grade_question(&question, &click(0.60), &square, true)
            .unwrap()
            .is_correct
    );
    assert!(
        !grade_question(&question, &click(1.20), &square, true)
            .unwrap()
            .is_correct
    );
}

#[test]
fn voided_and_practice_attempts_are_kept_but_do_not_update_fsrs() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);
    let voided = QuestionSpec::new(
        "voided",
        QuestionType::SingleChoice,
        GradingMode::Voided,
        vec![],
    )
    .options(vec![option("A")])
    .build();
    store::insert_question_card(connection, &voided).unwrap();

    let mut session = reinforce_core::quiz::QuizSession::new(
        SessionMode::DailyDue,
        vec![voided.clone()],
        None,
        None,
        GradingConfig::default(),
        true,
        false,
    )
    .unwrap();
    session.start(base());
    let outcome = session
        .submit_answer(
            QuizAnswer {
                submission: AnswerSubmission::Keys {
                    values: vec!["A".to_owned()],
                },
                confidence: Confidence::Certain,
                error_tags: vec![],
            },
            base(),
        )
        .unwrap()
        .unwrap();
    assert!(outcome.voided);
    assert!(!outcome.scoreable);
    assert!(!outcome.affects_scheduling);
    let attempts = session.attempts(&user.id, 1);
    assert_eq!(attempts.len(), 1);
    assert!(!attempts[0].affects_scheduling);
    assert!(is_voided_attempt(&attempts[0]));
    study_store::append_attempt(connection, &attempts[0]).unwrap();
    let replayed = study_store::list_attempts(
        connection,
        &user.id,
        &CardId::from(voided.id.clone()),
        AttemptDirection::Default,
    )
    .unwrap();
    assert_eq!(replayed.len(), 1);
    let scheduling = recompute_scheduling(
        user.id.clone(),
        CardId::from(voided.id.clone()),
        AttemptDirection::Default,
        &replayed,
        0.9,
    )
    .unwrap();
    assert_eq!(scheduling.reps, 0);
    let mut forced_voided = attempt(
        &user,
        CardId::from(voided.id.clone()),
        true,
        Confidence::Certain,
        1_000,
        base(),
        json!({"grading_mode": "voided"}),
    );
    forced_voided.affects_scheduling = true;
    let forced = recompute_scheduling(
        user.id.clone(),
        CardId::from(voided.id.clone()),
        AttemptDirection::Default,
        &[forced_voided],
        0.9,
    )
    .unwrap();
    assert_eq!(forced.reps, 0);

    let practice = choice("practice", "A");
    let mut practice_session = reinforce_core::quiz::QuizSession::new(
        SessionMode::DailyDue,
        vec![practice.clone()],
        None,
        None,
        GradingConfig::default(),
        false,
        false,
    )
    .unwrap();
    practice_session.start(base());
    practice_session
        .submit_answer(
            QuizAnswer {
                submission: AnswerSubmission::Keys {
                    values: vec!["A".to_owned()],
                },
                confidence: Confidence::Certain,
                error_tags: vec![],
            },
            base(),
        )
        .unwrap();
    let practice_attempts = practice_session.attempts(&user.id, 1);
    assert!(!practice_attempts[0].affects_scheduling);
    let mut with_practice = vec![attempt(
        &user,
        CardId::from(practice.id.clone()),
        true,
        Confidence::Certain,
        1_000,
        at(-1),
        json!({"answer": "A"}),
    )];
    with_practice.extend(practice_attempts);
    let derived = recompute_scheduling(
        user.id,
        CardId::from(practice.id),
        AttemptDirection::Default,
        &with_practice,
        0.9,
    )
    .unwrap();
    assert_eq!(derived.reps, 1);
}

#[test]
fn weakness_report_serializes_knowledge_question_and_option_pairs() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);
    let card = knowledge("transport");
    let question = QuestionSpec::new(
        "question",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["B".to_owned()],
    )
    .options(vec![option("A"), option("B")])
    .build();
    store::insert_knowledge_card(connection, &card).unwrap();
    store::insert_question_card(connection, &question).unwrap();
    store::insert_edge(
        connection,
        &tests_edge(
            EdgeEndpoint::Question {
                id: question.id.clone(),
            },
            card.id.clone(),
        ),
    )
    .unwrap();
    let logs = [
        attempt(
            &user,
            CardId::from(question.id.clone()),
            false,
            Confidence::Guessed,
            30_000,
            base(),
            json!({"answer": {"kind": "keys", "values": ["A"]}}),
        ),
        attempt(
            &user,
            CardId::from(question.id.clone()),
            true,
            Confidence::Certain,
            1_000,
            at(1),
            json!({"answer": {"kind": "keys", "values": ["B"]}}),
        ),
    ];
    for log in &logs {
        study_store::append_attempt(connection, log).unwrap();
    }

    let report = build_report(connection, &user.id, 10).unwrap();
    assert_eq!(report.questions[0].question_id, question.id);
    assert!((report.questions[0].error_rate - 0.5).abs() < f64::EPSILON);
    assert!((report.questions[0].hesitant_rate - 0.5).abs() < f64::EPSILON);
    assert_eq!(report.questions[0].average_duration_ms, 15_500.0);
    assert_eq!(report.knowledge_cards[0].card_id, card.id);
    assert_eq!(report.knowledge_cards[0].attempts, 2);
    assert_eq!(report.confusable_pairs[0].wrong_option, "A");
    assert_eq!(report.confusable_pairs[0].correct_option, "B");
    assert_eq!(report.confusable_pairs[0].count, 1);
    assert!(
        serde_json::to_string(&report)
            .unwrap()
            .contains("confusable_pairs")
    );
}

#[test]
fn short_answers_ignore_case_space_and_full_width_forms() {
    let question = QuestionSpec::new(
        "organelle",
        QuestionType::ShortAnswer,
        GradingMode::AnyAccepted,
        vec!["Mitochondria".to_owned()],
    )
    .accepted(vec![vec!["粒線體".to_owned()]])
    .build();
    let config = GradingConfig::default();
    let grade = |value: &str| {
        grade_question(
            &question,
            &AnswerSubmission::Text {
                value: value.to_owned(),
            },
            &config,
            true,
        )
        .unwrap()
        .is_correct
    };

    assert!(grade("mitochondria"));
    assert!(grade("  MITOCHONDRIA "));
    assert!(grade("ｍｉｔｏｃｈｏｎｄｒｉａ"));
    assert!(grade("粒線體"));
    assert!(!grade("ribosome"));
    assert!(!grade("   "));
}

#[test]
fn submitted_error_tags_reach_attempt_logs() {
    let question = choice("tagged", "A");
    let mut session = reinforce_core::quiz::QuizSession::new(
        SessionMode::DailyDue,
        vec![question],
        None,
        None,
        GradingConfig::default(),
        false,
        false,
    )
    .unwrap();
    session.start(base());
    session
        .submit_answer(
            QuizAnswer {
                submission: AnswerSubmission::Keys {
                    values: vec!["B".to_owned()],
                },
                confidence: Confidence::Split,
                error_tags: vec!["概念混淆".to_owned(), "incorrect".to_owned()],
            },
            base(),
        )
        .unwrap();

    let attempts = session.attempts(&UserId::generate(), 1);
    assert_eq!(attempts.len(), 1);
    assert_eq!(
        attempts[0].error_tags,
        vec!["incorrect".to_owned(), "概念混淆".to_owned()]
    );
}

fn keys(values: &[&str]) -> QuizAnswer {
    QuizAnswer {
        submission: AnswerSubmission::Keys {
            values: values.iter().map(|value| (*value).to_owned()).collect(),
        },
        confidence: Confidence::Certain,
        error_tags: Vec::new(),
    }
}

fn subject_pin(label: &str, subject: &str) -> QuestionCard {
    QuestionSpec::new(
        label,
        QuestionType::PinIdentify,
        GradingMode::Exact,
        vec!["1".to_owned()],
    )
    .subject(subject)
    .stem(pin_stem(pin("鈉幫浦", None)))
    .build()
}

#[test]
fn subject_scope_limits_every_build_mode_and_an_empty_scope_builds_nothing() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);
    let exam_set = ExamSet {
        id: ExamSetId::generate(),
        subject: "physics".to_owned(),
        title: "mixed".to_owned(),
        source_kind: SourceKind::PastExam,
        exam_year: Some(2025),
        source_resource_id: None,
        expected_questions: None,
        metadata: json!({}),
        is_complete: true,

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    };
    store::insert_exam_set(connection, &exam_set).unwrap();

    let physics = QuestionSpec::new(
        "physics",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .subject("physics")
    .exam(exam_set.id.clone(), 2)
    .options(vec![option("A"), option("B")])
    .build();
    let chemistry = QuestionSpec::new(
        "chemistry",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["B".to_owned()],
    )
    .subject("chemistry")
    .exam(exam_set.id.clone(), 1)
    .options(vec![option("A"), option("B")])
    .build();
    let physics_pin = subject_pin("physics pin", "physics");
    let chemistry_pin = subject_pin("chemistry pin", "chemistry");
    for question in [&physics, &chemistry, &physics_pin, &chemistry_pin] {
        store::insert_question_card(connection, question).unwrap();
    }
    let card = knowledge("weak card");
    store::insert_knowledge_card(connection, &card).unwrap();
    for question in [&physics, &chemistry] {
        store::insert_edge(
            connection,
            &tests_edge(
                EdgeEndpoint::Question {
                    id: question.id.clone(),
                },
                card.id.clone(),
            ),
        )
        .unwrap();
    }

    let physics_only = BuildOptions {
        subjects: Some(vec!["physics".to_owned()]),
        question_limit: 10,
        ..BuildOptions::default()
    };
    let daily = build_daily_due(connection, &user.id, base(), &physics_only).unwrap();
    assert_eq!(
        daily
            .questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![physics.id.clone(), physics_pin.id.clone()],
        "daily due must only contain physics questions"
    );
    let empty_scope = BuildOptions {
        subjects: Some(Vec::new()),
        ..BuildOptions::default()
    };
    assert!(
        build_daily_due(connection, &user.id, base(), &empty_scope)
            .unwrap()
            .questions()
            .is_empty(),
        "an empty subject scope must not fall back to every question"
    );

    let exam = build_full_exam(connection, &exam_set.id, &physics_only).unwrap();
    assert_eq!(
        exam.questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![physics.id.clone()]
    );
    let topic =
        build_topic_drill(connection, std::slice::from_ref(&card.id), &physics_only).unwrap();
    assert_eq!(
        topic
            .questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![physics.id.clone()]
    );
    let practical = build_practical_exam(connection, &[], &physics_only).unwrap();
    assert_eq!(
        practical
            .questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![physics_pin.id.clone()]
    );

    for (question, created_at) in [(&physics, at(1)), (&chemistry, at(2))] {
        let record = attempt(
            &user,
            CardId::from(question.id.clone()),
            false,
            Confidence::Guessed,
            30_000,
            created_at,
            json!({"answer": {"kind": "keys", "values": ["C"]}}),
        );
        study_store::append_attempt(connection, &record).unwrap();
    }
    let weakness_drill = build_weakness_drill(connection, &user.id, &physics_only).unwrap();
    assert_eq!(
        weakness_drill
            .questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![physics.id.clone()]
    );

    let subject_exam = build_subject_exam(
        connection,
        &["physics".to_owned(), "chemistry".to_owned()],
        &BuildOptions::default(),
    )
    .unwrap();
    assert_eq!(subject_exam.mode(), SessionMode::FullExam);
    assert_eq!(
        subject_exam
            .questions()
            .iter()
            .map(|q| q.id.clone())
            .collect::<Vec<_>>(),
        vec![
            chemistry_pin.id.clone(),
            chemistry.id.clone(),
            physics_pin.id.clone(),
            physics.id.clone()
        ],
        "combined exams order by subject, then exam set, then question number"
    );
    let mut subject_exam = subject_exam;
    subject_exam.start(base());
    assert!(
        subject_exam
            .submit_answer(keys(&["A"]), base())
            .unwrap()
            .is_none(),
        "combined subject exams defer grading"
    );
    assert_eq!(subject_exam.finish(base()).unwrap().len(), 1);

    assert!(
        build_subject_exam(connection, &[], &BuildOptions::default())
            .unwrap()
            .questions()
            .is_empty()
    );
}

#[test]
fn free_selection_and_reanswering_replace_answers_without_double_counting() {
    let questions = vec![choice("one", "A"), choice("two", "B"), choice("three", "C")];
    let mut session = reinforce_core::quiz::QuizSession::new(
        SessionMode::DailyDue,
        questions,
        None,
        None,
        GradingConfig::default(),
        false,
        false,
    )
    .unwrap();
    session.start(base());

    session.select_index(2, at(5)).unwrap();
    assert_eq!(session.state(), SessionState::InProgress { index: 2 });
    let outcome = session
        .submit_answer_at(2, keys(&["C"]), at(10))
        .unwrap()
        .unwrap();
    assert!(outcome.is_correct);
    assert_eq!(
        session.state(),
        SessionState::InProgress { index: 2 },
        "indexed answers must not advance the session"
    );
    assert_eq!(session.answers().len(), 1);
    assert!(session.answer_for(2).is_some());
    assert!(session.graded_for(2).is_some());

    let outcome = session
        .submit_answer_at(2, keys(&["A"]), at(20))
        .unwrap()
        .unwrap();
    assert!(!outcome.is_correct);
    assert_eq!(session.answers().len(), 1, "re-answering must replace");
    assert_eq!(session.graded().len(), 1);
    assert!(!session.graded_for(2).unwrap().outcome.is_correct);

    session.select_index(0, at(30)).unwrap();
    assert_eq!(session.state(), SessionState::InProgress { index: 0 });
    session.submit_answer_at(0, keys(&["A"]), at(40)).unwrap();
    assert_eq!(session.answers().len(), 2);
    let score = session.score().unwrap();
    assert_eq!((score.correct, score.scoreable), (1, 2));

    session.pause(at(50)).unwrap();
    assert_eq!(session.state(), SessionState::Paused { index: 0 });
    session.select_index(1, at(60)).unwrap();
    assert_eq!(
        session.state(),
        SessionState::Paused { index: 1 },
        "a paused session only moves its index"
    );
    assert!(
        session.submit_answer_at(1, keys(&["B"]), at(65)).is_err(),
        "paused sessions do not accept answers"
    );
    session.resume(at(70)).unwrap();
    assert_eq!(session.state(), SessionState::InProgress { index: 1 });

    assert!(session.select_index(3, at(80)).is_err());
    assert!(session.submit_answer_at(3, keys(&["A"]), at(80)).is_err());
    assert!(session.select_index(1, at(80)).is_ok());

    session.finish(at(90)).unwrap();
    assert_eq!(session.state(), SessionState::Submitted);
    assert_eq!(
        session.attempts(&UserId::generate(), 1).len(),
        2,
        "attempts must count each answered index once"
    );
    assert!(session.select_index(0, at(100)).is_err());
    assert!(session.submit_answer_at(0, keys(&["A"]), at(100)).is_err());
}

#[test]
fn deferred_grading_uses_the_final_answer_after_an_overwrite() {
    let questions = vec![choice("one", "A"), choice("two", "B")];
    let mut session = reinforce_core::quiz::QuizSession::new(
        SessionMode::FullExam,
        questions,
        Some(600),
        None,
        GradingConfig::default(),
        false,
        true,
    )
    .unwrap();
    session.start(base());
    assert!(
        session
            .submit_answer_at(1, keys(&["C"]), at(10))
            .unwrap()
            .is_none()
    );
    assert!(session.graded().is_empty());
    assert!(
        session
            .submit_answer_at(1, keys(&["B"]), at(20))
            .unwrap()
            .is_none()
    );
    assert_eq!(session.answers().len(), 1);
    let graded = session.finish(at(30)).unwrap();
    assert_eq!(graded.len(), 1);
    assert!(graded[0].outcome.is_correct);
    assert_eq!(session.attempts(&UserId::generate(), 1).len(), 1);
    assert_eq!(session.score().unwrap().correct, 1);
}

#[test]
fn indexed_submission_requires_a_running_session() {
    let questions = vec![choice("one", "A")];
    let mut session = reinforce_core::quiz::QuizSession::new(
        SessionMode::DailyDue,
        questions,
        None,
        None,
        GradingConfig::default(),
        false,
        false,
    )
    .unwrap();
    assert!(session.submit_answer_at(0, keys(&["A"]), base()).is_err());
    assert!(session.select_index(0, base()).is_err());
    session.start(base());
    session.submit_answer(keys(&["A"]), base()).unwrap();
    assert_eq!(session.state(), SessionState::Submitted);
    assert!(session.submit_answer_at(0, keys(&["A"]), base()).is_err());
}

#[test]
fn practical_timeout_and_linear_submit_never_duplicate_answered_indexes() {
    let questions = vec![choice("one", "A"), choice("two", "B")];
    let mut session = reinforce_core::quiz::QuizSession::new(
        SessionMode::PracticalExam,
        questions,
        None,
        Some(30),
        GradingConfig::default(),
        false,
        false,
    )
    .unwrap();
    session.start(base());

    // Answer index 0 via indexed submission; ticking past the 30s limit must not
    // record a timeout or overwrite/duplicate index 0.
    let outcome = session
        .submit_answer_at(0, keys(&["A"]), at(5))
        .unwrap()
        .unwrap();
    assert!(outcome.is_correct);
    assert!(matches!(
        session.tick(at(45)).unwrap(),
        reinforce_core::quiz::TickOutcome::None
    ));
    assert_eq!(session.answers().len(), 1);
    assert_eq!(session.graded().len(), 1);
    assert!(!session.answer_for(0).unwrap().timed_out);

    // Move to index 1, then select back to already-answered index 0; ticking past
    // the limit must still not duplicate or overwrite index 0.
    session.select_index(1, at(50)).unwrap();
    session.select_index(0, at(55)).unwrap();
    assert!(matches!(
        session.tick(at(100)).unwrap(),
        reinforce_core::quiz::TickOutcome::None
    ));
    assert_eq!(session.answers().len(), 1);
    assert_eq!(session.graded().len(), 1);
    assert!(session.graded_for(0).unwrap().outcome.is_correct);

    // Mixing linear submit_answer on already-answered index 0 must replace in place
    // rather than pushing a duplicate entry, then advance to index 1.
    let replaced = session
        .submit_answer(keys(&["B"]), at(105))
        .unwrap()
        .unwrap();
    assert!(!replaced.is_correct);
    assert_eq!(session.state(), SessionState::InProgress { index: 1 });
    assert_eq!(session.answers().len(), 1);
    assert_eq!(session.graded().len(), 1);

    // Unanswered index 1 still times out normally and advances to Submitted.
    let tick_outcome = session.tick(at(140)).unwrap();
    assert!(matches!(
        tick_outcome,
        reinforce_core::quiz::TickOutcome::QuestionTimedOut { index: 1, .. }
    ));
    assert_eq!(session.state(), SessionState::Submitted);
    assert_eq!(session.answers().len(), 2);
    assert_eq!(session.graded().len(), 2);
    let score = session.score().unwrap();
    assert_eq!((score.correct, score.scoreable), (0, 2));
    assert_eq!(session.attempts(&UserId::generate(), 1).len(), 2);
}

#[test]
fn scoped_weakness_report_excludes_other_subject_questions_and_cards() {
    let database = test_database();
    let connection = database.connection();
    let user = insert_user(connection);

    let mut physics_card = knowledge("physics concept");
    physics_card.subject = "physics".to_owned();
    let mut chemistry_card = knowledge("chemistry concept");
    chemistry_card.subject = "chemistry".to_owned();
    store::insert_knowledge_card(connection, &physics_card).unwrap();
    store::insert_knowledge_card(connection, &chemistry_card).unwrap();

    let physics_q = QuestionSpec::new(
        "physics q",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .subject("physics")
    .options(vec![option("A"), option("B")])
    .build();
    let chemistry_q = QuestionSpec::new(
        "chemistry q",
        QuestionType::SingleChoice,
        GradingMode::Exact,
        vec!["A".to_owned()],
    )
    .subject("chemistry")
    .options(vec![option("A"), option("B")])
    .build();
    store::insert_question_card(connection, &physics_q).unwrap();
    store::insert_question_card(connection, &chemistry_q).unwrap();
    store::insert_edge(
        connection,
        &tests_edge(
            EdgeEndpoint::Question {
                id: physics_q.id.clone(),
            },
            physics_card.id.clone(),
        ),
    )
    .unwrap();

    // Physics question: mild weakness (1 wrong, 1 right).
    // Chemistry question & chemistry card: severe weakness (3 wrong guessed) that would
    // outrank physics if erroneously included in knowledge_cards.
    let logs = [
        attempt(
            &user,
            CardId::from(physics_q.id.clone()),
            false,
            Confidence::Split,
            10_000,
            at(1),
            json!({"answer": {"kind": "keys", "values": ["B"]}}),
        ),
        attempt(
            &user,
            CardId::from(physics_q.id.clone()),
            true,
            Confidence::Certain,
            2_000,
            at(2),
            json!({"answer": {"kind": "keys", "values": ["A"]}}),
        ),
        attempt(
            &user,
            CardId::from(chemistry_q.id.clone()),
            false,
            Confidence::Guessed,
            30_000,
            at(3),
            json!({"answer": {"kind": "keys", "values": ["B"]}}),
        ),
        attempt(
            &user,
            CardId::from(chemistry_card.id.clone()),
            false,
            Confidence::Guessed,
            30_000,
            at(4),
            json!({"answer": {"kind": "keys", "values": ["B"]}}),
        ),
    ];
    for log in &logs {
        study_store::append_attempt(connection, log).unwrap();
    }

    let scope = vec!["physics".to_owned()];
    let report =
        reinforce_core::weakness::build_report_scoped(connection, &user.id, 1, Some(&scope))
            .unwrap();
    assert_eq!(report.questions.len(), 1);
    assert_eq!(report.questions[0].question_id, physics_q.id);
    assert_eq!(
        report
            .knowledge_cards
            .iter()
            .map(|item| item.card_id.clone())
            .collect::<Vec<_>>(),
        vec![physics_card.id.clone()],
        "out-of-scope chemistry question and card must never appear in physics knowledge_cards"
    );

    let empty_report =
        reinforce_core::weakness::build_report_scoped(connection, &user.id, 10, Some(&[])).unwrap();
    assert!(empty_report.questions.is_empty());
    assert!(empty_report.knowledge_cards.is_empty());
}

#[test]
fn each_pin_question_uses_the_aspect_ratio_of_its_own_image() {
    let database = test_database();
    let connection = database.connection();
    let mut ids = Vec::new();
    for (index, (width, height)) in [(2000, 1000), (500, 1000)].into_iter().enumerate() {
        let resource = Resource {
            id: ResourceId::generate(),
            kind: ResourceKind::Image,
            title: format!("image {index}"),
            sha256: ContentHash::from_bytes(format!("image {index}").as_bytes()),
            byte_size: 1,
            page_count: None,
            width: Some(width),
            height: Some(height),
            license: None,
            attribution_url: None,
            attribution_notice: None,
            sensitivity: Sensitivity::Normal,
            export_policy: ExportPolicy::Allow,
            created_at: base(),

            owner_user_id: test_owner_id(),
            visibility: reinforce_core::Visibility::Public,
        };
        store::upsert_resource(connection, &resource).unwrap();
        let question = QuestionSpec::new(
            "locate",
            QuestionType::PinLocate,
            GradingMode::Exact,
            vec!["1".to_owned()],
        )
        .stem(vec![ContentBlock::InteractivePins {
            resource_id: resource.id,
            overlay_resource_id: None,
            pins: vec![pin("target", None)],
        }])
        .build();
        store::insert_question_card(connection, &question).unwrap();
        ids.push(question.id);
    }
    let options = BuildOptions {
        pin_radius: 0.1,
        ..BuildOptions::default()
    };
    let mut session = build_practical_exam(connection, &ids, &options).unwrap();
    session.start(base());
    // A 0.08 horizontal offset is 0.16 image heights on the wide image (miss)
    // and 0.04 on the tall one (hit).
    for (id, expected) in ids.iter().zip([false, true]) {
        let index = session
            .questions()
            .iter()
            .position(|question| &question.id == id)
            .unwrap();
        let graded = session
            .submit_answer_at(
                index,
                QuizAnswer {
                    submission: AnswerSubmission::PinClicks {
                        clicks: vec![PinClick {
                            no: 1,
                            point: NormalizedPoint { x: 0.58, y: 0.5 },
                        }],
                    },
                    confidence: Confidence::Certain,
                    error_tags: vec![],
                },
                base(),
            )
            .unwrap();
        assert_eq!(graded.unwrap().is_correct, expected);
    }
}

#[test]
fn identify_terms_belong_to_their_own_pin() {
    let second = Pin {
        no: 2,
        ..pin("vena cava", None)
    };
    let question = QuestionSpec::new(
        "identify",
        QuestionType::PinIdentify,
        GradingMode::Exact,
        vec!["1".to_owned(), "2".to_owned()],
    )
    .stem(vec![ContentBlock::InteractivePins {
        resource_id: ResourceId::generate(),
        overlay_resource_id: None,
        pins: vec![pin("aorta", None), second],
    }])
    .build();
    for (values, expected) in [
        (["aorta", "vena cava"], true),
        (["vena cava", "aorta"], false),
    ] {
        let graded = grade_question(
            &question,
            &AnswerSubmission::Keys {
                values: values.map(str::to_owned).to_vec(),
            },
            &GradingConfig::default(),
            true,
        )
        .unwrap();
        assert_eq!(graded.is_correct, expected);
    }
}

#[test]
fn pin_targets_skip_voided_and_unanswered_identify_questions_and_repeats() {
    let build = |kind, mode, answer: Vec<&str>| {
        QuestionSpec::new(
            "pins",
            kind,
            mode,
            answer.into_iter().map(str::to_owned).collect(),
        )
        .stem(pin_stem(pin("aorta", None)))
        .build()
    };
    let targets = |question: &QuestionCard| reinforce_core::quiz::pin_targets(question);
    use GradingMode::{Exact, Voided};
    use QuestionType::{PinIdentify, PinLocate};
    assert!(targets(&build(PinIdentify, Voided, vec![])).is_empty());
    assert!(targets(&build(PinLocate, Voided, vec![])).is_empty());
    assert!(targets(&build(PinIdentify, Exact, vec![])).is_empty());
    assert_eq!(targets(&build(PinLocate, Exact, vec![])), vec![1]);
    assert_eq!(targets(&build(PinLocate, Exact, vec!["1", "1"])), vec![1]);
}
