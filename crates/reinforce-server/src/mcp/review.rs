//! Review-side MCP tools.
//!
//! Approving or rejecting a publish request needs the review capability, never
//! the account that submitted it (including that account's own tokens), and the
//! `updated_at` the caller last saw. A refusal carries no payload.

use reinforce_core::ProposalId;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Extensions};
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::json;

use super::McpServer;
use super::support::parse_id;
use super::write::{caller_from, flow_result};
use crate::write_flow;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalApproveParams {
    /// UUIDv7 of the pending publish request to approve.
    pub id: String,
    /// The updated_at the reviewer last saw; a newer row is a conflict.
    pub expected_updated_at: String,
    /// When true, verified cards in the request are promoted to verified.
    #[serde(default)]
    pub verify: bool,
    /// Ignored. Kept so older clients that sent a note still call the tool.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalRejectParams {
    /// UUIDv7 of the pending publish request to reject.
    pub id: String,
    /// The updated_at the reviewer last saw; a newer row is a conflict.
    pub expected_updated_at: String,
    /// Required review note explaining the rejection.
    pub note: String,
}

#[tool_router(router = tool_router_review, vis = "pub")]
impl McpServer {
    #[tool(
        description = "Approve a pending publish request. Needs the review capability, cannot approve your own account's request, and conflicts when updated_at is stale or the original was edited after submission."
    )]
    pub async fn proposal_approve(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalApproveParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let expected =
            super::support::parse_timestamp(&params.expected_updated_at, "expected_updated_at")?;
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                let proposal = write_flow::approve_proposal(
                    database.connection_mut(),
                    &caller,
                    &id,
                    expected,
                    params.verify,
                )?;
                Ok(json!({ "proposal": proposal, "approved": true }))
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Reject a pending publish request with a required note. Same eligibility, self-review and conflict rules as proposal_approve."
    )]
    pub async fn proposal_reject(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalRejectParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let expected =
            super::support::parse_timestamp(&params.expected_updated_at, "expected_updated_at")?;
        let caller = caller_from(self, &auth);
        let note = params.note;
        let outcome = self
            .state
            .with_db(move |database| {
                let proposal = write_flow::reject_proposal(
                    database.connection_mut(),
                    &caller,
                    &id,
                    Some(expected),
                    &note,
                )?;
                Ok(json!({ "proposal": proposal, "rejected": true }))
            })
            .await;
        flow_result(outcome)
    }
}
