//! Proposal submission and review.
//!
//! Submit, approve, reject and withdraw all go through the write engine. The
//! old pin and per-operation editors are gone: a change is a new direct write
//! or a new publish request.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::routing::{get, post};
use reinforce_core::primitives::ProposalStatus;
use reinforce_core::proposal::BatchOperation;
use reinforce_core::{ProposalId, Timestamp};
use serde::Deserialize;
use serde_json::Value;

use crate::auth::{MaybeTokenPrincipal, Principal};
use crate::error::{ApiError, ApiResult, JsonBody, PathParam, QueryParams};
use crate::routes::entities;
use crate::state::AppState;
use crate::write_flow;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/proposals", get(list_proposals).post(submit))
        .route("/proposals/{id}", get(get_proposal))
        .route("/proposals/{id}/approve", post(approve))
        .route("/proposals/{id}/reject", post(reject))
        .route("/proposals/{id}/withdraw", post(withdraw))
}

#[derive(Debug, Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    mine: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct SubmitBatch {
    operations: Vec<BatchOperation>,
}

#[derive(Debug, Deserialize, Default)]
struct ApproveRequest {
    #[serde(default)]
    expected_updated_at: Option<String>,
    #[serde(default)]
    verify: bool,
    #[serde(default)]
    promote_verified: bool,
}

#[derive(Debug, Deserialize, Default)]
struct RejectRequest {
    review_note: String,
    #[serde(default)]
    expected_updated_at: Option<String>,
}

async fn list_proposals(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Vec<Value>>> {
    let caller = entities::caller(&state, principal, token);
    let status = match query.status.as_deref() {
        None => ProposalStatus::Pending,
        Some(value) => value.parse().map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("status", error.to_string())
        })?,
    };
    let proposals = state
        .with_db(move |database| {
            write_flow::list_proposals(database.connection(), &caller, status, query.mine)
        })
        .await?;
    Ok(Json(proposals))
}

async fn get_proposal(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = entities::caller(&state, principal, token);
    let proposal = state
        .with_db(move |database| write_flow::get_proposal(database.connection(), &caller, &id))
        .await?;
    Ok(Json(proposal))
}

async fn submit(
    State(state): State<AppState>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(request): JsonBody<SubmitBatch>,
) -> ApiResult<Json<Value>> {
    let caller = entities::caller(&state, principal, token);
    let blobs = state.blobs.clone();
    let use_blobs = caller.token.is_some();
    let submitted = state
        .with_db(move |database| {
            write_flow::submit_batch(
                database.connection_mut(),
                &caller,
                use_blobs.then_some(blobs.as_path()),
                request.operations,
            )
        })
        .await?;
    Ok(Json(submitted["proposal"].clone()))
}

async fn approve(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(request): JsonBody<ApproveRequest>,
) -> ApiResult<Json<Value>> {
    let caller = entities::caller(&state, principal, token);
    let verify = request.verify || request.promote_verified;
    let expected = match request.expected_updated_at.as_deref() {
        Some(text) => text.parse().map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("expected_updated_at", error.to_string())
        })?,
        None => {
            let current = state
                .with_db({
                    let id = id.clone();
                    move |database| {
                        Ok(reinforce_core::content_store::get_proposal(
                            database.connection(),
                            &id,
                        )?)
                    }
                })
                .await?;
            match current {
                Some(proposal) => proposal.updated_at,
                None => Timestamp::now(),
            }
        }
    };
    let proposal = state
        .with_db(move |database| {
            write_flow::approve_proposal(database.connection_mut(), &caller, &id, expected, verify)
        })
        .await?;
    Ok(Json(proposal))
}

async fn reject(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(request): JsonBody<RejectRequest>,
) -> ApiResult<Json<Value>> {
    let caller = entities::caller(&state, principal, token);
    let expected = match request.expected_updated_at.as_deref() {
        Some(value) => Some(value.parse().map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("expected_updated_at", error.to_string())
        })?),
        None => None,
    };
    let note = request.review_note;
    let proposal = state
        .with_db(move |database| {
            write_flow::reject_proposal(database.connection_mut(), &caller, &id, expected, &note)
        })
        .await?;
    Ok(Json(proposal))
}

async fn withdraw(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let caller = entities::caller(&state, principal, token);
    let expected = entities::parse_optional_body_stamp(&body)?;
    let proposal = state
        .with_db(move |database| {
            write_flow::withdraw_proposal(database.connection_mut(), &caller, &id, expected)
        })
        .await?;
    Ok(Json(proposal))
}
