use rusqlite::Connection;

use crate::Timestamp;
use crate::content::Proposal;
use crate::db::content as store;
use crate::primitives::{Error, ProposalId, ProposalStatus, Result, Verification};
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
    let prepared = match batch::prepare(connection, actor, operations)? {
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
    // Rows whose payload left ownership unset (legacy payloads, owner/agent
    // submissions) take the submitting account when known, else the store's
    // first administrator. Explicit owners keep theirs; edits to existing
    // rows keep the stored owner because the upserts never rewrite
    // `owner_user_id` on conflict.
    let mut fallback: Option<crate::UserId> = owner_fallback.cloned();
    macro_rules! stamp_unowned {
        ($entries:expr) => {
            for entry in &mut $entries {
                if entry.value.owner_user_id.is_nil() {
                    if fallback.is_none() {
                        fallback = Some(crate::db::auth::resolve_content_owner(
                            connection,
                            owner_fallback,
                        )?);
                    }
                    entry.value.owner_user_id =
                        fallback.clone().expect("owner resolved above");
                }
            }
        };
    }
    stamp_unowned!(snapshot.resources);
    stamp_unowned!(snapshot.exam_sets);
    stamp_unowned!(snapshot.question_groups);
    stamp_unowned!(snapshot.notes);
    stamp_unowned!(snapshot.knowledge_cards);
    stamp_unowned!(snapshot.question_cards);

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
    Ok(applied)
}

fn promote_verification(snapshot: &mut Snapshot) {
    for entry in &mut snapshot.knowledge_cards {
        entry.value.verification = Verification::Verified;
    }
    for entry in &mut snapshot.question_cards {
        entry.value.verification = Verification::Verified;
    }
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
    // Re-validation and the apply share one transaction so a concurrent writer
    // cannot invalidate the snapshot between the check and the write.
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let proposal = store::get_proposal(&transaction, proposal_id)?
        .ok_or_else(|| Error::InvalidValue("proposal", "proposal does not exist".to_owned()))?;
    if proposal.status != ProposalStatus::Pending {
        return Err(Error::InvalidValue(
            "proposal",
            "only a pending proposal can be approved".to_owned(),
        ));
    }
    if options.promote_verified && !options.reviewer.has_owner_privileges() {
        return Err(Error::InvalidValue(
            "reviewer",
            "only the owner can promote a proposal to verified".to_owned(),
        ));
    }

    let payload = batch::batch_from_proposal(&proposal)?;
    let mut snapshot = batch::snapshot_from_payload(&payload)?;
    snapshot.actor = options.reviewer.clone();
    if options.promote_verified {
        promote_verification(&mut snapshot);
    }

    let errors = validate_snapshot(&snapshot, &*transaction)?;
    if !errors.is_ok() {
        return Ok(ApprovalOutcome::Rejected { proposal, errors });
    }

    let now = Timestamp::now();
    let mut approved = proposal;
    approved.status = ProposalStatus::Approved;
    approved.updated_at = now;
    approved.reviewed_by_name = Some(options.reviewer.as_str().to_owned());
    approved.reviewed_at = Some(now);
    let applied = apply_snapshot(
        &transaction,
        &mut snapshot,
        approved.submitted_by_user_id.as_ref(),
    )?;
    store::update_proposal(&transaction, &approved)?;
    transaction.commit()?;
    Ok(ApprovalOutcome::Applied {
        proposal: approved,
        applied,
    })
}

pub fn reject_batch(
    connection: &Connection,
    proposal_id: &ProposalId,
    review_note: &str,
) -> Result<Proposal> {
    if review_note.trim().is_empty() {
        return Err(Error::InvalidValue(
            "review_note",
            "a rejection needs a review note".to_owned(),
        ));
    }
    let mut proposal = store::get_proposal(connection, proposal_id)?
        .ok_or_else(|| Error::InvalidValue("proposal", "proposal does not exist".to_owned()))?;
    if proposal.status != ProposalStatus::Pending {
        return Err(Error::InvalidValue(
            "proposal",
            "only a pending proposal can be rejected".to_owned(),
        ));
    }
    proposal.status = ProposalStatus::Rejected;
    proposal.review_note = Some(review_note.to_owned());
    proposal.updated_at = Timestamp::now();
    store::update_proposal(connection, &proposal)?;
    Ok(proposal)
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
