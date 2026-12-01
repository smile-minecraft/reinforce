//! Standard MCP OAuth 2.1 endpoints.
//!
//! Every remote MCP client authorizes the same way: it reads the RFC 9728
//! protected-resource metadata a `/mcp` 401 points at, follows the RFC 8414
//! authorization-server metadata, optionally registers itself through RFC 7591
//! DCR, and then walks the normal authorization-code + PKCE flow. A static
//! client the owner pre-registered uses exactly the same endpoints, so there is
//! one consent path and one token path to audit.
//!
//! The browser half only decides *whether* to approve: the consent page reads
//! `/api/oauth/authorize/context` and posts a decision back to
//! `POST /oauth/authorize`. That POST, and every `/api/oauth/*` route, needs the
//! session cookie and passes the strict same-origin check in `guard`, while the
//! token-facing endpoints stay reachable from other origins because they are
//! authenticated by client credentials and PKCE rather than by cookies.
//!
//! An access token is not a second permission system: it resolves to an
//! `oauth_grants` row whose permission set and optional subject cap are fed into
//! the same `AccessPolicy` an agent token uses.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use base64::Engine;
use reinforce_core::Timestamp;
use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::{AgentPermission, validate_permissions};
use reinforce_core::oauth_store::{
    self, ACCESS_TOKEN_KIND, NewOAuthClient, NewOAuthGrant, NewOAuthToken, OAuthAuthCode,
    OAuthClient, OAuthGrant, REFRESH_TOKEN_KIND,
};
use reinforce_core::{SubjectGroupId, subject_groups_store};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::auth::{OptionalPrincipal, Principal, hash_token, random_token};
use crate::config::AuthMode;
use crate::error::{ApiError, ApiResult, JsonBody, PathParam, QueryParams};
use crate::routes::auth::validate_subject_group_grant;
use crate::state::AppState;

/// Path of the MCP endpoint every token is bound to.
pub const MCP_PATH: &str = "/mcp";
const RESOURCE_METADATA_PATH: &str = "/.well-known/oauth-protected-resource";

const AUTH_CODE_TTL_SECONDS: i64 = 60;
const ACCESS_TOKEN_TTL_SECONDS: i64 = 3_600;
const REFRESH_TOKEN_TTL_SECONDS: i64 = 30 * 24 * 3_600;

const GRANT_TYPE_AUTHORIZATION_CODE: &str = "authorization_code";
const GRANT_TYPE_REFRESH_TOKEN: &str = "refresh_token";

const DEFAULT_CLIENT_NAME: &str = "Dynamic MCP client";
const MAX_CLIENT_NAME_CHARS: usize = 80;
const MAX_REDIRECT_URIS: usize = 10;

/// The `WWW-Authenticate` challenge a `/mcp` 401 carries so a client can
/// discover the metadata document without out-of-band configuration.
pub fn unauthorized_challenge(base_url: &str) -> String {
    format!("Bearer resource_metadata=\"{base_url}{RESOURCE_METADATA_PATH}\"")
}

/// The 401 every unauthenticated `/mcp` request returns: the project's usual
/// unauthorized body plus the discovery challenge.
pub fn unauthorized_response(state: &AppState, headers: &HeaderMap) -> Response {
    let mut response = ApiError::unauthorized().into_response();
    if let Ok(value) = HeaderValue::from_str(&unauthorized_challenge(&state.base_url(headers))) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route(RESOURCE_METADATA_PATH, get(protected_resource_metadata))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_server_metadata),
        )
        .route("/oauth/register", post(register))
        .route(
            "/oauth/authorize",
            get(authorize_start).post(authorize_decide),
        )
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
}

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/oauth/meta", get(meta))
        .route("/oauth/authorize/context", get(authorize_context))
        .route("/oauth/grants", get(list_grants_route))
        .route("/oauth/grants/{id}", delete(revoke_grant_route))
        .route(
            "/oauth/clients",
            get(list_clients_route).post(create_client_route),
        )
        .route("/oauth/clients/{client_id}", delete(delete_client_route))
}

/// Response shape for the OAuth protocol endpoints.
///
/// They are consumed by MCP clients rather than the SPA, so they use the
/// RFC 6749 error object instead of the project's
/// `{ "error": { "code", "message" } }` envelope.
#[derive(Debug)]
struct OAuthError {
    status: StatusCode,
    error: &'static str,
    description: String,
}

impl OAuthError {
    fn new(status: StatusCode, error: &'static str, description: impl Into<String>) -> Self {
        Self {
            status,
            error,
            description: description.into(),
        }
    }

    fn invalid_request(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", description)
    }

    fn invalid_client(description: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "invalid_client", description)
    }

    fn invalid_grant(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_grant", description)
    }

    fn invalid_scope(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_scope", description)
    }

    fn invalid_target(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_target", description)
    }

    fn registration_disabled() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "invalid_request",
            "dynamic client registration is disabled",
        )
    }

    fn too_many_requests() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "temporarily_unavailable",
            "too many registration attempts; retry later",
        )
    }
}

impl From<ApiError> for OAuthError {
    fn from(value: ApiError) -> Self {
        if value.status == StatusCode::BAD_REQUEST {
            Self::invalid_request(value.message)
        } else {
            tracing::error!(error = %value.message, "oauth endpoint failed");
            Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "the authorization server failed to process the request",
            )
        }
    }
}

impl From<reinforce_core::Error> for OAuthError {
    fn from(value: reinforce_core::Error) -> Self {
        Self::from(ApiError::from(value))
    }
}

impl From<rusqlite::Error> for OAuthError {
    fn from(value: rusqlite::Error) -> Self {
        Self::from(ApiError::from(value))
    }
}

impl IntoResponse for OAuthError {
    fn into_response(self) -> Response {
        let body = json!({
            "error": self.error,
            "error_description": self.description,
        });
        (
            self.status,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
                (header::PRAGMA, "no-cache"),
            ],
            Json(body),
        )
            .into_response()
    }
}

/// Parses a token-request body that may be JSON or form encoded.
fn parse_payload<T: DeserializeOwned>(body: &Bytes, headers: &HeaderMap) -> Result<T, OAuthError> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("application/json") {
        serde_json::from_slice(body).map_err(|error| {
            OAuthError::invalid_request(format!("body is not valid JSON: {error}"))
        })
    } else if content_type.starts_with("application/x-www-form-urlencoded") {
        serde_urlencoded::from_bytes(body).map_err(|error| {
            OAuthError::invalid_request(format!("body is not a valid form: {error}"))
        })
    } else {
        Err(OAuthError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "invalid_request",
            "request body must be application/json or application/x-www-form-urlencoded",
        ))
    }
}

/// Percent-encodes everything outside the RFC 3986 unreserved set, which is
/// what a value echoed into a redirect query or `return_to` needs.
fn urlencode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        let character = char::from(*byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~') {
            encoded.push(character);
        } else {
            use std::fmt::Write;
            write!(&mut encoded, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    encoded
}

fn redirect(location: String) -> Response {
    let value = HeaderValue::from_str(&location).unwrap_or_else(|_| HeaderValue::from_static("/"));
    (StatusCode::FOUND, [(header::LOCATION, value)]).into_response()
}

/// Appends the given parameters, plus `state` when there is one, to a redirect
/// URI that has already been matched against the client's registrations.
fn redirect_with(redirect_uri: &str, pairs: &[(&str, &str)], state: Option<&str>) -> String {
    let separator = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut target = format!("{redirect_uri}{separator}");
    let mut append = |name: &str, value: &str| {
        if !target.ends_with(['?', '&']) {
            target.push('&');
        }
        target.push_str(name);
        target.push('=');
        target.push_str(&urlencode(value));
    };
    for (name, value) in pairs {
        append(name, value);
    }
    if let Some(state) = state {
        append("state", state);
    }
    target
}

fn permission_names(permissions: &BTreeSet<AgentPermission>) -> Vec<&'static str> {
    AgentPermission::ALL
        .iter()
        .filter(|permission| permissions.contains(permission))
        .map(|permission| permission.as_str())
        .collect()
}

fn all_permission_names() -> Vec<&'static str> {
    AgentPermission::ALL
        .iter()
        .map(|permission| permission.as_str())
        .collect()
}

/// Permissions this interaction may hand to a client right now. `read` and
/// `study` are always available; writing follows the caller's live role and
/// `review` stays owner-only, exactly as for an agent token.
fn allowed_permissions(policy: &AccessPolicy) -> BTreeSet<AgentPermission> {
    AgentPermission::ALL
        .into_iter()
        .filter(|permission| {
            let mut candidate = BTreeSet::from([AgentPermission::Read, *permission]);
            if *permission == AgentPermission::Publish {
                candidate.insert(AgentPermission::Propose);
            }
            policy.can_grant_agent_permissions(&candidate)
        })
        .collect()
}

/// Parses a space-delimited `scope` value into permissions.
fn parse_scopes(raw: Option<&str>) -> Result<BTreeSet<AgentPermission>, OAuthError> {
    let Some(raw) = raw else {
        return Ok(BTreeSet::new());
    };
    raw.split_whitespace()
        .map(|name| {
            name.parse::<AgentPermission>()
                .map_err(|_| OAuthError::invalid_scope(format!("unknown scope {name}")))
        })
        .collect()
}

/// The scopes a consent screen starts with: read, propose, upload and study,
/// trimmed to what the caller may actually grant.
fn default_permissions(allowed: &BTreeSet<AgentPermission>) -> BTreeSet<AgentPermission> {
    AgentPermission::default_set()
        .intersection(allowed)
        .copied()
        .collect()
}

fn code_challenge_characters_valid(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~')
        })
}

fn pkce_s256_matches(code_verifier: &str, code_challenge: &str) -> bool {
    let digest = Sha256::digest(code_verifier.as_bytes());
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    encoded == code_challenge
}

/// Scheme and authority of an absolute URL, lowercased, with no path.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
}

/// Whether a value carries an absolute `http`/`https` scheme.
fn has_http_scheme(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, rest)| {
        !rest.is_empty() && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
    })
}

fn path_of(url: &str) -> &str {
    let Some((_, rest)) = url.split_once("://") else {
        return "";
    };
    match rest.find('/') {
        Some(index) => &rest[index..],
        None => "/",
    }
}

/// Whether a redirect URI is one this server is willing to register: HTTPS
/// anywhere, or plain HTTP only towards the local machine, which is what a
/// desktop or CLI client needs.
fn redirect_uri_is_acceptable(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed.contains('#')
        || trimmed.contains(char::is_whitespace)
        || trimmed.chars().any(|character| character.is_control())
    {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() {
        return false;
    }
    let host = crate::guard::hostname(authority).to_ascii_lowercase();
    match scheme.to_ascii_lowercase().as_str() {
        "https" => !host.is_empty(),
        "http" => host == "localhost" || host == "127.0.0.1",
        _ => false,
    }
}

fn client_address(headers: &HeaderMap) -> String {
    for name in ["x-forwarded-for", "x-real-ip"] {
        if let Some(value) = headers.get(name).and_then(|value| value.to_str().ok())
            && let Some(first) = value
                .split(',')
                .next()
                .map(str::trim)
                .filter(|first| !first.is_empty())
        {
            return first.to_owned();
        }
    }
    "unknown".to_owned()
}

fn sanitized_client_name(name: Option<&str>) -> String {
    let Some(name) = name else {
        return DEFAULT_CLIENT_NAME.to_owned();
    };
    let cleaned: String = name
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_CLIENT_NAME_CHARS)
        .collect();
    if cleaned.is_empty() {
        DEFAULT_CLIENT_NAME.to_owned()
    } else {
        cleaned
    }
}

fn unix_seconds(instant: Timestamp) -> i64 {
    instant.as_datetime().unix_timestamp()
}

fn present_or_null<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<SubjectGroupId>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<SubjectGroupId>::deserialize(deserializer).map(Some)
}

fn require_interactive_session(principal: &Principal) -> ApiResult<()> {
    if principal.policy.token_restriction.is_some() {
        return Err(ApiError::forbidden(
            "an MCP token cannot manage or approve OAuth grants",
        ));
    }
    Ok(())
}

fn require_token_manager(principal: &Principal) -> ApiResult<()> {
    require_interactive_session(principal)?;
    if principal.policy.can_manage_own_agent_tokens() {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "contributor or owner access is required to inspect OAuth clients",
        ))
    }
}

fn require_owner(principal: &Principal) -> ApiResult<()> {
    require_interactive_session(principal)?;
    if principal.policy.can_manage_system() {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "owner access is required to manage OAuth clients",
        ))
    }
}

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    code_challenge: Option<String>,
    #[serde(default)]
    code_challenge_method: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

/// Everything a consent request needs after validation, shared by the redirect,
/// the context payload and the decision POST.
struct ConsentRequest {
    client: OAuthClient,
    redirect_uri: String,
    code_challenge: String,
    resource: String,
    state: Option<String>,
}

fn validated_consent(
    base_url: &str,
    query: &AuthorizeQuery,
    client: OAuthClient,
) -> Result<ConsentRequest, OAuthError> {
    if !client.accepts_redirect_uri(&query.redirect_uri) {
        return Err(OAuthError::invalid_request(
            "redirect_uri is not registered for this client",
        ));
    }
    if query.response_type != "code" {
        return Err(OAuthError::invalid_request("response_type must be code"));
    }
    if query.code_challenge_method.as_deref() != Some("S256") {
        return Err(OAuthError::invalid_request(
            "code_challenge_method must be S256",
        ));
    }
    let Some(code_challenge) = query.code_challenge.as_deref() else {
        return Err(OAuthError::invalid_request("code_challenge is required"));
    };
    if !code_challenge_characters_valid(code_challenge) {
        return Err(OAuthError::invalid_request(
            "code_challenge must be 43-128 unreserved characters",
        ));
    }
    let resource = effective_resource(base_url, query.resource.as_deref())?;
    Ok(ConsentRequest {
        client,
        redirect_uri: query.redirect_uri.clone(),
        code_challenge: code_challenge.to_owned(),
        resource,
        state: query.state.clone(),
    })
}

/// Resolves the audience a token is requested for. Only this server's MCP
/// endpoint is a valid audience, so a token minted here can never be presented
/// as belonging to another resource.
fn effective_resource(base_url: &str, requested: Option<&str>) -> Result<String, OAuthError> {
    let candidate = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{base_url}{MCP_PATH}"));
    let trimmed = candidate.trim_end_matches('/');
    if !has_http_scheme(trimmed) {
        return Err(OAuthError::invalid_target(
            "resource must be an absolute http:// or https:// URL",
        ));
    }
    if path_of(trimmed) != MCP_PATH {
        return Err(OAuthError::invalid_target(format!(
            "resource must point at {MCP_PATH}"
        )));
    }
    if origin_of(trimmed) != origin_of(base_url) {
        return Err(OAuthError::invalid_target(
            "resource is not this authorization server",
        ));
    }
    Ok(trimmed.to_owned())
}

async fn load_client(state: &AppState, client_id: String) -> ApiResult<Option<OAuthClient>> {
    state
        .with_db(move |database| {
            Ok(oauth_store::get_oauth_client(
                database.connection(),
                &client_id,
            )?)
        })
        .await
}

async fn protected_resource_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Json<Value> {
    let base = state.base_url(&headers);
    Json(json!({
        "resource": format!("{base}{MCP_PATH}"),
        "authorization_servers": [base],
        "bearer_methods_supported": ["header"],
        "scopes_supported": all_permission_names(),
        "resource_name": "Reinforce MCP",
    }))
}

async fn authorization_server_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Json<Value> {
    let base = state.base_url(&headers);
    let mut body = json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "revocation_endpoint": format!("{base}/oauth/revoke"),
        "scopes_supported": all_permission_names(),
        "response_types_supported": ["code"],
        "grant_types_supported": [GRANT_TYPE_AUTHORIZATION_CODE, GRANT_TYPE_REFRESH_TOKEN],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": [
            "none",
            "client_secret_post",
            "client_secret_basic"
        ],
    });
    if state.oauth_dcr
        && let Some(fields) = body.as_object_mut()
    {
        fields.insert(
            "registration_endpoint".to_owned(),
            json!(format!("{base}/oauth/register")),
        );
    }
    Json(body)
}

#[derive(Debug, Deserialize)]
struct RegistrationRequest {
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Option<Vec<String>>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
    #[serde(default)]
    grant_types: Option<Vec<String>>,
    #[serde(default)]
    response_types: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct RegistrationResponse {
    client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret_expires_at: Option<i64>,
    client_id_issued_at: i64,
    client_name: String,
    redirect_uris: Vec<String>,
    grant_types: Vec<String>,
    response_types: Vec<String>,
    token_endpoint_auth_method: String,
    scope: String,
}

async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, OAuthError> {
    if !state.oauth_dcr {
        return Err(OAuthError::registration_disabled());
    }
    if !state.oauth_register_limit.check(&client_address(&headers)) {
        return Err(OAuthError::too_many_requests());
    }
    let RegistrationRequest {
        client_name,
        redirect_uris,
        token_endpoint_auth_method,
        grant_types,
        response_types,
    } = parse_payload(&body, &headers)?;

    let redirect_uris = redirect_uris.unwrap_or_default();
    if redirect_uris.is_empty() || redirect_uris.len() > MAX_REDIRECT_URIS {
        return Err(OAuthError::new(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            format!("redirect_uris must hold 1 to {MAX_REDIRECT_URIS} entries"),
        ));
    }
    if let Some(invalid) = redirect_uris
        .iter()
        .find(|uri| !redirect_uri_is_acceptable(uri))
    {
        return Err(OAuthError::new(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            format!("redirect_uri {invalid} must be https or loopback http"),
        ));
    }
    let unsupported = grant_types
        .iter()
        .flatten()
        .find(|grant| {
            !matches!(
                grant.as_str(),
                GRANT_TYPE_AUTHORIZATION_CODE | GRANT_TYPE_REFRESH_TOKEN
            )
        })
        .or_else(|| {
            response_types
                .iter()
                .flatten()
                .find(|response| response.as_str() != "code")
        });
    if let Some(unsupported) = unsupported {
        return Err(OAuthError::new(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            format!("{unsupported} is not supported by this server"),
        ));
    }

    let auth_method = token_endpoint_auth_method.unwrap_or_else(|| "none".to_owned());
    let is_confidential = match auth_method.as_str() {
        "none" => false,
        "client_secret_post" | "client_secret_basic" => true,
        other => {
            return Err(OAuthError::new(
                StatusCode::BAD_REQUEST,
                "invalid_client_metadata",
                format!("token_endpoint_auth_method {other} is not supported"),
            ));
        }
    };

    let client_id = format!("rc_{}", random_token(16));
    let client_secret = is_confidential.then(|| random_token(32));
    let secret_hash = client_secret.as_deref().map(hash_token);
    let name = sanitized_client_name(client_name.as_deref());
    let created_at = Timestamp::now();
    let stored_id = client_id.clone();
    let stored_name = name.clone();
    let stored_uris = redirect_uris;
    let created = state
        .with_db(move |database| {
            Ok(oauth_store::insert_oauth_client(
                database.connection(),
                &NewOAuthClient {
                    client_id: &stored_id,
                    secret_hash: secret_hash.as_deref(),
                    name: &stored_name,
                    redirect_uris: &stored_uris,
                    is_dynamic: true,
                    is_confidential,
                    created_by: None,
                    created_at,
                },
            )?)
        })
        .await?;

    let body = RegistrationResponse {
        client_id: created.client_id,
        client_secret_expires_at: client_secret.as_ref().map(|_| 0),
        client_secret,
        client_id_issued_at: unix_seconds(created.created_at),
        client_name: created.name,
        redirect_uris: created.redirect_uris,
        grant_types: vec![
            GRANT_TYPE_AUTHORIZATION_CODE.to_owned(),
            GRANT_TYPE_REFRESH_TOKEN.to_owned(),
        ],
        response_types: vec!["code".to_owned()],
        token_endpoint_auth_method: auth_method,
        scope: permission_names(&AgentPermission::default_set()).join(" "),
    };
    Ok((
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(body),
    )
        .into_response())
}

async fn authorize_start(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<AuthorizeQuery>,
    headers: HeaderMap,
    uri: Uri,
    OptionalPrincipal(principal): OptionalPrincipal,
) -> Response {
    let base = state.base_url(&headers);
    let client = match load_client(&state, query.client_id.clone()).await {
        Ok(Some(client)) => client,
        Ok(None) => {
            return OAuthError::invalid_request("unknown client_id").into_response();
        }
        Err(error) => return error.into_response(),
    };
    if !client.accepts_redirect_uri(&query.redirect_uri) {
        return OAuthError::invalid_request("redirect_uri is not registered for this client")
            .into_response();
    }
    if let Err(error) = validated_consent(&base, &query, client) {
        return redirect(redirect_with(
            &query.redirect_uri,
            &[
                ("error", error.error),
                ("error_description", error.description.as_str()),
            ],
            query.state.as_deref(),
        ));
    }

    if principal.is_none() && state.auth_mode == AuthMode::Invite {
        let return_to = uri
            .path_and_query()
            .map(|value| value.as_str().to_owned())
            .unwrap_or_else(|| "/oauth/authorize".to_owned());
        return redirect(format!("/login?return_to={}", urlencode(&return_to)));
    }

    match uri.query().filter(|query| !query.is_empty()) {
        Some(query_string) => redirect(format!("/oauth/consent?{query_string}")),
        None => redirect("/oauth/consent".to_owned()),
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Approve,
    Deny,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeDecision {
    decision: Decision,
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    state: Option<String>,
    code_challenge: String,
    #[serde(default)]
    code_challenge_method: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    #[serde(default)]
    permissions: Option<Vec<AgentPermission>>,
    #[serde(default, deserialize_with = "present_or_null")]
    subject_group_id: Option<Option<SubjectGroupId>>,
}

async fn authorize_context(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<AuthorizeQuery>,
    headers: HeaderMap,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    require_interactive_session(&principal)?;
    let base = state.base_url(&headers);
    let client = load_client(&state, query.client_id.clone())
        .await?
        .ok_or_else(|| ApiError::not_found("oauth client"))?;
    let consent = validated_consent(&base, &query, client)
        .map_err(|error| ApiError::bad_request("request", error.description))?;

    let allowed = allowed_permissions(&principal.policy);
    let requested = parse_scopes(query.scope.as_deref())
        .map_err(|error| ApiError::bad_request("scope", error.description))?;
    let requested: BTreeSet<AgentPermission> = if requested.is_empty() {
        default_permissions(&allowed)
    } else {
        requested.intersection(&allowed).copied().collect()
    };

    let policy = principal.policy.clone();
    let subject_groups = state
        .with_db(move |database| {
            let groups = subject_groups_store::list_subject_groups(database.connection())?;
            Ok(groups
                .iter()
                .filter(|group| policy.can_view_subject_group(group, &groups))
                .map(|group| json!({ "id": group.id, "name": group.name }))
                .collect::<Vec<_>>())
        })
        .await?;

    Ok(Json(json!({
        "client": {
            "client_id": consent.client.client_id,
            "name": consent.client.name,
            "is_dynamic": consent.client.is_dynamic,
            "redirect_uri": consent.redirect_uri,
            "redirect_origin": origin_of(&consent.redirect_uri).unwrap_or_default(),
        },
        "requested_scopes": permission_names(&requested),
        "allowed_scopes": permission_names(&allowed),
        "default_scopes": permission_names(&default_permissions(&allowed)),
        "subject_groups": subject_groups,
        "resource": consent.resource,
        "state": consent.state,
        "code_challenge": consent.code_challenge,
    })))
}

async fn authorize_decide(
    State(state): State<AppState>,
    headers: HeaderMap,
    principal: Principal,
    JsonBody(request): JsonBody<AuthorizeDecision>,
) -> ApiResult<Json<Value>> {
    require_interactive_session(&principal)?;
    let base = state.base_url(&headers);
    let client = load_client(&state, request.client_id.clone())
        .await?
        .ok_or_else(|| ApiError::not_found("oauth client"))?;
    let query = AuthorizeQuery {
        response_type: "code".to_owned(),
        client_id: request.client_id.clone(),
        redirect_uri: request.redirect_uri.clone(),
        state: request.state.clone(),
        code_challenge: Some(request.code_challenge.clone()),
        code_challenge_method: request.code_challenge_method.clone(),
        resource: request.resource.clone(),
        scope: None,
    };
    let consent = validated_consent(&base, &query, client)
        .map_err(|error| ApiError::bad_request("request", error.description))?;

    if request.decision == Decision::Deny {
        let location = redirect_with(
            &consent.redirect_uri,
            &[
                ("error", "access_denied"),
                ("error_description", "the user denied the request"),
            ],
            consent.state.as_deref(),
        );
        return Ok(Json(json!({ "redirect_to": location })));
    }

    let allowed = allowed_permissions(&principal.policy);
    let permissions: BTreeSet<AgentPermission> = match request.permissions {
        Some(permissions) => permissions.into_iter().collect(),
        None => default_permissions(&allowed),
    };
    validate_permissions(&permissions).map_err(ApiError::from)?;
    if !permissions.is_subset(&allowed) {
        return Err(ApiError::forbidden(
            "the requested permissions exceed your live access",
        ));
    }

    let subject_group_id = request.subject_group_id.flatten();
    let user_id = principal.user_id.clone();
    let policy = principal.policy.clone();
    let client_id = consent.client.client_id.clone();
    let redirect_uri = consent.redirect_uri.clone();
    let code_challenge = consent.code_challenge.clone();
    let resource = consent.resource.clone();
    let state_param = consent.state.clone();
    let now = Timestamp::now();
    let code = random_token(32);
    let code_hash = hash_token(&code);

    state
        .with_db(move |database| {
            if let Some(group_id) = &subject_group_id {
                validate_subject_group_grant(
                    database.connection(),
                    group_id,
                    &policy,
                    &permissions,
                )?;
            }
            oauth_store::insert_oauth_auth_code(
                database.connection(),
                &OAuthAuthCode {
                    code_hash,
                    user_id,
                    client_id,
                    redirect_uri,
                    permissions,
                    subject_group_id,
                    resource: Some(resource),
                    code_challenge,
                    created_at: now,
                    expires_at: now.plus_days(AUTH_CODE_TTL_SECONDS as f64 / 86_400.0),
                },
            )?;
            Ok(())
        })
        .await?;

    let location = redirect_with(
        &consent.redirect_uri,
        &[("code", code.as_str())],
        state_param.as_deref(),
    );
    Ok(Json(json!({ "redirect_to": location })))
}

#[derive(Debug, Default, Deserialize)]
struct TokenRequest {
    #[serde(default)]
    grant_type: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    code_verifier: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
}

/// Client credentials from the `Authorization: Basic` header, which
/// confidential clients may prefer over the body.
fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())?;
    let (scheme, encoded) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (client_id, client_secret) = decoded.split_once(':')?;
    Some((client_id.to_owned(), client_secret.to_owned()))
}

fn authenticate_client(
    connection: &rusqlite::Connection,
    request: &TokenRequest,
    headers: &HeaderMap,
) -> Result<OAuthClient, OAuthError> {
    let (client_id, client_secret) = match basic_credentials(headers) {
        Some((client_id, secret)) => (client_id, Some(secret)),
        None => (
            request.client_id.clone().unwrap_or_default(),
            request.client_secret.clone(),
        ),
    };
    if client_id.is_empty() {
        return Err(OAuthError::invalid_client("client_id is required"));
    }
    let client = oauth_store::get_oauth_client(connection, &client_id)?
        .ok_or_else(|| OAuthError::invalid_client("unknown client"))?;
    if client.is_confidential {
        let Some(secret) = client_secret else {
            return Err(OAuthError::invalid_client("client_secret is required"));
        };
        let stored = oauth_store::oauth_client_secret_hash(connection, &client_id)?;
        if stored.as_deref() != Some(hash_token(&secret).as_str()) {
            return Err(OAuthError::invalid_client("client authentication failed"));
        }
    }
    Ok(client)
}

struct IssuedTokens {
    access_token: String,
    refresh_token: String,
    scope: String,
}

fn issue_tokens(
    connection: &rusqlite::Connection,
    grant: &OAuthGrant,
    now: Timestamp,
) -> Result<IssuedTokens, OAuthError> {
    let access_token = random_token(32);
    let refresh_token = random_token(32);
    let scope = permission_names(&grant.permissions).join(" ");
    for (token_hash, kind, lifetime) in [
        (
            hash_token(&access_token),
            ACCESS_TOKEN_KIND,
            ACCESS_TOKEN_TTL_SECONDS,
        ),
        (
            hash_token(&refresh_token),
            REFRESH_TOKEN_KIND,
            REFRESH_TOKEN_TTL_SECONDS,
        ),
    ] {
        oauth_store::insert_oauth_token(
            connection,
            &NewOAuthToken {
                token_hash: &token_hash,
                grant_id: &grant.id,
                kind,
                scope: &scope,
                created_at: now,
                expires_at: now.plus_days(lifetime as f64 / 86_400.0),
            },
        )?;
    }
    Ok(IssuedTokens {
        access_token,
        refresh_token,
        scope,
    })
}

/// Issues only an access token, leaving an existing refresh token in place.
/// Confidential clients keep one long-lived refresh token across exchanges, so
/// concurrent or retried refreshes cannot invalidate the shared credential.
fn issue_access_token(
    connection: &rusqlite::Connection,
    grant: &OAuthGrant,
    refresh_token: &str,
    now: Timestamp,
) -> Result<IssuedTokens, OAuthError> {
    let access_token = random_token(32);
    let scope = permission_names(&grant.permissions).join(" ");
    oauth_store::insert_oauth_token(
        connection,
        &NewOAuthToken {
            token_hash: &hash_token(&access_token),
            grant_id: &grant.id,
            kind: ACCESS_TOKEN_KIND,
            scope: &scope,
            created_at: now,
            expires_at: now.plus_days(ACCESS_TOKEN_TTL_SECONDS as f64 / 86_400.0),
        },
    )?;
    Ok(IssuedTokens {
        access_token,
        refresh_token: refresh_token.to_owned(),
        scope,
    })
}

fn token_response(tokens: &IssuedTokens) -> Response {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::PRAGMA, "no-cache"),
        ],
        Json(json!({
            "access_token": tokens.access_token,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_TTL_SECONDS,
            "refresh_token": tokens.refresh_token,
            "scope": tokens.scope,
        })),
    )
        .into_response()
}

async fn token(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, OAuthError> {
    let request: TokenRequest = parse_payload(&body, &headers)?;
    let outcome: Result<IssuedTokens, OAuthError> = state
        .with_db(move |database| {
            Ok(issue_from_request(
                database.connection(),
                &request,
                &headers,
            ))
        })
        .await?;
    Ok(token_response(&outcome?))
}

/// Authenticates the client and applies the requested grant type. Errors stay
/// in the OAuth shape so the wire format is the RFC 6749 object.
fn issue_from_request(
    connection: &rusqlite::Connection,
    request: &TokenRequest,
    headers: &HeaderMap,
) -> Result<IssuedTokens, OAuthError> {
    // Token issuance is the one request every client makes regularly, so it is
    // the natural place to drop abandoned authorization codes and long-expired
    // tokens instead of letting those tables grow for the life of the store.
    oauth_store::purge_expired_oauth_auth_codes(connection, Timestamp::now())?;
    oauth_store::purge_expired_oauth_tokens(connection, Timestamp::now())?;
    let client = authenticate_client(connection, request, headers)?;
    let now = Timestamp::now();
    match request.grant_type.as_deref() {
        Some(GRANT_TYPE_AUTHORIZATION_CODE) => {
            exchange_authorization_code(connection, request, &client, now)
        }
        Some(GRANT_TYPE_REFRESH_TOKEN) => exchange_refresh_token(connection, request, &client, now),
        Some(other) => Err(OAuthError::new(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            format!("{other} is not supported"),
        )),
        None => Err(OAuthError::invalid_request("grant_type is required")),
    }
}

fn exchange_authorization_code(
    connection: &rusqlite::Connection,
    request: &TokenRequest,
    client: &OAuthClient,
    now: Timestamp,
) -> Result<IssuedTokens, OAuthError> {
    let code = request
        .code
        .as_deref()
        .ok_or_else(|| OAuthError::invalid_request("code is required"))?;
    let consumed = oauth_store::consume_oauth_auth_code(connection, &hash_token(code), now)?
        .ok_or_else(|| OAuthError::invalid_grant("code is invalid, expired or already used"))?;
    if consumed.client_id != client.client_id {
        return Err(OAuthError::invalid_grant(
            "code was issued to another client",
        ));
    }
    let redirect_uri = request
        .redirect_uri
        .as_deref()
        .ok_or_else(|| OAuthError::invalid_request("redirect_uri is required"))?;
    if redirect_uri != consumed.redirect_uri {
        return Err(OAuthError::invalid_grant(
            "redirect_uri does not match the authorization request",
        ));
    }
    let verifier = request
        .code_verifier
        .as_deref()
        .ok_or_else(|| OAuthError::invalid_request("code_verifier is required"))?;
    if !code_challenge_characters_valid(verifier)
        || !pkce_s256_matches(verifier, &consumed.code_challenge)
    {
        return Err(OAuthError::invalid_grant("PKCE verification failed"));
    }
    let transaction = connection.unchecked_transaction()?;
    let grant = oauth_store::insert_oauth_grant(
        &transaction,
        &NewOAuthGrant {
            id: &uuid::Uuid::now_v7().to_string(),
            client_id: &consumed.client_id,
            user_id: &consumed.user_id,
            permissions: &consumed.permissions,
            subject_group_id: consumed.subject_group_id.as_ref(),
            resource: consumed.resource.as_deref(),
            created_at: now,
        },
    )?;
    let issued = issue_tokens(&transaction, &grant, now)?;
    transaction.commit()?;
    Ok(issued)
}

fn exchange_refresh_token(
    connection: &rusqlite::Connection,
    request: &TokenRequest,
    client: &OAuthClient,
    now: Timestamp,
) -> Result<IssuedTokens, OAuthError> {
    let presented = request
        .refresh_token
        .as_deref()
        .ok_or_else(|| OAuthError::invalid_request("refresh_token is required"))?;
    let token_hash = hash_token(presented);
    let stored = oauth_store::get_oauth_token(connection, &token_hash)?
        .ok_or_else(|| OAuthError::invalid_grant("refresh token is not valid"))?;
    if stored.kind != REFRESH_TOKEN_KIND {
        return Err(OAuthError::invalid_grant("refresh token is not valid"));
    }
    let grant = oauth_store::get_oauth_grant(connection, &stored.grant_id)?
        .ok_or_else(|| OAuthError::invalid_grant("grant no longer exists"))?;
    if grant.client_id != client.client_id {
        return Err(OAuthError::invalid_client(
            "refresh token was issued to another client",
        ));
    }
    if !grant.is_active() {
        return Err(OAuthError::invalid_grant("grant has been revoked"));
    }
    // A rotated or revoked token is a replay or a stolen credential: public
    // clients withdraw the whole grant (RFC 6749 reuse detection). Confidential
    // clients keep one persistent refresh token, so that state is an ordinary
    // invalid grant and must never revoke the connection.
    if stored.rotated_at.is_some() || stored.revoked_at.is_some() {
        if !client.is_confidential {
            oauth_store::revoke_oauth_grant(connection, &grant.id, now)?;
            tracing::warn!(
                grant = %grant.id,
                "refresh token replay detected; grant revoked"
            );
        }
        return Err(OAuthError::invalid_grant("refresh token has been used"));
    }
    if stored.expires_at <= now {
        return Err(OAuthError::invalid_grant("refresh token has expired"));
    }
    if client.is_confidential {
        let transaction = connection.unchecked_transaction()?;
        if !oauth_store::extend_oauth_refresh_token(
            &transaction,
            &token_hash,
            now.plus_days(REFRESH_TOKEN_TTL_SECONDS as f64 / 86_400.0),
        )? {
            return Err(OAuthError::invalid_grant("refresh token has been used"));
        }
        let issued = issue_access_token(&transaction, &grant, presented, now)?;
        transaction.commit()?;
        return Ok(issued);
    }
    let rotated: Option<IssuedTokens> = {
        let transaction = connection.unchecked_transaction()?;
        if oauth_store::rotate_oauth_refresh_token(&transaction, &token_hash, now)?.is_none() {
            // Dropping the transaction rolls the rotation attempt back.
            None
        } else {
            let issued = issue_tokens(&transaction, &grant, now)?;
            transaction.commit()?;
            Some(issued)
        }
    };
    match rotated {
        Some(issued) => Ok(issued),
        None => {
            oauth_store::revoke_oauth_grant(connection, &grant.id, now)?;
            Err(OAuthError::invalid_grant("refresh token has been used"))
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RevokeRequest {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
}

async fn revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, OAuthError> {
    let request: RevokeRequest = parse_payload(&body, &headers)?;
    let outcome: Result<(), OAuthError> = state
        .with_db(move |database| {
            Ok(revoke_from_request(
                database.connection(),
                &request,
                &headers,
            ))
        })
        .await?;
    outcome?;
    Ok((StatusCode::OK, Json(json!({}))).into_response())
}

fn revoke_from_request(
    connection: &rusqlite::Connection,
    request: &RevokeRequest,
    headers: &HeaderMap,
) -> Result<(), OAuthError> {
    let credentials = TokenRequest {
        client_id: request.client_id.clone(),
        client_secret: request.client_secret.clone(),
        ..TokenRequest::default()
    };
    let client = authenticate_client(connection, &credentials, headers)?;
    let Some(token) = request.token.as_deref().filter(|token| !token.is_empty()) else {
        return Ok(());
    };
    let Some(stored) = oauth_store::get_oauth_token(connection, &hash_token(token))? else {
        return Ok(());
    };
    let Some(grant) = oauth_store::get_oauth_grant(connection, &stored.grant_id)? else {
        return Ok(());
    };
    // Revoking is only allowed for tokens this client was granted; an unknown or
    // foreign token is answered with the same empty success RFC 7009 prescribes,
    // so a probe cannot discover live tokens.
    if grant.client_id == client.client_id {
        oauth_store::revoke_oauth_grant(connection, &grant.id, Timestamp::now())?;
    }
    Ok(())
}

async fn meta(State(state): State<AppState>, headers: HeaderMap) -> Json<Value> {
    let base = state.base_url(&headers);
    Json(json!({
        "dcr_enabled": state.oauth_dcr,
        "mcp_url": format!("{base}{MCP_PATH}"),
    }))
}

#[derive(Debug, Serialize)]
struct GrantSummary {
    id: String,
    client_id: String,
    client_name: String,
    is_dynamic: bool,
    permissions: Vec<String>,
    subject_group_id: Option<SubjectGroupId>,
    created_at: Timestamp,
    last_used_at: Option<Timestamp>,
    revoked_at: Option<Timestamp>,
}

fn summarize_grants(
    grants: Vec<OAuthGrant>,
    clients: &BTreeMap<String, OAuthClient>,
) -> Vec<GrantSummary> {
    grants
        .into_iter()
        .map(|grant| {
            let client = clients.get(&grant.client_id);
            GrantSummary {
                id: grant.id,
                client_name: client
                    .map(|client| client.name.clone())
                    .unwrap_or_else(|| grant.client_id.clone()),
                is_dynamic: client.is_some_and(|client| client.is_dynamic),
                permissions: permission_names(&grant.permissions)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                subject_group_id: grant.subject_group_id,
                created_at: grant.created_at,
                last_used_at: grant.last_used_at,
                revoked_at: grant.revoked_at,
                client_id: grant.client_id,
            }
        })
        .collect()
}

async fn list_grants_route(
    State(state): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    require_interactive_session(&principal)?;
    let user_id = principal.user_id.clone();
    let show_all = principal.policy.can_manage_system();
    let (grants, clients) = state
        .with_db(move |database| {
            let grants = if show_all {
                oauth_store::list_all_oauth_grants(database.connection())?
            } else {
                oauth_store::list_oauth_grants_for_user(database.connection(), &user_id)?
            };
            let clients = oauth_store::list_oauth_clients(database.connection())?
                .into_iter()
                .map(|client| (client.client_id.clone(), client))
                .collect::<BTreeMap<_, _>>();
            Ok((grants, clients))
        })
        .await?;
    let grants = summarize_grants(grants, &clients);
    Ok(Json(json!({ "grants": grants })))
}

async fn revoke_grant_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(id): PathParam<String>,
) -> ApiResult<Json<Value>> {
    require_interactive_session(&principal)?;
    let user_id = principal.user_id.clone();
    let is_owner = principal.policy.can_manage_system();
    state
        .with_db(move |database| {
            let Some(grant) = oauth_store::get_oauth_grant(database.connection(), &id)? else {
                return Err(ApiError::not_found("oauth grant"));
            };
            if !is_owner && grant.user_id != user_id {
                return Err(ApiError::forbidden("you do not own this grant"));
            }
            oauth_store::revoke_oauth_grant(database.connection(), &id, Timestamp::now())?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Serialize)]
struct ClientSummary {
    client_id: String,
    name: String,
    redirect_uris: Vec<String>,
    is_dynamic: bool,
    is_confidential: bool,
    created_at: Timestamp,
}

async fn list_clients_route(
    State(state): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    require_token_manager(&principal)?;
    let clients = state
        .with_db(move |database| Ok(oauth_store::list_oauth_clients(database.connection())?))
        .await?;
    let clients: Vec<ClientSummary> = clients
        .into_iter()
        .map(|client| ClientSummary {
            client_id: client.client_id,
            name: client.name,
            redirect_uris: client.redirect_uris,
            is_dynamic: client.is_dynamic,
            is_confidential: client.is_confidential,
            created_at: client.created_at,
        })
        .collect();
    Ok(Json(json!({ "clients": clients })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateClient {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    redirect_uris: Option<Vec<String>>,
    #[serde(default)]
    is_confidential: Option<bool>,
}

async fn create_client_route(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<CreateClient>,
) -> ApiResult<Json<Value>> {
    require_owner(&principal)?;
    let redirect_uris = request.redirect_uris.unwrap_or_default();
    if redirect_uris.is_empty() || redirect_uris.len() > MAX_REDIRECT_URIS {
        return Err(ApiError::bad_request(
            "redirect_uris",
            format!("must hold 1 to {MAX_REDIRECT_URIS} entries"),
        ));
    }
    if let Some(invalid) = redirect_uris
        .iter()
        .find(|uri| !redirect_uri_is_acceptable(uri))
    {
        return Err(ApiError::bad_request(
            "redirect_uris",
            format!("{invalid} must be https or loopback http"),
        ));
    }
    let is_confidential = request.is_confidential.unwrap_or(true);
    let client_id = format!("rc_{}", random_token(16));
    let client_secret = is_confidential.then(|| random_token(32));
    let secret_hash = client_secret.as_deref().map(hash_token);
    let name = sanitized_client_name(request.name.as_deref());
    let created_at = Timestamp::now();
    let user_id = principal.user_id.clone();
    let stored_id = client_id.clone();
    let stored_name = name.clone();
    let stored_uris = redirect_uris;
    let created = state
        .with_db(move |database| {
            Ok(oauth_store::insert_oauth_client(
                database.connection(),
                &NewOAuthClient {
                    client_id: &stored_id,
                    secret_hash: secret_hash.as_deref(),
                    name: &stored_name,
                    redirect_uris: &stored_uris,
                    is_dynamic: false,
                    is_confidential,
                    created_by: Some(&user_id),
                    created_at,
                },
            )?)
        })
        .await?;
    Ok(Json(json!({
        "client_id": created.client_id,
        "client_secret": client_secret,
        "name": created.name,
        "redirect_uris": created.redirect_uris,
        "is_confidential": created.is_confidential,
        "created_at": created.created_at,
    })))
}

async fn delete_client_route(
    State(state): State<AppState>,
    principal: Principal,
    PathParam(client_id): PathParam<String>,
) -> ApiResult<Json<Value>> {
    require_owner(&principal)?;
    state
        .with_db(move |database| {
            oauth_store::delete_oauth_client(database.connection(), &client_id)?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_uris_follow_the_registration_policy() {
        for accepted in [
            "https://example.org/callback",
            "https://example.org",
            "http://localhost:6274/oauth/callback",
            "http://127.0.0.1:1455/callback",
        ] {
            assert!(redirect_uri_is_acceptable(accepted), "{accepted}");
        }
        for rejected in [
            "",
            "example.org/callback",
            "http://example.org/callback",
            "http://localhost.attacker.example/callback",
            "ftp://example.org/callback",
            "https://example.org/callback#fragment",
            "https://example.org/call back",
            "https://",
        ] {
            assert!(!redirect_uri_is_acceptable(rejected), "{rejected}");
        }
    }

    #[test]
    fn resource_must_name_this_servers_mcp_endpoint() {
        let base = "https://reinforce.example.org";
        assert_eq!(
            effective_resource(base, None).expect("default resource"),
            "https://reinforce.example.org/mcp"
        );
        assert_eq!(
            effective_resource(base, Some("https://reinforce.example.org/mcp/")).expect("match"),
            "https://reinforce.example.org/mcp"
        );
        assert_eq!(
            effective_resource(base, Some("HTTPS://Reinforce.Example.Org/mcp")).expect("case"),
            "HTTPS://Reinforce.Example.Org/mcp"
        );
        for rejected in [
            "https://attacker.example/mcp",
            "https://reinforce.example.org/other",
            "https://reinforce.example.org",
            "reinforce.example.org/mcp",
        ] {
            let error = effective_resource(base, Some(rejected)).expect_err("rejected");
            assert_eq!(error.error, "invalid_target", "{rejected}");
        }
    }

    #[test]
    fn pkce_s256_matches_the_rfc_7636_vector() {
        // RFC 7636 appendix B: verifier and its S256 challenge.
        assert!(pkce_s256_matches(
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        ));
        assert!(!pkce_s256_matches(
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXy",
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        ));
    }

    #[test]
    fn challenge_values_stay_within_the_pkce_alphabet() {
        assert!(code_challenge_characters_valid(
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        ));
        assert!(!code_challenge_characters_valid("too-short"));
        assert!(!code_challenge_characters_valid(&"a".repeat(129)));
        assert!(!code_challenge_characters_valid(&format!(
            "{}+",
            "a".repeat(42)
        )));
    }

    #[test]
    fn redirects_percent_encode_state_and_codes() {
        assert_eq!(
            redirect_with("https://example.org/cb", &[("code", "abc")], Some("a b&c")),
            "https://example.org/cb?code=abc&state=a%20b%26c"
        );
        // An existing query string keeps its own separator.
        assert_eq!(
            redirect_with(
                "https://example.org/cb?next=1",
                &[("error", "denied")],
                None
            ),
            "https://example.org/cb?next=1&error=denied"
        );
        assert_eq!(
            urlencode("/oauth/authorize?a=1"),
            "%2Foauth%2Fauthorize%3Fa%3D1"
        );
    }

    #[test]
    fn client_names_are_trimmed_and_bounded() {
        assert_eq!(sanitized_client_name(None), DEFAULT_CLIENT_NAME);
        assert_eq!(sanitized_client_name(Some("   ")), DEFAULT_CLIENT_NAME);
        assert_eq!(sanitized_client_name(Some("  Claude  ")), "Claude");
        assert_eq!(
            sanitized_client_name(Some(&"n".repeat(200)))
                .chars()
                .count(),
            MAX_CLIENT_NAME_CHARS
        );
    }

    #[test]
    fn origins_ignore_paths_and_case() {
        assert_eq!(
            origin_of("https://Example.ORG:8443/callback?x=1"),
            Some("https://example.org:8443".to_owned())
        );
        assert_eq!(origin_of("not a url"), None);
        assert_eq!(path_of("https://example.org/mcp"), "/mcp");
        assert_eq!(path_of("https://example.org"), "/");
    }
}
