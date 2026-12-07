//! The session contract: `GET /api/auth/session` reports the live role, the
//! effective capability list, and a demoted account's token loses its grants
//! immediately.

use std::net::SocketAddr;
use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER_USERNAME: &str = "owner";
const OWNER_PASSWORD: &str = "owner-password-123";
const MEMBER_PASSWORD: &str = "member-password-123";
const SETUP_TOKEN: &str = "auth-session-caps-setup-token";

/// The capability table from the contract, role by role. A change here means
/// the contract changed, so the list is spelled out instead of derived.
const USER_CAPS: [&str; 9] = [
    "comment",
    "edit_public_own",
    "publish",
    "read_own",
    "read_public",
    "study",
    "upload",
    "withdraw",
    "write_own",
];
const CONTRIBUTOR_CAPS: [&str; 13] = [
    "comment",
    "edit_public_any",
    "edit_public_own",
    "publish",
    "read_own",
    "read_public",
    "resolve_comment_any",
    "review",
    "study",
    "upload",
    "verify",
    "withdraw",
    "write_own",
];
const ADMIN_CAPS: [&str; 16] = [
    "admin",
    "comment",
    "delete_public",
    "edit_public_any",
    "edit_public_own",
    "publish",
    "read_own",
    "read_public",
    "resolve_comment_any",
    "review",
    "revert_revision",
    "study",
    "upload",
    "verify",
    "withdraw",
    "write_own",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("reinforce-session-caps-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn invite_app(dir: &TempDir) -> (Router<()>, AppState) {
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 3000,
        db: dir.0.join("reinforce.db"),
        blobs: dir.0.join("blobs"),
        fonts: dir.0.join("fonts"),
        auth: AuthMode::Invite,
        demo: false,
    };
    let state = AppState::open(&config).await.expect("open invite state");
    let app = reinforce_server::app(state.clone());
    (app, state)
}

async fn call(
    app: &Router<()>,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    bearer: Option<&str>,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let mut request = builder.body(body).expect("build request");
    let peer = SocketAddr::new("127.0.0.1".parse().expect("ip address"), 40_000);
    request.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(request).await.expect("run request")
}

async fn read_json(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, value)
}

async fn expect_json(
    app: &Router<()>,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    expected: StatusCode,
) -> Value {
    let (status, value) = read_json(call(app, method.clone(), uri, body, cookie, None).await).await;
    assert_eq!(status, expected, "{method} {uri} returned {value}");
    value
}

fn cookie_pair(headers: &HeaderMap) -> String {
    headers
        .get(header::SET_COOKIE)
        .expect("set-cookie header")
        .to_str()
        .expect("cookie utf8")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

async fn login(app: &Router<()>, username: &str, password: &str) -> String {
    let response = call(
        app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": username, "password": password })),
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "login {username}");
    cookie_pair(response.headers())
}

async fn setup_owner(app: &Router<()>, state: &AppState) -> String {
    let token_hash = hash_token(SETUP_TOKEN);
    state
        .with_db(move |database| {
            reinforce_core::auth::set_setting(
                database.connection(),
                "owner_setup_token_hash",
                &token_hash,
            )?;
            Ok(())
        })
        .await
        .expect("store setup token");
    expect_json(
        app,
        Method::POST,
        "/api/auth/setup",
        Some(json!({
            "token": SETUP_TOKEN,
            "username": OWNER_USERNAME,
            "password": OWNER_PASSWORD
        })),
        None,
        StatusCode::OK,
    )
    .await;
    login(app, OWNER_USERNAME, OWNER_PASSWORD).await
}

async fn invite_and_register(app: &Router<()>, owner: &str, role: &str, username: &str) -> String {
    let invite = expect_json(
        app,
        Method::POST,
        "/api/auth/invites",
        Some(json!({ "role": role })),
        Some(owner),
        StatusCode::OK,
    )
    .await;
    let code = invite["code"].as_str().expect("invite code").to_owned();
    expect_json(
        app,
        Method::POST,
        "/api/auth/register",
        Some(json!({
            "invite_code": code,
            "username": username,
            "password": MEMBER_PASSWORD
        })),
        None,
        StatusCode::OK,
    )
    .await;
    login(app, username, MEMBER_PASSWORD).await
}

async fn account_id(app: &Router<()>, owner: &str, username: &str) -> String {
    let users = expect_json(
        app,
        Method::GET,
        "/api/auth/users",
        None,
        Some(owner),
        StatusCode::OK,
    )
    .await;
    users["users"]
        .as_array()
        .expect("users array")
        .iter()
        .find(|user| user["username"] == username)
        .and_then(|user| user["user_id"].as_str())
        .unwrap_or_else(|| panic!("{username} is missing from the account list: {users}"))
        .to_owned()
}

fn caps(session: &Value) -> Vec<String> {
    let mut caps: Vec<String> = session["caps"]
        .as_array()
        .unwrap_or_else(|| panic!("caps array is missing: {session}"))
        .iter()
        .map(|cap| cap.as_str().expect("capability name").to_owned())
        .collect();
    caps.sort();
    caps
}

fn expected(caps: &[&str]) -> Vec<String> {
    let mut expected: Vec<String> = caps.iter().map(|cap| (*cap).to_owned()).collect();
    expected.sort();
    expected
}

#[tokio::test]
async fn the_session_endpoint_reports_role_and_the_capability_table() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    let user = invite_and_register(&app, &owner, "user", "alice").await;
    let contributor = invite_and_register(&app, &owner, "contributor", "bob").await;

    for (cookie, role, table) in [
        (&owner, "admin", &ADMIN_CAPS[..]),
        (&contributor, "contributor", &CONTRIBUTOR_CAPS[..]),
        (&user, "user", &USER_CAPS[..]),
    ] {
        let session = expect_json(
            &app,
            Method::GET,
            "/api/auth/session",
            None,
            Some(cookie),
            StatusCode::OK,
        )
        .await;
        assert_eq!(session["role"], role);
        assert_eq!(
            caps(&session),
            expected(table),
            "{role} must report exactly the contract capabilities"
        );
    }
}

#[tokio::test]
async fn a_demoted_contributors_review_token_stops_working_immediately() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    let contributor = invite_and_register(&app, &owner, "contributor", "carol").await;

    let created = expect_json(
        &app,
        Method::POST,
        "/api/auth/agent-tokens",
        Some(json!({
            "name": "reviewer",
            "permissions": ["read", "write", "review"]
        })),
        Some(&contributor),
        StatusCode::OK,
    )
    .await;
    let token = created["token"].as_str().expect("agent token").to_owned();

    // Reading archived (review-only) cards proves the token holds review now.
    let (status, body) = read_json(
        call(
            &app,
            Method::GET,
            "/api/knowledge_cards?status=archived",
            None,
            None,
            Some(&token),
        )
        .await,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reviewer reads archived cards: {body}"
    );

    let carol_id = account_id(&app, &owner, "carol").await;
    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{carol_id}"),
        Some(json!({ "role": "user" })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;

    // The token row is untouched, yet review is gone the instant the role is:
    // the effective set is checked ∩ live role.
    let (status, body) = read_json(
        call(
            &app,
            Method::GET,
            "/api/knowledge_cards?status=archived",
            None,
            None,
            Some(&token),
        )
        .await,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a demoted account's review token must lose review: {body}"
    );

    let session = expect_json(
        &app,
        Method::GET,
        "/api/auth/session",
        None,
        Some(&contributor),
        StatusCode::OK,
    )
    .await;
    assert_eq!(session["role"], "user");
    assert_eq!(caps(&session), expected(&USER_CAPS));
}

#[tokio::test]
async fn a_contributor_write_token_can_probe_archived_rows_in_a_subject() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    let contributor = invite_and_register(&app, &owner, "contributor", "kit").await;
    let learner = invite_and_register(&app, &owner, "user", "learner").await;

    let writer = expect_json(
        &app,
        Method::POST,
        "/api/auth/agent-tokens",
        Some(json!({
            "name": "kit",
            "permissions": ["read", "write", "upload"]
        })),
        Some(&contributor),
        StatusCode::OK,
    )
    .await;
    let writer = writer["token"].as_str().expect("writer token").to_owned();
    let learner_token = expect_json(
        &app,
        Method::POST,
        "/api/auth/agent-tokens",
        Some(json!({
            "name": "learner",
            "permissions": ["read", "write", "upload"]
        })),
        Some(&learner),
        StatusCode::OK,
    )
    .await;
    let learner_token = learner_token["token"]
        .as_str()
        .expect("learner token")
        .to_owned();

    // No subject: archived stays a reviewer view, and this token has no review.
    let (status, body) = read_json(
        call(
            &app,
            Method::GET,
            "/api/knowledge_cards?status=archived",
            None,
            None,
            Some(&writer),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "unscoped archived: {body}");

    // Kit's absence probe. A 403 here is what makes a new push look hidden.
    for path in [
        "/api/knowledge_cards?subject=physiology&status=archived&limit=1",
        "/api/questions?subject=physiology&status=archived&limit=1",
        "/api/notes?subject=physiology&status=archived&limit=1",
    ] {
        let (status, body) =
            read_json(call(&app, Method::GET, path, None, None, Some(&writer)).await).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert_eq!(body, json!([]), "{path}: {body}");

        let (status, body) =
            read_json(call(&app, Method::GET, path, None, None, Some(&learner_token)).await).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "learner {path}: {body}");
    }
}
