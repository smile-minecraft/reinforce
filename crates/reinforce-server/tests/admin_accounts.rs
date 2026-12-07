//! Account administration: first-run setup, the account list, role and
//! disabled-state changes, session revocation, one-time reset links and
//! role-only invites.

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
const SETUP_TOKEN: &str = "admin-accounts-setup-token";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("reinforce-admin-accounts-{}", uuid::Uuid::now_v7()));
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

fn peer() -> SocketAddr {
    SocketAddr::new("127.0.0.1".parse().expect("ip address"), 40_000)
}

async fn call(
    app: &Router<()>,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let mut request = builder.body(body).expect("build request");
    request.extensions_mut().insert(ConnectInfo(peer()));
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
    let (status, value) = read_json(call(app, method.clone(), uri, body, cookie).await).await;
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
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "login {username}");
    cookie_pair(response.headers())
}

async fn store_setup_token(state: &AppState) {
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
}

async fn clear_setup_token(state: &AppState) {
    state
        .with_db(|database| {
            reinforce_core::auth::delete_setting(database.connection(), "owner_setup_token_hash")?;
            Ok(())
        })
        .await
        .expect("clear setup token");
}

async fn setup_owner(app: &Router<()>, state: &AppState) -> String {
    store_setup_token(state).await;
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

/// Creates an invite for `role` and registers `username` with it.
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

async fn account(app: &Router<()>, owner: &str, username: &str) -> Value {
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
        .cloned()
        .unwrap_or_else(|| panic!("{username} is missing from the account list: {users}"))
}

fn account_id(account: &Value) -> String {
    account["user_id"].as_str().expect("user id").to_owned()
}

async fn session_status(app: &Router<()>, cookie: &str) -> StatusCode {
    call(app, Method::GET, "/api/auth/session", None, Some(cookie))
        .await
        .status()
}

#[tokio::test]
async fn first_run_setup_is_reported_and_closed_once_an_admin_exists() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;

    let before = expect_json(
        &app,
        Method::GET,
        "/api/auth/setup",
        None,
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(before["auth_mode"], "invite");
    assert_eq!(
        before["needs_owner_setup"], true,
        "a fresh store has no administrator"
    );
    assert_eq!(
        before["setup_available"], true,
        "the server prints one setup token at boot"
    );

    // Without a stored token the flow is reported as unavailable, so a page
    // renders the "ask the operator for the boot token" state instead of a form
    // that cannot succeed.
    clear_setup_token(&state).await;
    let unavailable = expect_json(
        &app,
        Method::GET,
        "/api/auth/setup",
        None,
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(unavailable["needs_owner_setup"], true);
    assert_eq!(unavailable["setup_available"], false);

    store_setup_token(&state).await;
    let ready = expect_json(
        &app,
        Method::GET,
        "/api/auth/setup",
        None,
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(ready["needs_owner_setup"], true);
    assert_eq!(ready["setup_available"], true);

    expect_json(
        &app,
        Method::POST,
        "/api/auth/setup",
        Some(json!({
            "token": "wrong-setup-token",
            "username": OWNER_USERNAME,
            "password": OWNER_PASSWORD
        })),
        None,
        StatusCode::UNAUTHORIZED,
    )
    .await;

    let created = expect_json(
        &app,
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
    assert!(
        created["user_id"].as_str().is_some(),
        "setup reports the new administrator"
    );

    let closed = expect_json(
        &app,
        Method::GET,
        "/api/auth/setup",
        None,
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(closed["needs_owner_setup"], false);
    assert_eq!(closed["setup_available"], false);

    // The one-time token is spent: the flow stays closed even with the right
    // token, and the stored hash is gone.
    expect_json(
        &app,
        Method::POST,
        "/api/auth/setup",
        Some(json!({
            "token": SETUP_TOKEN,
            "username": "second-owner",
            "password": OWNER_PASSWORD
        })),
        None,
        StatusCode::CONFLICT,
    )
    .await;

    let cookie = login(&app, OWNER_USERNAME, OWNER_PASSWORD).await;
    let session = expect_json(
        &app,
        Method::GET,
        "/api/auth/session",
        None,
        Some(&cookie),
        StatusCode::OK,
    )
    .await;
    assert_eq!(session["role"], "admin");
}

#[tokio::test]
async fn admins_list_accounts_and_change_roles() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    invite_and_register(&app, &owner, "user", "alice").await;
    invite_and_register(&app, &owner, "contributor", "bob").await;

    let users = expect_json(
        &app,
        Method::GET,
        "/api/auth/users",
        None,
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    let listed: Vec<(String, String)> = users["users"]
        .as_array()
        .expect("users array")
        .iter()
        .map(|user| {
            (
                user["username"].as_str().unwrap_or_default().to_owned(),
                user["role"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert!(listed.contains(&("owner".to_owned(), "admin".to_owned())));
    assert!(listed.contains(&("alice".to_owned(), "user".to_owned())));
    assert!(listed.contains(&("bob".to_owned(), "contributor".to_owned())));

    let alice = account(&app, &owner, "alice").await;
    let alice_id = account_id(&alice);
    let promoted = expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{alice_id}"),
        Some(json!({ "role": "contributor" })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    assert_eq!(promoted["role"], "contributor");
    assert_eq!(
        account(&app, &owner, "alice").await["role"],
        "contributor",
        "the change is persisted"
    );

    // An unknown role is a client error, not a silent no-op.
    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{alice_id}"),
        Some(json!({ "role": "superuser" })),
        Some(&owner),
        StatusCode::BAD_REQUEST,
    )
    .await;

    expect_json(
        &app,
        Method::PATCH,
        "/api/auth/users/01900000-0000-7000-8000-00000000dead",
        Some(json!({ "role": "user" })),
        Some(&owner),
        StatusCode::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn the_site_never_loses_its_last_admin() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    let owner_id = account_id(&account(&app, &owner, OWNER_USERNAME).await);

    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{owner_id}"),
        Some(json!({ "role": "user" })),
        Some(&owner),
        StatusCode::BAD_REQUEST,
    )
    .await;
    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{owner_id}"),
        Some(json!({ "disabled": true })),
        Some(&owner),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(
        session_status(&app, &owner).await,
        StatusCode::OK,
        "the administrator keeps its session"
    );
    assert_eq!(
        account(&app, &owner, OWNER_USERNAME).await["role"],
        "admin",
        "the demotion was rejected, not applied"
    );

    // With a second active admin the same request is allowed.
    invite_and_register(&app, &owner, "user", "carol").await;
    let carol_id = account_id(&account(&app, &owner, "carol").await);
    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{carol_id}"),
        Some(json!({ "role": "admin" })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    let demoted = expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{owner_id}"),
        Some(json!({ "role": "contributor" })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    assert_eq!(demoted["role"], "contributor");
}

#[tokio::test]
async fn disabling_an_account_blocks_sign_in_until_it_is_reenabled() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    invite_and_register(&app, &owner, "user", "dave").await;
    let dave_id = account_id(&account(&app, &owner, "dave").await);

    let disabled = expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{dave_id}"),
        Some(json!({ "disabled": true })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    assert!(
        !disabled["disabled_at"].is_null(),
        "the account is marked disabled: {disabled}"
    );
    let (status, _) = read_json(
        call(
            &app,
            Method::POST,
            "/api/auth/login",
            Some(json!({ "username": "dave", "password": MEMBER_PASSWORD })),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{dave_id}"),
        Some(json!({ "disabled": false })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    login(&app, "dave", MEMBER_PASSWORD).await;
}

#[tokio::test]
async fn revoking_sessions_and_reset_links_end_every_session() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    let first = invite_and_register(&app, &owner, "user", "erin").await;
    let erin_id = account_id(&account(&app, &owner, "erin").await);

    // Two devices, then the administrator cuts both off.
    let second = login(&app, "erin", MEMBER_PASSWORD).await;
    assert_eq!(session_status(&app, &first).await, StatusCode::OK);
    assert_eq!(session_status(&app, &second).await, StatusCode::OK);
    let revoked = expect_json(
        &app,
        Method::DELETE,
        &format!("/api/auth/users/{erin_id}/sessions"),
        None,
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    assert_eq!(revoked["revoked"], 2);
    assert_eq!(session_status(&app, &first).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        session_status(&app, &second).await,
        StatusCode::UNAUTHORIZED
    );

    // A fresh session, then a one-time reset link replaces the password and
    // revokes that session too.
    let third = login(&app, "erin", MEMBER_PASSWORD).await;
    let reset = expect_json(
        &app,
        Method::POST,
        &format!("/api/auth/users/{erin_id}/password-reset"),
        None,
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    let token = reset["token"].as_str().expect("reset token").to_owned();
    assert!(
        reset["url"]
            .as_str()
            .is_some_and(|url| url.contains(&token) && url.starts_with("http")),
        "the reset link carries the token: {reset}"
    );
    expect_json(
        &app,
        Method::POST,
        "/api/auth/password/reset",
        Some(json!({ "token": token, "new_password": "brand-new-password" })),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(session_status(&app, &third).await, StatusCode::UNAUTHORIZED);

    let (old_status, _) = read_json(
        call(
            &app,
            Method::POST,
            "/api/auth/login",
            Some(json!({ "username": "erin", "password": MEMBER_PASSWORD })),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(old_status, StatusCode::UNAUTHORIZED);
    login(&app, "erin", "brand-new-password").await;

    // The link is single use.
    expect_json(
        &app,
        Method::POST,
        "/api/auth/password/reset",
        Some(json!({ "token": token, "new_password": "another-password" })),
        None,
        StatusCode::BAD_REQUEST,
    )
    .await;
}

#[tokio::test]
async fn only_admins_reach_the_account_administration_api() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;
    let member = invite_and_register(&app, &owner, "user", "frank").await;
    let frank_id = account_id(&account(&app, &owner, "frank").await);
    let contributor = invite_and_register(&app, &owner, "contributor", "gina").await;

    for cookie in [&member, &contributor] {
        expect_json(
            &app,
            Method::GET,
            "/api/auth/users",
            None,
            Some(cookie),
            StatusCode::FORBIDDEN,
        )
        .await;
        expect_json(
            &app,
            Method::PATCH,
            &format!("/api/auth/users/{frank_id}"),
            Some(json!({ "role": "admin" })),
            Some(cookie),
            StatusCode::FORBIDDEN,
        )
        .await;
        expect_json(
            &app,
            Method::DELETE,
            &format!("/api/auth/users/{frank_id}/sessions"),
            None,
            Some(cookie),
            StatusCode::FORBIDDEN,
        )
        .await;
        expect_json(
            &app,
            Method::POST,
            &format!("/api/auth/users/{frank_id}/password-reset"),
            None,
            Some(cookie),
            StatusCode::FORBIDDEN,
        )
        .await;
        expect_json(
            &app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": "admin" })),
            Some(cookie),
            StatusCode::FORBIDDEN,
        )
        .await;
    }

    // A contributor cannot promote itself either.
    let gina_id = account_id(&account(&app, &owner, "gina").await);
    expect_json(
        &app,
        Method::PATCH,
        &format!("/api/auth/users/{gina_id}"),
        Some(json!({ "role": "admin" })),
        Some(&contributor),
        StatusCode::FORBIDDEN,
    )
    .await;
}

#[tokio::test]
async fn invites_carry_only_a_role() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner = setup_owner(&app, &state).await;

    let invite = expect_json(
        &app,
        Method::POST,
        "/api/auth/invites",
        Some(json!({ "role": "contributor" })),
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    assert_eq!(invite["role"], "contributor");
    let code = invite["code"].as_str().expect("invite code").to_owned();

    let listed = expect_json(
        &app,
        Method::GET,
        "/api/auth/invites",
        None,
        Some(&owner),
        StatusCode::OK,
    )
    .await;
    let stored = listed["invites"]
        .as_array()
        .expect("invites array")
        .iter()
        .find(|entry| entry["id"] == invite["id"])
        .cloned()
        .expect("created invite is listed");
    assert_eq!(stored["role"], "contributor");
    assert!(
        stored.get("subject_groups").is_none(),
        "an invite grants one site-wide role and nothing else: {stored}"
    );

    expect_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({
            "invite_code": code,
            "username": "helen",
            "password": MEMBER_PASSWORD
        })),
        None,
        StatusCode::OK,
    )
    .await;
    let cookie = login(&app, "helen", MEMBER_PASSWORD).await;
    let session = expect_json(
        &app,
        Method::GET,
        "/api/auth/session",
        None,
        Some(&cookie),
        StatusCode::OK,
    )
    .await;
    assert_eq!(session["role"], "contributor");

    // The administrator role is never handed out through an invite.
    expect_json(
        &app,
        Method::POST,
        "/api/auth/invites",
        Some(json!({ "role": "admin" })),
        Some(&owner),
        StatusCode::BAD_REQUEST,
    )
    .await;
}
