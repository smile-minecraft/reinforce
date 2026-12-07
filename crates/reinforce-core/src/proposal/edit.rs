//! Agent edits of an already staged proposal.
//!
//! Both paths only accept a pending proposal the caller owns — either the same
//! account that submitted it or, for token callers, the same token — and both
//! require `propose` plus visibility of the stored proposal, so a subject cap
//! applies to the row being edited rather than only to its replacement content.
//! Every other refusal is reported as `NotFound`, the same answer a missing
//! proposal gets, so a token cannot probe rows outside its cap.
//!
//! A revision re-runs the complete submit gate (permissions, referential
//! integrity, typed validation, agent media blobs), rewrites payload, target
//! and attributed token in one transaction and moves `updated_at`, so a
//! reviewer holding the previous timestamp sees a conflict instead of silently
//! applying stale content.

use rusqlite::Connection;

use crate::db::access::AccessPolicy;
use crate::db::content as store;
use crate::primitives::{ProposalId, ProposalStatus, Result, UserId};
use crate::validation::{Actor, ValidationReport};
use crate::{Proposal, Timestamp};

use super::batch::{self, BatchOperation};
use super::engine::{self, BatchCheck};
use super::publish::{AgentTokenIdentity, SubmitOptions, WITHDRAWN_NOTE};

#[derive(Debug, Clone)]
pub enum WithdrawOutcome {
    Withdrawn { proposal: Proposal },
    NotFound,
    NotOwned,
    NotPending,
    Conflict { proposal: Proposal },
}

#[derive(Debug, Clone)]
pub enum ReviseOutcome {
    Revised {
        proposal: Proposal,
    },
    NotFound,
    NotOwned,
    NotPending,
    Conflict {
        proposal: Proposal,
    },
    /// The caller may not resubmit these operations right now.
    NotEligible,
    Rejected {
        errors: ValidationReport,
    },
}

/// Who is editing a staged proposal and which name to record on a withdrawal.
#[derive(Debug, Clone, Copy)]
pub struct EditOptions<'a> {
    pub user_id: &'a UserId,
    pub policy: &'a AccessPolicy,
    pub token: Option<&'a AgentTokenIdentity>,
    /// Stored as `reviewed_by_name` on a withdrawal.
    pub actor_name: &'a str,
}

/// A token caller may edit its own proposals, and any caller may edit a
/// proposal submitted by their own account (legacy rows can lack a user id, so
/// a matching token id is checked too).
fn owned_by(
    proposal: &Proposal,
    user_id: Option<&UserId>,
    token: Option<&AgentTokenIdentity>,
) -> bool {
    if let Some(user_id) = user_id
        && proposal.submitted_by_user_id.as_ref() == Some(user_id)
    {
        return true;
    }
    match (proposal.submitted_by_token_id.as_deref(), token) {
        (Some(stored), Some(current)) => stored == current.token_id,
        _ => false,
    }
}

/// Editing a proposal is a proposal write, so it needs the `propose`
/// capability and read access to the stored row (which enforces the token's
/// subject cap). Both a missing row and a hidden one answer `false`.
fn may_edit_proposal(
    connection: &Connection,
    policy: &AccessPolicy,
    proposal: &Proposal,
) -> Result<bool> {
    if !policy.can_submit_any_proposal() {
        return Ok(false);
    }
    policy.can_view_proposal_with_db(connection, proposal)
}

/// Marks an owned pending proposal as withdrawn: the row moves to the
/// `withdrawn` status with a fixed review note, so a retracted request stays
/// distinguishable from one a reviewer rejected.
pub fn withdraw_pending_proposal(
    connection: &mut Connection,
    proposal_id: &ProposalId,
    expected_updated_at: Timestamp,
    options: EditOptions<'_>,
) -> Result<WithdrawOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(mut proposal) = store::get_proposal(&transaction, proposal_id)? else {
        return Ok(WithdrawOutcome::NotFound);
    };
    if !may_edit_proposal(&transaction, options.policy, &proposal)? {
        return Ok(WithdrawOutcome::NotFound);
    }
    if !owned_by(&proposal, Some(options.user_id), options.token) {
        return Ok(WithdrawOutcome::NotOwned);
    }
    if proposal.status != ProposalStatus::Pending {
        return Ok(WithdrawOutcome::NotPending);
    }
    if expected_updated_at != proposal.updated_at {
        return Ok(WithdrawOutcome::Conflict { proposal });
    }

    let now = Timestamp::now();
    proposal.status = ProposalStatus::Withdrawn;
    proposal.review_note = Some(WITHDRAWN_NOTE.to_owned());
    proposal.reviewed_by_user_id = Some(options.user_id.clone());
    proposal.reviewed_by_token_id = options.token.map(|identity| identity.token_id.clone());
    proposal.reviewed_by_name = Some(options.actor_name.to_owned());
    proposal.reviewed_at = Some(now);
    proposal.updated_at = now;
    store::update_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(WithdrawOutcome::Withdrawn { proposal })
}

/// Replaces the operations of an owned pending proposal with a freshly
/// validated batch.
pub fn revise_pending_proposal(
    connection: &mut Connection,
    options: SubmitOptions<'_>,
    proposal_id: &ProposalId,
    expected_updated_at: Timestamp,
    operations: Vec<BatchOperation>,
) -> Result<ReviseOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(mut proposal) = store::get_proposal(&transaction, proposal_id)? else {
        return Ok(ReviseOutcome::NotFound);
    };
    let Some(policy) = options.policy else {
        return Ok(ReviseOutcome::NotFound);
    };
    if !may_edit_proposal(&transaction, policy, &proposal)? {
        return Ok(ReviseOutcome::NotFound);
    }
    if !owned_by(&proposal, options.submitted_by_user_id, options.token) {
        return Ok(ReviseOutcome::NotOwned);
    }
    if proposal.status != ProposalStatus::Pending {
        return Ok(ReviseOutcome::NotPending);
    }
    if proposal.updated_at != expected_updated_at {
        return Ok(ReviseOutcome::Conflict { proposal });
    }
    let actor: Actor = options.actor.clone();
    if !policy.can_submit_operations_with_db(&transaction, &operations)? {
        return Ok(ReviseOutcome::NotEligible);
    }
    let prepared =
        match engine::check_batch(&transaction, actor.clone(), operations, options.blobs_root)? {
            BatchCheck::Ready(prepared) => *prepared,
            BatchCheck::Invalid(errors) => return Ok(ReviseOutcome::Rejected { errors }),
        };

    proposal.target = batch::batch_target(&prepared.payload)?;
    proposal.payload = serde_json::to_value(&prepared.payload)?;
    proposal.submitted_by = batch::submitted_by(&actor);
    proposal.submitted_by_token_id = options.token.map(|identity| identity.token_id.clone());
    proposal.updated_at = Timestamp::now();
    store::update_proposal_revision(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(ReviseOutcome::Revised { proposal })
}
