//! Agent-token review of pending proposals.
//!
//! This path is separate from human approve/reject: it requires the explicit
//! `review` permission granted by an owner, re-checks the holder's live role on
//! every affected subject, and records which token performed the decision.

use rusqlite::Connection;

use crate::db::access::AccessPolicy;
use crate::db::content as store;
use crate::primitives::{Error, ProposalId, ProposalStatus, Result, UserId, Verification};
use crate::validation::{Actor, ValidationReport, validate_snapshot};
use crate::{Proposal, Timestamp};

use super::batch;
use super::engine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentReviewDecision {
    Approve,
    Reject,
}

#[derive(Debug, Clone)]
pub struct AgentReviewParams<'a> {
    pub decision: AgentReviewDecision,
    pub proposal_id: &'a ProposalId,
    pub token_id: &'a str,
    pub token_name: &'a str,
    pub holder_user_id: &'a UserId,
    pub policy: &'a AccessPolicy,
    pub expected_updated_at: Timestamp,
    pub note: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub enum AgentReviewOutcome {
    Approved { proposal: Proposal, applied: usize },
    Rejected { proposal: Proposal },
    Conflict { proposal: Proposal },
    Ineligible { proposal: Proposal },
    ValidationFailed { errors: ValidationReport },
}

/// Reviews one pending proposal in a single transaction. A stale
/// `expected_updated_at` is a conflict so two reviewers cannot race silently.
pub fn review_proposal_as_agent(
    connection: &mut Connection,
    params: AgentReviewParams<'_>,
) -> Result<AgentReviewOutcome> {
    if params.decision == AgentReviewDecision::Reject
        && params.note.is_none_or(|note| note.trim().is_empty())
    {
        return Err(Error::InvalidValue(
            "note",
            "a rejection needs a review note".to_owned(),
        ));
    }
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(mut proposal) = store::get_proposal(&transaction, params.proposal_id)? else {
        return Err(Error::InvalidValue(
            "proposal",
            "proposal does not exist".to_owned(),
        ));
    };
    // Eligibility first: a reviewer check must never disclose payload content to
    // a caller who may not see the proposal at all.
    if !params
        .policy
        .can_agent_review_proposal_with_db(&transaction, &proposal, params.token_id)?
    {
        return Ok(AgentReviewOutcome::Ineligible { proposal });
    }
    if proposal.status != ProposalStatus::Pending
        || proposal.updated_at != params.expected_updated_at
    {
        return Ok(AgentReviewOutcome::Conflict { proposal });
    }

    let mut applied = 0;
    if params.decision == AgentReviewDecision::Approve {
        let mut payload = batch::batch_from_proposal(&proposal)?;
        for operation in &mut payload.operations {
            if matches!(
                operation.op,
                batch::OperationKind::KnowledgeCard | batch::OperationKind::QuestionCard
            ) && operation.data.is_object()
            {
                operation.data["verification"] = serde_json::json!("unchecked");
            }
        }
        proposal.payload = serde_json::to_value(&payload)?;
        let mut snapshot = batch::snapshot_from_payload(&payload)?;
        snapshot.actor = Actor::Agent {
            name: params.token_name.to_owned(),
        };
        for entry in &mut snapshot.knowledge_cards {
            entry.value.verification = Verification::Unchecked;
        }
        for entry in &mut snapshot.question_cards {
            entry.value.verification = Verification::Unchecked;
        }
        let errors = validate_snapshot(&snapshot, &*transaction)?;
        if !errors.is_ok() {
            return Ok(AgentReviewOutcome::ValidationFailed { errors });
        }
        applied = engine::apply_snapshot(
            &transaction,
            &mut snapshot,
            proposal.submitted_by_user_id.as_ref(),
        )?;
        proposal.status = ProposalStatus::Approved;
    } else {
        proposal.status = ProposalStatus::Rejected;
    }

    let now = Timestamp::now();
    proposal.review_note = if params.decision == AgentReviewDecision::Reject {
        params.note.map(str::to_owned)
    } else {
        params
            .note
            .map(str::to_owned)
            .or(proposal.review_note.clone())
    };
    proposal.reviewed_by_user_id = Some(params.holder_user_id.clone());
    proposal.reviewed_by_token_id = Some(params.token_id.to_owned());
    proposal.reviewed_by_name = Some(params.token_name.to_owned());
    proposal.reviewed_at = Some(now);
    proposal.updated_at = now;
    store::update_proposal(&transaction, &proposal)?;
    transaction.commit()?;

    Ok(if params.decision == AgentReviewDecision::Approve {
        AgentReviewOutcome::Approved { proposal, applied }
    } else {
        AgentReviewOutcome::Rejected { proposal }
    })
}
