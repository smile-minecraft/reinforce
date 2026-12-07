//! Account administration: the site-wide account list, role and disabled-state
//! changes, session revocation, one-time password reset links and invites.
//!
//! Every route here needs the live `admin` capability. Agent tokens cannot
//! reach these paths at all — the HTTP bearer allowlist stops at content routes
//! — so an administrator's browser session is the only caller.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{delete, get, post};
use reinforce_core::auth::{
    NewInvite, Role, delete_invite_by_id, delete_user_sessions, get_account,
    insert_invite_with_role, list_accounts, list_invites, prune_expired_password_resets,
    set_account_disabled, set_password_reset_token, update_account_role,
};
use reinforce_core::{Timestamp, UserId};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{Principal, hash_token, random_token};
use crate::error::{ApiError, ApiResult, JsonBody, PathParam};
use crate::state::AppState;

/// Lifetime of one password reset link: long enough for an administrator to
/// hand it over out of band, short enough that a leaked link goes stale the
/// same day.
const PASSWORD_RESET_TTL_SECONDS: i64 = 24 * 60 * 60;
/// Page the web app serves the reset form on; generated links point here.
const PASSWORD_RESET_PATH: &str = "/reset-password";
const DEFAULT_INVITE_SECONDS: i64 = 24 * 60 * 60;
const MAX_INVITE_SECONDS: i64 = 30 * 24 * 60 * 60;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/users", get(list_users_route))
        .route(
            "/auth/users/{id}",
            get(get_user_route).patch(update_user_route),
        )
        .route(
            "/auth/users/{id}/sessions",
            delete(revoke_user_sessions_route),
        )
        .route(
            "/auth/users/{id}/password-reset",
            post(create_password_reset_route),
        )
        .route("/auth/invites", get(list_invites_route).post(create_invite))
        .route("/auth/invites/{id}", delete(revoke_invite_route))
}

#[derive(Deserialize, Default)]
struct CreateInvite {
    #[serde(default)]
    expires_in_secs: Option<i64>,
    #[serde(default)]
    role: Option<Role>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
struct UpdateUser {
    #[serde(default)]
    role: Option<Role>,
    #[serde(default)]
    disabled: Option<bool>,
}

async fn list_users_route(
    State(state): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let users = state
        .with_db(move |database| Ok(list_accounts(database.connection())?))
        .await?;
    Ok(Json(json!({ "users": users })))
}

async fn get_user_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(id): PathParam<UserId>,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let user = state
        .with_db(move |database| Ok(get_account(database.connection(), &id)?))
        .await?
        .ok_or_else(|| ApiError::not_found("user"))?;
    Ok(Json(json!(user)))
}

async fn update_user_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(id): PathParam<UserId>,
    JsonBody(request): JsonBody<UpdateUser>,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let account = state
        .with_db(move |database| {
            let transaction = database.transaction()?;
            if get_account(&transaction, &id)?.is_none() {
                return Err(ApiError::not_found("user"));
            }
            // Both calls refuse to leave the site without an active admin, so a
            // demotion and a disable are rejected before either one applies.
            if let Some(role) = request.role {
                update_account_role(&transaction, &id, role)?;
            }
            if let Some(disabled) = request.disabled {
                let disabled_at = disabled.then(Timestamp::now);
                set_account_disabled(&transaction, &id, disabled_at)?;
            }
            let updated =
                get_account(&transaction, &id)?.ok_or_else(|| ApiError::not_found("user"))?;
            transaction.commit()?;
            Ok(updated)
        })
        .await?;
    Ok(Json(json!(account)))
}

async fn revoke_user_sessions_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(id): PathParam<UserId>,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let revoked = state
        .with_db(move |database| Ok(delete_user_sessions(database.connection(), &id)?))
        .await?;
    Ok(Json(json!({ "ok": true, "revoked": revoked })))
}

/// Issues a fresh one-time reset link, replacing whatever link the account still
/// held. Nothing is emailed: the administrator copies the returned `url` (or the
/// bare `token`) to the account owner.
async fn create_password_reset_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    principal: Principal,
    PathParam(id): PathParam<UserId>,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let token = random_token(32);
    let token_hash = hash_token(&token);
    let now = Timestamp::now();
    let expires_at = now.plus_days(PASSWORD_RESET_TTL_SECONDS as f64 / 86_400.0);
    let account = state
        .with_db(move |database| {
            let transaction = database.transaction()?;
            let Some(account) = get_account(&transaction, &id)? else {
                return Err(ApiError::not_found("user"));
            };
            prune_expired_password_resets(&transaction, now)?;
            set_password_reset_token(&transaction, &id, &token_hash, expires_at)?;
            transaction.commit()?;
            Ok(account)
        })
        .await?;
    let base = state.base_url(&headers);
    Ok(Json(json!({
        "user_id": account.user_id,
        "username": account.username,
        "token": token,
        "url": format!("{}{PASSWORD_RESET_PATH}?token={token}", base.trim_end_matches('/')),
        "expires_at": expires_at,
    })))
}

async fn list_invites_route(
    State(state): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let invites = state
        .with_db(move |database| Ok(list_invites(database.connection(), Timestamp::now())?))
        .await?;
    Ok(Json(json!({ "invites": invites })))
}

/// Invites carry one site-wide role and nothing else: there is no per-subject
/// grant left to hand out.
async fn create_invite(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<CreateInvite>,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let seconds = request.expires_in_secs.unwrap_or(DEFAULT_INVITE_SECONDS);
    if !(60..=MAX_INVITE_SECONDS).contains(&seconds) {
        return Err(ApiError::bad_request(
            "expires_in_secs",
            "must be between 60 and 2592000 seconds",
        ));
    }
    let role = request.role.unwrap_or(Role::User);
    if role == Role::Admin {
        return Err(ApiError::bad_request(
            "role",
            "invites cannot grant the administrator role",
        ));
    }
    let code = random_token(18);
    let code_hash = hash_token(&code);
    let created_by = principal.user_id.clone();
    let note = request.note;
    let summary = state
        .with_db(move |database| {
            let now = Timestamp::now();
            let expires_at = now.plus_days(seconds as f64 / 86_400.0);
            Ok(insert_invite_with_role(
                database.connection(),
                &NewInvite {
                    code_hash: &code_hash,
                    role,
                    note: note.as_deref(),
                    created_by: &created_by,
                    created_at: now,
                    expires_at,
                },
            )?)
        })
        .await?;
    Ok(Json(json!({
        "id": summary.id,
        "code": code,
        "role": summary.role.as_str(),
        "note": summary.note,
        "expires_at": summary.expires_at,
    })))
}

async fn revoke_invite_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(id): PathParam<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require_system_admin(&principal)?;
    let revoked = state
        .with_db(move |database| Ok(delete_invite_by_id(database.connection(), &id)?))
        .await?;
    Ok(Json(json!({ "ok": true, "revoked": revoked })))
}

fn require_system_admin(principal: &Principal) -> ApiResult<()> {
    if principal.policy.can_manage_system() {
        Ok(())
    } else {
        Err(ApiError::forbidden("administrator access is required"))
    }
}
