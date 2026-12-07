//! Write-side MCP tools: uploads and proposal authoring.
//!
//! Every tool here goes through the same domain core as the HTTP API. Uploads
//! enforce the token's `upload` capability and the declared size/MIME limits;
//! batches run the full submit gate, including the agent media blob check.

use std::str::FromStr;

use base64::Engine;
use reinforce_core::primitives::{ExportPolicy, ResourceKind, Sensitivity};
use reinforce_core::proposal::{
    AutoSubmitOutcome, BatchCheck, EditOptions, ReviseOutcome, SubmitOptions, WithdrawOutcome,
    check_batch, revise_pending_proposal, submit_batch_with_options, withdraw_pending_proposal,
};
use reinforce_core::{ProposalId, Timestamp, content_store};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Extensions};
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::McpServer;
use super::support::{
    batch_lines_to_operations, hidden, mcp_error, parse_id, parse_timestamp, success,
    validation_failed,
};
use crate::error::{ApiError, ApiResult};
use crate::upload::{
    self, MAX_INLINE_UPLOAD_BYTES, StagedWriter, UploadCaller, UploadMetadata, check_stored_mime,
};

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
pub struct ProposalReviseParams {
    /// UUIDv7 of the pending proposal to revise.
    pub id: String,
    /// The updated_at the caller last saw; a newer row is a conflict.
    pub expected_updated_at: String,
    /// Replacement batch lines; the full submit gate runs again.
    pub operations: Vec<BatchLine>,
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
        let result = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                if !policy.can_submit_operations_with_db(connection, &operations)? {
                    return Err(ApiError::forbidden(
                        "agent token lacks propose permission for one or more target subjects or referenced resources",
                    ));
                }
                Ok(check_batch(connection, actor, operations, Some(&blobs))?)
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
        description = "Submit an atomic batch as an agent proposal; validation errors are returned as a structured report. Image material must have been uploaded first. Authorized tokens may publish directly when review is disabled."
    )]
    pub async fn proposal_submit_batch(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<SubmitBatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let operations = batch_lines_to_operations(params.operations)?;
        let actor = Self::actor_from_auth(&auth);
        let policy = auth.policy.clone();
        let user_id = policy.user_id.clone();
        let token = Self::token_identity(&auth);
        let blobs = self.state.blobs.clone();
        let outcome = self
            .state
            .with_db(move |database| {
                if !policy.can_submit_operations_with_db(database.connection(), &operations)? {
                    return Err(ApiError::forbidden(
                        "agent token lacks propose permission for one or more target subjects or referenced resources",
                    ));
                }
                Ok(submit_batch_with_options(
                    database.connection_mut(),
                    SubmitOptions {
                        actor: &actor,
                        submitted_by_user_id: Some(&user_id),
                        policy: Some(&policy),
                        token: token.as_ref(),
                        blobs_root: Some(&blobs),
                    },
                    operations,
                )?)
            })
            .await
            .map_err(mcp_error)?;
        match outcome {
            AutoSubmitOutcome::Accepted {
                proposal,
                published,
                applied,
            } => success(json!({
                "proposal": proposal,
                "published": published,
                "applied": applied,
            })),
            AutoSubmitOutcome::Rejected { errors } => validation_failed(errors),
        }
    }

    #[tool(
        description = "Withdraw one of your own pending proposals. Needs the propose capability and read access to the existing proposal, plus the updated_at you last saw. The row moves to the withdrawn status with a withdrawal note."
    )]
    pub async fn proposal_withdraw(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalWithdrawParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let expected = parse_timestamp(&params.expected_updated_at, "expected_updated_at")?;
        let user_id = auth.policy.user_id.clone();
        let token = Self::token_identity(&auth);
        let actor_name = auth.agent_name.clone();
        let policy = auth.policy;
        let outcome = self
            .state
            .with_db(move |database| {
                Ok(withdraw_pending_proposal(
                    database.connection_mut(),
                    &id,
                    expected,
                    EditOptions {
                        user_id: &user_id,
                        policy: &policy,
                        token: token.as_ref(),
                        actor_name: &actor_name,
                    },
                )?)
            })
            .await
            .map_err(mcp_error)?;
        match outcome {
            WithdrawOutcome::Withdrawn { proposal } => {
                success(json!({ "proposal": proposal, "withdrawn": true }))
            }
            WithdrawOutcome::NotFound | WithdrawOutcome::NotOwned => Err(hidden("proposal")),
            WithdrawOutcome::NotPending => Err(mcp_error(ApiError::conflict(
                "only a pending proposal can be withdrawn",
            ))),
            WithdrawOutcome::Conflict { .. } => Err(mcp_error(ApiError::conflict(
                "the proposal changed since expected_updated_at; read it again",
            ))),
        }
    }

    #[tool(
        description = "Replace the operations of your own pending proposal. Needs the propose capability and read access to the existing proposal, re-runs the full submit gate, records the current token and moves updated_at so stale reviewers conflict."
    )]
    pub async fn proposal_revise(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<ProposalReviseParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let id = parse_id::<ProposalId>(&params.id, "id")?;
        let expected = parse_timestamp(&params.expected_updated_at, "expected_updated_at")?;
        let operations = batch_lines_to_operations(params.operations)?;
        let actor = Self::actor_from_auth(&auth);
        let policy = auth.policy.clone();
        let user_id = policy.user_id.clone();
        let token = Self::token_identity(&auth);
        let blobs = self.state.blobs.clone();
        let outcome = self
            .state
            .with_db(move |database| {
                Ok(revise_pending_proposal(
                    database.connection_mut(),
                    SubmitOptions {
                        actor: &actor,
                        submitted_by_user_id: Some(&user_id),
                        policy: Some(&policy),
                        token: token.as_ref(),
                        blobs_root: Some(&blobs),
                    },
                    &id,
                    expected,
                    operations,
                )?)
            })
            .await
            .map_err(mcp_error)?;
        match outcome {
            ReviseOutcome::Revised { proposal } => {
                success(json!({ "proposal": proposal, "revised": true }))
            }
            ReviseOutcome::NotFound | ReviseOutcome::NotOwned => Err(hidden("proposal")),
            ReviseOutcome::NotPending => Err(mcp_error(ApiError::conflict(
                "only a pending proposal can be revised",
            ))),
            ReviseOutcome::Conflict { .. } => Err(mcp_error(ApiError::conflict(
                "the proposal changed since expected_updated_at; read it again",
            ))),
            ReviseOutcome::NotEligible => Err(mcp_error(ApiError::forbidden(
                "this token may not resubmit these operations",
            ))),
            ReviseOutcome::Rejected { errors } => validation_failed(errors),
        }
    }

    #[tool(
        description = "Read an existing entity, apply only the given fields and submit the result as a proposal. Never writes directly; refuses id and verification changes and reports a conflict on a stale updated_at."
    )]
    pub async fn entity_patch(
        &self,
        extensions: Extensions,
        Parameters(params): Parameters<EntityPatchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = self.auth_from_extensions(&extensions);
        let policy = auth.policy.clone();
        let kind = params.kind.trim().to_ascii_lowercase();
        let expected = params
            .expected_updated_at
            .as_deref()
            .map(|value| parse_timestamp(value, "expected_updated_at"))
            .transpose()?;
        let patch = params.patch;
        if !patch.is_object() {
            return Err(ErrorData::invalid_params("patch must be an object", None));
        }
        let entity_id = params.id.clone();
        let actor = Self::actor_from_auth(&auth);
        let user_id = policy.user_id.clone();
        let token = Self::token_identity(&auth);
        let blobs = self.state.blobs.clone();
        let outcome = self
            .state
            .with_db(move |database| {
                let connection = database.connection();
                let (operation_kind, mut entity) =
                    load_patchable(connection, &policy, &kind, &entity_id)?;
                let has_updated_at = entity.get("updated_at").is_some();
                if has_updated_at {
                    let Some(expected) = expected else {
                        return Err(ApiError::bad_request(
                            "expected_updated_at",
                            "is required for this entity kind",
                        ));
                    };
                    let current = entity
                        .get("updated_at")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .parse::<Timestamp>()
                        .map_err(|error: reinforce_core::Error| ApiError::from(error))?;
                    if current != expected {
                        return Err(ApiError::conflict(
                            "the entity changed since expected_updated_at; read it again",
                        ));
                    }
                } else if expected.is_some() {
                    return Err(ApiError::bad_request(
                        "expected_updated_at",
                        "is not supported for this entity kind",
                    ));
                }
                let Some(fields) = entity.as_object_mut() else {
                    return Err(ApiError::internal("stored entity is not an object"));
                };
                let Some(patch_fields) = patch.as_object() else {
                    return Err(ApiError::bad_request("patch", "must be an object"));
                };
                for (key, value) in patch_fields {
                    if key == "id" || key == "verification" {
                        return Err(ApiError::bad_request(
                            key.clone(),
                            "cannot be patched through entity_patch",
                        ));
                    }
                    if !fields.contains_key(key) {
                        return Err(ApiError::bad_request(
                            key.clone(),
                            "is not a field of this entity; call schema_get for the field list",
                        ));
                    }
                    fields.insert(key.clone(), value.clone());
                }
                if fields.contains_key("updated_at") {
                    fields.insert("updated_at".to_owned(), json!(Timestamp::now().as_str()));
                }
                let operations = vec![reinforce_core::proposal::BatchOperation::new(
                    operation_kind,
                    None,
                    entity,
                )];
                if !policy.can_submit_operations_with_db(connection, &operations)? {
                    return Err(ApiError::forbidden(
                        "you do not have permission to submit changes for this entity",
                    ));
                }
                Ok(submit_batch_with_options(
                    database.connection_mut(),
                    SubmitOptions {
                        actor: &actor,
                        submitted_by_user_id: Some(&user_id),
                        policy: Some(&policy),
                        token: token.as_ref(),
                        blobs_root: Some(&blobs),
                    },
                    operations,
                )?)
            })
            .await
            .map_err(mcp_error)?;
        match outcome {
            AutoSubmitOutcome::Accepted {
                proposal,
                published,
                applied,
            } => success(json!({
                "proposal": proposal,
                "published": published,
                "applied": applied,
            })),
            AutoSubmitOutcome::Rejected { errors } => validation_failed(errors),
        }
    }
}

/// Loads one patchable entity as JSON and checks that this caller may read it.
fn load_patchable(
    connection: &rusqlite::Connection,
    policy: &reinforce_core::access::AccessPolicy,
    kind: &str,
    id: &str,
) -> ApiResult<(reinforce_core::proposal::OperationKind, Value)> {
    use reinforce_core::proposal::OperationKind;
    match kind {
        "knowledge_card" => {
            let card_id = id
                .parse::<reinforce_core::KnowledgeCardId>()
                .map_err(|_| ApiError::bad_request("id", "invalid knowledge card id"))?;
            let card = content_store::get_knowledge_card(connection, &card_id)?
                .ok_or_else(|| ApiError::not_found("knowledge_card"))?;
            if !policy.can_read_card_status(&card.subject, card.status) {
                return Err(ApiError::not_found("knowledge_card"));
            }
            Ok((OperationKind::KnowledgeCard, serde_json::to_value(card)?))
        }
        "note" => {
            let note_id = id
                .parse::<reinforce_core::NoteId>()
                .map_err(|_| ApiError::bad_request("id", "invalid note id"))?;
            let note = content_store::get_note(connection, &note_id)?
                .ok_or_else(|| ApiError::not_found("note"))?;
            if !policy.can_read_card_status(&note.subject, note.status) {
                return Err(ApiError::not_found("note"));
            }
            Ok((OperationKind::Note, serde_json::to_value(note)?))
        }
        "question_card" => {
            let question_id = id
                .parse::<reinforce_core::QuestionCardId>()
                .map_err(|_| ApiError::bad_request("id", "invalid question card id"))?;
            let card = content_store::get_question_card(connection, &question_id)?
                .ok_or_else(|| ApiError::not_found("question_card"))?;
            if !policy.can_read_card_status(&card.subject, card.status) {
                return Err(ApiError::not_found("question_card"));
            }
            Ok((OperationKind::QuestionCard, serde_json::to_value(card)?))
        }
        "exam_set" => {
            let set_id = id
                .parse::<reinforce_core::ExamSetId>()
                .map_err(|_| ApiError::bad_request("id", "invalid exam set id"))?;
            let set = content_store::get_exam_set(connection, &set_id)?
                .ok_or_else(|| ApiError::not_found("exam_set"))?;
            if !policy.can_view_exam_set_with_db(connection, &set)? {
                return Err(ApiError::not_found("exam_set"));
            }
            Ok((OperationKind::ExamSet, serde_json::to_value(set)?))
        }
        "question_group" => {
            let group_id = id
                .parse::<reinforce_core::QuestionGroupId>()
                .map_err(|_| ApiError::bad_request("id", "invalid question group id"))?;
            let group = content_store::get_question_group(connection, &group_id)?
                .ok_or_else(|| ApiError::not_found("question_group"))?;
            if !policy.can_view_question_group_with_db(connection, &group_id)? {
                return Err(ApiError::not_found("question_group"));
            }
            Ok((OperationKind::QuestionGroup, serde_json::to_value(group)?))
        }
        other => Err(ApiError::bad_request(
            "kind",
            format!(
                "unknown patchable kind {other}; use knowledge_card, note, question_card, exam_set or question_group"
            ),
        )),
    }
}
