//! Review-side MCP tools.
//!
//! Publishing your own pending proposal needs `publish` and reviewer rights
//! with review switched off. Approving or rejecting someone else's work needs
//! the explicit `review` capability, never the same token that submitted it,
//! and the `updated_at` the caller last saw. Ineligible, foreign or stale
//! proposals answer with a payload-free forbidden/not-found/conflict, so a tool
//! never discloses a proposal the caller may not read.

use reinforce_core::proposal::{
    AgentReviewDecision, AgentReviewOutcome, AgentReviewParams, PublishProposalOutcome,
    publish_pending_proposal_for_user, review_proposal_as_agent,
};
use reinforce_core::{ProposalId, content_store};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Extensions};
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::json;

use super::McpServer;
use super::support::{hidden, mcp_error, parse_id, parse_timestamp, success};
use crate::error::ApiError;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalPublishParams {
    /// UUIDv7 of your own pending proposal to apply directly.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalApproveParams {
    /// UUIDv7 of the pending proposal to approve.
    pub id: String,
    /// The updated_at the reviewer last saw; a newer row is a conflict.
    pub expected_updated_at: String,
    /// Optional review note stored with the decision.
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalRejectParams {
    /// UUIDv7 of the pending proposal to reject.
    pub id: String,
    /// The updated_at the reviewer last saw; a newer row is a conflict.
    pub expected_updated_at: String,
    /// Required review note explaining the rejection.
    pub note: String,
}

#[tool_router(router = tool_router_review, vis = "pub")]
impl McpServer {
    #[tool(
        description = "Apply your own pending proposal directly. Requires the publish capability, reviewer rights on every affected subject and review switched off; otherwise the proposal stays pending unchanged."
    )]
    pub async fn proposal_publish(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalPublishParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let policy = auth.policy.clone();
        let user_id = policy.user_id.clone();
        let token = Self::token_identity(&auth);
        let outcome = self
            .state
            .with_db(move |database| {
                Ok(publish_pending_proposal_for_user(
                    database.connection_mut(),
                    &id,
                    &user_id,
                    Some(&policy),
                    token.as_ref(),
                )?)
            })
            .await
            .map_err(mcp_error)?;
        match outcome {
            PublishProposalOutcome::Published { proposal, applied } => success(json!({
                "proposal": proposal,
                "published": true,
                "applied": applied,
            })),
            PublishProposalOutcome::Pending { .. } => Err(mcp_error(ApiError::forbidden(
                "this proposal cannot be published directly: review must be disabled and the token needs publish plus reviewer rights on every affected subject",
            ))),
            // NotOwed and NotFound share one response so the tool never reveals
            // whether a proposal it may not touch exists.
            PublishProposalOutcome::NotOwned { .. } | PublishProposalOutcome::NotFound => {
                Err(hidden("proposal"))
            }
        }
    }

    #[tool(
        description = "Approve a pending proposal through the agent review path. Needs the review capability, cannot review your own token's work, and conflicts when updated_at is stale. No payload is returned when you are not eligible."
    )]
    pub async fn proposal_approve(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalApproveParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.decide(
            extensions,
            &params.id,
            &params.expected_updated_at,
            AgentReviewDecision::Approve,
            params.note.as_deref(),
        )
        .await
    }

    #[tool(
        description = "Reject a pending proposal through the agent review path with a required note. Same eligibility, self-review and conflict rules as proposal_approve."
    )]
    pub async fn proposal_reject(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalRejectParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.decide(
            extensions,
            &params.id,
            &params.expected_updated_at,
            AgentReviewDecision::Reject,
            Some(&params.note),
        )
        .await
    }
}

impl McpServer {
    async fn decide(
        &self,
        extensions: Extensions,
        id: &str,
        expected_updated_at: &str,
        decision: AgentReviewDecision,
        note: Option<&str>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let proposal_id = parse_id::<ProposalId>(id, "id")?;
        let expected = parse_timestamp(expected_updated_at, "expected_updated_at")?;
        let Some(token_id) = auth.token_id.clone() else {
            return Err(mcp_error(ApiError::forbidden(
                "reviewing a proposal requires an agent token with the review permission",
            )));
        };
        let token_name = auth.agent_name.clone();
        let holder = auth.policy.user_id.clone();
        let policy = auth.policy.clone();
        let note = note.map(str::to_owned);
        let outcome: Option<AgentReviewOutcome> = self
            .state
            .with_db(move |database| {
                // Reading first keeps "does not exist" and "not visible" the same
                // answer, so the decision path is the only source of truth.
                let existing = content_store::get_proposal(database.connection(), &proposal_id)?;
                let Some(existing) = existing else {
                    return Ok(None);
                };
                if !policy.can_view_proposal_with_db(database.connection(), &existing)? {
                    return Ok(None);
                }
                Ok(Some(review_proposal_as_agent(
                    database.connection_mut(),
                    AgentReviewParams {
                        decision,
                        proposal_id: &proposal_id,
                        token_id: &token_id,
                        token_name: &token_name,
                        holder_user_id: &holder,
                        policy: &policy,
                        expected_updated_at: expected,
                        note: note.as_deref(),
                    },
                )?))
            })
            .await
            .map_err(mcp_error)?;
        let Some(outcome) = outcome else {
            return Err(hidden("proposal"));
        };
        match outcome {
            AgentReviewOutcome::Approved { proposal, applied } => success(json!({
                "proposal": proposal,
                "approved": true,
                "applied": applied,
            })),
            AgentReviewOutcome::Rejected { proposal } => {
                success(json!({ "proposal": proposal, "rejected": true }))
            }
            AgentReviewOutcome::ValidationFailed { errors } => {
                super::support::validation_failed(errors)
            }
            // Eligibility never carries the proposal: the caller either may not
            // review it or submitted it with this very token.
            AgentReviewOutcome::Ineligible { .. } => Err(mcp_error(ApiError::forbidden(
                "this token is not allowed to review this proposal",
            ))),
            AgentReviewOutcome::Conflict { .. } => Err(mcp_error(ApiError::conflict(
                "the proposal changed since expected_updated_at; read it again",
            ))),
        }
    }
}
