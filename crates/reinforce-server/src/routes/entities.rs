//! Entity writes, revisions and comments.
//!
//! These routes are the HTTP face of [`crate::write_flow`]. A bearer token is
//! not on the HTTP allowlist for them; agents use the matching MCP tools.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::routing::{get, patch, post, put};
use reinforce_core::{CommentId, ProposalId, TextQuoteSelector};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{MaybeTokenPrincipal, Principal};
use crate::config::AuthMode;
use crate::error::{ApiError, ApiResult, JsonBody, PathParam};
use crate::state::AppState;
use crate::write_flow::{self, Caller};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/entities", post(create_entity))
        .route(
            "/entities/{kind}/{id}",
            put(update_entity).delete(delete_entity),
        )
        .route("/entities/{kind}/{id}/publish", post(publish_entity))
        .route("/entities/{kind}/{id}/revisions", get(list_revisions))
        .route("/revisions/{id}", get(get_revision))
        .route("/revisions/{id}/revert", post(revert_revision))
        .route(
            "/entities/{kind}/{id}/comments",
            get(list_comments).post(create_comment),
        )
        .route(
            "/comments/{id}",
            patch(update_comment).delete(delete_comment),
        )
        .route("/comments/{id}/resolve", post(resolve_comment))
        .route("/comments/{id}/reopen", post(reopen_comment))
}

pub(crate) fn caller(state: &AppState, principal: Principal, token: MaybeTokenPrincipal) -> Caller {
    let token_identity = token.0.map(|token| token.1);
    let actor = match &token_identity {
        Some(token) => reinforce_core::validation::Actor::Agent {
            name: token.name.clone(),
        },
        None if state.auth_mode == AuthMode::Single && principal.policy.is_admin_session() => {
            reinforce_core::validation::Actor::Owner
        }
        None => reinforce_core::validation::Actor::Member {
            user_id: principal.user_id.clone(),
        },
    };
    Caller {
        actor,
        user_id: principal.user_id,
        policy: principal.policy,
        token: token_identity,
        record_account: state.auth_mode != AuthMode::Single,
    }
}

#[derive(Debug, Deserialize)]
struct KindPath {
    kind: String,
    id: String,
}

#[derive(Debug, Deserialize)]
struct CreateBody {
    kind: String,
    data: Value,
}

#[derive(Debug, Deserialize)]
struct UpdateBody {
    #[serde(default)]
    expected_updated_at: Option<String>,
    data: Value,
}

fn expected_stamp(value: Option<&str>) -> ApiResult<Option<reinforce_core::Timestamp>> {
    match value {
        Some(text) if !text.is_empty() => Ok(Some(text.parse().map_err(
            |error: reinforce_core::Error| {
                ApiError::bad_request("expected_updated_at", error.to_string())
            },
        )?)),
        _ => Ok(None),
    }
}

async fn create_entity(
    State(state): State<AppState>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(body): JsonBody<CreateBody>,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let blobs = state.blobs.clone();
    let use_blobs = caller.token.is_some();
    let created = state
        .with_db(move |database| {
            write_flow::create_entity(
                database.connection_mut(),
                &caller,
                use_blobs.then_some(blobs.as_path()),
                &body.kind,
                &body.data,
            )
        })
        .await?;
    Ok(Json(created))
}

async fn update_entity(
    State(state): State<AppState>,
    PathParam(path): PathParam<KindPath>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(body): JsonBody<UpdateBody>,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let blobs = state.blobs.clone();
    let use_blobs = caller.token.is_some();
    let expected = expected_stamp(body.expected_updated_at.as_deref())?;
    let updated = state
        .with_db(move |database| {
            write_flow::update_entity(
                database.connection_mut(),
                &caller,
                use_blobs.then_some(blobs.as_path()),
                &path.kind,
                &path.id,
                expected,
                &body.data,
            )
        })
        .await?;
    Ok(Json(updated))
}

async fn delete_entity(
    State(state): State<AppState>,
    PathParam(path): PathParam<KindPath>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let deleted = state
        .with_db(move |database| {
            write_flow::remove_entity(database.connection_mut(), &caller, &path.kind, &path.id)
        })
        .await?;
    Ok(Json(deleted))
}

async fn publish_entity(
    State(state): State<AppState>,
    PathParam(path): PathParam<KindPath>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let blobs = state.blobs.clone();
    let use_blobs = caller.token.is_some();
    let proposal = state
        .with_db(move |database| {
            write_flow::publish_entity(
                database.connection_mut(),
                &caller,
                use_blobs.then_some(blobs.as_path()),
                &path.kind,
                &path.id,
            )
        })
        .await?;
    Ok(Json(proposal))
}

async fn list_revisions(
    State(state): State<AppState>,
    PathParam(path): PathParam<KindPath>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let revisions = state
        .with_db(move |database| {
            write_flow::list_revisions(database.connection(), &caller, &path.kind, &path.id)
        })
        .await?;
    Ok(Json(Value::Array(revisions)))
}

async fn get_revision(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let revision = state
        .with_db(move |database| write_flow::get_revision(database.connection(), &caller, &id))
        .await?;
    Ok(Json(revision))
}

async fn revert_revision(
    State(state): State<AppState>,
    PathParam(id): PathParam<ProposalId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let restored = state
        .with_db(move |database| {
            write_flow::revert_revision(database.connection_mut(), &caller, &id)
        })
        .await?;
    Ok(Json(restored))
}

async fn list_comments(
    State(state): State<AppState>,
    PathParam(path): PathParam<KindPath>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let comments = state
        .with_db(move |database| {
            write_flow::list_comments(database.connection(), &caller, &path.kind, &path.id)
        })
        .await?;
    Ok(Json(Value::Array(comments)))
}

#[derive(Debug, Deserialize)]
struct CommentBody {
    body: String,
    #[serde(default)]
    parent_id: Option<CommentId>,
    #[serde(default)]
    anchor: Option<TextQuoteSelector>,
}

async fn create_comment(
    State(state): State<AppState>,
    PathParam(path): PathParam<KindPath>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(body): JsonBody<CommentBody>,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let comment = state
        .with_db(move |database| {
            write_flow::create_comment(
                database.connection(),
                &caller,
                &path.kind,
                &path.id,
                &body.body,
                body.parent_id,
                body.anchor,
            )
        })
        .await?;
    Ok(Json(comment))
}

#[derive(Debug, Deserialize)]
struct CommentPatch {
    body: String,
}

async fn update_comment(
    State(state): State<AppState>,
    PathParam(id): PathParam<CommentId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
    JsonBody(body): JsonBody<CommentPatch>,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let comment = state
        .with_db(move |database| {
            write_flow::update_comment(database.connection(), &caller, &id, &body.body)
        })
        .await?;
    Ok(Json(comment))
}

async fn delete_comment(
    State(state): State<AppState>,
    PathParam(id): PathParam<CommentId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let deleted = state
        .with_db(move |database| write_flow::delete_comment(database.connection(), &caller, &id))
        .await?;
    Ok(Json(deleted))
}

async fn resolve_comment(
    State(state): State<AppState>,
    PathParam(id): PathParam<CommentId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    set_resolved(state, id, principal, token, false).await
}

async fn reopen_comment(
    State(state): State<AppState>,
    PathParam(id): PathParam<CommentId>,
    principal: Principal,
    token: MaybeTokenPrincipal,
) -> ApiResult<Json<Value>> {
    set_resolved(state, id, principal, token, true).await
}

async fn set_resolved(
    state: AppState,
    id: CommentId,
    principal: Principal,
    token: MaybeTokenPrincipal,
    reopen: bool,
) -> ApiResult<Json<Value>> {
    let caller = caller(&state, principal, token);
    let comment = state
        .with_db(move |database| {
            write_flow::resolve_comment(database.connection(), &caller, &id, reopen)
        })
        .await?;
    Ok(Json(comment))
}

/// Accepts a missing body, because withdraw is a POST with no payload.
fn empty_or_json(bytes: &Bytes) -> ApiResult<Value> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(bytes).map_err(|error| ApiError::bad_request("body", error.to_string()))
}

pub(crate) fn parse_optional_body_stamp(
    bytes: &Bytes,
) -> ApiResult<Option<reinforce_core::Timestamp>> {
    let value = empty_or_json(bytes)?;
    expected_stamp(value.get("expected_updated_at").and_then(Value::as_str))
}
