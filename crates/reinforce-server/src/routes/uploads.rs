//! One-time upload URLs.
//!
//! `POST /api/resources/upload-tickets` mints a short-lived URL instead of
//! asking an agent to inline a large base64 payload. The URL is bound to the
//! creating account and token, carries the declared metadata and hard limits,
//! and can be redeemed exactly once. Redeeming re-resolves the bearer token, so
//! revoking or narrowing it takes effect immediately.

use std::str::FromStr;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::routing::{post, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use reinforce_core::primitives::ResourceKind;
use reinforce_core::upload_store;
use reinforce_core::{Resource, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{MaybeTokenPrincipal, Principal, hash_token};
use crate::error::{ApiError, ApiResult, JsonBody, PathParam};
use crate::state::AppState;
use crate::upload::{
    self, MAX_UPLOAD_BYTES, UPLOAD_BODY_LIMIT, UploadCaller, UploadMetadata, check_stored_mime,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/resources/upload-tickets", post(create_ticket))
        .route("/resources/upload-tickets/{ticket}", put(redeem_ticket))
        .layer(axum::extract::DefaultBodyLimit::max(UPLOAD_BODY_LIMIT))
}

#[derive(Debug, Deserialize)]
struct CreateTicketRequest {
    /// Title recorded on the resource row.
    title: String,
    /// Resource kind: pdf, image, audio, video, transcript or web.
    kind: String,
    /// Exact MIME type the uploaded bytes must have.
    mime: String,
    /// Optional per-file byte cap; defaults to 8 MiB and never exceeds 64 MiB.
    max_bytes: Option<u64>,
    /// Optional lifetime in seconds; defaults to 900 and never exceeds 3600.
    expires_in_secs: Option<i64>,
    page_count: Option<i64>,
    width: Option<i64>,
    height: Option<i64>,
    license: Option<String>,
    attribution_url: Option<String>,
    attribution_notice: Option<String>,
    sensitivity: Option<String>,
    export_policy: Option<String>,
}

fn parse_kind(value: &str) -> ApiResult<ResourceKind> {
    ResourceKind::from_str(value).map_err(|error| ApiError::bad_request("kind", error.to_string()))
}

/// Mints a one-time upload URL for a file this caller is allowed to store.
async fn create_ticket(
    State(state): State<AppState>,
    principal: Principal,
    MaybeTokenPrincipal(token_principal): MaybeTokenPrincipal,
    JsonBody(request): JsonBody<CreateTicketRequest>,
) -> ApiResult<Json<Value>> {
    if !principal.policy.can_upload() {
        return Err(ApiError::forbidden(
            "contributor access and the upload permission are required to upload resources",
        ));
    }
    let kind = parse_kind(&request.kind)?;
    let token_id = token_principal
        .as_ref()
        .map(|token| token.1.token_id.clone());
    let issued = upload::issue_ticket(
        &state,
        &principal.user_id,
        token_id.as_deref(),
        upload::TicketDraft {
            title: request.title,
            kind,
            mime: request.mime,
            max_bytes: request.max_bytes,
            expires_in_secs: request.expires_in_secs,
            page_count: request.page_count,
            width: request.width,
            height: request.height,
            license: request.license,
            attribution_url: request.attribution_url,
            attribution_notice: request.attribution_notice,
            sensitivity: request.sensitivity,
            export_policy: request.export_policy,
        },
    )
    .await?;
    Ok(Json(json!({
        "ticket": issued.secret,
        "upload_url": format!("/api/resources/upload-tickets/{}", issued.secret),
        "method": "PUT",
        "kind": issued.ticket.kind,
        "mime": issued.ticket.mime,
        "max_bytes": issued.max_bytes,
        "expires_at": issued.ticket.expires_at,
    })))
}

/// Redeems a ticket: re-checks the live token, streams the body under the
/// ticket's limits and stores the resource.
async fn redeem_ticket(
    State(state): State<AppState>,
    PathParam(ticket): PathParam<String>,
    principal: Principal,
    MaybeTokenPrincipal(token_principal): MaybeTokenPrincipal,
    request: Request,
) -> ApiResult<Json<Resource>> {
    if !principal.policy.can_upload() {
        return Err(ApiError::forbidden(
            "contributor access and the upload permission are required to upload resources",
        ));
    }
    let now = Timestamp::now();
    let ticket_hash = hash_token(&ticket);
    let peek_hash = ticket_hash.clone();
    let peeked = state
        .with_db(move |database| {
            Ok(upload_store::peek_upload_ticket(
                database.connection(),
                &peek_hash,
                now,
            )?)
        })
        .await?;
    let Some(ticket_row) = peeked else {
        return Err(ApiError::new(
            StatusCode::GONE,
            "upload_ticket_unusable",
            "this upload URL is unknown, already used or expired",
        ));
    };
    // The URL is bound to the account and token that minted it. A browser
    // session binds the account only (the token id is empty).
    if ticket_row.user_id != principal.user_id {
        return Err(ApiError::forbidden(
            "this upload URL belongs to another account",
        ));
    }
    let presented_token = token_principal
        .as_ref()
        .map(|token| token.1.token_id.clone());
    if !ticket_row.token_id.is_empty() && presented_token.as_deref() != Some(&ticket_row.token_id) {
        return Err(ApiError::forbidden(
            "this upload URL was issued to a different token",
        ));
    }

    // Single-use: the delete is the consume step, so a replayed or concurrent
    // request finds no row left.
    let consumed = {
        let ticket_hash = ticket_hash.clone();
        state
            .with_db(move |database| {
                Ok(upload_store::consume_upload_ticket(
                    database.connection(),
                    &ticket_hash,
                    now,
                )?)
            })
            .await?
    };
    let Some(ticket_row) = consumed else {
        return Err(ApiError::new(
            StatusCode::GONE,
            "upload_ticket_unusable",
            "this upload URL is unknown, already used or expired",
        ));
    };

    let max_bytes = u64::try_from(ticket_row.max_bytes).unwrap_or(MAX_UPLOAD_BYTES);
    let mut writer = upload::StagedWriter::create(&state, max_bytes).await?;
    let mut stream = request.into_body().into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| ApiError::bad_request("file", error.to_string()))?;
        writer.write(&chunk).await?;
    }
    let staged = writer.finish().await?;
    check_stored_mime(&ticket_row.mime, &staged.head)?;

    let metadata = UploadMetadata {
        title: ticket_row.title.clone(),
        kind: ticket_row.kind,
        mime: Some(ticket_row.mime.clone()),
        page_count: ticket_row.page_count,
        width: ticket_row.width,
        height: ticket_row.height,
        license: ticket_row.license.clone(),
        attribution_url: ticket_row.attribution_url.clone(),
        attribution_notice: ticket_row.attribution_notice.clone(),
        sensitivity: ticket_row.sensitivity,
        export_policy: ticket_row.export_policy,
    };
    let resource = upload::commit(
        &state,
        UploadCaller {
            policy: principal.policy,
            user_id: principal.user_id,
            token_id: presented_token,
        },
        metadata,
        staged,
    )
    .await?;
    Ok(Json(resource))
}
