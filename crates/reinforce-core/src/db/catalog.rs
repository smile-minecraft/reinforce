//! Catalogue queries for clients that browse the store without the HTTP API.
//!
//! These read-only helpers answer the questions a native or offline client asks
//! when rendering a library view: which subjects exist, what each subject
//! contains, how a note outline resolves to cards, and what an exam set holds.
//! Ordering is deterministic (`id` order, question cards by number) so clients
//! can page through results without duplicates.

use std::collections::HashSet;

use rusqlite::{Connection, params};
use serde::Serialize;

use crate::UserId;
use crate::content::{ExamSet, KnowledgeCard, Note, OutlineNode, QuestionCard, QuestionGroup};
use crate::db::access::{AccessPolicy, Capability};
use crate::db::content::{
    get_exam_set, get_knowledge_card, get_note, get_question_card, get_question_group,
};
use crate::primitives::{CardStatus, Result, Visibility};
use crate::{ExamSetId, KnowledgeCardId, NoteId, QuestionCardId, QuestionGroupId};

const MAX_LIST_LIMIT: usize = 1000;

fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit.clamp(1, MAX_LIST_LIMIT)).unwrap_or(1000)
}

fn count_of(value: i64) -> u32 {
    u32::try_from(value.max(0)).unwrap_or(u32::MAX)
}

/// Per-subject totals for a library landing view.
///
/// Note, knowledge card and question card counts only include `published`
/// rows; task drills and quizzes cannot reach unpublished content. Exam sets
/// carry no status of their own, so `exam_set_count` counts every set of the
/// subject and [`ExamSetSummary`] reports how many of its questions are
/// published.
///
/// `owner_user_id` and `visibility` scope one row to a single owner and
/// audience, which is what [`list_subjects_for`] returns: two accounts holding
/// a subject of the same name are two rows. The aggregate [`list_subjects`]
/// leaves both `None` because it merges every owner and both visibilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectSummary {
    pub subject: String,
    pub owner_user_id: Option<UserId>,
    pub visibility: Option<Visibility>,
    pub note_count: u32,
    pub knowledge_card_count: u32,
    pub exam_set_count: u32,
    pub question_card_count: u32,
}

/// An exam set plus the size of its question bank.
#[derive(Debug, Clone, PartialEq)]
pub struct ExamSetSummary {
    pub exam_set: ExamSet,
    pub question_count: u32,
    pub published_question_count: u32,
}

/// A note with its outline resolved to stored cards.
///
/// `cards` holds the referenced cards in first-appearance order without
/// duplicates. `missing_card_ids` lists references whose card is absent so the
/// caller can decide whether that is a repair or an error.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteOutline {
    pub note: Note,
    pub cards: Vec<KnowledgeCard>,
    pub missing_card_ids: Vec<KnowledgeCardId>,
}

/// Counts every subject that owns at least one row in any content table.
pub fn list_subjects(connection: &Connection) -> Result<Vec<SubjectSummary>> {
    let mut statement = connection.prepare(
        "WITH subjects(subject) AS (
             SELECT subject FROM notes
             UNION SELECT subject FROM knowledge_cards
             UNION SELECT subject FROM exam_sets
             UNION SELECT subject FROM question_cards
         )
         SELECT subjects.subject,
             (SELECT COUNT(*) FROM notes n
                 WHERE n.subject = subjects.subject AND n.status = 'published'),
             (SELECT COUNT(*) FROM knowledge_cards k
                 WHERE k.subject = subjects.subject AND k.status = 'published'),
             (SELECT COUNT(*) FROM exam_sets e WHERE e.subject = subjects.subject),
             (SELECT COUNT(*) FROM question_cards q
                 WHERE q.subject = subjects.subject AND q.status = 'published')
         FROM subjects
         ORDER BY subjects.subject",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(SubjectSummary {
            subject: row.get(0)?,
            owner_user_id: None,
            visibility: None,
            note_count: count_of(row.get(1)?),
            knowledge_card_count: count_of(row.get(2)?),
            exam_set_count: count_of(row.get(3)?),
            question_card_count: count_of(row.get(4)?),
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// Every subject scope this viewer may read.
///
/// A scope is one `(subject, visibility, owner)` triple, so a private subject
/// of the viewer and a public subject of another account with the same name
/// are two separate rows instead of one merged total. `None` keeps every scope
/// (CLI and desktop).
pub fn list_subjects_for(
    connection: &Connection,
    viewer: Option<&UserId>,
) -> Result<Vec<SubjectSummary>> {
    let mut statement = connection.prepare(
        "WITH scopes(subject, owner_user_id, visibility) AS (
             SELECT subject, owner_user_id, visibility FROM notes
             UNION SELECT subject, owner_user_id, visibility FROM knowledge_cards
             UNION SELECT subject, owner_user_id, visibility FROM exam_sets
             UNION SELECT subject, owner_user_id, visibility FROM question_cards
         )
         SELECT scopes.subject,
             scopes.owner_user_id,
             scopes.visibility,
             (SELECT COUNT(*) FROM notes n
                 WHERE n.subject = scopes.subject
                   AND n.owner_user_id = scopes.owner_user_id
                   AND n.visibility = scopes.visibility
                   AND n.status = 'published'),
             (SELECT COUNT(*) FROM knowledge_cards k
                 WHERE k.subject = scopes.subject
                   AND k.owner_user_id = scopes.owner_user_id
                   AND k.visibility = scopes.visibility
                   AND k.status = 'published'),
             (SELECT COUNT(*) FROM exam_sets e
                 WHERE e.subject = scopes.subject
                   AND e.owner_user_id = scopes.owner_user_id
                   AND e.visibility = scopes.visibility),
             (SELECT COUNT(*) FROM question_cards q
                 WHERE q.subject = scopes.subject
                   AND q.owner_user_id = scopes.owner_user_id
                   AND q.visibility = scopes.visibility
                   AND q.status = 'published')
         FROM scopes
         WHERE (?1 IS NULL OR scopes.visibility = 'public' OR scopes.owner_user_id = ?1)
         ORDER BY scopes.subject, scopes.visibility, scopes.owner_user_id",
    )?;
    let rows = statement.query_map(params![viewer], |row| {
        Ok(SubjectSummary {
            subject: row.get(0)?,
            owner_user_id: row.get(1)?,
            visibility: row.get(2)?,
            note_count: count_of(row.get(3)?),
            knowledge_card_count: count_of(row.get(4)?),
            exam_set_count: count_of(row.get(5)?),
            question_card_count: count_of(row.get(6)?),
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// Lists notes, optionally narrowed to one subject and one status.
pub fn list_notes(
    connection: &Connection,
    subject: Option<&str>,
    status: Option<CardStatus>,
    limit: usize,
) -> Result<Vec<Note>> {
    let mut statement = connection.prepare(
        "SELECT id FROM notes
         WHERE (?1 IS NULL OR subject = ?1) AND (?2 IS NULL OR status = ?2)
         ORDER BY id LIMIT ?3",
    )?;
    let ids = statement
        .query_map(params![subject, status, limit_of(limit)], |row| {
            row.get::<_, NoteId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut notes = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(note) = get_note(connection, &id)? {
            notes.push(note);
        }
    }
    Ok(notes)
}

/// Lists knowledge cards, optionally narrowed to one subject and one status.
pub fn list_knowledge_cards(
    connection: &Connection,
    subject: Option<&str>,
    status: Option<CardStatus>,
    limit: usize,
) -> Result<Vec<KnowledgeCard>> {
    let mut statement = connection.prepare(
        "SELECT id FROM knowledge_cards
         WHERE (?1 IS NULL OR subject = ?1) AND (?2 IS NULL OR status = ?2)
         ORDER BY id LIMIT ?3",
    )?;
    let ids = statement
        .query_map(params![subject, status, limit_of(limit)], |row| {
            row.get::<_, KnowledgeCardId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut cards = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(card) = get_knowledge_card(connection, &id)? {
            cards.push(card);
        }
    }
    Ok(cards)
}

/// Lists exam sets with the size of their question banks.
pub fn list_exam_sets(
    connection: &Connection,
    subject: Option<&str>,
    limit: usize,
) -> Result<Vec<ExamSetSummary>> {
    let mut statement = connection.prepare(
        "SELECT exam_sets.id,
             (SELECT COUNT(*) FROM question_cards q WHERE q.exam_set_id = exam_sets.id),
             (SELECT COUNT(*) FROM question_cards q
                 WHERE q.exam_set_id = exam_sets.id AND q.status = 'published')
         FROM exam_sets
         WHERE (?1 IS NULL OR exam_sets.subject = ?1)
         ORDER BY exam_sets.id LIMIT ?2",
    )?;
    let rows = statement.query_map(params![subject, limit_of(limit)], |row| {
        Ok((
            row.get::<_, ExamSetId>(0)?,
            count_of(row.get(1)?),
            count_of(row.get(2)?),
        ))
    })?;
    let mut summaries = Vec::new();
    for row in rows {
        let (id, question_count, published_question_count) = row?;
        if let Some(exam_set) = get_exam_set(connection, &id)? {
            summaries.push(ExamSetSummary {
                exam_set,
                question_count,
                published_question_count,
            });
        }
    }
    Ok(summaries)
}

/// Lists the question groups of one exam set in id order.
pub fn list_question_groups(
    connection: &Connection,
    exam_set_id: &ExamSetId,
    limit: usize,
) -> Result<Vec<QuestionGroup>> {
    let mut statement = connection.prepare(
        "SELECT id FROM question_groups WHERE exam_set_id = ?1
         ORDER BY id LIMIT ?2",
    )?;
    let ids = statement
        .query_map(params![exam_set_id, limit_of(limit)], |row| {
            row.get::<_, QuestionGroupId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut groups = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(group) = get_question_group(connection, &id)? {
            groups.push(group);
        }
    }
    Ok(groups)
}

/// Lists the question cards of one exam set by question number.
///
/// Cards without a number come last so a printed exam keeps its order even
/// when placeholders lack numbering.
pub fn list_question_cards(
    connection: &Connection,
    exam_set_id: &ExamSetId,
    status: Option<CardStatus>,
    limit: usize,
) -> Result<Vec<QuestionCard>> {
    let mut statement = connection.prepare(
        "SELECT id FROM question_cards
         WHERE exam_set_id = ?1 AND (?2 IS NULL OR status = ?2)
         ORDER BY question_no IS NULL, question_no, id LIMIT ?3",
    )?;
    let ids = statement
        .query_map(params![exam_set_id, status, limit_of(limit)], |row| {
            row.get::<_, QuestionCardId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut cards = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(card) = get_question_card(connection, &id)? {
            cards.push(card);
        }
    }
    Ok(cards)
}

/// SQL-level filters for [`list_question_filter_rows`].
#[derive(Debug, Clone, Copy, Default)]
pub struct QuestionFilters<'a> {
    pub subject: Option<&'a str>,
    pub status: Option<CardStatus>,
    pub exam_set_id: Option<&'a ExamSetId>,
    pub question_group_id: Option<&'a QuestionGroupId>,
    /// Rows this account may read; `None` keeps every row (CLI and desktop).
    pub viewer: Option<&'a crate::UserId>,
}

/// One question row with only the columns a list view needs to decide whether
/// a caller may see it: identity, subject, status and (when asked) topics.
/// Everything else stays in the database until a row is actually returned.
#[derive(Debug, Clone)]
pub struct QuestionFilterRow {
    pub id: QuestionCardId,
    pub subject: String,
    pub status: CardStatus,
    pub topics: Option<Vec<String>>,
}

/// Lists every question card matching the SQL filters in display order without
/// truncating. Visibility and topic checks happen per row afterwards, so a
/// page never depends on how many earlier rows the caller may not read.
pub fn list_question_filter_rows(
    connection: &Connection,
    filters: QuestionFilters<'_>,
    with_topics: bool,
) -> Result<Vec<QuestionFilterRow>> {
    let columns = if with_topics {
        "id, subject, status, topics_json"
    } else {
        "id, subject, status"
    };
    let mut statement = connection.prepare(&format!(
        "SELECT {columns} FROM question_cards
         WHERE (?1 IS NULL OR subject = ?1)
           AND (?2 IS NULL OR status = ?2)
           AND (?3 IS NULL OR exam_set_id = ?3)
           AND (?4 IS NULL OR question_group_id = ?4)
           AND (?5 IS NULL OR visibility = 'public' OR owner_user_id = ?5)
         ORDER BY question_no IS NULL, question_no, id"
    ))?;
    let rows = statement.query_map(
        params![
            filters.subject,
            filters.status,
            filters.exam_set_id,
            filters.question_group_id,
            filters.viewer
        ],
        |row| {
            let topics = if with_topics {
                let raw: String = row.get(3)?;
                Some(serde_json::from_str(&raw).unwrap_or_default())
            } else {
                None
            };
            Ok(QuestionFilterRow {
                id: row.get(0)?,
                subject: row.get(1)?,
                status: row.get(2)?,
                topics,
            })
        },
    )?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// One question row with the stored search text, used for similarity ranking
/// without loading every card's blocks.
#[derive(Debug, Clone)]
pub struct QuestionSimilarityRow {
    pub id: QuestionCardId,
    pub subject: String,
    pub status: CardStatus,
    pub topics: Vec<String>,
    pub search_text: String,
}

/// Lists every question card (optionally one subject) with its indexed search
/// text. The similarity tool scores these rows in Rust, so visibility is
/// decided per row and no candidate prefix is ever dropped.
pub fn list_question_similarity_rows(
    connection: &Connection,
    subject: Option<&str>,
) -> Result<Vec<QuestionSimilarityRow>> {
    let mut statement = connection.prepare(
        "SELECT id, subject, status, topics_json, search_text FROM question_cards
         WHERE (?1 IS NULL OR subject = ?1)
         ORDER BY question_no IS NULL, question_no, id",
    )?;
    let rows = statement.query_map(params![subject], |row| {
        let topics: String = row.get(3)?;
        Ok(QuestionSimilarityRow {
            id: row.get(0)?,
            subject: row.get(1)?,
            status: row.get(2)?,
            topics: serde_json::from_str(&topics).unwrap_or_default(),
            search_text: row.get(4)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// Collects the card ids an outline references, depth-first and deduplicated.
pub fn outline_card_ids(outline: &[OutlineNode]) -> Vec<KnowledgeCardId> {
    fn walk(
        nodes: &[OutlineNode],
        seen: &mut HashSet<KnowledgeCardId>,
        ids: &mut Vec<KnowledgeCardId>,
    ) {
        for node in nodes {
            match node {
                OutlineNode::CardRef { card_id } => {
                    if seen.insert(card_id.clone()) {
                        ids.push(card_id.clone());
                    }
                }
                OutlineNode::Section { children, .. } => walk(children, seen, ids),
            }
        }
    }

    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    walk(outline, &mut seen, &mut ids);
    ids
}

/// Loads a note together with every card its outline references.
pub fn note_outline(connection: &Connection, id: &NoteId) -> Result<Option<NoteOutline>> {
    let Some(note) = get_note(connection, id)? else {
        return Ok(None);
    };
    let mut cards = Vec::new();
    let mut missing_card_ids = Vec::new();
    for card_id in outline_card_ids(&note.outline) {
        match get_knowledge_card(connection, &card_id)? {
            Some(card) => cards.push(card),
            None => missing_card_ids.push(card_id),
        }
    }
    Ok(Some(NoteOutline {
        note,
        cards,
        missing_card_ids,
    }))
}

// ---------------------------------------------------------------------------
// Viewer-scoped reads and the access view attached to every response
// ---------------------------------------------------------------------------
//
// Every read entry point answers with the same three access fields: the
// record's `visibility`, its `owner`, and the `can` table for the caller.
// The SQL helpers below push the same rule into the query itself — a row is
// readable when it is public or when the caller owns it — so a page never
// depends on how many earlier rows the caller may not read.

/// The account a record belongs to, as clients render it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContentOwnerView {
    pub id: UserId,
    pub display_name: String,
}

/// What the caller may do with one record, per the permissions contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ContentCanView {
    pub edit: bool,
    pub delete: bool,
    pub publish: bool,
    pub comment: bool,
    pub review: bool,
}

/// `owner` and `can` for one record and one caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContentAccessView {
    pub visibility: Visibility,
    pub owner: ContentOwnerView,
    pub can: ContentCanView,
}

/// Capability table for one record: private content is its owner's alone,
/// public content is readable by everyone and curated by contributors.
pub fn content_can(
    policy: &AccessPolicy,
    owner: &UserId,
    visibility: Visibility,
) -> ContentCanView {
    ContentCanView {
        edit: policy.can_edit(owner, visibility),
        delete: policy.can_delete(owner, visibility),
        publish: policy.can_publish(owner, visibility),
        comment: policy.can_comment(owner, visibility),
        review: visibility == Visibility::Public && policy.has(Capability::Review),
    }
}

/// Display name of the account a record belongs to. A record whose owner row
/// is gone falls back to the id so a response never loses the field.
pub fn owner_view(connection: &Connection, owner: &UserId) -> Result<ContentOwnerView> {
    let display_name = match super::auth::user_by_id(connection, owner)? {
        Some(user) => user.display_name,
        None => owner.as_str().to_owned(),
    };
    Ok(ContentOwnerView {
        id: owner.clone(),
        display_name,
    })
}

/// The access view for one record the caller can already see.
pub fn access_view(
    connection: &Connection,
    policy: &AccessPolicy,
    owner: &UserId,
    visibility: Visibility,
) -> Result<ContentAccessView> {
    Ok(ContentAccessView {
        visibility,
        owner: owner_view(connection, owner)?,
        can: content_can(policy, owner, visibility),
    })
}

/// Adds `owner` and `can` to an already serialized record.
pub fn attach_access(value: &mut serde_json::Value, access: &ContentAccessView) {
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "visibility".to_owned(),
            serde_json::json!(access.visibility),
        );
        object.insert("owner".to_owned(), serde_json::json!(access.owner));
        object.insert("can".to_owned(), serde_json::json!(access.can));
    }
}

/// Owner and visibility of the record a proposal targets, when that record
/// still exists. Edges carry no owner or visibility of their own.
pub fn proposal_target_access(
    connection: &Connection,
    target: &crate::ProposalTarget,
) -> Result<Option<(UserId, Visibility)>> {
    Ok(match target {
        crate::ProposalTarget::Resource(id) => super::content::get_resource(connection, id)?
            .map(|entity| (entity.owner_user_id, entity.visibility)),
        crate::ProposalTarget::KnowledgeCard(id) => get_knowledge_card(connection, id)?
            .map(|entity| (entity.owner_user_id, entity.visibility)),
        crate::ProposalTarget::Note(id) => {
            get_note(connection, id)?.map(|entity| (entity.owner_user_id, entity.visibility))
        }
        crate::ProposalTarget::ExamSet(id) => {
            get_exam_set(connection, id)?.map(|entity| (entity.owner_user_id, entity.visibility))
        }
        crate::ProposalTarget::QuestionGroup(id) => get_question_group(connection, id)?
            .map(|entity| (entity.owner_user_id, entity.visibility)),
        crate::ProposalTarget::QuestionCard(id) => get_question_card(connection, id)?
            .map(|entity| (entity.owner_user_id, entity.visibility)),
        crate::ProposalTarget::Edge(_) => None,
    })
}

/// Serializes one record and attaches its access view.
pub fn view_value<T: Serialize + ?Sized>(
    connection: &Connection,
    policy: &AccessPolicy,
    entity: &T,
    owner: &UserId,
    visibility: Visibility,
) -> Result<serde_json::Value> {
    let mut value = serde_json::to_value(entity).unwrap_or(serde_json::Value::Null);
    attach_access(
        &mut value,
        &access_view(connection, policy, owner, visibility)?,
    );
    Ok(value)
}

/// Notes this viewer may read: public rows plus their own private rows.
pub fn list_notes_for(
    connection: &Connection,
    subject: Option<&str>,
    status: Option<CardStatus>,
    limit: usize,
    viewer: Option<&UserId>,
) -> Result<Vec<Note>> {
    let mut statement = connection.prepare(
        "SELECT id FROM notes
         WHERE (?1 IS NULL OR subject = ?1) AND (?2 IS NULL OR status = ?2)
           AND (?3 IS NULL OR visibility = 'public' OR owner_user_id = ?3)
         ORDER BY id LIMIT ?4",
    )?;
    let ids = statement
        .query_map(params![subject, status, viewer, limit_of(limit)], |row| {
            row.get::<_, NoteId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut notes = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(note) = get_note(connection, &id)? {
            notes.push(note);
        }
    }
    Ok(notes)
}

/// Knowledge cards this viewer may read.
pub fn list_knowledge_cards_for(
    connection: &Connection,
    subject: Option<&str>,
    status: Option<CardStatus>,
    limit: usize,
    viewer: Option<&UserId>,
) -> Result<Vec<KnowledgeCard>> {
    let mut statement = connection.prepare(
        "SELECT id FROM knowledge_cards
         WHERE (?1 IS NULL OR subject = ?1) AND (?2 IS NULL OR status = ?2)
           AND (?3 IS NULL OR visibility = 'public' OR owner_user_id = ?3)
         ORDER BY id LIMIT ?4",
    )?;
    let ids = statement
        .query_map(params![subject, status, viewer, limit_of(limit)], |row| {
            row.get::<_, KnowledgeCardId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut cards = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(card) = get_knowledge_card(connection, &id)? {
            cards.push(card);
        }
    }
    Ok(cards)
}

/// Exam sets this viewer may read.
pub fn list_exam_sets_for(
    connection: &Connection,
    subject: Option<&str>,
    limit: usize,
    viewer: Option<&UserId>,
) -> Result<Vec<ExamSetSummary>> {
    let mut statement = connection.prepare(
        "SELECT exam_sets.id,
             (SELECT COUNT(*) FROM question_cards q WHERE q.exam_set_id = exam_sets.id),
             (SELECT COUNT(*) FROM question_cards q
                 WHERE q.exam_set_id = exam_sets.id AND q.status = 'published')
         FROM exam_sets
         WHERE (?1 IS NULL OR exam_sets.subject = ?1)
           AND (?2 IS NULL OR exam_sets.visibility = 'public' OR exam_sets.owner_user_id = ?2)
         ORDER BY exam_sets.id LIMIT ?3",
    )?;
    let rows = statement.query_map(params![subject, viewer, limit_of(limit)], |row| {
        Ok((
            row.get::<_, ExamSetId>(0)?,
            count_of(row.get(1)?),
            count_of(row.get(2)?),
        ))
    })?;
    let mut summaries = Vec::new();
    for row in rows {
        let (id, question_count, published_question_count) = row?;
        if let Some(exam_set) = get_exam_set(connection, &id)? {
            summaries.push(ExamSetSummary {
                exam_set,
                question_count,
                published_question_count,
            });
        }
    }
    Ok(summaries)
}

/// Question groups this viewer may read, optionally narrowed to one exam set.
pub fn list_question_groups_for(
    connection: &Connection,
    exam_set_id: Option<&ExamSetId>,
    limit: usize,
    viewer: Option<&UserId>,
) -> Result<Vec<QuestionGroup>> {
    let mut statement = connection.prepare(
        "SELECT id FROM question_groups
         WHERE (?1 IS NULL OR exam_set_id = ?1)
           AND (?2 IS NULL OR visibility = 'public' OR owner_user_id = ?2)
         ORDER BY id LIMIT ?3",
    )?;
    let ids = statement
        .query_map(params![exam_set_id, viewer, limit_of(limit)], |row| {
            row.get::<_, QuestionGroupId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut groups = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(group) = get_question_group(connection, &id)? {
            groups.push(group);
        }
    }
    Ok(groups)
}

/// Question cards this viewer may read, optionally narrowed to one subject.
pub fn list_question_cards_for_subject(
    connection: &Connection,
    subject: Option<&str>,
    status: Option<CardStatus>,
    limit: usize,
    viewer: Option<&UserId>,
) -> Result<Vec<QuestionCard>> {
    let mut statement = connection.prepare(
        "SELECT id FROM question_cards
         WHERE (?1 IS NULL OR subject = ?1) AND (?2 IS NULL OR status = ?2)
           AND (?3 IS NULL OR visibility = 'public' OR owner_user_id = ?3)
         ORDER BY question_no IS NULL, question_no, id LIMIT ?4",
    )?;
    let ids = statement
        .query_map(params![subject, status, viewer, limit_of(limit)], |row| {
            row.get::<_, QuestionCardId>(0)
        })?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut cards = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(card) = get_question_card(connection, &id)? {
            cards.push(card);
        }
    }
    Ok(cards)
}

/// Question cards of one exam set that this viewer may read.
pub fn list_question_cards_for(
    connection: &Connection,
    exam_set_id: &ExamSetId,
    status: Option<CardStatus>,
    limit: usize,
    viewer: Option<&UserId>,
) -> Result<Vec<QuestionCard>> {
    let mut statement = connection.prepare(
        "SELECT id FROM question_cards
         WHERE exam_set_id = ?1 AND (?2 IS NULL OR status = ?2)
           AND (?3 IS NULL OR visibility = 'public' OR owner_user_id = ?3)
         ORDER BY question_no IS NULL, question_no, id LIMIT ?4",
    )?;
    let ids = statement
        .query_map(
            params![exam_set_id, status, viewer, limit_of(limit)],
            |row| row.get::<_, QuestionCardId>(0),
        )?
        .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
    let mut cards = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(card) = get_question_card(connection, &id)? {
            cards.push(card);
        }
    }
    Ok(cards)
}

/// Similarity rows this viewer may read, so a private question never ranks
/// against another account's free-text query.
pub fn list_question_similarity_rows_for(
    connection: &Connection,
    subject: Option<&str>,
    viewer: Option<&UserId>,
) -> Result<Vec<QuestionSimilarityRow>> {
    let mut statement = connection.prepare(
        "SELECT id, subject, status, topics_json, search_text FROM question_cards
         WHERE (?1 IS NULL OR subject = ?1)
           AND (?2 IS NULL OR visibility = 'public' OR owner_user_id = ?2)
         ORDER BY question_no IS NULL, question_no, id",
    )?;
    let rows = statement.query_map(params![subject, viewer], |row| {
        let topics: String = row.get(3)?;
        Ok(QuestionSimilarityRow {
            id: row.get(0)?,
            subject: row.get(1)?,
            status: row.get(2)?,
            topics: serde_json::from_str(&topics).unwrap_or_default(),
            search_text: row.get(4)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}
