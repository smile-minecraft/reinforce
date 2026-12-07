//! Revisions and comments for MCP.
//!
//! The same rules as the HTTP routes: comments only on public content, and
//! only an administrator can restore a revision.

use reinforce_core::{CommentId, ProposalId, TextQuoteSelector};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Extensions};
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::McpServer;
use super::support::parse_id;
use super::write::{caller_from, flow_result};
use crate::write_flow;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RevisionListParams {
    /// Entity kind: knowledge_card, note, exam_set, question_group or question_card.
    pub kind: String,
    /// UUIDv7 of the entity.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RevisionGetParams {
    /// UUIDv7 of the revision (the direct-write proposal row).
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CommentListParams {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CommentCreateParams {
    pub kind: String,
    pub id: String,
    /// Comment text.
    pub body: String,
    /// Set to reply to another comment on the same entity.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// Optional TextQuoteSelector `{ exact, prefix, suffix, field, block_index_hint }`.
    #[serde(default)]
    pub anchor: Option<Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CommentResolveParams {
    /// UUIDv7 of the comment.
    pub id: String,
    /// True reopens a resolved comment. Omitted or false resolves it.
    #[serde(default)]
    pub reopen: bool,
}

#[tool_router(router = tool_router_social, vis = "pub")]
impl McpServer {
    #[tool(
        description = "List applied revisions of one visible entity, newest first. can.restore is true only for an administrator, which is what shows a restore button."
    )]
    pub async fn revision_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<RevisionListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                let revisions = write_flow::list_revisions(
                    database.connection(),
                    &caller,
                    &params.kind,
                    &params.id,
                )?;
                Ok(json!({ "revisions": revisions }))
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Read one revision, including base (the state it replaced) and after (the state it wrote), so a client can diff them."
    )]
    pub async fn revision_get(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<RevisionGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| write_flow::get_revision(database.connection(), &caller, &id))
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Restore a revision. Administrator only. The rewind is itself a new revision, so it can be restored again."
    )]
    pub async fn revision_revert(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<RevisionGetParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::revert_revision(database.connection_mut(), &caller, &id)
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "List comments on a public entity, oldest first, including replies in that same order. Private content answers as not found."
    )]
    pub async fn comment_list(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<CommentListParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                let comments = write_flow::list_comments(
                    database.connection(),
                    &caller,
                    &params.kind,
                    &params.id,
                )?;
                Ok(json!({ "comments": comments }))
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Comment on a public entity, or reply when parent_id is set. Private content answers as not found. The author is the token's account."
    )]
    pub async fn comment_create(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<CommentCreateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let parent = match params.parent_id.as_deref() {
            Some(value) => Some(parse_id::<CommentId>(value, "parent_id")?),
            None => None,
        };
        let anchor = match params.anchor {
            Some(value) => Some(serde_json::from_value::<TextQuoteSelector>(value).map_err(
                |error| ErrorData::invalid_params(format!("invalid anchor: {error}"), None),
            )?),
            None => None,
        };
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::create_comment(
                    database.connection(),
                    &caller,
                    &params.kind,
                    &params.id,
                    &params.body,
                    parent,
                    anchor,
                )
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Resolve a comment, or reopen it when reopen is true. Requires contributor access: the author alone cannot close someone else's thread, and a contributor can close any comment."
    )]
    pub async fn comment_resolve(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<CommentResolveParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<CommentId>(&params.id, "id")?;
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::resolve_comment(database.connection(), &caller, &id, params.reopen)
            })
            .await;
        flow_result(outcome)
    }
}
