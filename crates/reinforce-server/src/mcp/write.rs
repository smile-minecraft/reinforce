//! Write-side MCP tools: uploads and proposal authoring.
//!
//! Every tool here goes through the same domain core as the HTTP API. Uploads
//! enforce the token's `upload` capability and the declared size/MIME limits;
//! batches run the full submit gate, including the agent media blob check.

use std::str::FromStr;

use base64::Engine;
use reinforce_core::ProposalId;
use reinforce_core::primitives::{ExportPolicy, ResourceKind, Sensitivity};
use reinforce_core::proposal::{BatchCheck, check_batch};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Extensions};
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::McpServer;
use super::support::{
    batch_lines_to_operations, mcp_error, parse_id, parse_timestamp, success, validation_failed,
};
use crate::config::AuthMode;
use crate::error::{ApiError, ApiResult};
use crate::upload::{
    self, MAX_INLINE_UPLOAD_BYTES, StagedWriter, UploadCaller, UploadMetadata, check_stored_mime,
};
use crate::write_flow::{self, Caller};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BatchLine {
    /// Operation name: resource, anchor, knowledge_card, note, exam_set,
    /// question_group, question_card or edge.
    pub op: String,
    /// Optional in-batch alias such as $card_1; must be unique in the batch.
    pub temp_ref: Option<String>,
    /// Complete entity snapshot. Ids and references may use $aliases.
    pub data: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SubmitBatchParams {
    /// Ordered batch lines. Validation is atomic: no row is written on failure.
    pub operations: Vec<BatchLine>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ValidateBatchParams {
    /// Ordered batch lines to validate. Nothing is written.
    pub operations: Vec<BatchLine>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceUploadParams {
    /// Title recorded on the resource row.
    pub title: String,
    /// Resource kind: pdf, image, audio, video, transcript or web (default image).
    pub kind: Option<String>,
    /// Base64 (standard alphabet, padded) file bytes, at most 8 MiB decoded.
    pub data_base64: String,
    /// Optional exact MIME type; the stored bytes must match it.
    pub mime: Option<String>,
    /// Page count for documents.
    pub page_count: Option<i64>,
    /// Pixel width for images.
    pub width: Option<i64>,
    /// Pixel height for images.
    pub height: Option<i64>,
    /// License identifier such as CC0-1.0.
    pub license: Option<String>,
    /// Source URL for attribution.
    pub attribution_url: Option<String>,
    /// Free-text attribution notice.
    pub attribution_notice: Option<String>,
    /// normal or restricted (default normal).
    pub sensitivity: Option<String>,
    /// Export policy: allow, redact or owner_only (default allow).
    pub export_policy: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceUploadBeginParams {
    /// Title recorded on the resource row.
    pub title: String,
    /// Resource kind: pdf, image, audio, video, transcript or web.
    pub kind: String,
    /// Exact MIME type the uploaded bytes must have.
    pub mime: String,
    /// Optional byte cap for the file (default 8 MiB, never above 64 MiB).
    pub max_bytes: Option<u64>,
    /// Optional URL lifetime in seconds (default 900, never above 3600).
    pub expires_in_secs: Option<i64>,
    /// Page count for documents.
    pub page_count: Option<i64>,
    /// Pixel width for images.
    pub width: Option<i64>,
    /// Pixel height for images.
    pub height: Option<i64>,
    /// License identifier such as CC0-1.0.
    pub license: Option<String>,
    /// Source URL for attribution.
    pub attribution_url: Option<String>,
    /// Free-text attribution notice.
    pub attribution_notice: Option<String>,
    /// normal or restricted (default normal).
    pub sensitivity: Option<String>,
    /// Export policy: allow, redact or owner_only (default allow).
    pub export_policy: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposalWithdrawParams {
    /// UUIDv7 of the pending proposal to withdraw.
    pub id: String,
    /// Required guard: the updated_at the caller last saw. A newer row is a
    /// conflict, so a withdrawal cannot discard work the caller has not seen.
    pub expected_updated_at: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EntityCreateParams {
    /// Entity kind: knowledge_card, note, exam_set, question_group or question_card.
    pub kind: String,
    /// Fields to set on the new private record.
    pub data: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EntityUpdateParams {
    /// Entity kind: knowledge_card, note, question_card, exam_set or question_group.
    pub kind: String,
    /// UUIDv7 of the existing entity.
    pub id: String,
    /// The updated_at the caller last saw. Required for kinds that carry one.
    pub expected_updated_at: Option<String>,
    /// Fields to replace. Identity and visibility are ignored.
    pub data: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EntityRefParams {
    /// Entity kind: knowledge_card, note, question_card, exam_set or question_group.
    pub kind: String,
    /// UUIDv7 of the entity.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EntityPatchParams {
    /// Entity kind: knowledge_card, note, question_card, exam_set or question_group.
    pub kind: String,
    /// UUIDv7 of the existing entity to patch.
    pub id: String,
    /// The updated_at the caller last saw. Required for kinds that carry one.
    pub expected_updated_at: Option<String>,
    /// Fields to replace. `id`, `verification` and unknown fields are refused.
    pub patch: Value,
}

fn parse_optional_text(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn parse_sensitivity(value: Option<&str>) -> ApiResult<Sensitivity> {
    upload::parse_sensitivity(value)
}

fn parse_export_policy(value: Option<&str>) -> ApiResult<ExportPolicy> {
    upload::parse_export_policy(value)
}

pub(super) fn caller_from(server: &McpServer, auth: &super::McpAuth) -> Caller {
    Caller {
        actor: McpServer::actor_from_auth(auth),
        user_id: auth.policy.user_id.clone(),
        policy: auth.policy.clone(),
        token: McpServer::token_identity(auth),
        record_account: server.state.auth_mode != AuthMode::Single,
    }
}

pub(super) fn flow_result(result: ApiResult<Value>) -> Result<CallToolResult, ErrorData> {
    match result {
        Ok(value) => success(value),
        Err(error) if error.code == "validation_failed" => {
            let Some(details) = error.details else {
                return Err(mcp_error(error));
            };
            match serde_json::from_value::<reinforce_core::ValidationReport>(details) {
                Ok(report) => validation_failed(report),
                Err(error) => Err(mcp_error(ApiError::internal(error.to_string()))),
            }
        }
        Err(error) => Err(mcp_error(error)),
    }
}

fn forbidden_upload(policy: &reinforce_core::access::AccessPolicy) -> Option<ErrorData> {
    if policy.can_upload() {
        None
    } else {
        Some(mcp_error(ApiError::forbidden(
            "contributor access and the upload permission are required to upload resources",
        )))
    }
}

#[tool_router(router = tool_router_write, vis = "pub")]
impl McpServer {
    #[tool(
        description = "Upload a small file (max 8 MiB decoded) as a resource using base64 bytes. Requires the upload capability and records the uploader."
    )]
    pub async fn resource_upload(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ResourceUploadParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        if let Some(error) = forbidden_upload(&auth.policy) {
            return Err(error);
        }
        // Reject before decoding so an oversized payload never allocates.
        let encoded_limit = (MAX_INLINE_UPLOAD_BYTES / 3 + 1) * 4 + 8;
        if params.data_base64.len() as u64 > encoded_limit {
            return Err(mcp_error(ApiError::bad_request(
                "data_base64",
                "the payload exceeds the 8 MiB inline limit; use resource_upload_begin for larger files",
            )));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(params.data_base64.as_bytes())
            .map_err(|error| {
                ErrorData::invalid_params(format!("invalid base64 payload: {error}"), None)
            })?;
        if bytes.len() as u64 > MAX_INLINE_UPLOAD_BYTES {
            return Err(mcp_error(ApiError::bad_request(
                "data_base64",
                "the decoded payload exceeds the 8 MiB inline limit",
            )));
        }
        let kind = match params.kind.as_deref() {
            Some(value) => ResourceKind::from_str(value)
                .map_err(|error| ApiError::bad_request("kind", error.to_string()))
                .map_err(mcp_error)?,
            None => ResourceKind::Image,
        };
        let mime = match params.mime.as_deref() {
            Some(value) => Some(upload::check_declared_mime(kind, value).map_err(mcp_error)?),
            None => None,
        };
        if let Some(mime) = &mime {
            check_stored_mime(mime, &bytes).map_err(mcp_error)?;
        } else if kind == ResourceKind::Image {
            // Without a declared type an image upload must still look like one.
            match upload::sniff_mime(&bytes) {
                Some(actual) if actual.starts_with("image/") => {}
                _ => {
                    return Err(mcp_error(ApiError::bad_request(
                        "data_base64",
                        "the payload is not a supported image; declare mime for other formats",
                    )));
                }
            }
        }
        let mut writer = StagedWriter::create(&self.state, MAX_INLINE_UPLOAD_BYTES)
            .await
            .map_err(mcp_error)?;
        writer.write(&bytes).await.map_err(mcp_error)?;
        let staged = writer.finish().await.map_err(mcp_error)?;
        let metadata = UploadMetadata {
            title: params.title,
            kind,
            mime,
            page_count: params.page_count,
            width: params.width,
            height: params.height,
            license: parse_optional_text(params.license),
            attribution_url: parse_optional_text(params.attribution_url),
            attribution_notice: parse_optional_text(params.attribution_notice),
            sensitivity: parse_sensitivity(params.sensitivity.as_deref()).map_err(mcp_error)?,
            export_policy: parse_export_policy(params.export_policy.as_deref())
                .map_err(mcp_error)?,
        };
        let caller = UploadCaller {
            user_id: auth.policy.user_id.clone(),
            policy: auth.policy,
            token_id: auth.token_id.clone(),
        };
        let resource = upload::commit(&self.state, caller, metadata, staged)
            .await
            .map_err(mcp_error)?;
        success(json!({ "resource": resource }))
    }

    #[tool(
        description = "Preferred upload path: mint a one-time, short-lived upload URL bound to this token and account. PUT the raw bytes to the returned URL; it can be redeemed once and re-checks the live token."
    )]
    pub async fn resource_upload_begin(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ResourceUploadBeginParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        if let Some(error) = forbidden_upload(&auth.policy) {
            return Err(error);
        }
        let kind = ResourceKind::from_str(&params.kind)
            .map_err(|error| ApiError::bad_request("kind", error.to_string()))
            .map_err(mcp_error)?;
        let issued = upload::issue_ticket(
            &self.state,
            &auth.policy.user_id.clone(),
            auth.token_id.as_deref(),
            upload::TicketDraft {
                title: params.title,
                kind,
                mime: params.mime,
                max_bytes: params.max_bytes,
                expires_in_secs: params.expires_in_secs,
                page_count: params.page_count,
                width: params.width,
                height: params.height,
                license: params.license,
                attribution_url: params.attribution_url,
                attribution_notice: params.attribution_notice,
                sensitivity: params.sensitivity,
                export_policy: params.export_policy,
            },
        )
        .await
        .map_err(mcp_error)?;
        let path = format!("/api/resources/upload-tickets/{}", issued.secret);
        let url = match Self::request_origin(&extensions) {
            Some(origin) => format!("{origin}{path}"),
            None => path.clone(),
        };
        success(json!({
            "ticket": issued.secret,
            "upload_url": url,
            "upload_path": path,
            "method": "PUT",
            "kind": issued.ticket.kind,
            "mime": issued.ticket.mime,
            "max_bytes": issued.max_bytes,
            "expires_at": issued.ticket.expires_at,
            "single_use": true,
            "note": "PUT the raw file bytes with the same bearer token. The URL is consumed when the upload starts and expires at expires_at.",
        }))
    }

    #[tool(
        description = "Validate a batch without writing anything. Same permission and media-blob rules as proposal_submit_batch; returns the structured error list."
    )]
    pub async fn proposal_validate(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ValidateBatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let operations = batch_lines_to_operations(params.operations)?;
        let actor = Self::actor_from_auth(&auth);
        let policy = auth.policy;
        let blobs = self.state.blobs.clone();
        if !write_flow::can_attempt_write(&policy) {
            return Err(mcp_error(ApiError::forbidden(
                "this token cannot validate a write",
            )));
        }
        let result = self
            .state
            .with_db(move |database| {
                Ok(check_batch(
                    database.connection(),
                    actor,
                    operations,
                    Some(&blobs),
                )?)
            })
            .await
            .map_err(mcp_error)?;
        match result {
            BatchCheck::Ready(prepared) => success(json!({
                "valid": true,
                "operations": prepared.payload.operations.len(),
                "prepared": prepared.payload.operations,
            })),
            BatchCheck::Invalid(report) => validation_failed(report),
        }
    }

    #[tool(
        description = "Import an atomic batch. Every target must be writable by the caller, or the whole batch is a publish request. Image material must have been uploaded first. A direct write applies immediately; a publish request waits for review unless review is off and the caller may edit public content."
    )]
    pub async fn proposal_submit_batch(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<SubmitBatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let operations = batch_lines_to_operations(params.operations)?;
        let caller = caller_from(self, &auth);
        let blobs = self.state.blobs.clone();
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::submit_batch(
                    database.connection_mut(),
                    &caller,
                    Some(blobs.as_path()),
                    operations,
                )
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Withdraw one of your own pending publish requests. The row moves to withdrawn and can no longer be approved. Pass the updated_at you last saw."
    )]
    pub async fn proposal_withdraw(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalWithdrawParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let expected = parse_timestamp(&params.expected_updated_at, "expected_updated_at")?;
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                let proposal = write_flow::withdraw_proposal(
                    database.connection_mut(),
                    &caller,
                    &id,
                    Some(expected),
                )?;
                Ok(json!({ "proposal": proposal, "withdrawn": true }))
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Create a private record owned by the caller. kind is knowledge_card, note, exam_set, question_group or question_card. data holds the fields to set; identity and visibility are assigned by the server."
    )]
    pub async fn entity_create(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<EntityCreateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let caller = caller_from(self, &auth);
        let blobs = self.state.blobs.clone();
        let kind = params.kind;
        let data = params.data;
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::create_entity(
                    database.connection_mut(),
                    &caller,
                    Some(blobs.as_path()),
                    &kind,
                    &data,
                )
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Replace fields on a record the caller may edit and apply the change immediately. expected_updated_at is required when the record has one; a mismatch is a conflict. This does not publish a private record."
    )]
    pub async fn entity_update(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<EntityUpdateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit_entity(
            extensions,
            params.kind,
            params.id,
            params.expected_updated_at,
            params.data,
        )
        .await
    }

    #[tool(
        description = "Read an existing entity, apply only the given fields and write the result directly. Refuses unknown fields and reports a conflict on a stale updated_at. Same rules as entity_update."
    )]
    pub async fn entity_patch(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<EntityPatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.edit_entity(
            extensions,
            params.kind,
            params.id,
            params.expected_updated_at,
            params.patch,
        )
        .await
    }

    #[tool(
        description = "Delete a record. A private record can be deleted by its owner; a public record only by an administrator."
    )]
    pub async fn entity_delete(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<EntityRefParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let caller = caller_from(self, &auth);
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::remove_entity(
                    database.connection_mut(),
                    &caller,
                    &params.kind,
                    &params.id,
                )
            })
            .await;
        flow_result(outcome)
    }

    #[tool(
        description = "Ask to publish one private record you own. Referenced private cards and resources of the same owner travel with it. The request waits for someone else to approve it, unless review is off and you may edit public content."
    )]
    pub async fn entity_publish(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<EntityRefParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let caller = caller_from(self, &auth);
        let blobs = self.state.blobs.clone();
        let outcome = self
            .state
            .with_db(move |database| {
                let proposal = write_flow::publish_entity(
                    database.connection_mut(),
                    &caller,
                    Some(blobs.as_path()),
                    &params.kind,
                    &params.id,
                )?;
                Ok(json!({ "proposal": proposal }))
            })
            .await;
        flow_result(outcome)
    }
}

impl McpServer {
    async fn edit_entity(
        &self,
        extensions: Extensions,
        kind: String,
        id: String,
        expected_updated_at: Option<String>,
        data: Value,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let expected = expected_updated_at
            .as_deref()
            .map(|value| parse_timestamp(value, "expected_updated_at"))
            .transpose()?;
        if !data.is_object() {
            return Err(ErrorData::invalid_params("data must be an object", None));
        }
        let caller = caller_from(self, &auth);
        let blobs = self.state.blobs.clone();
        let outcome = self
            .state
            .with_db(move |database| {
                write_flow::update_entity(
                    database.connection_mut(),
                    &caller,
                    Some(blobs.as_path()),
                    &kind,
                    &id,
                    expected,
                    &data,
                )
            })
            .await;
        flow_result(outcome)
    }
}
