//! End-to-end coverage for the MCP OAuth 2.1 authorization server.

use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use base64::Engine;
use reinforce_core::auth::{Role, create_user, insert_credential, insert_session};
use reinforce_core::{SubjectGroupId, Timestamp, subject_groups_store};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const REDIRECT_URI: &str = "https://example.org/callback";
const BASE: &str = "http://127.0.0.1";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("reinforce-oauth-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn app_with(
    dir: &TempDir,
    auth: AuthMode,
    public_url: Option<&str>,
    dcr: bool,
) -> (Router<()>, AppState) {
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 3000,
        db: dir.0.join("reinforce.db"),
        blobs: dir.0.join("blobs"),
        fonts: dir.0.join("fonts"),
        auth,
        demo: false,
    };
    let mut state = AppState::open(&config).await.expect("open state");
    state.public_url = public_url.map(str::to_owned);
    state.oauth_dcr = dcr;
    (reinforce_server::app(state.clone()), state)
}

async fn call(
    app: &Router<()>,
    method: Method,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, String)],
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1");
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    app.clone()
        .oneshot(builder.body(body).expect("build request"))
        .await
        .expect("run request")
}

async fn form_call(
    app: &Router<()>,
    uri: &str,
    pairs: &[(&str, &str)],
    headers: &[(&str, String)],
) -> axum::response::Response {
    let body = serde_urlencoded::to_string(pairs).expect("encode form");
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, "127.0.0.1")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    app.clone()
        .oneshot(builder.body(Body::from(body)).expect("build request"))
        .await
        .expect("run request")
}

async fn read_json(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": text.into_owned() }))
}

async fn expect_json(response: axum::response::Response, expected: StatusCode) -> Value {
    let status = response.status();
    let value = read_json(response).await;
    assert_eq!(status, expected, "unexpected status with body {value}");
    value
}

fn header_value(response: &axum::response::Response, name: axum::http::HeaderName) -> String {
    response
        .headers()
        .get(&name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .expect("header text")
        .to_owned()
}

async fn session_cookie(state: &AppState, name: &str, role: Role) -> String {
    let display_name = name.to_owned();
    let (user_id, now) = state
        .with_db(move |database| {
            let now = Timestamp::now();
            let user = create_user(database.connection(), &display_name, now)?;
            insert_credential(
                database.connection(),
                &user,
                &display_name,
                "pw-hash",
                role,
                now,
            )?;
            Ok((user, now))
        })
        .await
        .expect("create user");
    let token = format!("session-{name}");
    let hash = hash_token(&token);
    state
        .with_db(move |database| {
            insert_session(
                database.connection(),
                &hash,
                &user_id,
                now,
                now.plus_days(7.0),
            )?;
            Ok(())
        })
        .await
        .expect("insert session");
    format!("reinforce_session={token}")
}

fn cookie_header(cookie: &str) -> (&'static str, String) {
    ("cookie", cookie.to_owned())
}

/// A PKCE verifier plus its S256 challenge.
fn pkce() -> (String, String) {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn authorize_query(client_id: &str, challenge: &str, state: &str) -> String {
    authorize_query_for(client_id, REDIRECT_URI, challenge, state)
}

fn authorize_query_for(
    client_id: &str,
    redirect_uri: &str,
    challenge: &str,
    state: &str,
) -> String {
    serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("state", state),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("resource", &format!("{BASE}/mcp")),
        ("scope", "read study propose upload"),
    ])
    .expect("encode authorize query")
}

fn grant_code(redirect_to: &str) -> String {
    redirect_to
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("code="))
        .unwrap_or_else(|| panic!("no code in {redirect_to}"))
        .to_owned()
}

fn scope_names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("scope array")
        .iter()
        .map(|item| item.as_str().expect("scope string").to_owned())
        .collect()
}

async fn create_static_client(app: &Router<()>, cookie: &str, name: &str) -> (String, String) {
    let created = expect_json(
        call(
            app,
            Method::POST,
            "/api/oauth/clients",
            Some(json!({ "name": name, "redirect_uris": [REDIRECT_URI] })),
            &[cookie_header(cookie)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    (
        created["client_id"].as_str().expect("client id").to_owned(),
        created["client_secret"]
            .as_str()
            .expect("client secret")
            .to_owned(),
    )
}

async fn approve_for(
    app: &Router<()>,
    cookie: &str,
    client_id: &str,
    redirect_uri: &str,
    challenge: &str,
    state_pattern: &str,
    permissions: Value,
) -> String {
    let approved = expect_json(
        call(
            app,
            Method::POST,
            "/oauth/authorize",
            Some(json!({
                "decision": "approve",
                "client_id": client_id,
                "redirect_uri": redirect_uri,
                "state": state_pattern,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "resource": format!("{BASE}/mcp"),
                "permissions": permissions,
                "subject_group_id": null,
            })),
            &[cookie_header(cookie)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    approved["redirect_to"]
        .as_str()
        .expect("redirect_to")
        .to_owned()
}

async fn approve(
    app: &Router<()>,
    cookie: &str,
    client_id: &str,
    challenge: &str,
    state_pattern: &str,
    permissions: Value,
) -> String {
    let approved = expect_json(
        call(
            app,
            Method::POST,
            "/oauth/authorize",
            Some(json!({
                "decision": "approve",
                "client_id": client_id,
                "redirect_uri": REDIRECT_URI,
                "state": state_pattern,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "resource": format!("{BASE}/mcp"),
                "permissions": permissions,
                "subject_group_id": null,
            })),
            &[cookie_header(cookie)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    approved["redirect_to"]
        .as_str()
        .expect("redirect_to")
        .to_owned()
}

async fn mcp_initialize(app: &Router<()>, access_token: &str) -> StatusCode {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::HOST, "127.0.0.1")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
        .body(Body::from(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "oauth-test", "version": "0.1.0" }
                }
            })
            .to_string(),
        ))
        .expect("build mcp request");
    app.clone()
        .oneshot(request)
        .await
        .expect("run mcp request")
        .status()
}

#[tokio::test]
async fn discovery_documents_describe_the_mcp_resource() {
    let dir = TempDir::new();
    let (app, _state) = app_with(&dir, AuthMode::Invite, None, true).await;

    let metadata = expect_json(
        call(
            &app,
            Method::GET,
            "/.well-known/oauth-protected-resource",
            None,
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(metadata["resource"], format!("{BASE}/mcp"));
    assert_eq!(metadata["authorization_servers"], json!([BASE]));
    assert_eq!(metadata["bearer_methods_supported"], json!(["header"]));
    assert!(scope_names(&metadata["scopes_supported"]).contains(&"read".to_owned()));

    // The path-suffixed document RFC 9728 allows must describe the same resource.
    let suffixed = expect_json(
        call(
            &app,
            Method::GET,
            "/.well-known/oauth-protected-resource/mcp",
            None,
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(suffixed["resource"], metadata["resource"]);

    let server = expect_json(
        call(
            &app,
            Method::GET,
            "/.well-known/oauth-authorization-server",
            None,
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(server["issuer"], BASE);
    assert_eq!(
        server["authorization_endpoint"],
        format!("{BASE}/oauth/authorize")
    );
    assert_eq!(server["token_endpoint"], format!("{BASE}/oauth/token"));
    assert_eq!(
        server["revocation_endpoint"],
        format!("{BASE}/oauth/revoke")
    );
    assert_eq!(
        server["registration_endpoint"],
        format!("{BASE}/oauth/register")
    );
    assert_eq!(server["response_types_supported"], json!(["code"]));
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    assert!(
        server["token_endpoint_auth_methods_supported"]
            .as_array()
            .expect("auth methods")
            .contains(&json!("client_secret_post"))
    );

    // Turning DCR off hides the registration endpoint without breaking discovery.
    let without_dcr = TempDir::new();
    let (app, _state) = app_with(&without_dcr, AuthMode::Invite, None, false).await;
    let server = expect_json(
        call(
            &app,
            Method::GET,
            "/.well-known/oauth-authorization-server",
            None,
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(server.get("registration_endpoint").is_none());

    // A configured public URL wins over request headers.
    let configured = TempDir::new();
    let (app, _state) = app_with(
        &configured,
        AuthMode::Invite,
        Some("https://reinforce.example.org"),
        true,
    )
    .await;
    let metadata = expect_json(
        call(
            &app,
            Method::GET,
            "/.well-known/oauth-protected-resource",
            None,
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(metadata["resource"], "https://reinforce.example.org/mcp");
    assert_eq!(
        metadata["authorization_servers"],
        json!(["https://reinforce.example.org"])
    );
}

#[tokio::test]
async fn unauthenticated_mcp_requests_advertise_the_resource_metadata() {
    let dir = TempDir::new();
    let (app, _state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let quick = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t" } }
    });
    let response = call(&app, Method::POST, "/mcp", Some(quick.clone()), &[]).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        header_value(&response, header::WWW_AUTHENTICATE),
        format!("Bearer resource_metadata=\"{BASE}/.well-known/oauth-protected-resource\"")
    );

    // An unknown token is unauthenticated too, so it gets the same challenge.
    let response = call(
        &app,
        Method::POST,
        "/mcp",
        Some(quick),
        &[("authorization", "Bearer not-a-real-token".to_owned())],
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        header_value(&response, header::WWW_AUTHENTICATE)
            .contains("/.well-known/oauth-protected-resource")
    );

    // The challenge follows the configured public URL, not the proxy headers.
    let configured = TempDir::new();
    let (app, _state) = app_with(
        &configured,
        AuthMode::Invite,
        Some("https://reinforce.example.org"),
        true,
    )
    .await;
    let response = call(&app, Method::POST, "/mcp", Some(json!({})), &[]).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        header_value(&response, header::WWW_AUTHENTICATE),
        "Bearer resource_metadata=\"https://reinforce.example.org/.well-known/oauth-protected-resource\""
    );
}

#[tokio::test]
async fn dynamic_registration_validates_metadata_and_can_be_switched_off() {
    let dir = TempDir::new();
    let (app, _state) = app_with(&dir, AuthMode::Invite, None, true).await;

    let public = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "client_name": "  Inspector  ",
                "redirect_uris": ["http://localhost:6274/oauth/callback"],
            })),
            &[],
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    assert!(
        public["client_id"]
            .as_str()
            .expect("client id")
            .starts_with("rc_")
    );
    assert!(public.get("client_secret").is_none());
    assert!(public.get("client_secret_expires_at").is_none());
    assert_eq!(public["client_name"], "Inspector");
    assert_eq!(public["token_endpoint_auth_method"], "none");
    assert_eq!(public["response_types"], json!(["code"]));
    assert_eq!(
        public["redirect_uris"],
        json!(["http://localhost:6274/oauth/callback"])
    );
    assert_eq!(public["scope"], "read propose upload study");

    let confidential = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "redirect_uris": [REDIRECT_URI],
                "token_endpoint_auth_method": "client_secret_post",
            })),
            &[],
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(
        confidential["client_secret"]
            .as_str()
            .expect("secret")
            .len(),
        64
    );
    assert_eq!(confidential["client_secret_expires_at"], 0);
    assert_eq!(
        confidential["token_endpoint_auth_method"],
        "client_secret_post"
    );

    let rejected = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({ "redirect_uris": ["http://example.org/callback"] })),
            &[],
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(rejected["error"], "invalid_redirect_uri");

    let rejected = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({ "redirect_uris": [] })),
            &[],
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(rejected["error"], "invalid_redirect_uri");

    let rejected = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "redirect_uris": [REDIRECT_URI],
                "grant_types": ["client_credentials"],
            })),
            &[],
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(rejected["error"], "invalid_client_metadata");

    // The switch closes the endpoint but keeps pre-registered clients usable.
    let closed = TempDir::new();
    let (app, _state) = app_with(&closed, AuthMode::Invite, None, false).await;
    let response = call(
        &app,
        Method::POST,
        "/oauth/register",
        Some(json!({ "redirect_uris": [REDIRECT_URI] })),
        &[],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        read_json(response).await["error_description"],
        "dynamic client registration is disabled"
    );
}

#[tokio::test]
async fn registration_is_rate_limited_per_caller() {
    let dir = TempDir::new();
    let (app, _state) = app_with(&dir, AuthMode::Invite, None, true).await;
    for attempt in 0..10 {
        let response = call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({ "redirect_uris": [format!("https://example.org/cb-{attempt}")] })),
            &[],
        )
        .await;
        assert_eq!(response.status(), StatusCode::CREATED, "attempt {attempt}");
    }
    let limited = call(
        &app,
        Method::POST,
        "/oauth/register",
        Some(json!({ "redirect_uris": [REDIRECT_URI] })),
        &[],
    )
    .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(read_json(limited).await["error"], "temporarily_unavailable");

    // Another caller keeps its own budget.
    let other = call(
        &app,
        Method::POST,
        "/oauth/register",
        Some(json!({ "redirect_uris": [REDIRECT_URI] })),
        &[("x-forwarded-for", "203.0.113.9, 10.0.0.1".to_owned())],
    )
    .await;
    assert_eq!(other.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn authorization_code_flow_issues_rotating_tokens() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let registered = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "client_name": "Inspector",
                "redirect_uris": ["http://localhost:6274/oauth/callback"],
            })),
            &[],
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    let client_id = registered["client_id"]
        .as_str()
        .expect("client id")
        .to_owned();
    let redirect_uri = "http://localhost:6274/oauth/callback";
    let (verifier, challenge) = pkce();
    let query = authorize_query_for(&client_id, redirect_uri, &challenge, "state-1");

    // Signed out: the browser is sent to the login page and back.
    let response = call(
        &app,
        Method::GET,
        &format!("/oauth/authorize?{query}"),
        None,
        &[],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let location = header_value(&response, header::LOCATION);
    assert!(location.starts_with("/login?return_to="), "{location}");
    assert!(location.contains("%2Foauth%2Fauthorize"), "{location}");

    // Signed in: the consent page receives the untouched query.
    let response = call(
        &app,
        Method::GET,
        &format!("/oauth/authorize?{query}"),
        None,
        &[cookie_header(&owner)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        header_value(&response, header::LOCATION),
        format!("/oauth/consent?{query}")
    );

    // An unregistered redirect URI is refused before any redirect happens.
    let unregistered = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", "https://example.org/other"),
        ("state", "state-1"),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ])
    .expect("encode unregistered query");
    let response = call(
        &app,
        Method::GET,
        &format!("/oauth/authorize?{unregistered}"),
        None,
        &[cookie_header(&owner)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let context = expect_json(
        call(
            &app,
            Method::GET,
            &format!("/api/oauth/authorize/context?{query}"),
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(context["client"]["client_id"], client_id);
    assert_eq!(context["client"]["name"], "Inspector");
    assert_eq!(context["client"]["is_dynamic"], true);
    assert_eq!(context["client"]["redirect_uri"], redirect_uri);
    assert_eq!(
        context["client"]["redirect_origin"],
        "http://localhost:6274"
    );
    assert_eq!(context["resource"], format!("{BASE}/mcp"));
    assert_eq!(context["state"], "state-1");
    assert_eq!(context["code_challenge"], challenge);
    assert_eq!(
        scope_names(&context["requested_scopes"]),
        vec!["read", "propose", "upload", "study"]
    );
    assert_eq!(
        scope_names(&context["default_scopes"]),
        vec!["read", "propose", "upload", "study"]
    );
    // The owner may hand out review; a member may not (covered below).
    assert!(scope_names(&context["allowed_scopes"]).contains(&"review".to_owned()));
    assert_eq!(context["subject_groups"], json!([]));

    // A wrong verifier consumes the code, so a stolen code cannot be replayed.
    let first_code = grant_code(
        &approve_for(
            &app,
            &owner,
            &client_id,
            redirect_uri,
            &challenge,
            "state-1",
            json!(["read", "study"]),
        )
        .await,
    );
    let wrong = form_call(
        &app,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &first_code),
            ("redirect_uri", redirect_uri),
            ("client_id", &client_id),
            ("code_verifier", &"b".repeat(43)),
        ],
        &[],
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(wrong).await["error"], "invalid_grant");

    let replay = form_call(
        &app,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &first_code),
            ("redirect_uri", redirect_uri),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
        ],
        &[],
    )
    .await;
    assert_eq!(replay.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(replay).await["error"], "invalid_grant");

    // A fresh consent issues a usable code.
    let code = grant_code(
        &approve_for(
            &app,
            &owner,
            &client_id,
            redirect_uri,
            &challenge,
            "state-2",
            json!(["read", "study"]),
        )
        .await,
    );
    let response = form_call(
        &app,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", redirect_uri),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
        ],
        &[],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_value(&response, header::CACHE_CONTROL), "no-store");
    let tokens = read_json(response).await;
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 3600);
    assert_eq!(tokens["scope"], "read study");
    let access = tokens["access_token"].as_str().expect("access").to_owned();
    let refresh = tokens["refresh_token"]
        .as_str()
        .expect("refresh")
        .to_owned();
    assert_eq!(access.len(), 64);
    assert_eq!(refresh.len(), 64);

    // The access token authorizes the MCP endpoint through the normal policy.
    assert_eq!(mcp_initialize(&app, &access).await, StatusCode::OK);

    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let grant = grants["grants"]
        .as_array()
        .expect("grants")
        .iter()
        .find(|grant| grant["client_id"] == client_id.as_str())
        .expect("grant for the client");
    assert_eq!(grant["client_name"], "Inspector");
    assert_eq!(grant["is_dynamic"], true);
    assert_eq!(grant["permissions"], json!(["read", "study"]));
    assert!(grant["created_at"].is_string());
    assert!(grant["last_used_at"].is_string());
    assert!(grant["revoked_at"].is_null());

    // Refreshing rotates the refresh token for a public client.
    let response = form_call(
        &app,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", &client_id),
        ],
        &[],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let rotated = read_json(response).await;
    let rotated_access = rotated["access_token"].as_str().expect("access").to_owned();
    let rotated_refresh = rotated["refresh_token"]
        .as_str()
        .expect("refresh")
        .to_owned();
    assert_ne!(rotated_access, access);
    assert_ne!(rotated_refresh, refresh);

    // Reusing the spent refresh token revokes the whole public-client grant.
    let reuse = form_call(
        &app,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", &client_id),
        ],
        &[],
    )
    .await;
    assert_eq!(reuse.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_json(reuse).await["error"], "invalid_grant");
    assert_eq!(
        mcp_initialize(&app, &rotated_access).await,
        StatusCode::UNAUTHORIZED
    );
    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let grant = grants["grants"]
        .as_array()
        .expect("grants")
        .iter()
        .find(|grant| grant["client_id"] == client_id.as_str())
        .expect("grant for the client");
    assert!(grant["revoked_at"].is_string());
}

#[tokio::test]
async fn confidential_clients_keep_one_persistent_refresh_token() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let (verifier, challenge) = pkce();

    // A DCR confidential client using client_secret_post.
    let post_client = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "client_name": "Gemini POST",
                "redirect_uris": [REDIRECT_URI],
                "token_endpoint_auth_method": "client_secret_post",
            })),
            &[],
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    let post_id = post_client["client_id"]
        .as_str()
        .expect("client id")
        .to_owned();
    let post_secret = post_client["client_secret"]
        .as_str()
        .expect("client secret")
        .to_owned();

    // A DCR confidential client using client_secret_basic.
    let basic_client = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "client_name": "Gemini Basic",
                "redirect_uris": [REDIRECT_URI],
                "token_endpoint_auth_method": "client_secret_basic",
            })),
            &[],
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    let basic_id = basic_client["client_id"]
        .as_str()
        .expect("client id")
        .to_owned();
    let basic_secret = basic_client["client_secret"]
        .as_str()
        .expect("client secret")
        .to_owned();

    // An owner pre-registered confidential client.
    let (static_id, static_secret) = create_static_client(&app, &owner, "Gemini CLI").await;

    for (case, client_id, secret, use_basic) in [
        ("post", post_id.as_str(), post_secret.as_str(), false),
        ("basic", basic_id.as_str(), basic_secret.as_str(), true),
        ("static", static_id.as_str(), static_secret.as_str(), false),
    ] {
        let code = grant_code(
            &approve(
                &app,
                &owner,
                client_id,
                &challenge,
                &format!("state-{case}"),
                json!(["read", "study"]),
            )
            .await,
        );
        let mut auth_pairs: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", client_id),
            ("code_verifier", &verifier),
        ];
        if !use_basic {
            auth_pairs.push(("client_secret", secret));
        }
        let auth_headers = if use_basic {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{client_id}:{secret}"));
            vec![(header::AUTHORIZATION.as_str(), format!("Basic {encoded}"))]
        } else {
            Vec::new()
        };
        let tokens = expect_json(
            form_call(&app, "/oauth/token", &auth_pairs, &auth_headers).await,
            StatusCode::OK,
        )
        .await;
        let original_access = tokens["access_token"].as_str().expect("access").to_owned();
        let refresh = tokens["refresh_token"]
            .as_str()
            .expect("refresh")
            .to_owned();
        assert_eq!(mcp_initialize(&app, &original_access).await, StatusCode::OK);

        let mut previous_access = original_access.clone();
        for exchange in 1..=3 {
            let mut pairs: Vec<(&str, &str)> =
                vec![("grant_type", "refresh_token"), ("refresh_token", &refresh)];
            if !use_basic {
                pairs.push(("client_id", client_id));
                pairs.push(("client_secret", secret));
            }
            let response = expect_json(
                form_call(&app, "/oauth/token", &pairs, &auth_headers).await,
                StatusCode::OK,
            )
            .await;
            assert_eq!(
                response["refresh_token"],
                refresh.as_str(),
                "case {case} exchange {exchange}"
            );
            let access = response["access_token"]
                .as_str()
                .expect("access")
                .to_owned();
            assert_ne!(access, previous_access, "case {case} exchange {exchange}");
            assert_eq!(mcp_initialize(&app, &access).await, StatusCode::OK);
            previous_access = access;
        }

        // Repeated use of the same refresh token never withdraws the grant.
        let grants = expect_json(
            call(
                &app,
                Method::GET,
                "/api/oauth/grants",
                None,
                &[cookie_header(&owner)],
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let grant = grants["grants"]
            .as_array()
            .expect("grants")
            .iter()
            .find(|grant| grant["client_id"] == client_id)
            .unwrap_or_else(|| panic!("grant for {case}"));
        assert!(grant["revoked_at"].is_null(), "case {case} grant revoked");

        // RFC 7009 revocation still ends both the refresh token and access tokens.
        let mut revoke_pairs: Vec<(&str, &str)> = vec![("token", refresh.as_str())];
        if !use_basic {
            revoke_pairs.push(("client_id", client_id));
            revoke_pairs.push(("client_secret", secret));
        }
        let response = form_call(&app, "/oauth/revoke", &revoke_pairs, &auth_headers).await;
        assert_eq!(response.status(), StatusCode::OK, "case {case} revoke");
        assert_eq!(
            mcp_initialize(&app, &previous_access).await,
            StatusCode::UNAUTHORIZED
        );
        let mut pairs: Vec<(&str, &str)> =
            vec![("grant_type", "refresh_token"), ("refresh_token", &refresh)];
        if !use_basic {
            pairs.push(("client_id", client_id));
            pairs.push(("client_secret", secret));
        }
        let rejected = form_call(&app, "/oauth/token", &pairs, &auth_headers).await;
        assert_eq!(
            rejected.status(),
            StatusCode::BAD_REQUEST,
            "case {case} revoked refresh"
        );
        assert_eq!(read_json(rejected).await["error"], "invalid_grant");
    }
}

#[tokio::test]
async fn consent_rejects_tokens_and_permission_escalation() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let member = session_cookie(&state, "member-login", Role::Member).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let (client_id, _secret) = create_static_client(&app, &owner, "ChatGPT").await;
    let (_verifier, challenge) = pkce();
    let query = authorize_query(&client_id, &challenge, "state-1");

    // A member's allowed scopes never include review or publishing.
    let context = expect_json(
        call(
            &app,
            Method::GET,
            &format!("/api/oauth/authorize/context?{query}"),
            None,
            &[cookie_header(&member)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let allowed = scope_names(&context["allowed_scopes"]);
    assert_eq!(allowed, vec!["read", "study"]);
    assert_eq!(
        scope_names(&context["requested_scopes"]),
        vec!["read", "study"]
    );
    assert_eq!(
        scope_names(&context["default_scopes"]),
        vec!["read", "study"]
    );

    // Asking for more than the caller may grant is refused.
    let response = call(
        &app,
        Method::POST,
        "/oauth/authorize",
        Some(json!({
            "decision": "approve",
            "client_id": client_id,
            "redirect_uri": REDIRECT_URI,
            "state": "state-1",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "resource": format!("{BASE}/mcp"),
            "permissions": ["read", "review"],
            "subject_group_id": null,
        })),
        &[cookie_header(&member)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // A deny decision sends the OAuth error back to the client.
    let denied = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/authorize",
            Some(json!({
                "decision": "deny",
                "client_id": client_id,
                "redirect_uri": REDIRECT_URI,
                "state": "state-1",
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "resource": format!("{BASE}/mcp"),
            })),
            &[cookie_header(&member)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let redirect_to = denied["redirect_to"].as_str().expect("redirect_to");
    assert!(redirect_to.starts_with("https://example.org/callback?error=access_denied"));
    assert!(redirect_to.ends_with("&state=state-1"));

    // PKCE is mandatory: a plain challenge method is not accepted.
    let response = call(
        &app,
        Method::POST,
        "/oauth/authorize",
        Some(json!({
            "decision": "approve",
            "client_id": client_id,
            "redirect_uri": REDIRECT_URI,
            "state": "state-1",
            "code_challenge": challenge,
            "code_challenge_method": "plain",
            "resource": format!("{BASE}/mcp"),
            "permissions": ["read"],
        })),
        &[cookie_header(&member)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // A resource that is not this MCP endpoint is a different audience.
    let response = call(
        &app,
        Method::POST,
        "/oauth/authorize",
        Some(json!({
            "decision": "approve",
            "client_id": client_id,
            "redirect_uri": REDIRECT_URI,
            "state": "state-1",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "resource": "https://attacker.example/mcp",
            "permissions": ["read"],
        })),
        &[cookie_header(&member)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // A subject-group cap outside the caller's access is refused. A plain
    // member can read every subject, so this needs an account without any
    // read access at all.
    let outsider = session_cookie(&state, "outsider-login", Role::None).await;
    let group_id = state
        .with_db(|database| {
            Ok(subject_groups_store::create_subject_group(
                database.connection(),
                None,
                "Medicine",
                &["physiology".to_owned()],
                0,
                Timestamp::now(),
            )?
            .id)
        })
        .await
        .expect("subject group");
    let response = call(
        &app,
        Method::POST,
        "/oauth/authorize",
        Some(json!({
            "decision": "approve",
            "client_id": client_id,
            "redirect_uri": REDIRECT_URI,
            "state": "state-1",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "resource": format!("{BASE}/mcp"),
            "permissions": ["read", "study"],
            "subject_group_id": group_id,
        })),
        &[cookie_header(&outsider)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let _: SubjectGroupId = group_id;

    // The owner sees the group it may scope a grant to.
    let context = expect_json(
        call(
            &app,
            Method::GET,
            &format!("/api/oauth/authorize/context?{query}"),
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(context["subject_groups"][0]["name"], "Medicine");
}

#[tokio::test]
async fn grants_and_clients_stay_scoped_to_their_owner() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let first = session_cookie(&state, "first-member", Role::Member).await;
    let second = session_cookie(&state, "second-member", Role::Member).await;
    let (client_id, client_secret) = create_static_client(&app, &owner, "Inspector").await;
    let (verifier, challenge) = pkce();

    let code =
        grant_code(&approve(&app, &first, &client_id, &challenge, "s", json!(["read"])).await);
    let tokens = expect_json(
        form_call(
            &app,
            "/oauth/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT_URI),
                ("client_id", &client_id),
                ("client_secret", &client_secret),
                ("code_verifier", &verifier),
            ],
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let access = tokens["access_token"].as_str().expect("access").to_owned();

    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&first)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let grant_id = grants["grants"][0]["id"]
        .as_str()
        .expect("grant id")
        .to_owned();
    assert_eq!(grants["grants"].as_array().expect("grants").len(), 1);

    // Another user has no grants; the owner sees every grant.
    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&second)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(grants["grants"], json!([]));
    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(grants["grants"].as_array().expect("grants").len(), 1);

    // Revoking somebody else's grant is refused.
    let response = call(
        &app,
        Method::DELETE,
        &format!("/api/oauth/grants/{grant_id}"),
        None,
        &[cookie_header(&second)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // An OAuth access token is not a session and cannot manage grants.
    let response = call(
        &app,
        Method::GET,
        "/api/oauth/grants",
        None,
        &[("authorization", format!("Bearer {access}"))],
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // The owner of the grant can revoke it, which kills the token.
    let response = call(
        &app,
        Method::DELETE,
        &format!("/api/oauth/grants/{grant_id}"),
        None,
        &[cookie_header(&first)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(read_json(response).await["ok"], true);
    assert_eq!(
        mcp_initialize(&app, &access).await,
        StatusCode::UNAUTHORIZED
    );

    // A replayed revoke is still a no-op success.
    let response = call(
        &app,
        Method::DELETE,
        &format!("/api/oauth/grants/{grant_id}"),
        None,
        &[cookie_header(&first)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn client_management_requires_the_owner_and_never_repeats_secrets() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let member = session_cookie(&state, "member-login", Role::Member).await;
    let contributor = session_cookie(&state, "contributor-login", Role::Contributor).await;

    // Listing is open to token managers, creating and deleting is not.
    let response = call(
        &app,
        Method::GET,
        "/api/oauth/clients",
        None,
        &[cookie_header(&member)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let listed = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/clients",
            None,
            &[cookie_header(&contributor)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed["clients"], json!([]));

    let response = call(
        &app,
        Method::POST,
        "/api/oauth/clients",
        Some(json!({ "name": "Nope", "redirect_uris": [REDIRECT_URI] })),
        &[cookie_header(&contributor)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let (client_id, client_secret) = create_static_client(&app, &owner, "Gemini CLI").await;
    assert_eq!(client_secret.len(), 64);

    // The secret is returned once and never listed again.
    let listed = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/clients",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let client = &listed["clients"][0];
    assert_eq!(client["client_id"], client_id.as_str());
    assert_eq!(client["name"], "Gemini CLI");
    assert_eq!(client["redirect_uris"], json!([REDIRECT_URI]));
    assert_eq!(client["is_dynamic"], false);
    assert_eq!(client["is_confidential"], true);
    assert!(client["created_at"].is_string());
    assert!(client.get("client_secret").is_none());

    let rejected = expect_json(
        call(
            &app,
            Method::POST,
            "/api/oauth/clients",
            Some(json!({ "redirect_uris": ["http://example.org/cb"] })),
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(rejected["error"]["message"].as_str().is_some());

    let response = call(
        &app,
        Method::DELETE,
        &format!("/api/oauth/clients/{client_id}"),
        None,
        &[cookie_header(&contributor)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = call(
        &app,
        Method::DELETE,
        &format!("/api/oauth/clients/{client_id}"),
        None,
        &[cookie_header(&owner)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(read_json(response).await["ok"], true);
    let listed = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/clients",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed["clients"], json!([]));
}

#[tokio::test]
async fn oauth_meta_reports_the_dcr_switch_and_mcp_url() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, false).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let meta = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/meta",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(meta["dcr_enabled"], false);
    assert_eq!(meta["mcp_url"], format!("{BASE}/mcp"));

    let configured = TempDir::new();
    let (app, state) = app_with(
        &configured,
        AuthMode::Invite,
        Some("https://reinforce.example.org"),
        true,
    )
    .await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let meta = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/meta",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(meta["dcr_enabled"], true);
    assert_eq!(meta["mcp_url"], "https://reinforce.example.org/mcp");
}

#[tokio::test]
async fn cross_origin_rules_split_token_endpoints_from_the_consent_post() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let (client_id, _secret) = create_static_client(&app, &owner, "Inspector").await;
    let (_verifier, challenge) = pkce();

    // A browser preflight against the token endpoint is answered without routing.
    let preflight = call(
        &app,
        Method::OPTIONS,
        "/oauth/token",
        None,
        &[("origin", "https://inspector.example".to_owned())],
    )
    .await;
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        header_value(&preflight, header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "*"
    );
    assert!(
        header_value(&preflight, header::ACCESS_CONTROL_ALLOW_HEADERS).contains("authorization")
    );

    // And a cross-origin token request reaches the handler instead of the guard.
    let response = form_call(
        &app,
        "/oauth/token",
        &[("grant_type", "authorization_code"), ("code", "nope")],
        &[("origin", "https://inspector.example".to_owned())],
    )
    .await;
    assert_ne!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        header_value(&response, header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "*"
    );

    // Discovery is cross-origin readable too.
    let response = call(
        &app,
        Method::GET,
        "/.well-known/oauth-authorization-server",
        None,
        &[("origin", "https://inspector.example".to_owned())],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_value(&response, header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "*"
    );

    // The consent POST spends the session cookie, so it stays strictly same-origin.
    let response = call(
        &app,
        Method::POST,
        "/oauth/authorize",
        Some(json!({
            "decision": "approve",
            "client_id": client_id,
            "redirect_uri": REDIRECT_URI,
            "state": "s",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "resource": format!("{BASE}/mcp"),
            "permissions": ["read"],
        })),
        &[
            cookie_header(&owner),
            ("origin", "https://attacker.example".to_owned()),
        ],
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn single_mode_keeps_mcp_closed_to_foreign_origins() {
    let dir = TempDir::new();
    let (app, _state) = app_with(&dir, AuthMode::Single, None, true).await;
    let response = call(
        &app,
        Method::OPTIONS,
        "/mcp",
        None,
        &[("origin", "https://attacker.example".to_owned())],
    )
    .await;
    // Single mode has no token gate, so `/mcp` must not be CORS-exempt: the
    // preflight is not answered by the guard and gains no allow-origin header.
    assert_ne!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    let response = form_call(
        &app,
        "/oauth/token",
        &[("grant_type", "authorization_code")],
        &[("origin", "https://inspector.example".to_owned())],
    )
    .await;
    assert_eq!(
        header_value(&response, header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "*"
    );
}

#[tokio::test]
async fn dynamic_public_client_flow_supports_subject_caps_and_revocation() {
    let dir = TempDir::new();
    let (app, state) = app_with(&dir, AuthMode::Invite, None, true).await;
    let member = session_cookie(&state, "member-login", Role::Member).await;
    let owner = session_cookie(&state, "owner-login", Role::Owner).await;
    let group_id = state
        .with_db(|database| {
            Ok(subject_groups_store::create_subject_group(
                database.connection(),
                None,
                "Medicine",
                &["physiology".to_owned()],
                0,
                Timestamp::now(),
            )?
            .id)
        })
        .await
        .expect("subject group");
    let (verifier, challenge) = pkce();

    // A client that registers itself needs no owner involvement.
    let registered = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/register",
            Some(json!({
                "client_name": "MCP Inspector",
                "redirect_uris": ["http://localhost:6274/oauth/callback"],
            })),
            &[],
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    let client_id = registered["client_id"]
        .as_str()
        .expect("client id")
        .to_owned();
    assert!(registered.get("client_secret").is_none());

    // The registered client shows up in the owner's client list as dynamic.
    let clients = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/clients",
            None,
            &[cookie_header(&owner)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(clients["clients"][0]["client_id"], client_id.as_str());
    assert_eq!(clients["clients"][0]["is_dynamic"], true);
    assert_eq!(clients["clients"][0]["is_confidential"], false);

    let context = expect_json(
        call(
            &app,
            Method::GET,
            &format!(
                "/api/oauth/authorize/context?{}",
                authorize_query_for(
                    &client_id,
                    "http://localhost:6274/oauth/callback",
                    &challenge,
                    "abc"
                )
            ),
            None,
            &[cookie_header(&member)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(context["client"]["is_dynamic"], true);
    assert_eq!(
        context["client"]["redirect_origin"],
        "http://localhost:6274"
    );

    // A member may cap the grant to a subject group it can see.
    let approved = expect_json(
        call(
            &app,
            Method::POST,
            "/oauth/authorize",
            Some(json!({
                "decision": "approve",
                "client_id": client_id,
                "redirect_uri": "http://localhost:6274/oauth/callback",
                "state": "abc",
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "resource": format!("{BASE}/mcp"),
                "permissions": ["read", "study"],
                "subject_group_id": group_id,
            })),
            &[cookie_header(&member)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let code = grant_code(approved["redirect_to"].as_str().expect("redirect_to"));

    // A public client exchanges the code without a client secret.
    let tokens = expect_json(
        form_call(
            &app,
            "/oauth/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", "http://localhost:6274/oauth/callback"),
                ("client_id", &client_id),
                ("code_verifier", &verifier),
            ],
            &[],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let access = tokens["access_token"].as_str().expect("access").to_owned();
    assert_eq!(mcp_initialize(&app, &access).await, StatusCode::OK);

    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&member)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(grants["grants"][0]["subject_group_id"], group_id.as_str());
    assert_eq!(grants["grants"][0]["is_dynamic"], true);
    assert_eq!(grants["grants"][0]["client_name"], "MCP Inspector");

    // Revocation ends the grant, so the access token stops working.
    let response = form_call(
        &app,
        "/oauth/revoke",
        &[("token", &access), ("client_id", &client_id)],
        &[],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        mcp_initialize(&app, &access).await,
        StatusCode::UNAUTHORIZED
    );
    let grants = expect_json(
        call(
            &app,
            Method::GET,
            "/api/oauth/grants",
            None,
            &[cookie_header(&member)],
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(grants["grants"][0]["revoked_at"].is_string());

    // An unknown token is still an empty success, per RFC 7009.
    let response = form_call(
        &app,
        "/oauth/revoke",
        &[("token", "not-a-token"), ("client_id", &client_id)],
        &[],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}
