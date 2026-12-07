//! Shared direct-publish path for authorized agent tokens.
//!
//! Submission and publishing an existing pending proposal use the same
//! checks: human review must be disabled, the caller must be an agent token
//! with `publish`, and the holder must still be a reviewer on every affected
//! subject. The setting read, permission check, proposal write and snapshot
//! apply all happen in one immediate transaction.

use rusqlite::Connection;

use crate::db::access::AccessPolicy;
use crate::db::content as store;
use crate::db::settings;
use crate::primitives::{ProposalId, ProposalStatus, Result, UserId, Verification};
use crate::validation::{Actor, ValidationReport, validate_snapshot};
use crate::{Proposal, Timestamp};

use super::batch::{self, BatchOperation};
use super::engine::{self, BatchCheck, SubmitOutcome};

const AUTO_PUBLISH_NOTE: &str = "automatically published by an authorized agent token";
pub const WITHDRAWN_NOTE: &str = "withdrawn by the submitter";

/// Identity stamps written to proposals submitted or published by a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTokenIdentity {
    pub token_id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub enum AutoSubmitOutcome {
    Accepted {
        /// Boxed: a `Proposal` dwarfs the rejection variant.
        proposal: Box<Proposal>,
        published: bool,
        applied: usize,
    },
    Rejected {
        errors: ValidationReport,
    },
}

impl AutoSubmitOutcome {
    pub fn accepted(proposal: Proposal, published: bool, applied: usize) -> Self {
        Self::Accepted {
            proposal: Box::new(proposal),
            published,
            applied,
        }
    }

    pub fn is_published(&self) -> bool {
        matches!(
            self,
            Self::Accepted {
                published: true,
                ..
            }
        )
    }

    pub fn applied(&self) -> usize {
        match self {
            Self::Accepted { applied, .. } => *applied,
            Self::Rejected { .. } => 0,
        }
    }
}

impl From<SubmitOutcome> for AutoSubmitOutcome {
    fn from(outcome: SubmitOutcome) -> Self {
        match outcome {
            SubmitOutcome::Accepted { proposal } => Self::accepted(*proposal, false, 0),
            SubmitOutcome::Rejected { errors } => Self::Rejected { errors },
        }
    }
}

#[derive(Debug, Clone)]
pub enum PublishProposalOutcome {
    Published { proposal: Proposal, applied: usize },
    Pending { proposal: Proposal },
    NotOwned { proposal: Proposal },
    NotFound,
}

/// Everything the submit path needs besides the operations themselves.
#[derive(Debug, Clone, Copy)]
pub struct SubmitOptions<'a> {
    pub actor: &'a Actor,
    pub submitted_by_user_id: Option<&'a UserId>,
    pub policy: Option<&'a AccessPolicy>,
    pub token: Option<&'a AgentTokenIdentity>,
    /// When set, image material in the batch must have a blob below this root.
    /// MCP callers pass the server blob directory; human submissions leave it
    /// `None` so imported bundles keep working.
    pub blobs_root: Option<&'a std::path::Path>,
}

/// Validates and stages a batch, applying it immediately only when the token is
/// allowed to bypass review. Rejected batches remain unstaged.
pub fn submit_batch_with_optional_publish(
    connection: &mut Connection,
    actor: Actor,
    submitted_by_user_id: Option<UserId>,
    operations: Vec<BatchOperation>,
    policy: Option<&AccessPolicy>,
    token: Option<&AgentTokenIdentity>,
) -> Result<AutoSubmitOutcome> {
    submit_batch_with_options(
        connection,
        SubmitOptions {
            actor: &actor,
            submitted_by_user_id: submitted_by_user_id.as_ref(),
            policy,
            token,
            blobs_root: None,
        },
        operations,
    )
}

/// Same as [`submit_batch_with_optional_publish`], with the agent media gate
/// available to callers that own the blob store.
pub fn submit_batch_with_options(
    connection: &mut Connection,
    options: SubmitOptions<'_>,
    operations: Vec<BatchOperation>,
) -> Result<AutoSubmitOutcome> {
    let actor = options.actor.clone();
    let token = options.token.cloned();
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut prepared =
        match engine::check_batch(&transaction, actor.clone(), operations, options.blobs_root)? {
            BatchCheck::Ready(prepared) => *prepared,
            BatchCheck::Invalid(errors) => return Ok(AutoSubmitOutcome::Rejected { errors }),
        };

    // Eligibility is graded on the prepared operations: `prepare` has already
    // replaced temp_ref aliases and sha256 matches with their permanent ids, so
    // an operation that lands on an existing row is judged by that row's own
    // subjects instead of whatever the raw request claimed.
    let auto_publish = !settings::review_required(&transaction)
        && token.is_some()
        && options.policy.is_some_and(|policy| {
            policy
                .can_publish_stored_operations_with_db(&transaction, &prepared.payload.operations)
                .unwrap_or(false)
        });

    let now = Timestamp::now();
    let submitted_by_token_id = token.as_ref().map(|identity| identity.token_id.clone());
    let mut proposal = Proposal {
        id: crate::ProposalId::generate(),
        target: batch::batch_target(&prepared.payload)?,
        payload: serde_json::to_value(&prepared.payload)?,
        submitted_by: batch::submitted_by(&actor),
        submitted_by_user_id: options.submitted_by_user_id.cloned(),
        submitted_by_token_id: submitted_by_token_id.clone(),
        status: if auto_publish {
            ProposalStatus::Approved
        } else {
            ProposalStatus::Pending
        },
        kind: if auto_publish {
            crate::ProposalKind::Direct
        } else {
            crate::ProposalKind::PublishRequest
        },
        base_payload: None,
        review_note: auto_publish.then(|| AUTO_PUBLISH_NOTE.to_owned()),
        reviewed_by_user_id: auto_publish
            .then(|| options.submitted_by_user_id.cloned())
            .flatten(),
        reviewed_by_token_id: auto_publish
            .then(|| submitted_by_token_id.clone())
            .flatten(),
        reviewed_by_name: auto_publish
            .then(|| token.as_ref().map(|identity| identity.name.clone()))
            .flatten(),
        reviewed_at: auto_publish.then(Timestamp::now),
        created_at: now,
        updated_at: now,
        sync_cursor: engine::next_sync_cursor(&transaction)?,
    };
    store::insert_proposal(&transaction, &proposal)?;
    let applied = if auto_publish {
        engine::apply_snapshot(
            &transaction,
            &mut prepared.snapshot,
            options.submitted_by_user_id,
        )?
    } else {
        0
    };
    transaction.commit()?;
    if auto_publish {
        proposal.updated_at = now;
    }
    Ok(AutoSubmitOutcome::Accepted {
        proposal: Box::new(proposal),
        published: auto_publish,
        applied,
    })
}

/// Publishes one pending proposal submitted by `user_id` when the same direct
/// publish rules apply. Non-eligible proposals stay pending and untouched.
pub fn publish_pending_proposal_for_user(
    connection: &mut Connection,
    proposal_id: &ProposalId,
    user_id: &UserId,
    policy: Option<&AccessPolicy>,
    token: Option<&AgentTokenIdentity>,
) -> Result<PublishProposalOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(mut proposal) = store::get_proposal(&transaction, proposal_id)? else {
        return Ok(PublishProposalOutcome::NotFound);
    };
    if proposal.status != ProposalStatus::Pending {
        return Err(crate::Error::InvalidValue(
            "proposal",
            "only a pending proposal can be published".to_owned(),
        ));
    }
    if proposal.submitted_by_user_id.as_ref() != Some(user_id) {
        return Ok(PublishProposalOutcome::NotOwned { proposal });
    }
    let review_required = settings::review_required(&transaction);
    let allowed = !review_required
        && token.is_some()
        && policy.is_some_and(|policy| {
            policy
                .can_publish_proposal_with_db(&transaction, &proposal)
                .unwrap_or(false)
        });
    if !allowed {
        return Ok(PublishProposalOutcome::Pending { proposal });
    }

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
        name: proposal.submitted_by.clone(),
    };
    for entry in &mut snapshot.knowledge_cards {
        entry.value.verification = Verification::Unchecked;
    }
    for entry in &mut snapshot.question_cards {
        entry.value.verification = Verification::Unchecked;
    }
    let errors = validate_snapshot(&snapshot, &*transaction)?;
    if !errors.is_ok() {
        return Err(crate::Error::InvalidValue(
            "proposal",
            "the pending proposal no longer validates".to_owned(),
        ));
    }
    let applied = engine::apply_snapshot(&transaction, &mut snapshot, Some(user_id))?;
    proposal.status = ProposalStatus::Approved;
    proposal.review_note = Some(AUTO_PUBLISH_NOTE.to_owned());
    proposal.reviewed_by_user_id = Some(user_id.clone());
    proposal.reviewed_by_token_id = token.map(|identity| identity.token_id.clone());
    proposal.reviewed_by_name = token.map(|identity| identity.name.clone());
    proposal.reviewed_at = Some(Timestamp::now());
    proposal.updated_at = proposal.reviewed_at.expect("just set");
    store::update_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(PublishProposalOutcome::Published { proposal, applied })
}
