//! Custom site name: /api/meta exposure, /api/settings writes and permissions.

use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER_SETUP_TOKEN: &str = "site-name-owner-token";
const OWNER_PASSWORD: &str = "owner-password";
const MEMBER_PASSWORD: &str = "member-password";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "reinforce-site-name-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Env {
    _dir: TempDir,
    app: Router<()>,
    owner_cookie: String,
}

fn test_owner_id() -> reinforce_core::UserId {
    "01900000-0000-7000-8000-000000000901"
        .parse()
        .expect("static test owner id")
}

async fn seed_test_owner(state: &AppState) {
    state
        .with_db(|database| {
            let now = reinforce_core::Timestamp::now();
            reinforce_core::study_store::insert_user(
                database.connection(),
                &reinforce_core::User {
                    id: test_owner_id(),
                    display_name: "owner".to_owned(),
                    created_at: now,
                },
            )?;
            Ok(())
        })
        .await
        .expect("seed test owner");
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
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let body = body
        .map(|value| value.to_string().into_bytes())
        .unwrap_or_default();
    app.clone()
        .oneshot(builder.body(Body::from(body)).expect("build request"))
        .await
        .expect("run request")
}

async fn read_json(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }))
}

async fn expect_json(response: axum::response::Response, expected: StatusCode) -> Value {
    let status = response.status();
    let value = read_json(response).await;
    assert_eq!(status, expected, "unexpected status with body {value}");
    value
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
    assert_eq!(response.status(), StatusCode::OK);
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("cookie utf8")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

impl Env {
    async fn new() -> Self {
        let dir = TempDir::new();
        let config = ServeArgs {
            host: "127.0.0.1".to_owned(),
            port: 0,
            db: dir.0.join("reinforce.db"),
            blobs: dir.0.join("blobs"),
            fonts: dir.0.join("fonts"),
            auth: AuthMode::Invite,
            demo: false,
        };
        let state = AppState::open(&config).await.expect("open state");
        seed_test_owner(&state).await;
        let app = reinforce_server::app(state.clone());
        let setup_hash = hash_token(OWNER_SETUP_TOKEN);
        state
            .with_db(move |database| {
                reinforce_core::auth::set_setting(
                    database.connection(),
                    "owner_setup_token_hash",
                    &setup_hash,
                )?;
                Ok(())
            })
            .await
            .expect("store setup token");
        expect_json(
            call(
                &app,
                Method::POST,
                "/api/auth/owner/setup",
                Some(json!({
                    "token": OWNER_SETUP_TOKEN,
                    "username": "owner",
                    "password": OWNER_PASSWORD
                })),
                None,
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let owner_cookie = login(&app, "owner", OWNER_PASSWORD).await;
        Self {
            _dir: dir,
            app,
            owner_cookie,
        }
    }

    async fn contributor_cookie(&self, username: &str) -> String {
        let invite = expect_json(
            call(
                &self.app,
                Method::POST,
                "/api/auth/invites",
                Some(json!({ "role": "contributor" })),
                Some(&self.owner_cookie),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let code = invite["code"].as_str().expect("invite code").to_owned();
        expect_json(
            call(
                &self.app,
                Method::POST,
                "/api/auth/register",
                Some(json!({
                    "invite_code": code,
                    "username": username,
                    "password": MEMBER_PASSWORD
                })),
                None,
            )
            .await,
            StatusCode::OK,
        )
        .await;
        login(&self.app, username, MEMBER_PASSWORD).await
    }

    async fn meta_site_name(&self) -> Value {
        let meta = expect_json(
            call(&self.app, Method::GET, "/api/meta", None, None).await,
            StatusCode::OK,
        )
        .await;
        meta["site_name"].clone()
    }

    async fn get_settings(&self) -> Value {
        expect_json(
            call(
                &self.app,
                Method::GET,
                "/api/settings",
                None,
                Some(&self.owner_cookie),
            )
            .await,
            StatusCode::OK,
        )
        .await
    }

    async fn put_settings(&self, body: Value, cookie: &str) -> axum::response::Response {
        call(
            &self.app,
            Method::PUT,
            "/api/settings",
            Some(body),
            Some(cookie),
        )
        .await
    }
}

#[tokio::test]
async fn site_name_is_public_via_meta_and_only_admins_can_change_it() {
    let env = Env::new().await;

    // Unset: meta reports null and settings agree.
    assert_eq!(env.meta_site_name().await, json!(null));
    let settings = env.get_settings().await;
    assert_eq!(settings["site_name"], json!(null));
    assert_eq!(settings["review_required"], json!(true));

    // A contributor cannot set the site name.
    let member_cookie = env.contributor_cookie("site-name-member").await;
    let forbidden = env
        .put_settings(
            json!({ "review_required": true, "site_name": "member name" }),
            &member_cookie,
        )
        .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(env.meta_site_name().await, json!(null));

    // The owner sets it; surrounding whitespace is trimmed and
    // review_required is left untouched when omitted.
    let updated = expect_json(
        env.put_settings(
            json!({ "site_name": "  CMU \u{5b78}\u{7fd2}\u{7ad9}  " }),
            &env.owner_cookie,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["site_name"], json!("CMU \u{5b78}\u{7fd2}\u{7ad9}"));
    assert_eq!(updated["review_required"], json!(true));

    // Logged-out visitors (the login page) see the custom name.
    assert_eq!(
        env.meta_site_name().await,
        json!("CMU \u{5b78}\u{7fd2}\u{7ad9}")
    );

    // Omitting site_name leaves it unchanged while review_required flips.
    let updated = expect_json(
        env.put_settings(json!({ "review_required": false }), &env.owner_cookie)
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["review_required"], json!(false));
    assert_eq!(updated["site_name"], json!("CMU \u{5b78}\u{7fd2}\u{7ad9}"));

    // Over the 60-character limit: validation error, nothing written.
    let too_long = "\u{540d}".repeat(61);
    let rejected = expect_json(
        env.put_settings(json!({ "site_name": too_long }), &env.owner_cookie)
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(rejected["error"]["code"], json!("invalid_request"));
    assert_eq!(
        env.meta_site_name().await,
        json!("CMU \u{5b78}\u{7fd2}\u{7ad9}")
    );

    // Empty string clears the custom name back to null.
    let updated = expect_json(
        env.put_settings(json!({ "site_name": "" }), &env.owner_cookie)
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["site_name"], json!(null));
    assert_eq!(env.meta_site_name().await, json!(null));

    // Explicit null clears it too.
    expect_json(
        env.put_settings(
            json!({ "site_name": "\u{81e8}\u{6642}\u{540d}\u{7a31}" }),
            &env.owner_cookie,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let updated = expect_json(
        env.put_settings(json!({ "site_name": null }), &env.owner_cookie)
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["site_name"], json!(null));
    assert_eq!(env.meta_site_name().await, json!(null));
}
