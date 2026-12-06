//! Account security: login rate limiting, account-enumeration resistance,
//! secure cookies and session revocation on password change.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::{AppState, LOGIN_ACCOUNT_LIMIT, LOGIN_IP_LIMIT};
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER_NAME: &str = "owner";
const OWNER_PASSWORD: &str = "owner-password-123";
const NEW_OWNER_PASSWORD: &str = "owner-password-456";
const SETUP_TOKEN: &str = "setup-token-for-auth-security-tests";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("reinforce-auth-security-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn invite_app(dir: &TempDir, trust_proxy: bool) -> (Router, AppState) {
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 3000,
        db: dir.0.join("reinforce.db"),
        blobs: dir.0.join("blobs"),
        fonts: dir.0.join("fonts"),
        auth: AuthMode::Invite,
        demo: false,
    };
    let mut state = AppState::open(&config).await.expect("open invite state");
    state.trust_proxy = trust_proxy;
    let app = reinforce_server::app(state.clone());
    (app, state)
}

fn peer(address: &str) -> SocketAddr {
    SocketAddr::new(address.parse().expect("ip address"), 40_000)
}

async fn api_call(
    app: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    headers: &[(&str, &str)],
    peer: Option<SocketAddr>,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let mut request = builder.body(body).expect("build request");
    if let Some(peer) = peer {
        request.extensions_mut().insert(ConnectInfo(peer));
    }
    app.clone().oneshot(request).await.expect("run request")
}

async fn login(
    app: &Router,
    username: &str,
    password: &str,
    headers: &[(&str, &str)],
    peer: Option<SocketAddr>,
) -> axum::response::Response {
    api_call(
        app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": username, "password": password })),
        None,
        headers,
        peer,
    )
    .await
}

async fn read_body(response: axum::response::Response) -> (StatusCode, HeaderMap, Vec<u8>) {
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    (status, headers, bytes.to_vec())
}

fn set_cookie(headers: &HeaderMap) -> String {
    headers
        .get(header::SET_COOKIE)
        .expect("set-cookie header")
        .to_str()
        .expect("cookie utf8")
        .to_owned()
}

fn cookie_pair(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

async fn setup_and_login_owner(app: &Router, state: &AppState) -> String {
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
    let response = api_call(
        app,
        Method::POST,
        "/api/auth/owner/setup",
        Some(json!({
            "token": SETUP_TOKEN,
            "username": OWNER_NAME,
            "password": OWNER_PASSWORD
        })),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "owner setup");
    login_cookie(app, OWNER_NAME, OWNER_PASSWORD).await
}

async fn login_cookie(app: &Router, username: &str, password: &str) -> String {
    let response = login(app, username, password, &[], None).await;
    assert_eq!(response.status(), StatusCode::OK, "login {username}");
    cookie_pair(&set_cookie(response.headers()))
}

async fn session_status(app: &Router, cookie: &str) -> StatusCode {
    api_call(
        app,
        Method::GET,
        "/api/auth/session",
        None,
        Some(cookie),
        &[],
        None,
    )
    .await
    .status()
}

#[tokio::test]
async fn login_is_rate_limited_per_account_with_retry_after() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir, false).await;
    setup_and_login_owner(&app, &state).await;
    let attacker = peer("198.51.100.7");

    for attempt in 0..LOGIN_ACCOUNT_LIMIT {
        let response = login(&app, OWNER_NAME, "wrong-password", &[], Some(attacker)).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "attempt {attempt} should be a normal rejection"
        );
    }
    let (status, headers, body) =
        read_body(login(&app, OWNER_NAME, "wrong-password", &[], Some(attacker)).await).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body:?}");
    let retry_after: u64 = headers
        .get(header::RETRY_AFTER)
        .expect("Retry-After header")
        .to_str()
        .expect("Retry-After utf8")
        .parse()
        .expect("Retry-After is a number of seconds");
    assert!(retry_after >= 1, "Retry-After must be at least one second");
}

#[tokio::test]
async fn successful_login_resets_the_account_window() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir, false).await;
    setup_and_login_owner(&app, &state).await;
    let attacker = peer("198.51.100.8");

    for _ in 0..LOGIN_ACCOUNT_LIMIT - 1 {
        let response = login(&app, OWNER_NAME, "wrong-password", &[], Some(attacker)).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let response = login(&app, OWNER_NAME, OWNER_PASSWORD, &[], Some(attacker)).await;
    assert_eq!(response.status(), StatusCode::OK, "correct password");

    // Without the reset these would already answer 429.
    for attempt in 0..LOGIN_ACCOUNT_LIMIT - 1 {
        let response = login(&app, OWNER_NAME, "wrong-password", &[], Some(attacker)).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "attempt {attempt} after a successful login should not be limited"
        );
    }
}

#[tokio::test]
async fn login_is_rate_limited_per_source_address_across_accounts() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir, false).await;
    setup_and_login_owner(&app, &state).await;
    let attacker = peer("203.0.113.9");

    // Distinct usernames keep every account window at a single failure, so
    // only the address window can trip.
    for attempt in 0..LOGIN_IP_LIMIT {
        let response = login(
            &app,
            &format!("ghost-{attempt}"),
            "wrong-password",
            &[],
            Some(attacker),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "attempt {attempt} should be a normal rejection"
        );
    }
    let (status, headers, _) =
        read_body(login(&app, "ghost-final", "wrong-password", &[], Some(attacker)).await).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(header::RETRY_AFTER));

    // Another address still has its own budget.
    let response = login(
        &app,
        "ghost-final",
        "wrong-password",
        &[],
        Some(peer("203.0.113.10")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn forwarded_address_is_only_used_when_the_proxy_is_trusted() {
    let dir = TempDir::new();
    let (app, _state) = invite_app(&dir, true).await;
    let forwarded = [("x-forwarded-for", "203.0.113.99, 192.0.2.50")];
    let attacker = peer("203.0.113.11");

    for attempt in 0..LOGIN_IP_LIMIT {
        let response = login(
            &app,
            &format!("ghost-{attempt}"),
            "wrong-password",
            &forwarded,
            Some(attacker),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    // The forwarded address is the limited key, not the connection address.
    let response = login(
        &app,
        "ghost-final",
        "wrong-password",
        &forwarded,
        Some(attacker),
    )
    .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    // A spoofed leftmost hop does not open a new bucket: only the hop the
    // proxy appended (rightmost) is trusted.
    let spoofed = [("x-forwarded-for", "198.18.0.1, 192.0.2.50")];
    let response = login(
        &app,
        "ghost-final",
        "wrong-password",
        &spoofed,
        Some(attacker),
    )
    .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    // A different rightmost hop gets its own budget.
    let other = [("x-forwarded-for", "192.0.2.51")];
    let response = login(
        &app,
        "ghost-final",
        "wrong-password",
        &other,
        Some(attacker),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    // Without the header the connection address is used, which is not limited.
    let response = login(&app, "ghost-final", "wrong-password", &[], Some(attacker)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unknown_account_and_wrong_password_are_indistinguishable() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir, false).await;
    setup_and_login_owner(&app, &state).await;
    let attacker = peer("198.51.100.9");

    let started = Instant::now();
    let wrong = login(&app, OWNER_NAME, "definitely-wrong", &[], Some(attacker)).await;
    let wrong_elapsed = started.elapsed();
    let (wrong_status, _, wrong_body) = read_body(wrong).await;

    let started = Instant::now();
    let unknown = login(&app, "nobody-here", "definitely-wrong", &[], Some(attacker)).await;
    let unknown_elapsed = started.elapsed();
    let (unknown_status, _, unknown_body) = read_body(unknown).await;

    assert_eq!(wrong_status, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown_status, wrong_status);
    assert_eq!(
        unknown_body, wrong_body,
        "bodies must not reveal the account"
    );

    // Both paths must spend real Argon2 work: an early return for unknown
    // accounts would finish in microseconds while the real hash takes much
    // longer in a debug build.
    let floor = Duration::from_millis(10);
    assert!(
        wrong_elapsed > floor,
        "wrong-password path was too fast: {wrong_elapsed:?}"
    );
    assert!(
        unknown_elapsed > floor,
        "unknown-account path skipped password hashing: {unknown_elapsed:?}"
    );
    assert!(
        unknown_elapsed * 8 >= wrong_elapsed,
        "unknown account ({unknown_elapsed:?}) is dramatically faster than a wrong password ({wrong_elapsed:?})"
    );
}

#[tokio::test]
async fn session_cookies_are_secure_only_behind_trusted_https() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir, true).await;
    setup_and_login_owner(&app, &state).await;
    let https = [("x-forwarded-proto", "https")];

    let response = login(&app, OWNER_NAME, OWNER_PASSWORD, &https, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        set_cookie(response.headers()).contains("; Secure"),
        "forwarded HTTPS must mark the session cookie Secure"
    );
    let cookie = cookie_pair(&set_cookie(response.headers()));

    let response = login(&app, OWNER_NAME, OWNER_PASSWORD, &[], None).await;
    assert!(
        !set_cookie(response.headers()).contains("Secure"),
        "plain HTTP must not mark the cookie Secure"
    );

    let response = api_call(
        &app,
        Method::POST,
        "/api/auth/logout",
        None,
        Some(&cookie),
        &https,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        set_cookie(response.headers()).contains("; Secure"),
        "the expired cookie must keep the Secure flag on HTTPS"
    );

    // Without a trusted proxy the header is client-controlled and ignored.
    let untrusted_dir = TempDir::new();
    let (untrusted_app, untrusted_state) = invite_app(&untrusted_dir, false).await;
    setup_and_login_owner(&untrusted_app, &untrusted_state).await;
    let response = login(&untrusted_app, OWNER_NAME, OWNER_PASSWORD, &https, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        !set_cookie(response.headers()).contains("Secure"),
        "an untrusted X-Forwarded-Proto must be ignored"
    );
}

#[tokio::test]
async fn password_change_revokes_other_sessions_but_keeps_the_caller() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir, false).await;
    let first = setup_and_login_owner(&app, &state).await;
    let second = login_cookie(&app, OWNER_NAME, OWNER_PASSWORD).await;
    assert_eq!(session_status(&app, &first).await, StatusCode::OK);
    assert_eq!(session_status(&app, &second).await, StatusCode::OK);

    let response = api_call(
        &app,
        Method::POST,
        "/api/auth/password",
        Some(json!({
            "current_password": OWNER_PASSWORD,
            "new_password": NEW_OWNER_PASSWORD
        })),
        Some(&first),
        &[],
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    assert_eq!(
        session_status(&app, &first).await,
        StatusCode::OK,
        "the session that changed the password stays usable"
    );
    assert_eq!(
        session_status(&app, &second).await,
        StatusCode::UNAUTHORIZED,
        "other sessions are revoked"
    );

    let response = login(&app, OWNER_NAME, OWNER_PASSWORD, &[], None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = login(&app, OWNER_NAME, NEW_OWNER_PASSWORD, &[], None).await;
    assert_eq!(response.status(), StatusCode::OK);
}
