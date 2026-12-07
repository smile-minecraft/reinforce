use std::str::FromStr;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::{get, patch, post};
use reinforce_core::auth::AgentPermission;
use reinforce_core::content_store;
use reinforce_core::primitives::{ProposalId, ProposalStatus};
use reinforce_core::proposal::batch::snapshot_from_payload;
use reinforce_core::proposal::{
    ApprovalOptions, AutoSubmitOutcome, BatchOperation, SubmitOptions, approve_batch,
    batch_from_proposal, reject_batch, submit_batch_with_options,
};
use reinforce_core::validation::{
    Actor, ValidationError, ValidationReport, ValidationRule, validate_snapshot,
};
use reinforce_core::{BatchPayload, Error as CoreError, Proposal, ResourceId, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{MaybeTokenPrincipal, Principal};
use crate::error::{ApiError, ApiResult, JsonBody, PathParam, QueryParams};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    // `auth::agent_token_gate` decides which of these accept an agent token;
    // approve, reject, pins and edit stay cookie-only.
    Router::new()
        .route("/proposals", get(list_proposals).post(submit))
        .route("/proposals/{id}", get(get_proposal))
        .route("/proposals/{id}/approve", post(approve))
        .route("/proposals/{id}/reject", post(reject))
        .route("/proposals/{id}/pins", patch(adjust_pins))
        .route("/proposals/{id}/operations/{index}", patch(edit_operation))
}

#[derive(Debug, Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SubmitBatch {
    operations: Vec<BatchOperation>,
}

#[derive(Debug, Deserialize, Default)]
struct ApproveRequest {
    #[serde(default)]
    promote_verified: bool,
}

#[derive(Debug, Deserialize)]
struct RejectRequest {
    review_note: String,
}

#[derive(Debug, Deserialize)]
struct PinAdjustment {
    no: Option<u32>,
    index: Option<usize>,
    x: f64,
    y: f64,
    label_x: f64,
    label_y: f64,
}

#[derive(Debug, Deserialize)]
struct OperationPath {
    id: ProposalId,
    index: usize,
}

#[derive(Debug, Deserialize)]
struct OperationEditRequest {
    data: Value,
}

#[derive(Debug, Deserialize)]
struct PinTarget {
    operation_index: usize,
    field: String,
    block_index: usize,
}

#[derive(Debug, Deserialize)]
struct AdjustPinsRequest {
    resource_id: Option<ResourceId>,
    /// Limits the change to one block. Pin numbers repeat between cards that
    /// share an image, so a resource id alone is ambiguous.
    target: Option<PinTarget>,
    pins: Vec<PinAdjustment>,
}

fn can_edit_pending_proposal(
    connection: &rusqlite::Connection,
    principal: &Principal,
    proposal: &Proposal,
    operations: &[reinforce_core::proposal::StoredOperation],
) -> ApiResult<bool> {
    if principal
        .policy
        .can_review_proposal_with_db(connection, proposal)?
    {
        return Ok(true);
    }
    let is_own = proposal
        .submitted_by_user_id
        .as_ref()
        .is_some_and(|id| id == &principal.user_id);
    if !is_own {
        return Ok(false);
    }
    Ok(principal
        .policy
        .can_submit_stored_operations_with_db(connection, operations)?)
}

async fn list_proposals(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
) -> ApiResult<Json<Vec<Proposal>>> {
    let token_can_read = principal.policy.has_agent_permission(AgentPermission::Read)
        && principal.policy.token_restriction.is_some();
    if !token_can_read
        && !principal.policy.can_review_any_proposal()
        && !principal.policy.can_submit_any_proposal()
    {
        return Err(ApiError::forbidden(
            "contributor or reviewer access is required to view proposals",
        ));
    }
    let status = match query.status.as_deref() {
        None => ProposalStatus::Pending,
        Some(value) => ProposalStatus::from_str(value)
            .map_err(|error| ApiError::bad_request("status", error.to_string()))?,
    };
    let policy = principal.policy;
    let proposals = state
        .with_db(move |database| {
            let connection = database.connection();
            let all = content_store::list_proposals(connection, status)?;
            let mut visible = Vec::new();
            for proposal in all {
                if policy.can_view_proposal_with_db(connection, &proposal)? {
                    visible.push(proposal);
                }
            }
            Ok(visible)
        })
        .await?;
    Ok(Json(proposals))
}

async fn get_proposal(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
) -> ApiResult<Json<Proposal>> {
    let token_can_read = principal.policy.has_agent_permission(AgentPermission::Read)
        && principal.policy.token_restriction.is_some();
    if !token_can_read
        && !principal.policy.can_review_any_proposal()
        && !principal.policy.can_submit_any_proposal()
    {
        return Err(ApiError::forbidden(
            "contributor or reviewer access is required to view proposals",
        ));
    }
    let policy = principal.policy;
    let proposal = state
        .with_db(move |database| {
            let connection = database.connection();
            let proposal = content_store::get_proposal(connection, &id)?
                .ok_or_else(|| ApiError::not_found("proposal"))?;
            if !policy.can_view_proposal_with_db(connection, &proposal)? {
                return Err(ApiError::forbidden(
                    "you do not have access to this proposal",
                ));
            }
            Ok(proposal)
        })
        .await?;
    Ok(Json(proposal))
}

async fn edit_operation(
    State(state): State<AppState>,
    PathParam(path): PathParam<OperationPath>,
    principal: Principal,
    JsonBody(request): JsonBody<OperationEditRequest>,
) -> ApiResult<Json<Proposal>> {
    let OperationPath { id, index } = path;
    let proposal = state
        .with_db(move |database| {
            let connection = database.connection();
            let mut proposal = content_store::get_proposal(connection, &id)?
                .ok_or_else(|| ApiError::not_found("proposal"))?;
            let mut payload = batch_from_proposal(&proposal)?;
            if !can_edit_pending_proposal(connection, &principal, &proposal, &payload.operations)? {
                return Err(ApiError::forbidden(
                    "you do not have permission to edit this proposal",
                ));
            }
            if proposal.status != ProposalStatus::Pending {
                return Err(ApiError::conflict("only a pending proposal can be edited"));
            }
            let Some(operation) = payload.operations.get_mut(index) else {
                return Err(ApiError::not_found("operation"));
            };
            operation.data = request.data;
            let temp_ref = operation.temp_ref.clone();
            let is_reviewer_for_edited = principal.policy.can_review_proposal_with_db(
                connection,
                &Proposal {
                    payload: serde_json::to_value(&payload)?,
                    ..proposal.clone()
                },
            )?;
            let is_contributor_for_edited = principal
                .policy
                .can_submit_stored_operations_with_db(connection, &payload.operations)?;
            if !is_reviewer_for_edited && !is_contributor_for_edited {
                return Err(ApiError::forbidden(
                    "you do not have permission for the edited proposal targets",
                ));
            }
            let snapshot = match snapshot_from_payload(&payload) {
                Ok(snapshot) => snapshot,
                Err(CoreError::InvalidValue(_, message)) => {
                    let report = ValidationReport::new(vec![ValidationError {
                        op_index: Some(index),
                        temp_ref,
                        field_path: "data".to_owned(),
                        rule: ValidationRule::OperationShape,
                        message,
                    }]);
                    return Err(ApiError::validation(report));
                }
                Err(error) => return Err(error.into()),
            };
            let report = validate_snapshot(&snapshot, connection)?;
            if !report.is_ok() {
                return Err(ApiError::validation(report));
            }
            proposal.payload = serde_json::to_value(&payload)?;
            proposal.updated_at = Timestamp::now();
            content_store::update_proposal_payload(
                connection,
                &id,
                &proposal.payload,
                proposal.updated_at,
            )?;
            Ok(proposal)
        })
        .await?;
    Ok(Json(proposal))
}

async fn submit(
    State(state): State<AppState>,
    principal: Principal,
    MaybeTokenPrincipal(token_principal): MaybeTokenPrincipal,
    JsonBody(request): JsonBody<SubmitBatch>,
) -> ApiResult<Json<Proposal>> {
    // A bearer token acts as its own named agent, so the stored provenance is
    // `agent:<token name>` exactly like the MCP path. A browser session keeps
    // the user-based name, and the owner keeps the owner actor.
    let actor = match &token_principal {
        Some(token) => Actor::Agent {
            name: token.1.name.clone(),
        },
        None if principal.policy.is_admin_session() => Actor::Owner,
        None => Actor::Agent {
            name: format!("user:{}", principal.user_id),
        },
    };
    let submitter_id = principal.user_id.clone();
    let policy = principal.policy.clone();
    let token_identity = token_principal.as_ref().map(|token| token.1.clone());
    // A bearer token submits as an agent, so it passes the same media gate as
    // /mcp. A browser session keeps the old behaviour, where an offline bundle
    // import or the upload endpoint registered the blob outside this path.
    let blobs_root = token_identity.as_ref().map(|_| state.blobs.clone());
    let proposal = state
        .with_db(move |database| {
            if !policy
                .can_submit_operations_with_db(database.connection(), &request.operations)?
            {
                return Err(ApiError::forbidden(
                    "contributor access for all target subjects and referenced resources is required",
                ));
            }
            // Single-user mode has no account identity to ban self-review
            // against (the local owner actor predates accounts); invite
            // mode always records the submitting account.
            let submitter = if state.auth_mode == crate::config::AuthMode::Single {
                None
            } else {
                Some(&submitter_id)
            };
            let options = SubmitOptions {
                actor: &actor,
                submitted_by_user_id: submitter,
                policy: Some(&policy),
                token: token_identity.as_ref(),
                blobs_root: blobs_root.as_deref(),
            };
            match submit_batch_with_options(
                database.connection_mut(),
                options,
                request.operations,
            )? {
                AutoSubmitOutcome::Accepted { proposal, .. } => Ok(*proposal),
                AutoSubmitOutcome::Rejected { errors } => Err(ApiError::validation(errors)),
            }
        })
        .await?;
    Ok(Json(proposal))
}

async fn approve(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    JsonBody(request): JsonBody<ApproveRequest>,
) -> ApiResult<Json<Proposal>> {
    let user_id = principal.user_id.clone();
    let proposal = state
        .with_db(move |database| {
            let existing = content_store::get_proposal(database.connection(), &id)?
                .ok_or_else(|| ApiError::not_found("proposal"))?;
            if !principal
                .policy
                .can_review_proposal_with_db(database.connection(), &existing)?
            {
                return Err(ApiError::forbidden(
                    "reviewer access for all proposal subjects is required to approve",
                ));
            }
            let reviewer_name = reinforce_core::auth::user_by_id(database.connection(), &user_id)?
                .map(|user| user.display_name)
                .unwrap_or_else(|| format!("user:{user_id}"));
            match approve_batch(
                database.connection_mut(),
                &id,
                ApprovalOptions {
                    reviewer: Actor::Owner,
                    promote_verified: request.promote_verified,
                },
            )? {
                reinforce_core::ApprovalOutcome::Applied { proposal, .. } => {
                    let mut proposal = proposal;
                    proposal.reviewed_by_user_id = Some(user_id);
                    proposal.reviewed_by_name = Some(reviewer_name);
                    content_store::update_proposal(database.connection(), &proposal)?;
                    Ok(proposal)
                }
                reinforce_core::ApprovalOutcome::Rejected { errors, .. } => {
                    Err(ApiError::validation(errors))
                }
            }
        })
        .await?;
    Ok(Json(proposal))
}

async fn reject(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    JsonBody(request): JsonBody<RejectRequest>,
) -> ApiResult<Json<Proposal>> {
    if request.review_note.trim().is_empty() {
        return Err(ApiError::bad_request("review_note", "cannot be empty"));
    }
    let user_id = principal.user_id.clone();
    let proposal = state
        .with_db(move |database| {
            let existing = content_store::get_proposal(database.connection(), &id)?
                .ok_or_else(|| ApiError::not_found("proposal"))?;
            if !principal
                .policy
                .can_review_proposal_with_db(database.connection(), &existing)?
            {
                return Err(ApiError::forbidden(
                    "reviewer access for all proposal subjects is required to reject",
                ));
            }
            let mut proposal = reject_batch(database.connection(), &id, &request.review_note)?;
            let reviewer_name = reinforce_core::auth::user_by_id(database.connection(), &user_id)?
                .map(|user| user.display_name)
                .unwrap_or_else(|| format!("user:{user_id}"));
            proposal.reviewed_by_user_id = Some(user_id);
            proposal.reviewed_by_name = Some(reviewer_name);
            proposal.reviewed_at = Some(proposal.updated_at);
            content_store::update_proposal(database.connection(), &proposal)?;
            Ok(proposal)
        })
        .await?;
    Ok(Json(proposal))
}

async fn adjust_pins(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    JsonBody(request): JsonBody<AdjustPinsRequest>,
) -> ApiResult<Json<Value>> {
    let result = state
        .with_db(move |database| {
            let connection = database.connection();
            let mut proposal = content_store::get_proposal(connection, &id)?
                .ok_or_else(|| ApiError::not_found("proposal"))?;
            let mut payload = batch_from_proposal(&proposal)?;
            if !can_edit_pending_proposal(connection, &principal, &proposal, &payload.operations)? {
                return Err(ApiError::forbidden(
                    "you do not have permission to adjust pins on this proposal",
                ));
            }
            if proposal.status != ProposalStatus::Pending {
                return Err(ApiError::conflict(
                    "only a pending proposal can be adjusted",
                ));
            }
            let adjusted = apply_adjustments(&mut payload, &request)?;
            let snapshot = snapshot_from_payload(&payload)?;
            let report = validate_snapshot(&snapshot, connection)?;
            if !report.is_ok() {
                return Err(ApiError::validation(report));
            }
            proposal.payload = serde_json::to_value(&payload)?;
            proposal.updated_at = Timestamp::now();
            content_store::update_proposal_payload(
                connection,
                &id,
                &proposal.payload,
                proposal.updated_at,
            )?;
            Ok(json!({ "id": proposal.id, "adjusted": adjusted }))
        })
        .await?;
    Ok(Json(result))
}

fn apply_adjustments(payload: &mut BatchPayload, request: &AdjustPinsRequest) -> ApiResult<usize> {
    if request.pins.is_empty() {
        return Err(ApiError::bad_request(
            "pins",
            "at least one pin is required",
        ));
    }
    let mut adjusted = 0;
    for (operation_index, operation) in payload.operations.iter_mut().enumerate() {
        if request
            .target
            .as_ref()
            .is_some_and(|target| target.operation_index != operation_index)
        {
            continue;
        }
        let keys: &[&str] = match operation.op {
            reinforce_core::OperationKind::KnowledgeCard => &["blocks"],
            reinforce_core::OperationKind::QuestionCard => {
                &["blocks", "stem_blocks", "explanation_blocks"]
            }
            reinforce_core::OperationKind::QuestionGroup => &["shared_stem_blocks"],
            _ => &[],
        };
        for key in keys {
            let Some(Value::Array(blocks)) = operation.data.get_mut(*key) else {
                continue;
            };
            for (block_index, block) in blocks.iter_mut().enumerate() {
                if request
                    .target
                    .as_ref()
                    .is_some_and(|target| target.field != *key || target.block_index != block_index)
                {
                    continue;
                }
                if block.get("type").and_then(Value::as_str) != Some("interactive_pins") {
                    continue;
                }
                if let Some(expected) = &request.resource_id {
                    let actual = block
                        .get("resource_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if actual != expected.as_str() {
                        continue;
                    }
                }
                for adjustment in &request.pins {
                    adjusted += apply_to_block(block, adjustment)?;
                }
            }
        }
    }
    if adjusted == 0 {
        return Err(ApiError::bad_request(
            "pins",
            "no matching interactive pin was found in the proposal",
        ));
    }
    Ok(adjusted)
}

fn apply_to_block(block: &mut Value, adjustment: &PinAdjustment) -> ApiResult<usize> {
    for (field, value) in [
        ("x", adjustment.x),
        ("y", adjustment.y),
        ("label_x", adjustment.label_x),
        ("label_y", adjustment.label_y),
    ] {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(ApiError::bad_request(
                field,
                "must be a finite value in 0..=1",
            ));
        }
    }
    if adjustment.no.is_none() && adjustment.index.is_none() {
        return Err(ApiError::bad_request(
            "pins",
            "each pin needs either no or index",
        ));
    }
    let Some(Value::Array(pins)) = block.get_mut("pins") else {
        return Ok(0);
    };
    let mut changed = 0;
    for (position, pin) in pins.iter_mut().enumerate() {
        let matches = match (adjustment.no, adjustment.index) {
            (Some(number), _) => pin.get("no").and_then(Value::as_u64) == Some(u64::from(number)),
            (None, Some(index)) => index == position,
            _ => false,
        };
        if !matches {
            continue;
        }
        pin["x"] = json!(adjustment.x);
        pin["y"] = json!(adjustment.y);
        pin["label_x"] = json!(adjustment.label_x);
        pin["label_y"] = json!(adjustment.label_y);
        changed += 1;
    }
    Ok(changed)
}
