use std::collections::BTreeSet;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::{Router, response::IntoResponse};
use reinforce_core::auth::{
    AgentPermission, AgentTokenScope, NewInvite, Role, admin_exists, credential_by_user_id,
    credential_by_username, delete_invite_by_id, delete_session, delete_user_sessions,
    delete_user_sessions_except, get_account, get_agent_token_by_id, get_setting,
    insert_credential, insert_invite_with_role, insert_session, list_accounts, list_invites,
    register_with_invite, set_account_disabled, update_account_role, update_password_hash,
};
use reinforce_core::{Timestamp, UserId};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{
    AgentTokenSummary, OptionalPrincipal, PeerAddr, Principal, SESSION_COOKIE,
    create_agent_token_for_user, dummy_password_hash, expired_cookie, hash_password, hash_token,
    list_agent_tokens, list_user_agent_tokens, random_token, revoke_agent_token_by_id_for_user,
    revoke_agent_token_for_user, session_cookie, session_ttl, update_agent_token_record,
    verify_password,
};
use crate::config::AuthMode;
use crate::error::{ApiError, ApiResult, JsonBody, PathParam, QueryParams};
use crate::state::AppState;

const SETUP_TOKEN_SETTING: &str = "owner_setup_token_hash";
const DEFAULT_INVITE_SECONDS: i64 = 24 * 60 * 60;
const MAX_INVITE_SECONDS: i64 = 30 * 24 * 60 * 60;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/status", get(status))
        .route("/auth/owner/setup", post(setup_owner))
        .route("/auth/invites", get(list_invites_route).post(create_invite))
        .route("/auth/invites/{id}", delete(revoke_invite_route))
        .route("/auth/register", post(register))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/session", get(current_session))
        .route("/auth/password", post(change_password))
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
            "/auth/agent-tokens",
            get(list_agent_tokens_route)
                .post(create_agent_token_route)
                .delete(revoke_agent_token_route),
        )
        .route(
            "/auth/agent-tokens/{id}",
            get(get_agent_token_route)
                .patch(update_agent_token_route)
                .delete(revoke_agent_token_by_id_route),
        )
}

#[derive(Deserialize)]
struct SetupOwner {
    token: String,
    #[serde(default = "default_owner_name")]
    username: String,
    password: String,
}

fn default_owner_name() -> String {
    "owner".to_owned()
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
struct Register {
    invite_code: String,
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct ChangePassword {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct UpdateUser {
    #[serde(default)]
    role: Option<Role>,
    #[serde(default)]
    disabled: Option<bool>,
}

#[derive(Deserialize, Default)]
struct ListAgentTokensQuery {
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct CreateAgentToken {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    permissions: Option<Vec<AgentPermission>>,
    /// Legacy field accepted for compatibility; cannot be combined with
    /// `permissions`.
    #[serde(default)]
    scope: Option<AgentTokenScope>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct PatchAgentToken {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    permissions: Option<Vec<AgentPermission>>,
    #[serde(default)]
    scope: Option<AgentTokenScope>,
}

#[derive(Deserialize)]
struct RevokeAgentToken {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

fn requested_permissions(
    permissions: Option<Vec<AgentPermission>>,
    scope: Option<AgentTokenScope>,
    default: Option<BTreeSet<AgentPermission>>,
) -> ApiResult<Option<BTreeSet<AgentPermission>>> {
    if permissions.is_some() && scope.is_some() {
        return Err(ApiError::bad_request(
            "permissions",
            "cannot be combined with the legacy scope field",
        ));
    }
    let Some(permissions) = permissions else {
        return Ok(match scope {
            Some(scope) => Some(AgentPermission::for_scope(scope)),
            None => default,
        });
    };
    let set: BTreeSet<_> = permissions.into_iter().collect();
    reinforce_core::auth::validate_permissions(&set).map_err(ApiError::from)?;
    Ok(Some(set))
}

async fn status(
    State(state): State<AppState>,
    OptionalPrincipal(principal): OptionalPrincipal,
) -> ApiResult<Json<serde_json::Value>> {
    let invite_mode = state.auth_mode == AuthMode::Invite;
    let needs_admin_setup = state
        .with_db(move |database| {
            if !invite_mode {
                return Ok(false);
            }
            Ok(!admin_exists(database.connection())?)
        })
        .await?;
    Ok(Json(json!({
        "auth_mode": state.auth_mode.as_str(),
        "needs_owner_setup": needs_admin_setup,
        "authenticated": principal.is_some(),
        "role": principal.as_ref().map(|value| value.role.as_str()),
    })))
}

async fn current_session(principal: Principal) -> Json<serde_json::Value> {
    Json(json!({
        "user_id": principal.user_id,
        "role": principal.role.as_str(),
        "can_manage_tokens": principal.policy.can_manage_own_agent_tokens(),
        "can_review": principal.policy.can_review_any_proposal(),
        "can_submit_proposals": principal.policy.can_submit_any_proposal(),
    }))
}

async fn setup_owner(
    State(state): State<AppState>,
    JsonBody(request): JsonBody<SetupOwner>,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "owner setup is only available in invite auth mode",
        ));
    }
    validate_credentials(&request.username, &request.password)?;
    let stored_hash = hash_password(request.password.clone()).await?;
    let submitted_hash = hash_token(&request.token);
    let username = request.username;
    let owner_id = state.owner_id.clone();
    let user_id = state
        .with_db(move |database| {
            let transaction = database.transaction()?;
            if admin_exists(&transaction)? {
                return Err(ApiError::conflict("an administrator is already configured"));
            }
            let expected = get_setting(&transaction, SETUP_TOKEN_SETTING)?
                .ok_or_else(ApiError::unauthorized)?;
            if expected != submitted_hash {
                return Err(ApiError::unauthorized());
            }
            let now = Timestamp::now();
            insert_credential(
                &transaction,
                &owner_id,
                &username,
                &stored_hash,
                Role::Admin,
                now,
            )?;
            reinforce_core::auth::delete_setting(&transaction, SETUP_TOKEN_SETTING)?;
            transaction.commit()?;
            Ok(owner_id)
        })
        .await?;
    Ok(Json(json!({ "user_id": user_id })))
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
    let owner_id = principal.user_id.clone();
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
                    created_by: &owner_id,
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

async fn register(
    State(state): State<AppState>,
    JsonBody(request): JsonBody<Register>,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "registration is only available in invite auth mode",
        ));
    }
    validate_credentials(&request.username, &request.password)?;
    if request.invite_code.trim().is_empty() {
        return Err(ApiError::bad_request("invite_code", "cannot be empty"));
    }
    let stored_hash = hash_password(request.password.clone()).await?;
    let code_hash = hash_token(&request.invite_code);
    let username = request.username;
    let user_id = state
        .with_db(move |database| {
            register_with_invite(
                database.connection_mut(),
                &code_hash,
                Timestamp::now(),
                &username,
                &stored_hash,
            )?
            .ok_or_else(|| ApiError::bad_request("invite_code", "invalid or expired invite"))
        })
        .await?;
    Ok(Json(json!({ "user_id": user_id })))
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    peer: PeerAddr,
    JsonBody(request): JsonBody<Login>,
) -> ApiResult<Response> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "login is only available in invite auth mode",
        ));
    }
    let account_key = login_account_key(&request.username);
    let ip_key = format!("ip:{}", client_address(state.trust_proxy, &headers, peer));
    if let Err(retry_after) = state.login_account_limit.peek(&account_key) {
        return Ok(too_many_requests(retry_after));
    }
    if let Err(retry_after) = state.login_ip_limit.peek(&ip_key) {
        return Ok(too_many_requests(retry_after));
    }
    let username = request.username.clone();
    let credential = state
        .with_db(move |database| Ok(credential_by_username(database.connection(), &username)?))
        .await?;
    // An unknown account still pays one Argon2 verification against a fixed
    // hash, so response time cannot reveal whether the username exists.
    let stored_hash = credential
        .as_ref()
        .map(|credential| credential.password_hash.clone())
        .unwrap_or_else(|| dummy_password_hash().to_owned());
    let password_ok = verify_password(request.password.clone(), stored_hash).await;
    let Some(credential) = credential else {
        let _ = state.login_account_limit.record(&account_key);
        let _ = state.login_ip_limit.record(&ip_key);
        return Err(ApiError::unauthorized());
    };
    if !password_ok {
        let _ = state.login_account_limit.record(&account_key);
        let _ = state.login_ip_limit.record(&ip_key);
        return Err(ApiError::unauthorized());
    }
    if credential.disabled_at.is_some() {
        return Err(ApiError::forbidden("this account has been disabled"));
    }
    let token = random_token(32);
    let token_hash = hash_token(&token);
    let user_id = credential.user_id;
    let session_user_id = user_id.clone();
    state
        .with_db(move |database| {
            let now = Timestamp::now();
            insert_session(
                database.connection(),
                &token_hash,
                &session_user_id,
                now,
                session_ttl(now),
            )?;
            Ok(())
        })
        .await?;
    // A successful login clears the account's failure window; the address
    // window keeps counting failures from other accounts.
    state.login_account_limit.reset(&account_key);
    let secure = request_is_https(state.trust_proxy, &uri, &headers);
    Ok((
        [(header::SET_COOKIE, session_cookie(&token, secure))],
        Json(json!({ "user_id": user_id, "role": credential.role.as_str() })),
    )
        .into_response())
}

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<impl IntoResponse> {
    if let Some(token) = cookie_from_headers(&headers) {
        let token_hash = hash_token(&token);
        state
            .with_db(move |database| {
                delete_session(database.connection(), &token_hash)?;
                Ok(())
            })
            .await?;
    }
    let secure = request_is_https(state.trust_proxy, &uri, &headers);
    Ok((
        [(header::SET_COOKIE, expired_cookie(secure))],
        Json(json!({ "ok": true })),
    ))
}

async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    principal: Principal,
    JsonBody(request): JsonBody<ChangePassword>,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "password changes are only available in invite auth mode",
        ));
    }
    validate_password(&request.new_password)?;
    let user_id = principal.user_id.clone();
    let credential = state
        .with_db(move |database| Ok(credential_by_user_id(database.connection(), &user_id)?))
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    if !verify_password(request.current_password, credential.password_hash).await {
        return Err(ApiError::unauthorized());
    }
    let new_hash = hash_password(request.new_password).await?;
    let user_id = principal.user_id;
    // The caller's own session survives the change; every other device is
    // signed out because it may hold a session opened with the old password.
    let current_session = cookie_from_headers(&headers).map(|token| hash_token(&token));
    state
        .with_db(move |database| {
            let transaction = database.transaction()?;
            update_password_hash(&transaction, &user_id, &new_hash)?;
            match current_session.as_deref() {
                Some(current) => {
                    delete_user_sessions_except(&transaction, &user_id, current)?;
                }
                None => {
                    delete_user_sessions(&transaction, &user_id)?;
                }
            }
            transaction.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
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
            let Some(_) = get_account(&transaction, &id)? else {
                return Err(ApiError::not_found("user"));
            };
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

async fn list_agent_tokens_route(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListAgentTokensQuery>,
    principal: Principal,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "agent tokens are only available in invite auth mode",
        ));
    }
    require_agent_token_manager(&principal)?;
    let show_all = query.all && principal.policy.can_manage_system();
    let user_id = principal.user_id.clone();
    let tokens = state
        .with_db(move |database| {
            if show_all {
                list_agent_tokens(database.connection())
            } else {
                list_user_agent_tokens(database.connection(), &user_id)
            }
        })
        .await?;
    Ok(Json(json!({ "tokens": tokens })))
}

async fn create_agent_token_route(
    State(state): State<AppState>,
    principal: Principal,
    body: axum::body::Bytes,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "agent tokens are only available in invite auth mode",
        ));
    }
    require_agent_token_manager(&principal)?;
    let parsed: CreateAgentToken = if body.is_empty() {
        CreateAgentToken::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|error| ApiError::bad_request("body", format!("invalid JSON: {error}")))?
    };
    let permissions = requested_permissions(
        parsed.permissions,
        parsed.scope,
        Some(AgentPermission::default_set()),
    )?
    .expect("create always has permissions");
    if !principal.policy.can_grant_agent_permissions(&permissions) {
        return Err(ApiError::forbidden(
            "the requested permissions exceed your live access",
        ));
    }
    let name = parsed.name;
    let user_id = principal.user_id.clone();

    let created = state
        .with_db(move |database| {
            create_agent_token_for_user(
                database.connection(),
                &user_id,
                name.as_deref(),
                permissions,
            )
        })
        .await?;
    Ok(Json(json!({
        "id": created.id,
        "user_id": created.user_id,
        "name": created.name,
        "token": created.token,
        "permissions": created.permissions,
        "scope": created.scope,
        "created_at": created.created_at,
    })))
}

async fn get_agent_token_route(
    State(state): State<AppState>,
    PathParam(id): PathParam<String>,
    principal: Principal,
) -> ApiResult<Json<AgentTokenSummary>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "agent tokens are only available in invite auth mode",
        ));
    }
    require_agent_token_manager(&principal)?;
    require_non_token_principal(&principal)?;
    let user_id = principal.user_id.clone();
    let is_owner = principal.policy.can_manage_system();
    let record = state
        .with_db(move |database| Ok(get_agent_token_by_id(database.connection(), &id)?))
        .await?
        .ok_or_else(|| ApiError::not_found("agent token"))?;
    if !is_owner && record.user_id != user_id {
        return Err(ApiError::forbidden("you do not own this agent token"));
    }
    Ok(Json(AgentTokenSummary::from(record)))
}

async fn update_agent_token_route(
    State(state): State<AppState>,
    PathParam(id): PathParam<String>,
    principal: Principal,
    JsonBody(request): JsonBody<PatchAgentToken>,
) -> ApiResult<Json<AgentTokenSummary>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "agent tokens are only available in invite auth mode",
        ));
    }
    require_agent_token_manager(&principal)?;
    require_non_token_principal(&principal)?;
    let requested = requested_permissions(request.permissions, request.scope, None)?;
    let user_id = principal.user_id.clone();
    let is_owner = principal.policy.can_manage_system();
    let policy = principal.policy.clone();
    let name = request.name;

    let updated = state
        .with_db(move |database| {
            let Some(existing) = get_agent_token_by_id(database.connection(), &id)? else {
                return Err(ApiError::not_found("agent token"));
            };
            if !is_owner && existing.user_id != user_id {
                return Err(ApiError::forbidden("you do not own this agent token"));
            }
            if let Some(permissions) = &requested
                && !policy.can_grant_agent_permissions(permissions)
            {
                return Err(ApiError::forbidden(
                    "the requested permissions exceed your live access",
                ));
            }
            update_agent_token_record(
                database.connection_mut(),
                &id,
                reinforce_core::auth::AgentTokenUpdate {
                    name: name.as_deref(),
                    permissions: requested.as_ref(),
                },
            )?
            .ok_or_else(|| ApiError::not_found("agent token"))
            .map(AgentTokenSummary::from)
        })
        .await?;
    Ok(Json(updated))
}

async fn revoke_agent_token_route(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<RevokeAgentToken>,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "agent tokens are only available in invite auth mode",
        ));
    }
    require_agent_token_manager(&principal)?;
    let owner_filter = (!principal.policy.can_manage_system()).then(|| principal.user_id.clone());
    if let Some(id) = request.id {
        let revoked = state
            .with_db(move |database| {
                revoke_agent_token_by_id_for_user(database.connection(), &id, owner_filter.as_ref())
            })
            .await?;
        return Ok(Json(json!({ "ok": true, "revoked": revoked })));
    }
    let Some(token) = request.token else {
        return Err(ApiError::bad_request(
            "id",
            "either id or token must be provided",
        ));
    };
    let revoked = state
        .with_db(move |database| {
            revoke_agent_token_for_user(database.connection(), &token, owner_filter.as_ref())
        })
        .await?;
    Ok(Json(json!({ "ok": true, "revoked": revoked })))
}

async fn revoke_agent_token_by_id_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(id): PathParam<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if state.auth_mode != AuthMode::Invite {
        return Err(ApiError::forbidden(
            "agent tokens are only available in invite auth mode",
        ));
    }
    require_agent_token_manager(&principal)?;
    let owner_filter = (!principal.policy.can_manage_system()).then(|| principal.user_id.clone());
    let revoked = state
        .with_db(move |database| {
            revoke_agent_token_by_id_for_user(database.connection(), &id, owner_filter.as_ref())
        })
        .await?;
    Ok(Json(json!({ "ok": true, "revoked": revoked })))
}

fn require_system_admin(principal: &Principal) -> ApiResult<()> {
    if principal.policy.can_manage_system() {
        Ok(())
    } else {
        Err(ApiError::forbidden("owner access is required"))
    }
}

fn require_agent_token_manager(principal: &Principal) -> ApiResult<()> {
    if principal.policy.can_manage_own_agent_tokens() {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "an interactive session is required to manage agent tokens",
        ))
    }
}

fn require_non_token_principal(principal: &Principal) -> ApiResult<()> {
    if principal.policy.token_restriction.is_some() {
        return Err(ApiError::forbidden(
            "agent tokens cannot manage agent tokens",
        ));
    }
    Ok(())
}

fn validate_password(password: &str) -> ApiResult<()> {
    if password.len() < 8 || password.len() > 256 {
        return Err(ApiError::bad_request(
            "password",
            "must be between 8 and 256 bytes",
        ));
    }
    Ok(())
}

fn validate_credentials(username: &str, password: &str) -> ApiResult<()> {
    if !(3..=64).contains(&username.len())
        || !username.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
    {
        return Err(ApiError::bad_request(
            "username",
            "must be 3-64 characters of letters, digits, '_' or '-'",
        ));
    }
    validate_password(password)
}

fn cookie_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|entry| {
            let (key, value) = entry.trim().split_once('=')?;
            (key == SESSION_COOKIE).then(|| value.trim().to_owned())
        })
}

/// Key for the per-account login window. The username is client-controlled, so
/// it is bounded before it becomes a limiter key.
fn login_account_key(username: &str) -> String {
    let bounded: String = username.trim().chars().take(128).collect();
    format!("account:{bounded}")
}

fn forwarded_proto(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|value| !value.is_empty())
}

/// Client address forwarded by the proxy.
///
/// The rightmost hop is the one our own proxy appended, so it is the only hop
/// the proxy itself vouches for: an attacker can prepend arbitrary entries to
/// `X-Forwarded-For`, and reading the leftmost one would hand them a fresh
/// rate-limit bucket per request.
fn forwarded_for(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next_back())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Source address for login rate limiting: the first forwarded hop only when
/// the proxy is trusted, otherwise the TCP peer address.
fn client_address(trust_proxy: bool, headers: &HeaderMap, peer: PeerAddr) -> String {
    if trust_proxy && let Some(forwarded) = forwarded_for(headers) {
        return forwarded;
    }
    peer.0
        .map(|address| address.ip().to_string())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Whether the browser reached the server over HTTPS, either directly (the
/// request URI carries the scheme) or through a trusted proxy that forwarded
/// `X-Forwarded-Proto: https`. Plain HTTP stays insecure so local development
/// keeps working.
fn request_is_https(trust_proxy: bool, uri: &Uri, headers: &HeaderMap) -> bool {
    if uri.scheme_str() == Some("https") {
        return true;
    }
    trust_proxy && forwarded_proto(headers).as_deref() == Some("https")
}

fn too_many_requests(retry_after: Duration) -> Response {
    let seconds = retry_after.as_secs().max(1).to_string();
    let mut response = ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_requests",
        "too many login attempts; try again later",
    )
    .into_response();
    if let Ok(value) = HeaderValue::from_str(&seconds) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}
