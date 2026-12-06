//! Human revision of an already published entity.
//!
//! [`super::edit::revise_pending_proposal`] edits work that has not been applied
//! yet; this module edits the live row. It reads the current entity, merges only
//! the fields the caller supplied and re-runs the same snapshot gate a batch
//! submission goes through, so a revision cannot skip referential integrity,
//! count conservation or the verification lock.
//!
//! Four properties make the write safe:
//!
//! * Identity fields (`id`, `created_at`, `anchor_ids`, `verification`,
//!   `unsure_count`) always come from the database. A client that echoes a whole
//!   entity back cannot rename it, re-date it, attach anchors it never proved or
//!   grant itself verification.
//! * `verification` is downgraded to `unchecked` for every non-owner caller, the
//!   same rule `batch::prepare` applies to every other non-owner write, because
//!   a verified row is owner-only.
//! * Edges live in their own table and this path never stages them, so a
//!   revision cannot delete or rewrite an existing edge.
//! * Kinds that carry `updated_at` require the caller's `expected_updated_at`,
//!   so two people editing the same card cannot silently overwrite each other.
//!
//! Every revision leaves a `Proposal` row: the audit trail records who changed
//! what, and whether the change was applied immediately or left pending.

use std::str::FromStr;

use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::Timestamp;
use crate::content::{Proposal, ProposalTarget};
use crate::db::access::AccessPolicy;
use crate::db::content as store;
use crate::primitives::{
    Error, ExamSetId, KnowledgeCardId, NoteId, ProposalId, ProposalStatus, QuestionCardId,
    QuestionGroupId, Result, UserId, Verification,
};
use crate::validation::{
    Actor, Snapshot, Staged, ValidationError, ValidationReport, ValidationRule, validate_snapshot,
};

use super::batch::{self, BatchPayload, OperationKind, StoredOperation};
use super::engine;

/// Review note recorded when a revision is applied immediately.
const REVISED_NOTE: &str = "revised and published by a reviewer";

/// Fields a revision may never change, whatever the request carries.
const FROZEN_FIELDS: [&str; 7] = [
    "id",
    "created_at",
    "anchor_ids",
    "verification",
    "unsure_count",
    "owner_user_id",
    "visibility",
];

/// Entity kinds a published revision can target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublishedEntityKind {
    KnowledgeCard,
    QuestionCard,
    Note,
    ExamSet,
    QuestionGroup,
}

impl PublishedEntityKind {
    pub const ALL: [Self; 5] = [
        Self::KnowledgeCard,
        Self::QuestionCard,
        Self::Note,
        Self::ExamSet,
        Self::QuestionGroup,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KnowledgeCard => "knowledge_card",
            Self::QuestionCard => "question_card",
            Self::Note => "note",
            Self::ExamSet => "exam_set",
            Self::QuestionGroup => "question_group",
        }
    }

    pub const fn operation_kind(self) -> OperationKind {
        match self {
            Self::KnowledgeCard => OperationKind::KnowledgeCard,
            Self::QuestionCard => OperationKind::QuestionCard,
            Self::Note => OperationKind::Note,
            Self::ExamSet => OperationKind::ExamSet,
            Self::QuestionGroup => OperationKind::QuestionGroup,
        }
    }

    /// Kinds whose row carries `updated_at` are edited optimistically: the
    /// caller must send the timestamp it read, and a stale one is a conflict.
    /// `exam_set` and `question_group` have no such column.
    pub const fn has_updated_at(self) -> bool {
        matches!(self, Self::KnowledgeCard | Self::QuestionCard | Self::Note)
    }
}

impl FromStr for PublishedEntityKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        let normalized = value.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == normalized)
            .ok_or_else(|| {
                Error::InvalidValue(
                    "kind",
                    format!(
                        "{value}; use {}",
                        Self::ALL
                            .iter()
                            .map(|kind| kind.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            })
    }
}

/// One addressed published entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishedEntityRef {
    KnowledgeCard(KnowledgeCardId),
    QuestionCard(QuestionCardId),
    Note(NoteId),
    ExamSet(ExamSetId),
    QuestionGroup(QuestionGroupId),
}

impl PublishedEntityRef {
    /// Parses the id for a known kind, so the caller cannot address a card with
    /// a note id.
    pub fn parse(kind: PublishedEntityKind, id: &str) -> Result<Self> {
        Ok(match kind {
            PublishedEntityKind::KnowledgeCard => Self::KnowledgeCard(id.parse()?),
            PublishedEntityKind::QuestionCard => Self::QuestionCard(id.parse()?),
            PublishedEntityKind::Note => Self::Note(id.parse()?),
            PublishedEntityKind::ExamSet => Self::ExamSet(id.parse()?),
            PublishedEntityKind::QuestionGroup => Self::QuestionGroup(id.parse()?),
        })
    }

    pub const fn kind(&self) -> PublishedEntityKind {
        match self {
            Self::KnowledgeCard(_) => PublishedEntityKind::KnowledgeCard,
            Self::QuestionCard(_) => PublishedEntityKind::QuestionCard,
            Self::Note(_) => PublishedEntityKind::Note,
            Self::ExamSet(_) => PublishedEntityKind::ExamSet,
            Self::QuestionGroup(_) => PublishedEntityKind::QuestionGroup,
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            Self::KnowledgeCard(id) => id.as_str(),
            Self::QuestionCard(id) => id.as_str(),
            Self::Note(id) => id.as_str(),
            Self::ExamSet(id) => id.as_str(),
            Self::QuestionGroup(id) => id.as_str(),
        }
    }

    pub fn target(&self) -> ProposalTarget {
        match self {
            Self::KnowledgeCard(id) => ProposalTarget::KnowledgeCard(id.clone()),
            Self::QuestionCard(id) => ProposalTarget::QuestionCard(id.clone()),
            Self::Note(id) => ProposalTarget::Note(id.clone()),
            Self::ExamSet(id) => ProposalTarget::ExamSet(id.clone()),
            Self::QuestionGroup(id) => ProposalTarget::QuestionGroup(id.clone()),
        }
    }
}

/// Why an `expected_updated_at` cannot be used for the requested kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedUpdatedAtIssue {
    /// The kind carries `updated_at`, so the conflict check needs the value.
    Missing,
    /// The kind has no `updated_at` column, so a value is meaningless.
    Unsupported,
}

/// Who is revising and how the result is stored.
#[derive(Debug, Clone, Copy)]
pub struct ReviseEntityOptions<'a> {
    pub actor: &'a Actor,
    pub user_id: &'a UserId,
    /// Recorded as `reviewed_by_name` when the revision publishes immediately.
    pub reviewer_name: &'a str,
    pub policy: &'a AccessPolicy,
    /// Apply the change now instead of staging a pending proposal.
    pub publish_now: bool,
    /// Required for versioned kinds, refused for the others.
    pub expected_updated_at: Option<Timestamp>,
}

#[derive(Debug, Clone)]
pub enum ReviseEntityOutcome {
    Revised {
        /// Audit row describing this revision.
        proposal: Box<Proposal>,
        published: bool,
        applied: usize,
        /// The entity as stored after the revision.
        entity: Value,
    },
    NotFound,
    /// The caller may not apply (or even stage) a change to this entity.
    Forbidden,
    /// The entity moved on since `expected_updated_at` was read.
    Conflict {
        current_updated_at: Timestamp,
    },
    InvalidExpectedUpdatedAt(ExpectedUpdatedAtIssue),
    Rejected {
        errors: ValidationReport,
    },
}

struct LoadedEntity {
    json: Value,
    updated_at: Option<Timestamp>,
}

fn shape_error(field_path: &str, message: impl Into<String>) -> ValidationReport {
    ValidationReport::new(vec![ValidationError {
        op_index: Some(0),
        temp_ref: None,
        field_path: field_path.to_owned(),
        rule: ValidationRule::OperationShape,
        message: message.into(),
    }])
}

/// Reads the current row, applying the same visibility rule as a plain read.
fn load_current(
    connection: &Connection,
    policy: &AccessPolicy,
    target: &PublishedEntityRef,
) -> Result<Option<LoadedEntity>> {
    let loaded = match target {
        PublishedEntityRef::KnowledgeCard(id) => {
            let Some(card) = store::get_knowledge_card(connection, id)? else {
                return Ok(None);
            };
            if !policy.can_read_card_status(&card.subject, card.status) {
                return Ok(None);
            }
            LoadedEntity {
                json: serde_json::to_value(&card)?,
                updated_at: Some(card.updated_at),
            }
        }
        PublishedEntityRef::QuestionCard(id) => {
            let Some(card) = store::get_question_card(connection, id)? else {
                return Ok(None);
            };
            if !policy.can_read_card_status(&card.subject, card.status) {
                return Ok(None);
            }
            LoadedEntity {
                json: serde_json::to_value(&card)?,
                updated_at: Some(card.updated_at),
            }
        }
        PublishedEntityRef::Note(id) => {
            let Some(note) = store::get_note(connection, id)? else {
                return Ok(None);
            };
            if !policy.can_read_card_status(&note.subject, note.status) {
                return Ok(None);
            }
            LoadedEntity {
                json: serde_json::to_value(&note)?,
                updated_at: Some(note.updated_at),
            }
        }
        PublishedEntityRef::ExamSet(id) => {
            let Some(set) = store::get_exam_set(connection, id)? else {
                return Ok(None);
            };
            if !policy.can_view_exam_set_with_db(connection, &set)? {
                return Ok(None);
            }
            LoadedEntity {
                json: serde_json::to_value(&set)?,
                updated_at: None,
            }
        }
        PublishedEntityRef::QuestionGroup(id) => {
            let Some(group) = store::get_question_group(connection, id)? else {
                return Ok(None);
            };
            if !policy.can_view_question_group_with_db(connection, id)? {
                return Ok(None);
            }
            LoadedEntity {
                json: serde_json::to_value(&group)?,
                updated_at: None,
            }
        }
    };
    Ok(Some(loaded))
}

/// Applies the caller's fields on top of the stored row.
///
/// Frozen fields keep their database value, `updated_at` becomes `now`, and a
/// non-owner loses any verification the row held.
fn merge_entity(
    current: &Map<String, Value>,
    patch: &Map<String, Value>,
    actor: &Actor,
    now: Timestamp,
) -> Result<Map<String, Value>> {
    let mut merged = current.clone();
    for (key, value) in patch {
        if FROZEN_FIELDS.contains(&key.as_str()) || key == "updated_at" {
            continue;
        }
        merged.insert(key.clone(), value.clone());
    }
    if merged.contains_key("updated_at") {
        merged.insert("updated_at".to_owned(), Value::String(now.as_str()));
    }
    if !actor.has_owner_privileges() && merged.contains_key("verification") {
        merged.insert(
            "verification".to_owned(),
            serde_json::to_value(Verification::Unchecked)?,
        );
    }
    Ok(merged)
}

/// Builds the one-entity snapshot the validation gate and the apply step read.
fn staged_snapshot(
    actor: &Actor,
    operation: &StoredOperation,
) -> std::result::Result<Snapshot, String> {
    let mut snapshot = Snapshot::new(actor.clone());
    let data = operation.data.clone();
    match operation.op {
        OperationKind::KnowledgeCard => {
            let value = serde_json::from_value(data).map_err(|error| error.to_string())?;
            snapshot.push_knowledge_card(Staged {
                op_index: 0,
                temp_ref: None,
                value,
            });
        }
        OperationKind::QuestionCard => {
            let value = serde_json::from_value(data).map_err(|error| error.to_string())?;
            snapshot.push_question_card(Staged {
                op_index: 0,
                temp_ref: None,
                value,
            });
        }
        OperationKind::Note => {
            let value = serde_json::from_value(data).map_err(|error| error.to_string())?;
            snapshot.push_note(Staged {
                op_index: 0,
                temp_ref: None,
                value,
            });
        }
        OperationKind::ExamSet => {
            let value = serde_json::from_value(data).map_err(|error| error.to_string())?;
            snapshot.push_exam_set(Staged {
                op_index: 0,
                temp_ref: None,
                value,
            });
        }
        OperationKind::QuestionGroup => {
            let value = serde_json::from_value(data).map_err(|error| error.to_string())?;
            snapshot.push_question_group(Staged {
                op_index: 0,
                temp_ref: None,
                value,
            });
        }
        other => return Err(format!("unsupported revision kind {other:?}")),
    }
    Ok(snapshot)
}

/// Revises one published entity in place.
///
/// `data` carries only the fields to change; every other field keeps its stored
/// value. The whole read, permission check, validation, audit row and apply run
/// in one immediate transaction so a concurrent writer cannot slip in between.
pub fn revise_published_entity(
    connection: &mut Connection,
    options: ReviseEntityOptions<'_>,
    target: &PublishedEntityRef,
    data: Value,
) -> Result<ReviseEntityOutcome> {
    let kind = target.kind();
    match (kind.has_updated_at(), options.expected_updated_at) {
        (true, None) => {
            return Ok(ReviseEntityOutcome::InvalidExpectedUpdatedAt(
                ExpectedUpdatedAtIssue::Missing,
            ));
        }
        (false, Some(_)) => {
            return Ok(ReviseEntityOutcome::InvalidExpectedUpdatedAt(
                ExpectedUpdatedAtIssue::Unsupported,
            ));
        }
        _ => {}
    }
    let Value::Object(patch) = data else {
        return Ok(ReviseEntityOutcome::Rejected {
            errors: shape_error("data", "must be an object"),
        });
    };

    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(current) = load_current(&transaction, options.policy, target)? else {
        return Ok(ReviseEntityOutcome::NotFound);
    };
    let now = Timestamp::now();
    let Value::Object(current_fields) = &current.json else {
        return Err(Error::InvalidValue(
            "entity",
            "the stored row is not a JSON object".to_owned(),
        ));
    };

    // Pre-flight permission check on the stored row. A caller who may neither
    // stage nor publish this entity must not learn whether the timestamp is
    // stale or the merged payload can be decoded.
    let provisional_operation = StoredOperation {
        op: kind.operation_kind(),
        temp_ref: None,
        id: target.as_str(),
        data: current.json.clone(),
    };
    let provisional_payload = BatchPayload {
        format: batch::BATCH_FORMAT.to_owned(),
        actor: options.actor.clone(),
        operations: vec![provisional_operation.clone()],
    };
    let published = options.publish_now;
    let mut proposal = Proposal {
        id: ProposalId::generate(),
        target: target.target(),
        payload: serde_json::to_value(&provisional_payload)?,
        submitted_by: batch::submitted_by(options.actor),
        submitted_by_user_id: Some(options.user_id.clone()),
        submitted_by_token_id: None,
        status: if published {
            ProposalStatus::Approved
        } else {
            ProposalStatus::Pending
        },
        kind: if published {
            crate::ProposalKind::Direct
        } else {
            crate::ProposalKind::PublishRequest
        },
        base_payload: None,
        review_note: published.then(|| REVISED_NOTE.to_owned()),
        reviewed_by_user_id: published.then(|| options.user_id.clone()),
        reviewed_by_token_id: None,
        reviewed_by_name: published.then(|| options.reviewer_name.to_owned()),
        reviewed_at: published.then_some(now),
        created_at: now,
        updated_at: now,
        sync_cursor: engine::next_sync_cursor(&transaction)?,
    };
    let allowed = if published {
        options
            .policy
            .can_direct_write_proposal_with_db(&transaction, &proposal)?
    } else {
        options.policy.can_submit_stored_operations_with_db(
            &transaction,
            std::slice::from_ref(&provisional_operation),
        )?
    };
    if !allowed {
        return Ok(ReviseEntityOutcome::Forbidden);
    }

    if let Some(current_updated_at) = current.updated_at
        && options.expected_updated_at != Some(current_updated_at)
    {
        return Ok(ReviseEntityOutcome::Conflict { current_updated_at });
    }

    let merged = merge_entity(current_fields, &patch, options.actor, now)?;
    let merged = Value::Object(merged);

    let operation = StoredOperation {
        op: kind.operation_kind(),
        temp_ref: None,
        id: target.as_str(),
        data: merged.clone(),
    };
    // Decoding here turns a mistyped field into a field error instead of a
    // generic failure, and proves the merged row still matches the schema.
    let mut snapshot = match staged_snapshot(options.actor, &operation) {
        Ok(snapshot) => snapshot,
        Err(message) => {
            return Ok(ReviseEntityOutcome::Rejected {
                errors: shape_error("data", format!("cannot decode the entity: {message}")),
            });
        }
    };
    let payload = BatchPayload {
        format: batch::BATCH_FORMAT.to_owned(),
        actor: options.actor.clone(),
        operations: vec![operation.clone()],
    };
    proposal.payload = serde_json::to_value(&payload)?;

    // The pre-flight check used the stored row; this one covers a patch that
    // moves the entity into a subject the caller cannot write.
    let allowed = if published {
        options
            .policy
            .can_direct_write_proposal_with_db(&transaction, &proposal)?
    } else {
        options
            .policy
            .can_submit_stored_operations_with_db(&transaction, std::slice::from_ref(&operation))?
    };
    if !allowed {
        return Ok(ReviseEntityOutcome::Forbidden);
    }

    let report = validate_snapshot(&snapshot, &*transaction)?;
    if !report.is_ok() {
        return Ok(ReviseEntityOutcome::Rejected { errors: report });
    }

    store::insert_proposal(&transaction, &proposal)?;
    let applied = if published {
        engine::apply_snapshot(&transaction, &mut snapshot, Some(&options.user_id))?
    } else {
        0
    };
    transaction.commit()?;
    Ok(ReviseEntityOutcome::Revised {
        proposal: Box::new(proposal),
        published,
        applied,
        entity: merged,
    })
}
