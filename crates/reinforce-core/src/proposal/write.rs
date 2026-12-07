//! Permissions v2 write engine: the one path every content write takes.
//!
//! Contract: docs/PERMISSIONS.md sections 1 and 2.
//!
//! A batch is resolved to one of two kinds once the caller's rights on every
//! target are known:
//!
//! * [WriteKind::Direct] - the caller may edit every target (private content of
//!   their own; public content of their own or, as a contributor or
//!   administrator, anyone's). The batch is validated and applied inside one
//!   transaction, and the pre-write state of every target is stored in
//!   base_payload: that is both the version record and the input of a rewind.
//! * [WriteKind::PublishRequest] - the caller is pushing private content of
//!   their own to the public warehouse. The snapshot is stamped public,
//!   referenced private cards and resources of the same owner travel with it,
//!   and it is applied only by a reviewer - unless review is disabled and the
//!   caller may publish directly.
//!
//! Both kinds write exactly one proposals row, so every applied row has an
//! audit trail and there is no second write path to keep in sync. Tokens never
//! verify: a token write is stored unchecked.
//!
//! Approval, rejection, withdrawal, deletion and rewinding are the remaining
//! decisions of the same contract and live here too.

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::Timestamp;
use crate::content::{Proposal, ProposalTarget};
use crate::db::access::{AccessPolicy, Capability};
use crate::db::content as store;
use crate::db::settings;
use crate::primitives::{
    Error, ProposalId, ProposalKind, ProposalStatus, Result, UserId, Verification, Visibility,
};
use crate::validation::{Actor, ValidationReport, validate_snapshot};

use super::batch::{self, BatchOperation, BatchPayload, OperationKind, StoredOperation};
use super::engine::{self, BatchCheck, Stamp};
use super::publish::AgentTokenIdentity;

/// Recorded on a write that applied without review.
pub const DIRECT_NOTE: &str = "applied as a direct write";
/// Recorded when a publisher skips review because review is disabled.
pub const AUTO_PUBLISH_NOTE: &str = "published without review by an authorized caller";
/// Recorded on a rewind, which is itself a direct write.
pub const RESTORE_NOTE: &str = "rewound to the stored pre-write state";
/// Recorded when a reviewer approves a publish request.
pub const APPROVED_NOTE: &str = "publish request approved";

/// Ceiling on how many entities one write may touch. A publish request adds one
/// entity per referenced card or resource, so the limit is generous but finite.
const MAX_ENTITIES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteKind {
    Direct,
    PublishRequest,
}

/// Everything the write engine needs besides the operations themselves.
#[derive(Debug, Clone, Copy)]
pub struct WriteOptions<'a> {
    pub actor: &'a Actor,
    pub user_id: Option<&'a UserId>,
    pub policy: Option<&'a AccessPolicy>,
    pub token: Option<&'a AgentTokenIdentity>,
    /// When set, image material in the batch must have a blob below this root.
    pub blobs_root: Option<&'a std::path::Path>,
}

#[derive(Debug, Clone)]
pub enum WriteOutcome {
    /// A direct write: validated, recorded and applied.
    Applied {
        proposal: Box<Proposal>,
        applied: usize,
    },
    /// A publish request waiting for review.
    Staged {
        proposal: Box<Proposal>,
    },
    /// The caller may neither edit nor publish every target.
    NotEligible,
    Rejected {
        errors: ValidationReport,
    },
}

impl WriteOutcome {
    pub fn proposal(&self) -> Option<&Proposal> {
        match self {
            Self::Applied { proposal, .. } | Self::Staged { proposal } => Some(proposal),
            Self::NotEligible | Self::Rejected { .. } => None,
        }
    }

    pub fn applied(&self) -> usize {
        match self {
            Self::Applied { applied, .. } => *applied,
            _ => 0,
        }
    }

    pub fn is_applied(&self) -> bool {
        matches!(self, Self::Applied { .. })
    }
}

fn missing(what: &'static str, id: &str) -> Error {
    Error::InvalidValue(what, format!("referenced {what} {id} does not exist"))
}

fn owned_kind(op: OperationKind) -> bool {
    matches!(
        op,
        OperationKind::Resource
            | OperationKind::KnowledgeCard
            | OperationKind::Note
            | OperationKind::ExamSet
            | OperationKind::QuestionGroup
            | OperationKind::QuestionCard
    )
}

/// The stored row a batch operation addresses, as JSON. None means the
/// operation creates the row. Anchors and edges are unowned and carry neither
/// owner nor visibility.
fn target_value(connection: &Connection, operation: &StoredOperation) -> Result<Option<Value>> {
    let value = match operation.op {
        OperationKind::Resource => store::get_resource(connection, &operation.id.parse()?)?
            .map(serde_json::to_value)
            .transpose()?,
        OperationKind::Anchor => store::get_anchor(connection, &operation.id.parse()?)?
            .map(serde_json::to_value)
            .transpose()?,
        OperationKind::KnowledgeCard => {
            store::get_knowledge_card(connection, &operation.id.parse()?)?
                .map(serde_json::to_value)
                .transpose()?
        }
        OperationKind::Note => store::get_note(connection, &operation.id.parse()?)?
            .map(serde_json::to_value)
            .transpose()?,
        OperationKind::ExamSet => store::get_exam_set(connection, &operation.id.parse()?)?
            .map(serde_json::to_value)
            .transpose()?,
        OperationKind::QuestionGroup => {
            store::get_question_group(connection, &operation.id.parse()?)?
                .map(serde_json::to_value)
                .transpose()?
        }
        OperationKind::QuestionCard => {
            store::get_question_card(connection, &operation.id.parse()?)?
                .map(serde_json::to_value)
                .transpose()?
        }
        OperationKind::Edge => store::get_edge(connection, &operation.id.parse()?)?
            .map(serde_json::to_value)
            .transpose()?,
    };
    Ok(value)
}

fn json_owner(value: &Value) -> Option<UserId> {
    value
        .get("owner_user_id")
        .and_then(Value::as_str)
        .and_then(|id| id.parse().ok())
}

fn json_visibility(value: &Value) -> Visibility {
    value
        .get("visibility")
        .and_then(|raw| serde_json::from_value(raw.clone()).ok())
        .unwrap_or(Visibility::Private)
}

fn json_updated_at(value: &Value) -> Option<Timestamp> {
    value
        .get("updated_at")
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse().ok())
}

/// The visibility an operation asks for. A row that already exists keeps its
/// stored visibility unless the caller says otherwise. A missing field used
/// to mean `private`, which made legacy batches (written before the
/// visibility column existed, when every staged entity was forced public)
/// read as a private new row and get refused as ineligible. A create with no
/// visibility field now means `public` again, so those batches stage as the
/// publish request they always were. Callers that want a private new row
/// send `private` explicitly, which the server write surfaces now do.
fn requested_visibility(operation: &StoredOperation, stored: Option<&Value>) -> Visibility {
    operation
        .data
        .get("visibility")
        .and_then(|raw| serde_json::from_value(raw.clone()).ok())
        .or_else(|| stored.map(json_visibility))
        .unwrap_or(Visibility::Public)
}

/// The pre-write state of every target that already exists, as a batch payload.
/// Stored in base_payload, it is the version record a rewind replays.
pub fn pre_state(connection: &Connection, payload: &BatchPayload) -> Result<BatchPayload> {
    let mut operations = Vec::new();
    for operation in &payload.operations {
        if let Some(value) = target_value(connection, operation)? {
            operations.push(StoredOperation {
                op: operation.op,
                temp_ref: None,
                id: operation.id.clone(),
                data: value,
            });
        }
    }
    Ok(BatchPayload {
        format: batch::BATCH_FORMAT.to_owned(),
        actor: payload.actor.clone(),
        operations,
    })
}

/// Targets whose stored row no longer matches the recorded pre-write state. A
/// publish request naming one of them is outdated: the owner edited the
/// original after the snapshot was taken.
pub fn outdated_targets(connection: &Connection, base: &BatchPayload) -> Result<Vec<String>> {
    let mut outdated = Vec::new();
    for operation in &base.operations {
        let Some(stored) = target_value(connection, operation)? else {
            continue;
        };
        if json_updated_at(&stored) != json_updated_at(&operation.data) {
            outdated.push(operation.id.clone());
        }
    }
    Ok(outdated)
}

fn collect_card_refs(value: &Value, cards: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_card_refs(item, cards);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                if key == "linked_card_ids" || key == "knowledge_card_ids" {
                    if let Value::Array(ids) = item {
                        cards.extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
                    }
                } else {
                    collect_card_refs(item, cards);
                }
            }
        }
        _ => {}
    }
}

/// Collects the ids an entity references: resources through explicit fields,
/// blocks and anchors, cards through the option links of a question card.
fn referenced_ids(value: &Value, resources: &mut Vec<String>, cards: &mut Vec<String>) {
    const BLOCK_FIELDS: [&str; 4] = [
        "blocks",
        "stem_blocks",
        "explanation_blocks",
        "shared_stem_blocks",
    ];
    for field in ["resource_id", "source_resource_id"] {
        if let Some(id) = value.get(field).and_then(Value::as_str) {
            resources.push(id.to_owned());
        }
    }
    for field in BLOCK_FIELDS {
        let mut found = Vec::new();
        crate::db::access::collect_block_resource_refs(value.get(field), &mut found);
        resources.extend(found);
    }
    collect_card_refs(value, cards);
}

fn is_carried(operations: &[StoredOperation], op: OperationKind, id: &str) -> bool {
    operations
        .iter()
        .any(|operation| operation.op == op && operation.id == id)
}

fn carry(
    operations: &mut Vec<StoredOperation>,
    op: OperationKind,
    id: &str,
    value: Value,
) -> Result<()> {
    operations.push(StoredOperation {
        op,
        temp_ref: None,
        id: id.to_owned(),
        data: value,
    });
    if operations.len() > MAX_ENTITIES {
        return Err(Error::InvalidValue(
            "operations",
            "the write touches too many entities".to_owned(),
        ));
    }
    Ok(())
}

/// Applies the reference rules to a batch before it is stamped and validated.
///
/// * A public write may not reference private content, so the caller's own
///   private cards and resources travel with it as public rows.
/// * A private write may not reference someone else's private content; such a
///   reference fails exactly like a missing one.
fn enforce_references(
    connection: &Connection,
    payload: &mut BatchPayload,
    caller: &UserId,
    public_write: bool,
) -> Result<()> {
    let mut resources = Vec::new();
    let mut cards = Vec::new();
    for operation in &payload.operations {
        match operation.op {
            OperationKind::Anchor => {
                if let Some(id) = operation.data.get("resource_id").and_then(Value::as_str) {
                    resources.push(id.to_owned());
                }
            }
            OperationKind::KnowledgeCard
            | OperationKind::QuestionCard
            | OperationKind::Note
            | OperationKind::ExamSet
            | OperationKind::QuestionGroup => {
                referenced_ids(&operation.data, &mut resources, &mut cards);
            }
            _ => {}
        }
        for id in operation
            .data
            .get("anchor_ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let Ok(anchor_id) = id.parse() else {
                continue;
            };
            if let Some(anchor) = store::get_anchor(connection, &anchor_id)? {
                resources.push(anchor.resource_id.to_string());
            }
        }
    }

    for id in resources {
        if is_carried(&payload.operations, OperationKind::Resource, &id) {
            continue;
        }
        let Ok(resource_id) = id.parse() else {
            continue;
        };
        let Some(row) = store::get_resource(connection, &resource_id)? else {
            continue;
        };
        if row.visibility == Visibility::Public {
            continue;
        }
        if &row.owner_user_id != caller {
            return Err(missing("resource", &id));
        }
        if public_write {
            let mut value = serde_json::to_value(&row)?;
            value["visibility"] = serde_json::to_value(Visibility::Public)?;
            carry(&mut payload.operations, OperationKind::Resource, &id, value)?;
        }
    }

    for id in cards {
        if is_carried(&payload.operations, OperationKind::KnowledgeCard, &id) {
            continue;
        }
        let Ok(card_id) = id.parse() else {
            continue;
        };
        let Some(card) = store::get_knowledge_card(connection, &card_id)? else {
            continue;
        };
        if card.visibility == Visibility::Public {
            continue;
        }
        if &card.owner_user_id != caller {
            return Err(missing("knowledge_card", &id));
        }
        if public_write {
            let mut value = serde_json::to_value(&card)?;
            value["visibility"] = serde_json::to_value(Visibility::Public)?;
            carry(
                &mut payload.operations,
                OperationKind::KnowledgeCard,
                &id,
                value,
            )?;
        }
    }
    Ok(())
}

/// Stamps owner, visibility and verification on every entity of a batch.
///
/// The database owns identity: an existing row keeps its stored owner and, for
/// a private write, its stored visibility, so a payload cannot move content
/// between accounts. A new row belongs to the caller and starts private. A
/// public write publishes everything it carries, and a token write is never
/// verified.
fn stamp_payload(
    connection: &Connection,
    payload: &mut BatchPayload,
    caller: &UserId,
    public_write: bool,
    unverified: bool,
) -> Result<()> {
    for operation in &mut payload.operations {
        if !owned_kind(operation.op) {
            continue;
        }
        let stored = target_value(connection, operation)?;
        let owner = stored
            .as_ref()
            .and_then(json_owner)
            .unwrap_or_else(|| caller.clone());
        let visibility = if public_write {
            Visibility::Public
        } else {
            stored
                .as_ref()
                .map(json_visibility)
                .unwrap_or(Visibility::Private)
        };
        let Value::Object(fields) = &mut operation.data else {
            continue;
        };
        fields.insert("owner_user_id".to_owned(), serde_json::to_value(&owner)?);
        fields.insert("visibility".to_owned(), serde_json::to_value(visibility)?);
        if unverified
            && matches!(
                operation.op,
                OperationKind::KnowledgeCard | OperationKind::QuestionCard
            )
        {
            fields.insert("verification".to_owned(), json!(Verification::Unchecked));
        }
    }
    Ok(())
}

/// Resolves the kind of a batch from the caller's rights on every target.
///
/// Without an account policy the caller is the trusted local actor (CLI,
/// desktop, import): the engine still records the same rows, only the
/// permission gate is the local-actor one.
fn plan(
    connection: &Connection,
    options: &WriteOptions<'_>,
    payload: &BatchPayload,
    caller: &UserId,
) -> Result<Option<WriteKind>> {
    let Some(policy) = options.policy else {
        return Ok(Some(WriteKind::Direct));
    };
    let trusted = options.actor.has_owner_privileges();
    let mut editable = true;
    let mut publishing = false;
    for operation in &payload.operations {
        let stored = target_value(connection, operation)?;
        let requested = requested_visibility(operation, stored.as_ref());
        match &stored {
            Some(row) => {
                let owner = json_owner(row).unwrap_or_else(|| caller.clone());
                let visibility = json_visibility(row);
                if !trusted && !policy.can_edit(&owner, visibility) {
                    editable = false;
                }
                if requested == Visibility::Public && visibility == Visibility::Private {
                    if !trusted && !policy.can_publish(&owner, visibility) {
                        return Ok(None);
                    }
                    publishing = true;
                }
            }
            None => {
                if requested == Visibility::Public {
                    if !trusted
                        && !(policy.has(Capability::Publish) && policy.has(Capability::WriteOwn))
                    {
                        return Ok(None);
                    }
                    publishing = true;
                } else if !trusted && !policy.has(Capability::WriteOwn) {
                    return Ok(None);
                }
            }
        }
    }
    if publishing {
        Ok(Some(WriteKind::PublishRequest))
    } else if editable {
        Ok(Some(WriteKind::Direct))
    } else {
        Ok(None)
    }
}

fn next_cursor(connection: &Connection) -> Result<i64> {
    engine::next_sync_cursor(connection)
}

/// One proposal row to record: what the write carries, what it replaces and
/// how it is presented in the review queue.
struct Record<'a> {
    target: ProposalTarget,
    payload: &'a BatchPayload,
    base: Option<&'a BatchPayload>,
    kind: WriteKind,
    status: ProposalStatus,
    note: &'a str,
}

fn new_proposal(
    connection: &Connection,
    options: &WriteOptions<'_>,
    caller: &UserId,
    record: Record<'_>,
) -> Result<Proposal> {
    let now = Timestamp::now();
    let reviewed = record.status == ProposalStatus::Approved;
    Ok(Proposal {
        id: ProposalId::generate(),
        target: record.target,
        payload: serde_json::to_value(record.payload)?,
        submitted_by: batch::submitted_by(options.actor),
        submitted_by_user_id: Some(caller.clone()),
        submitted_by_token_id: options.token.map(|token| token.token_id.clone()),
        status: record.status,
        kind: match record.kind {
            WriteKind::Direct => ProposalKind::Direct,
            WriteKind::PublishRequest => ProposalKind::PublishRequest,
        },
        base_payload: record.base.map(serde_json::to_value).transpose()?,
        review_note: reviewed.then(|| record.note.to_owned()),
        reviewed_by_user_id: reviewed.then(|| caller.clone()),
        reviewed_by_token_id: reviewed
            .then(|| options.token.map(|token| token.token_id.clone()))
            .flatten(),
        reviewed_by_name: reviewed.then(|| batch::submitted_by(options.actor)),
        reviewed_at: reviewed.then_some(now),
        created_at: now,
        updated_at: now,
        sync_cursor: next_cursor(connection)?,
    })
}

/// Validates, records and - for a direct write - applies one batch.
pub fn submit_write(
    connection: &mut Connection,
    options: WriteOptions<'_>,
    operations: Vec<BatchOperation>,
) -> Result<WriteOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let prepared = match engine::check_batch_with(
        &transaction,
        options.actor.clone(),
        operations,
        options.blobs_root,
        true,
    )? {
        BatchCheck::Ready(prepared) => *prepared,
        BatchCheck::Invalid(errors) => return Ok(WriteOutcome::Rejected { errors }),
    };
    let caller = match options.user_id {
        Some(user_id) => user_id.clone(),
        None => crate::db::auth::resolve_content_owner(&transaction, None)?,
    };
    let Some(kind) = plan(&transaction, &options, &prepared.payload, &caller)? else {
        return Ok(WriteOutcome::NotEligible);
    };

    let mut payload = prepared.payload;
    let public_write = kind == WriteKind::PublishRequest;
    enforce_references(&transaction, &mut payload, &caller, public_write)?;
    stamp_payload(
        &transaction,
        &mut payload,
        &caller,
        public_write,
        options.token.is_some(),
    )?;
    let mut snapshot = batch::snapshot_from_payload(&payload)?;
    snapshot.actor = options.actor.clone();
    let report = validate_snapshot(&snapshot, &*transaction)?;
    if !report.is_ok() {
        return Ok(WriteOutcome::Rejected { errors: report });
    }

    let base = pre_state(&transaction, &payload)?;
    let target = batch::batch_target(&payload)?;
    let auto_publish = public_write
        && !settings::review_required(&transaction)
        && options
            .policy
            .is_some_and(|policy| policy.has(Capability::EditPublicAny));
    let status = if public_write && !auto_publish {
        ProposalStatus::Pending
    } else {
        ProposalStatus::Approved
    };
    let note = if public_write {
        AUTO_PUBLISH_NOTE
    } else {
        DIRECT_NOTE
    };
    let proposal = new_proposal(
        &transaction,
        &options,
        &caller,
        Record {
            target,
            payload: &payload,
            base: Some(&base),
            kind,
            status,
            note,
        },
    )?;
    let applied = if status == ProposalStatus::Approved {
        engine::apply_snapshot_with(&transaction, &mut snapshot, Some(&caller), Stamp::Inherit)?
    } else {
        0
    };
    store::insert_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(if status == ProposalStatus::Approved {
        WriteOutcome::Applied {
            proposal: Box::new(proposal),
            applied,
        }
    } else {
        WriteOutcome::Staged {
            proposal: Box::new(proposal),
        }
    })
}
/// Who is deciding on a publish request.
#[derive(Debug, Clone, Copy)]
pub struct ReviewOptions<'a> {
    pub reviewer: &'a Actor,
    pub reviewer_user_id: Option<&'a UserId>,
    pub policy: Option<&'a AccessPolicy>,
    /// The updated_at the reviewer read. A mismatch is a conflict.
    pub expected_updated_at: Option<Timestamp>,
    pub promote_verified: bool,
}

#[derive(Debug, Clone)]
pub enum ReviewOutcome {
    Applied {
        proposal: Proposal,
        applied: usize,
    },
    /// The stored snapshot no longer validates.
    Rejected {
        proposal: Proposal,
        errors: ValidationReport,
    },
    NotFound,
    /// The request is not (or no longer) a pending publish request.
    NotPending {
        proposal: Proposal,
    },
    /// The reviewer read a different version of the request.
    Conflict {
        proposal: Proposal,
    },
    /// The owner edited the original after the request was submitted.
    Outdated {
        proposal: Proposal,
        outdated: Vec<String>,
    },
    /// The submitting account may not review its own request.
    SelfReview {
        proposal: Proposal,
    },
    Forbidden {
        proposal: Proposal,
    },
}

impl ReviewOutcome {
    pub fn proposal(&self) -> Option<&Proposal> {
        match self {
            Self::Applied { proposal, .. }
            | Self::Rejected { proposal, .. }
            | Self::NotPending { proposal }
            | Self::Conflict { proposal }
            | Self::Outdated { proposal, .. }
            | Self::SelfReview { proposal }
            | Self::Forbidden { proposal } => Some(proposal),
            Self::NotFound => None,
        }
    }

    pub fn applied(&self) -> usize {
        match self {
            Self::Applied { applied, .. } => *applied,
            _ => 0,
        }
    }
}

/// Applies a pending publish request.
///
/// Approval re-runs the whole validator on the stored snapshot, so a request
/// cannot land on content that stopped making sense while it waited. The owner
/// of every target is kept: publishing never transfers ownership.
pub fn approve_request(
    connection: &mut Connection,
    proposal_id: &ProposalId,
    options: ReviewOptions<'_>,
) -> Result<ReviewOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(mut proposal) = store::get_proposal(&transaction, proposal_id)? else {
        return Ok(ReviewOutcome::NotFound);
    };
    if proposal.status != ProposalStatus::Pending || proposal.kind != ProposalKind::PublishRequest {
        return Ok(ReviewOutcome::NotPending { proposal });
    }
    if let Some(policy) = options.policy
        && !policy.can_review(&proposal)
    {
        let own_request = options.reviewer_user_id.is_some()
            && options.reviewer_user_id == proposal.submitted_by_user_id.as_ref();
        return Ok(if own_request {
            ReviewOutcome::SelfReview { proposal }
        } else {
            ReviewOutcome::Forbidden { proposal }
        });
    }
    if let Some(expected) = options.expected_updated_at
        && expected != proposal.updated_at
    {
        return Ok(ReviewOutcome::Conflict { proposal });
    }
    if options.promote_verified
        && options
            .policy
            .is_some_and(|policy| !policy.has(Capability::Verify))
        && !options.reviewer.has_owner_privileges()
    {
        return Ok(ReviewOutcome::Forbidden { proposal });
    }

    // The snapshot was taken at submission. If the original moved on since,
    // approving it would overwrite the owner's newer work.
    let owner = match proposal.submitted_by_user_id.clone() {
        Some(user_id) => user_id,
        // Legacy and local proposals carry no account: the store owner is the
        // submitter, exactly like the apply fallback of the legacy path.
        None => crate::db::auth::resolve_content_owner(&transaction, None)?,
    };
    if let Some(base) = proposal
        .base_payload
        .as_ref()
        .map(|raw| serde_json::from_value::<BatchPayload>(raw.clone()))
        .transpose()?
    {
        let outdated = outdated_targets(&transaction, &base)?;
        if !outdated.is_empty() {
            return Ok(ReviewOutcome::Outdated { proposal, outdated });
        }
    }

    let mut payload = batch::batch_from_proposal(&proposal)?;
    enforce_references(&transaction, &mut payload, &owner, true)?;
    stamp_payload(&transaction, &mut payload, &owner, true, false)?;
    if options.promote_verified {
        for operation in &mut payload.operations {
            if matches!(
                operation.op,
                OperationKind::KnowledgeCard | OperationKind::QuestionCard
            ) {
                operation.data["verification"] = json!(Verification::Verified);
            }
        }
    }
    let mut snapshot = batch::snapshot_from_payload(&payload)?;
    snapshot.actor = options.reviewer.clone();
    let report = validate_snapshot(&snapshot, &*transaction)?;
    if !report.is_ok() {
        return Ok(ReviewOutcome::Rejected {
            proposal,
            errors: report,
        });
    }

    let now = Timestamp::now();
    proposal.payload = serde_json::to_value(&payload)?;
    proposal.status = ProposalStatus::Approved;
    proposal.review_note = Some(APPROVED_NOTE.to_owned());
    proposal.reviewed_by_user_id = options.reviewer_user_id.cloned();
    proposal.reviewed_by_name = Some(options.reviewer.as_str());
    proposal.reviewed_at = Some(now);
    proposal.updated_at = now;
    let applied =
        engine::apply_snapshot_with(&transaction, &mut snapshot, Some(&owner), Stamp::Inherit)?;
    store::update_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(ReviewOutcome::Applied { proposal, applied })
}

/// Rejects a pending publish request. A rejection always carries a reason.
pub fn reject_request(
    connection: &Connection,
    proposal_id: &ProposalId,
    review_note: &str,
) -> Result<ReviewOutcome> {
    if review_note.trim().is_empty() {
        return Err(Error::InvalidValue(
            "review_note",
            "a rejection needs a review note".to_owned(),
        ));
    }
    let Some(mut proposal) = store::get_proposal(connection, proposal_id)? else {
        return Ok(ReviewOutcome::NotFound);
    };
    if proposal.status != ProposalStatus::Pending {
        return Ok(ReviewOutcome::NotPending { proposal });
    }
    let now = Timestamp::now();
    proposal.status = ProposalStatus::Rejected;
    proposal.review_note = Some(review_note.to_owned());
    proposal.reviewed_at = Some(now);
    proposal.updated_at = now;
    store::update_proposal(connection, &proposal)?;
    Ok(ReviewOutcome::Applied {
        proposal,
        applied: 0,
    })
}

fn operation_of(kind: crate::primitives::ProposalTargetKind) -> OperationKind {
    use crate::primitives::ProposalTargetKind;
    match kind {
        ProposalTargetKind::Resource => OperationKind::Resource,
        ProposalTargetKind::KnowledgeCard => OperationKind::KnowledgeCard,
        ProposalTargetKind::Note => OperationKind::Note,
        ProposalTargetKind::ExamSet => OperationKind::ExamSet,
        ProposalTargetKind::QuestionGroup => OperationKind::QuestionGroup,
        ProposalTargetKind::QuestionCard => OperationKind::QuestionCard,
        ProposalTargetKind::Edge => OperationKind::Edge,
    }
}

fn table_of(kind: crate::primitives::ProposalTargetKind) -> &'static str {
    use crate::primitives::ProposalTargetKind;
    match kind {
        ProposalTargetKind::Resource => "resources",
        ProposalTargetKind::KnowledgeCard => "knowledge_cards",
        ProposalTargetKind::Note => "notes",
        ProposalTargetKind::ExamSet => "exam_sets",
        ProposalTargetKind::QuestionGroup => "question_groups",
        ProposalTargetKind::QuestionCard => "question_cards",
        ProposalTargetKind::Edge => "edges",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    NotFound,
    /// Private content belongs to its owner; public content only to an
    /// administrator.
    Forbidden,
}

/// Deletes one content row under the ownership rules.
pub fn delete_entity(
    connection: &mut Connection,
    policy: &AccessPolicy,
    target: &ProposalTarget,
) -> Result<DeleteOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let operation = StoredOperation {
        op: operation_of(target.kind()),
        temp_ref: None,
        id: target.id(),
        data: Value::Null,
    };
    let Some(stored) = target_value(&transaction, &operation)? else {
        return Ok(DeleteOutcome::NotFound);
    };
    let owned = owned_kind(operation.op);
    let allowed = if owned {
        let owner = json_owner(&stored).unwrap_or_else(|| policy.user_id.clone());
        policy.can_delete(&owner, json_visibility(&stored))
    } else {
        policy.has(Capability::DeletePublic)
    };
    if !allowed {
        return Ok(DeleteOutcome::Forbidden);
    }
    transaction.execute(
        &format!("DELETE FROM {} WHERE id = ?1", table_of(target.kind())),
        rusqlite::params![target.id()],
    )?;
    transaction.commit()?;
    Ok(DeleteOutcome::Deleted)
}

#[derive(Debug, Clone)]
pub enum RestoreOutcome {
    Restored {
        /// The new direct-write row that records the rewind.
        proposal: Box<Proposal>,
        applied: usize,
    },
    NotFound,
    /// The row is not an applied version with a stored pre-write state.
    NotVersion,
    /// Rewinding is an administrator action.
    Forbidden,
    Rejected {
        errors: ValidationReport,
    },
}

/// Rewinds one target to the pre-write state recorded by a version row.
///
/// The rewind is itself a direct write: it applies the stored state and records
/// a new version whose base_payload is the state it replaced, so a rewind can be
/// rewound again.
pub fn restore_version(
    connection: &mut Connection,
    policy: &AccessPolicy,
    version_id: &ProposalId,
) -> Result<RestoreOutcome> {
    if !policy.has(Capability::RevertRevision) {
        return Ok(RestoreOutcome::Forbidden);
    }
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(version) = store::get_proposal(&transaction, version_id)? else {
        return Ok(RestoreOutcome::NotFound);
    };
    if version.kind != ProposalKind::Direct || version.status != ProposalStatus::Approved {
        return Ok(RestoreOutcome::NotVersion);
    }
    let Some(raw) = version.base_payload.clone() else {
        return Ok(RestoreOutcome::NotVersion);
    };
    let restored: BatchPayload = serde_json::from_value(raw)?;
    let mut snapshot = batch::snapshot_from_payload(&restored)?;
    snapshot.actor = Actor::Owner;
    let report = validate_snapshot(&snapshot, &*transaction)?;
    if !report.is_ok() {
        return Ok(RestoreOutcome::Rejected { errors: report });
    }
    let base = pre_state(&transaction, &restored)?;
    let now = Timestamp::now();
    let proposal = Proposal {
        id: ProposalId::generate(),
        target: version.target.clone(),
        payload: serde_json::to_value(&restored)?,
        submitted_by: version.submitted_by.clone(),
        submitted_by_user_id: policy.user_id.clone().into(),
        submitted_by_token_id: None,
        status: ProposalStatus::Approved,
        kind: ProposalKind::Direct,
        base_payload: Some(serde_json::to_value(&base)?),
        review_note: Some(RESTORE_NOTE.to_owned()),
        reviewed_by_user_id: Some(policy.user_id.clone()),
        reviewed_by_token_id: None,
        reviewed_by_name: Some(version.submitted_by),
        reviewed_at: Some(now),
        created_at: now,
        updated_at: now,
        sync_cursor: next_cursor(&transaction)?,
    };
    let applied = engine::apply_snapshot_with(
        &transaction,
        &mut snapshot,
        Some(&policy.user_id),
        Stamp::Inherit,
    )?;
    store::insert_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(RestoreOutcome::Restored {
        proposal: Box::new(proposal),
        applied,
    })
}

/// Every applied version of one target, newest first. A version row carries the
/// state the write replaced, which is what a rewind replays.
pub fn list_versions(connection: &Connection, target: &ProposalTarget) -> Result<Vec<Proposal>> {
    let mut versions: Vec<Proposal> = store::list_proposals(connection, ProposalStatus::Approved)?
        .into_iter()
        .filter(|proposal| {
            proposal.kind == ProposalKind::Direct
                && proposal.target.kind() == target.kind()
                && proposal.target.id() == target.id()
        })
        .collect();
    versions.sort_by(|left, right| {
        right
            .created_at
            .as_str()
            .cmp(&left.created_at.as_str())
            .then_with(|| right.id.as_str().cmp(&left.id.as_str()))
    });
    Ok(versions)
}
