use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{
    HeaderMap,
    header::{AUTHORIZATION, COOKIE},
};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use reinforce_core::access::{AccessPolicy, Capability};
use reinforce_core::auth::{
    AgentPermission, AgentTokenRecord, AgentTokenScope, NewAgentToken, Role, SessionAuth,
    delete_agent_token_by_hash, delete_agent_token_by_id, insert_agent_token,
    list_agent_tokens_for_user as core_list_user_tokens, list_all_agent_tokens,
    resolve_agent_token_by_hash, session_by_token_hash, touch_agent_token_last_used,
    update_agent_token,
};
use reinforce_core::{AgentTokenIdentity, ContentHash, Timestamp, UserId, oauth_store};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::OnceLock;
use tokio::task::spawn_blocking;
use uuid::Uuid;

use crate::config::AuthMode;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "reinforce_session";
const SESSION_TTL_SECONDS: i64 = 7 * 24 * 60 * 60;
const DEFAULT_AGENT_TOKEN_NAME: &str = "mcp-http";

#[derive(Debug, Clone)]
pub struct Principal {
    pub user_id: UserId,
    pub role: Role,
    pub mode: AuthMode,
    pub policy: AccessPolicy,
}

impl Principal {
    /// True only for an interactive administrator session.
    pub fn is_admin_session(&self) -> bool {
        self.policy.is_admin_session()
    }
}

/// Contract name of one site-wide capability. The names mirror
/// [`Capability`] one to one and are what `GET /auth/session` reports, so a
/// client reads the same table the server enforces.
pub fn capability_name(capability: Capability) -> &'static str {
    match capability {
        Capability::ReadPublic => "read_public",
        Capability::ReadOwn => "read_own",
        Capability::WriteOwn => "write_own",
        Capability::Publish => "publish",
        Capability::Withdraw => "withdraw",
        Capability::EditPublicOwn => "edit_public_own",
        Capability::EditPublicAny => "edit_public_any",
        Capability::Review => "review",
        Capability::Verify => "verify",
        Capability::Comment => "comment",
        Capability::ResolveCommentAny => "resolve_comment_any",
        Capability::DeletePublic => "delete_public",
        Capability::RevertRevision => "revert_revision",
        Capability::Admin => "admin",
        Capability::Upload => "upload",
        Capability::Study => "study",
    }
}

/// Every capability the caller effectively holds: the live role's set
/// intersected with the token ceiling, straight from `AccessPolicy::caps`.
/// Sorted by the capability enum so the list is stable across requests.
pub fn effective_capabilities(policy: &AccessPolicy) -> Vec<&'static str> {
    policy.caps().iter().copied().map(capability_name).collect()
}

#[derive(Debug, Clone)]
pub struct OptionalPrincipal(pub Option<Principal>);

/// Marker inserted only by the explicit HTTP bearer-token allowlist. The
/// regular [`Principal`] extractor reads it; routes without the middleware
/// keep their cookie-only behavior.
#[derive(Debug, Clone)]
pub struct TokenPrincipal(pub Principal, pub reinforce_core::AgentTokenIdentity);

#[derive(Debug, Clone)]
pub struct MaybeTokenPrincipal(pub Option<TokenPrincipal>);

impl FromRequestParts<AppState> for MaybeTokenPrincipal {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(parts.extensions.get::<TokenPrincipal>().cloned()))
    }
}

/// Peer address of the TCP connection.
///
/// `serve` installs connect info, but a `Router` driven directly (unit and
/// integration tests) has no socket, so the address stays optional instead of
/// failing the request.
#[derive(Debug, Clone, Copy)]
pub struct PeerAddr(pub Option<SocketAddr>);

impl FromRequestParts<AppState> for PeerAddr {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(address)| *address),
        ))
    }
}

impl FromRequestParts<AppState> for OptionalPrincipal {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(Principal::from_request_parts(parts, state).await.ok()))
    }
}

impl FromRequestParts<AppState> for Principal {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token_principal) = parts.extensions.get::<TokenPrincipal>() {
            return Ok(token_principal.0.clone());
        }
        if state.auth_mode == AuthMode::Single {
            let policy = AccessPolicy::owner(state.owner_id.clone());
            return Ok(Self {
                user_id: state.owner_id.clone(),
                role: Role::Admin,
                mode: state.auth_mode,
                policy,
            });
        }
        let token = cookie_value(parts, SESSION_COOKIE).ok_or_else(ApiError::unauthorized)?;
        let token_hash = hash_token(&token);
        let resolved: Option<(SessionAuth, AccessPolicy)> = state
            .with_db(move |database| {
                let Some(session) =
                    session_by_token_hash(database.connection(), &token_hash, Timestamp::now())?
                else {
                    return Ok(None);
                };
                let Some(policy) =
                    AccessPolicy::resolve(database.connection(), &session.user_id, None)?
                else {
                    return Ok(None);
                };
                Ok(Some((session, policy)))
            })
            .await?;
        let (session, policy) = resolved.ok_or_else(ApiError::unauthorized)?;
        Ok(Self {
            user_id: session.user_id,
            role: session.role,
            mode: state.auth_mode,
            policy,
        })
    }
}

fn bearer_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(AUTHORIZATION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| {
            let (scheme, token) = value.split_once(' ')?;
            if scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty() {
                Some(token.trim().to_owned())
            } else {
                None
            }
        })
}

/// Single gate for every `Authorization: Bearer` request. A path that is not
/// listed in [`bearer_requirement`] is refused outright, so adding a route can
/// never widen token access by accident, and an allowlisted route still needs
/// the matching token capability.
pub async fn agent_token_gate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    // Single mode has no tokens: the loopback caller is already the owner, and
    // a leftover header from an invite-mode client config must not lock it out.
    if state.auth_mode != AuthMode::Invite {
        return next.run(request).await;
    }
    let Some(token) = bearer_from_headers(request.headers()) else {
        return next.run(request).await;
    };
    let resolved = state
        .with_db(move |database| resolve_bearer_policy(database.connection(), &token))
        .await;
    match resolved {
        Ok(Some((identity, policy))) => {
            let Some(required) = bearer_requirement(request.method(), request.uri().path()) else {
                // A token is not a session: outside the allowlist it grants
                // nothing, and the route's own extractor decides (device sync
                // rejects any Authorization header, everything else needs a
                // cookie).
                return next.run(request).await;
            };
            if !required
                .iter()
                .any(|permission| policy.has_agent_permission(*permission))
            {
                let names: Vec<&str> = required.iter().map(|value| value.as_str()).collect();
                return ApiError::forbidden(format!(
                    "agent token lacks the {} permission",
                    names.join(" or ")
                ))
                .into_response();
            }
            request.extensions_mut().insert(TokenPrincipal(
                Principal {
                    user_id: policy.user_id.clone(),
                    role: policy.base_role,
                    mode: state.auth_mode,
                    policy,
                },
                identity,
            ));
            next.run(request).await
        }
        Ok(None) => {
            // A rejected bearer token on `/mcp` still deserves the discovery
            // challenge, so the client can start the OAuth flow instead of
            // guessing where the metadata lives.
            if request.uri().path() == crate::routes::oauth::MCP_PATH {
                return crate::routes::oauth::unauthorized_response(&state, request.headers());
            }
            ApiError::unauthorized().into_response()
        }
        Err(error) => error.into_response(),
    }
}

/// Capabilities that accept a bearer token, keyed by method and path. Anything
/// missing here is cookie-only.
fn bearer_requirement(
    method: &axum::http::Method,
    path: &str,
) -> Option<&'static [AgentPermission]> {
    const READ: &[AgentPermission] = &[AgentPermission::Read];
    const WRITE: &[AgentPermission] = &[AgentPermission::Write];
    const UPLOAD: &[AgentPermission] = &[AgentPermission::Upload];
    // A contributing token follows its own proposals even without the plain
    // read capability on the content endpoints.
    const READ_OR_WRITE: &[AgentPermission] = &[AgentPermission::Read, AgentPermission::Write];

    if path == "/mcp" {
        return Some(READ);
    }
    if method == axum::http::Method::POST {
        return match path {
            "/api/resources/upload" => Some(UPLOAD),
            "/api/resources/upload-tickets" => Some(UPLOAD),
            "/api/proposals" => Some(WRITE),
            _ => None,
        };
    }
    if method == axum::http::Method::PUT && path_matches(path, "/api/resources/upload-tickets/{}") {
        return Some(UPLOAD);
    }
    if method != axum::http::Method::GET {
        return None;
    }
    let reads = [
        "/api/notes",
        "/api/notes/{}",
        "/api/notes/{}/edges",
        "/api/knowledge_cards",
        "/api/knowledge_cards/{}",
        "/api/knowledge_cards/{}/questions",
        "/api/questions",
        "/api/questions/{}",
        "/api/exam_sets",
        "/api/exam_sets/{}",
        "/api/question_groups",
        "/api/question_groups/{}",
        "/api/subject_groups",
        "/api/search",
        "/api/graph/{}/{}/neighbors",
        "/api/resources/{}",
        "/api/resources/{}/blob",
        "/api/anchors/{}",
    ];
    if reads.iter().any(|pattern| path_matches(path, pattern)) {
        return Some(READ);
    }
    let proposals = ["/api/proposals", "/api/proposals/{}"];
    if proposals.iter().any(|pattern| path_matches(path, pattern)) {
        return Some(READ_OR_WRITE);
    }
    None
}

fn path_matches(path: &str, pattern: &str) -> bool {
    let actual: Vec<&str> = path.trim_matches('/').split('/').collect();
    let expected: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    actual.len() == expected.len()
        && expected
            .iter()
            .zip(actual)
            .all(|(rule, value)| *rule == "{}" || *rule == value)
}

pub fn hash_token(value: &str) -> String {
    ContentHash::from_bytes(value.as_bytes())
        .as_str()
        .to_owned()
}

pub fn random_token(byte_count: usize) -> String {
    let mut text = String::with_capacity(byte_count * 2);
    for _ in 0..byte_count {
        let byte: u8 = rand::random();
        use std::fmt::Write;
        write!(&mut text, "{byte:02x}").expect("writing to a String cannot fail");
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentTokenSummary {
    pub id: String,
    pub user_id: UserId,
    pub name: String,
    pub permissions: BTreeSet<AgentPermission>,
    /// Derived legacy value kept so existing clients keep working.
    pub scope: AgentTokenScope,
    pub created_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<Timestamp>,
}

impl From<AgentTokenRecord> for AgentTokenSummary {
    fn from(record: AgentTokenRecord) -> Self {
        let scope = record.scope();
        Self {
            id: record.id,
            user_id: record.user_id,
            name: record.name,
            permissions: record.permissions,
            scope,
            created_at: record.created_at,
            last_used_at: record.last_used_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreatedAgentToken {
    pub id: String,
    pub user_id: UserId,
    pub name: String,
    pub token: String,
    pub permissions: BTreeSet<AgentPermission>,
    pub scope: AgentTokenScope,
    pub created_at: Timestamp,
}

fn validate_agent_token_name(name: Option<&str>) -> ApiResult<String> {
    let Some(raw) = name else {
        return Ok(DEFAULT_AGENT_TOKEN_NAME.to_owned());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_AGENT_TOKEN_NAME.to_owned());
    }
    if trimmed.len() > 64
        || !trimmed.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | ' ')
        })
    {
        return Err(ApiError::bad_request(
            "name",
            "must be 1-64 characters of ASCII letters, digits, spaces, '.', '_' or '-'",
        ));
    }
    Ok(trimmed.to_owned())
}

fn default_admin_user_id(connection: &Connection) -> ApiResult<UserId> {
    let owner: Option<UserId> = connection
        .query_row(
            "SELECT user_id FROM credentials WHERE role = 'admin' AND disabled_at IS NULL ORDER BY created_at LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?
        .or(connection
            .query_row(
                "SELECT id FROM users ORDER BY created_at LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?);
    owner.ok_or_else(|| ApiError::internal("no owner user exists in database"))
}

/// Creates a user-bound MCP agent token with an explicit permission set.
/// Only the SHA-256 hash is stored.
pub fn create_agent_token_for_user(
    connection: &Connection,
    user_id: &UserId,
    name: Option<&str>,
    permissions: BTreeSet<AgentPermission>,
) -> ApiResult<CreatedAgentToken> {
    let name = validate_agent_token_name(name)?;
    let token = random_token(32);
    let id = Uuid::now_v7().to_string();
    let created_at = Timestamp::now();
    let token_hash = hash_token(&token);
    let record = insert_agent_token(
        connection,
        &NewAgentToken {
            id: &id,
            user_id,
            name: &name,
            token_hash: &token_hash,
            permissions,
            created_at,
        },
    )?;
    let scope = record.scope();
    Ok(CreatedAgentToken {
        id: record.id,
        user_id: record.user_id,
        name: record.name,
        token,
        permissions: record.permissions,
        scope,
        created_at: record.created_at,
    })
}

/// Creates a named owner API token for remote MCP clients. Only its hash is stored.
pub fn create_named_agent_token(
    connection: &Connection,
    name: Option<&str>,
) -> ApiResult<CreatedAgentToken> {
    let owner_id = default_admin_user_id(connection)?;
    create_agent_token_for_user(connection, &owner_id, name, AgentPermission::default_set())
}

/// Creates an owner API token for remote MCP clients. Only its hash is stored.
pub fn create_agent_token(connection: &Connection) -> ApiResult<String> {
    Ok(create_named_agent_token(connection, None)?.token)
}

/// Lists all configured agent tokens without exposing plaintext secrets or hashes.
pub fn list_agent_tokens(connection: &Connection) -> ApiResult<Vec<AgentTokenSummary>> {
    Ok(list_all_agent_tokens(connection)?
        .into_iter()
        .map(AgentTokenSummary::from)
        .collect())
}

/// Lists agent tokens owned by a specific user.
pub fn list_user_agent_tokens(
    connection: &Connection,
    user_id: &UserId,
) -> ApiResult<Vec<AgentTokenSummary>> {
    Ok(core_list_user_tokens(connection, user_id)?
        .into_iter()
        .map(AgentTokenSummary::from)
        .collect())
}

/// Removes a token by its plaintext value. A missing or unknown token is a
/// no-op so revocation is safe to retry.
pub fn revoke_agent_token(connection: &Connection, token: &str) -> ApiResult<()> {
    let hash = hash_token(token);
    delete_agent_token_by_hash(connection, &hash, None)?;
    Ok(())
}

pub fn revoke_agent_token_for_user(
    connection: &Connection,
    token: &str,
    user_id: Option<&UserId>,
) -> ApiResult<bool> {
    let hash = hash_token(token);
    Ok(delete_agent_token_by_hash(connection, &hash, user_id)?)
}

/// Removes a token by its stored identifier. Returns whether a matching token
/// was removed.
pub fn revoke_agent_token_by_id(connection: &Connection, id: &str) -> ApiResult<bool> {
    Ok(delete_agent_token_by_id(connection, id, None)?)
}

pub fn revoke_agent_token_by_id_for_user(
    connection: &Connection,
    id: &str,
    user_id: Option<&UserId>,
) -> ApiResult<bool> {
    Ok(delete_agent_token_by_id(connection, id, user_id)?)
}

pub fn resolve_agent_token(
    connection: &Connection,
    token: &str,
) -> ApiResult<Option<AgentTokenSummary>> {
    let hash = hash_token(token);
    let Some(record) = resolve_agent_token_by_hash(connection, &hash)? else {
        return Ok(None);
    };
    let _ = touch_agent_token_last_used(connection, &record.id, Timestamp::now());
    Ok(Some(AgentTokenSummary::from(record)))
}

pub fn resolve_agent_policy(
    connection: &Connection,
    token: &str,
) -> ApiResult<Option<(AgentTokenSummary, AccessPolicy)>> {
    let hash = hash_token(token);
    let Some(record) = resolve_agent_token_by_hash(connection, &hash)? else {
        return Ok(None);
    };
    let Some(policy) = AccessPolicy::resolve(
        connection,
        &record.user_id,
        Some(record.permissions.clone()),
    )?
    else {
        return Ok(None);
    };
    let policy = policy.with_token_id(&record.id);
    let _ = touch_agent_token_last_used(connection, &record.id, Timestamp::now());
    Ok(Some((AgentTokenSummary::from(record), policy)))
}

/// Resolves either credential an MCP client may present: a named agent token or
/// an OAuth access token.
///
/// Both end up as an [`AccessPolicy`] built from the owning account's live role
/// intersected with the credential's own permission set, and both report the
/// identity later recorded as proposal provenance. Keeping one resolver means a
/// route cannot accept one credential kind and silently skip the other.
pub fn resolve_bearer_policy(
    connection: &Connection,
    token: &str,
) -> ApiResult<Option<(AgentTokenIdentity, AccessPolicy)>> {
    if let Some((summary, policy)) = resolve_agent_policy(connection, token)? {
        return Ok(Some((agent_token_identity(&summary), policy)));
    }
    let Some(resolved) =
        oauth_store::resolve_oauth_access_token(connection, &hash_token(token), Timestamp::now())?
    else {
        return Ok(None);
    };
    let grant = &resolved.grant;
    let Some(policy) =
        AccessPolicy::resolve(connection, &grant.user_id, Some(grant.permissions.clone()))?
    else {
        return Ok(None);
    };
    let policy = policy.with_token_id(&grant.id);
    Ok(Some((
        AgentTokenIdentity {
            token_id: grant.id.clone(),
            name: resolved.client_name,
        },
        policy,
    )))
}

pub fn agent_token_identity(summary: &AgentTokenSummary) -> reinforce_core::AgentTokenIdentity {
    reinforce_core::AgentTokenIdentity {
        token_id: summary.id.clone(),
        name: summary.name.clone(),
    }
}

pub fn update_agent_token_record(
    connection: &mut rusqlite::Connection,
    id: &str,
    update: reinforce_core::auth::AgentTokenUpdate<'_>,
) -> ApiResult<Option<AgentTokenRecord>> {
    Ok(update_agent_token(connection, id, update)?)
}

pub fn verify_agent_token(connection: &Connection, token: &str) -> ApiResult<bool> {
    Ok(resolve_agent_token(connection, token)?.is_some())
}

fn hash_password_sync(password: &str) -> ApiResult<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|error| ApiError::internal(format!("cannot hash password: {error}")))
}

pub async fn hash_password(password: String) -> ApiResult<String> {
    spawn_blocking(move || hash_password_sync(&password))
        .await
        .map_err(|error| ApiError::internal(format!("password hashing task failed: {error}")))?
}

fn verify_password_sync(password: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub async fn verify_password(password: String, stored: String) -> bool {
    spawn_blocking(move || verify_password_sync(&password, &stored))
        .await
        .unwrap_or(false)
}

/// Hash checked when a login names an account that does not exist.
///
/// The unknown-account path must cost the same Argon2 work as the
/// wrong-password path, otherwise response time reveals which usernames are
/// registered. It is hashed lazily with the same parameters as real
/// credentials so the two verifications stay comparable.
pub fn dummy_password_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        hash_password_sync("reinforce-dummy-password")
            .expect("hashing with the default Argon2 parameters cannot fail")
    })
}

pub fn session_cookie(token: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECONDS}{secure}"
    )
}

pub fn expired_cookie(secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
}

pub fn session_ttl(now: Timestamp) -> Timestamp {
    now.plus_days(SESSION_TTL_SECONDS as f64 / 86_400.0)
}

fn cookie_value(parts: &Parts, name: &str) -> Option<String> {
    parts
        .headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|entry| {
            let (key, value) = entry.trim().split_once('=')?;
            (key == name).then(|| value.trim().to_owned())
        })
}
