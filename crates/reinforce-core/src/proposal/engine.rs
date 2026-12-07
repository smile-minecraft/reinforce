use rusqlite::Connection;

use crate::Timestamp;
use crate::content::Proposal;
use crate::db::content as store;
use crate::primitives::{Error, ProposalId, ProposalStatus, Result};
use crate::validation::{Snapshot, ValidationReport, validate_snapshot};

use super::batch::{self, BatchOperation, BatchPayload, PreparedBatch};
use super::media;

#[derive(Debug, Clone)]
pub enum SubmitOutcome {
    /// Boxed: a `Proposal` dwarfs the rejection variant.
    Accepted {
        proposal: Box<Proposal>,
    },
    Rejected {
        errors: ValidationReport,
    },
}

/// Result of a dry run: the prepared batch that would be staged, or every
/// validation error. Nothing is written either way.
#[derive(Debug, Clone)]
pub enum BatchCheck {
    Ready(Box<PreparedBatch>),
    Invalid(ValidationReport),
}

/// Resolves `$alias` references, decodes every operation and runs all hard
/// gates without writing. An optional blob root adds the agent-only media gate,
/// which rejects image material whose bytes were never uploaded.
pub fn check_batch(
    connection: &Connection,
    actor: crate::validation::Actor,
    operations: Vec<BatchOperation>,
    blobs_root: Option<&std::path::Path>,
) -> Result<BatchCheck> {
    check_batch_with(connection, actor, operations, blobs_root, false)
}

/// Same as [check_batch], with the visibility of the staged operations kept
/// instead of being rewritten to public. The v2 write engine calls this one.
pub fn check_batch_with(
    connection: &Connection,
    actor: crate::validation::Actor,
    operations: Vec<BatchOperation>,
    blobs_root: Option<&std::path::Path>,
    keep_visibility: bool,
) -> Result<BatchCheck> {
    let prepared = match batch::prepare_with(connection, actor, operations, keep_visibility)? {
        batch::Preparation::Ready(prepared) => prepared,
        batch::Preparation::Invalid(errors) => return Ok(BatchCheck::Invalid(errors)),
    };
    let mut report = validate_snapshot(&prepared.snapshot, connection)?;
    if let Some(root) = blobs_root {
        report.errors.extend(media::media_blob_errors(
            &prepared.snapshot,
            connection,
            root,
        )?);
    }
    if report.is_ok() {
        Ok(BatchCheck::Ready(prepared))
    } else {
        Ok(BatchCheck::Invalid(report))
    }
}

#[derive(Debug, Clone)]
pub struct ApprovalOptions {
    pub reviewer: crate::validation::Actor,
    pub promote_verified: bool,
}

#[derive(Debug, Clone)]
pub enum ApprovalOutcome {
    Applied {
        proposal: Proposal,
        applied: usize,
    },
    Rejected {
        proposal: Proposal,
        errors: ValidationReport,
    },
}

pub(crate) fn next_sync_cursor(connection: &Connection) -> Result<i64> {
    let cursor: i64 = connection.query_row(
        "SELECT COALESCE(MAX(sync_cursor), 0) + 1 FROM proposals",
        [],
        |row| row.get(0),
    )?;
    Ok(cursor)
}

pub(crate) fn apply_snapshot(
    connection: &Connection,
    snapshot: &mut Snapshot,
    owner_fallback: Option<&crate::UserId>,
) -> Result<usize> {
    apply_snapshot_with(connection, snapshot, owner_fallback, Stamp::Attribute)
}

/// How an applied snapshot is stamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stamp {
    /// Legacy single-tenant apply: every row becomes public content owned by
    /// the applying account, and referenced private resources are published
    /// with it.
    Attribute,
    /// Permissions v2: the write engine stamped every row with its stored
    /// owner and visibility before the snapshot was built and enforced the
    /// reference rules itself, so applying keeps the rows as they are.
    Inherit,
}

pub(crate) fn apply_snapshot_with(
    connection: &Connection,
    snapshot: &mut Snapshot,
    owner_fallback: Option<&crate::UserId>,
    mode: Stamp,
) -> Result<usize> {
    // Applied rows are attributed to the submitting account (or the
    // store's first administrator for owner-mode submissions): payloads
    // cannot attribute content to someone else, and cross-store imports
    // land on the local owner instead of dangling foreign ids. Edits to
    // existing rows still keep the stored owner, because the upserts
    // never rewrite `owner_user_id` on conflict.
    let mut fallback: Option<crate::UserId> = owner_fallback.cloned();
    macro_rules! stamp_owner {
        ($entries:expr) => {
            for entry in &mut $entries {
                if fallback.is_none() {
                    fallback = Some(crate::db::auth::resolve_content_owner(connection, None)?);
                }
                match mode {
                    Stamp::Attribute => {
                        entry.value.owner_user_id = fallback.clone().expect("owner resolved above");
                        // Legacy applies publish everything they write.
                        entry.value.visibility = crate::Visibility::Public;
                    }
                    Stamp::Inherit => {
                        if entry.value.owner_user_id.is_nil() {
                            entry.value.owner_user_id =
                                fallback.clone().expect("owner resolved above");
                        }
                    }
                }
            }
        };
    }
    stamp_owner!(snapshot.resources);
    stamp_owner!(snapshot.exam_sets);
    stamp_owner!(snapshot.question_groups);
    stamp_owner!(snapshot.notes);
    stamp_owner!(snapshot.knowledge_cards);
    stamp_owner!(snapshot.question_cards);

    let mut applied = 0;
    for entry in &snapshot.resources {
        store::upsert_resource(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.anchors {
        store::upsert_anchor(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.exam_sets {
        store::upsert_exam_set(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.question_groups {
        store::upsert_question_group(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.notes {
        store::upsert_note(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.knowledge_cards {
        store::upsert_knowledge_card(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.question_cards {
        store::upsert_question_card(connection, &entry.value)?;
        applied += 1;
    }
    for entry in &snapshot.edges {
        store::upsert_edge(connection, &entry.value)?;
        applied += 1;
    }
    let owner = match fallback {
        Some(owner) => owner,
        None => crate::db::auth::resolve_content_owner(connection, None)?,
    };
    if mode == Stamp::Attribute {
        publish_referenced_resources(connection, snapshot, &owner)?;
    }
    Ok(applied)
}

/// Applied content is public, so every resource it references must be
/// public too. A private resource owned by the applying account is published
/// along with the content (the owner is publishing their own upload); another
/// account's private resource is refused as if it did not exist.
fn publish_referenced_resources(
    connection: &Connection,
    snapshot: &Snapshot,
    owner: &crate::UserId,
) -> Result<()> {
    use serde_json::Value;
    use std::collections::BTreeSet;

    const BLOCK_FIELDS: [&str; 4] = [
        "blocks",
        "stem_blocks",
        "explanation_blocks",
        "shared_stem_blocks",
    ];
    let mut resource_ids = BTreeSet::new();
    let mut anchor_ids = BTreeSet::new();
    let mut visit = |value: Value| {
        for field in ["resource_id", "source_resource_id"] {
            if let Some(id) = value.get(field).and_then(Value::as_str) {
                resource_ids.insert(id.to_owned());
            }
        }
        if let Some(ids) = value.get("anchor_ids").and_then(Value::as_array) {
            anchor_ids.extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        for field in BLOCK_FIELDS {
            let mut refs = Vec::new();
            crate::db::access::collect_block_resource_refs(value.get(field), &mut refs);
            resource_ids.extend(refs);
        }
    };
    for entry in &snapshot.anchors {
        visit(serde_json::to_value(&entry.value)?);
    }
    for entry in &snapshot.exam_sets {
        visit(serde_json::to_value(&entry.value)?);
    }
    for entry in &snapshot.question_groups {
        visit(serde_json::to_value(&entry.value)?);
    }
    for entry in &snapshot.knowledge_cards {
        visit(serde_json::to_value(&entry.value)?);
    }
    for entry in &snapshot.question_cards {
        visit(serde_json::to_value(&entry.value)?);
    }
    for id in &anchor_ids {
        let Ok(anchor_id) = id.parse::<crate::AnchorId>() else {
            continue;
        };
        if let Some(anchor) = store::get_anchor(connection, &anchor_id)? {
            resource_ids.insert(anchor.resource_id.to_string());
        }
    }
    for id in &resource_ids {
        let Ok(resource_id) = id.parse::<crate::ResourceId>() else {
            continue;
        };
        let Some(resource) = store::get_resource(connection, &resource_id)? else {
            continue;
        };
        if resource.visibility == crate::Visibility::Public {
            continue;
        }
        if &resource.owner_user_id != owner {
            return Err(Error::InvalidValue(
                "resource_id",
                format!("referenced resource {id} does not exist"),
            ));
        }
        connection.execute(
            "UPDATE resources SET visibility = 'public' WHERE id = ?1",
            rusqlite::params![resource_id],
        )?;
    }
    Ok(())
}

/// Validates and stages the whole batch in one proposal row. Validation
/// errors are returned field by field and no row is written on rejection.
pub fn submit_batch(
    connection: &mut Connection,
    actor: crate::validation::Actor,
    operations: Vec<batch::BatchOperation>,
) -> Result<SubmitOutcome> {
    submit_batch_for_user(connection, actor, None, operations)
}

/// Validates and stages a batch while recording the owning user account that
/// submitted it (either directly or via a user-bound MCP agent token).
pub fn submit_batch_for_user(
    connection: &mut Connection,
    actor: crate::validation::Actor,
    submitted_by_user_id: Option<crate::primitives::UserId>,
    operations: Vec<batch::BatchOperation>,
) -> Result<SubmitOutcome> {
    // Validation reads and the proposal write share one transaction so the
    // store cannot change between the check and the insert.
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let prepared = match batch::prepare(&transaction, actor.clone(), operations)? {
        batch::Preparation::Ready(prepared) => *prepared,
        batch::Preparation::Invalid(errors) => return Ok(SubmitOutcome::Rejected { errors }),
    };
    let errors = validate_snapshot(&prepared.snapshot, &*transaction)?;
    if !errors.is_ok() {
        return Ok(SubmitOutcome::Rejected { errors });
    }

    let now = Timestamp::now();
    let proposal = Proposal {
        id: ProposalId::generate(),
        target: batch::batch_target(&prepared.payload)?,
        payload: serde_json::to_value(&prepared.payload)?,
        submitted_by: batch::submitted_by(&actor),
        submitted_by_user_id,
        submitted_by_token_id: None,
        status: ProposalStatus::Pending,
        kind: crate::ProposalKind::PublishRequest,
        base_payload: None,
        review_note: None,
        reviewed_by_user_id: None,
        reviewed_by_token_id: None,
        reviewed_by_name: None,
        reviewed_at: None,
        created_at: now,
        updated_at: now,
        sync_cursor: next_sync_cursor(&transaction)?,
    };
    store::insert_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(SubmitOutcome::Accepted {
        proposal: Box::new(proposal),
    })
}

/// Applies the stored snapshot with full replacement semantics. Every entity
/// and the proposal status change live in one transaction.
pub fn approve_batch(
    connection: &mut Connection,
    proposal_id: &ProposalId,
    options: ApprovalOptions,
) -> Result<ApprovalOutcome> {
    // Review decisions live in the write engine. This wrapper keeps the legacy
    // call shape - no reviewer account, no expected_updated_at - for the CLI,
    // the desktop store and the import paths that decide locally.
    match super::write::approve_request(
        connection,
        proposal_id,
        super::write::ReviewOptions {
            reviewer: &options.reviewer,
            reviewer_user_id: None,
            policy: None,
            expected_updated_at: None,
            promote_verified: options.promote_verified,
        },
    )? {
        super::write::ReviewOutcome::Applied { proposal, applied } => {
            Ok(ApprovalOutcome::Applied { proposal, applied })
        }
        super::write::ReviewOutcome::Rejected { proposal, errors } => {
            Ok(ApprovalOutcome::Rejected { proposal, errors })
        }
        super::write::ReviewOutcome::NotFound => Err(Error::InvalidValue(
            "proposal",
            "proposal does not exist".to_owned(),
        )),
        super::write::ReviewOutcome::NotPending { .. } => Err(Error::InvalidValue(
            "proposal",
            "only a pending proposal can be approved".to_owned(),
        )),
        super::write::ReviewOutcome::Conflict { .. } => Err(Error::InvalidValue(
            "proposal",
            "the proposal changed since it was read".to_owned(),
        )),
        super::write::ReviewOutcome::Outdated { .. } => Err(Error::InvalidValue(
            "proposal",
            "the submitted snapshot is outdated".to_owned(),
        )),
        super::write::ReviewOutcome::SelfReview { .. } => Err(Error::InvalidValue(
            "reviewer",
            "an account cannot review its own request".to_owned(),
        )),
        super::write::ReviewOutcome::Forbidden { .. } => Err(Error::InvalidValue(
            "proposal",
            "the reviewer may not decide this request".to_owned(),
        )),
    }
}

pub fn reject_batch(
    connection: &Connection,
    proposal_id: &ProposalId,
    review_note: &str,
) -> Result<Proposal> {
    match super::write::reject_request(connection, proposal_id, review_note)? {
        super::write::ReviewOutcome::Applied { proposal, .. } => Ok(proposal),
        super::write::ReviewOutcome::NotFound => Err(Error::InvalidValue(
            "proposal",
            "proposal does not exist".to_owned(),
        )),
        super::write::ReviewOutcome::NotPending { .. } => Err(Error::InvalidValue(
            "proposal",
            "only a pending proposal can be rejected".to_owned(),
        )),
        other => Err(Error::InvalidValue(
            "proposal",
            format!("the rejection did not apply: {other:?}"),
        )),
    }
}

/// Rejected batches keep their resolved operations so an agent can read the
/// review note, revise the JSON and resubmit it.
pub fn rejected_batches(connection: &Connection) -> Result<Vec<(Proposal, BatchPayload)>> {
    store::list_proposals(connection, ProposalStatus::Rejected)?
        .into_iter()
        .map(|proposal| {
            let payload = batch::batch_from_proposal(&proposal)?;
            Ok((proposal, payload))
        })
        .collect()
}
