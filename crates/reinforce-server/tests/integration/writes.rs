//! HTTP and MCP coverage for the permissions v2 write contract.
//!
//! One private note is created, published, refused to its author, rejected on
//! a stale review timestamp, then approved. A second account can read and
//! comment but not edit. The author’s edit leaves a revision an administrator
//! can restore and, afterwards, delete.

use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("reinforce-writes-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type TestApp = Router<()>;

async fn invite_app(dir: &TempDir) -> (TestApp, AppState) {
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
    (reinforce_server::app(state.clone()), state)
}

async fn api_call(
    app: &TestApp,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    bearer: Option<&str>,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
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

async fn read_json(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let text = String::from_utf8_lossy(&bytes);
    if let Some(data) = text
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .next_back()
        && let Ok(value) = serde_json::from_str::<Value>(data)
    {
        return value;
    }
    serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(text.into_owned()))
}

async fn expect_json(response: axum::response::Response, expected: StatusCode) -> Value {
    let status = response.status();
    let value = read_json(response).await;
    assert_eq!(status, expected, "unexpected status with body {value}");
    value
}

fn extract_cookie(response: &axum::response::Response) -> String {
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie header")
        .to_str()
        .expect("cookie text")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

async fn login(app: &TestApp, username: &str, password: &str) -> String {
    let response = api_call(
        app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": username, "password": password })),
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "login {username}");
    extract_cookie(&response)
}

async fn setup_admin(app: &TestApp, state: &AppState) -> String {
    const SETUP_TOKEN: &str = "writes-setup-token";
    const ADMIN_PASSWORD: &str = "admin-password-1";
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
        api_call(
            app,
            Method::POST,
            "/api/auth/owner/setup",
            Some(json!({
                "token": SETUP_TOKEN,
                "username": "admin",
                "password": ADMIN_PASSWORD,
            })),
            None,
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    login(app, "admin", ADMIN_PASSWORD).await
}

async fn invite_account(app: &TestApp, admin_cookie: &str, role: &str, username: &str) -> String {
    let password = format!("{username}-password-1");
    let invite = expect_json(
        api_call(
            app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": role })),
            Some(admin_cookie),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let code = invite["code"].as_str().expect("invite code");
    expect_json(
        api_call(
            app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "invite_code": code,
                "username": username,
                "password": password,
            })),
            None,
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    login(app, username, &password).await
}

async fn token_for(app: &TestApp, cookie: &str, name: &str, permissions: &[&str]) -> String {
    let created = expect_json(
        api_call(
            app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({ "name": name, "permissions": permissions })),
            Some(cookie),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    created["token"].as_str().expect("agent token").to_owned()
}

async fn mcp_call(app: &TestApp, token: &str, tool: &str, arguments: Value) -> Value {
    let response = api_call(
        app,
        Method::POST,
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        })),
        None,
        Some(token),
    )
    .await;
    let status = response.status();
    let body = read_json(response).await;
    assert_eq!(status, StatusCode::OK, "{tool} transport failed: {body}");
    body
}

fn tool_ok(body: &Value, tool: &str) -> Value {
    assert!(body.get("error").is_none(), "{tool} failed: {body}");
    assert_ne!(
        body["result"]["isError"],
        json!(true),
        "{tool} tool error: {body}"
    );
    body["result"]["structuredContent"].clone()
}

fn tool_refused(body: &Value, tool: &str) -> String {
    let refused = body.get("error").is_some() || body["result"]["isError"] == json!(true);
    assert!(refused, "{tool} was not refused: {body}");
    body.to_string()
}

#[tokio::test]
async fn http_write_review_comment_and_restore_follow_the_contract() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let admin = setup_admin(&app, &state).await;
    let author = invite_account(&app, &admin, "user", "author").await;
    let reader = invite_account(&app, &admin, "user", "reader").await;
    let contributor = invite_account(&app, &admin, "contributor", "contributor").await;

    let created = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/entities",
            Some(json!({
                "kind": "note",
                "data": { "subject": "physics", "title": "Private note" }
            })),
            Some(&author),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let note_id = created["id"].as_str().expect("note id").to_owned();
    assert_eq!(created["visibility"], "private");
    assert_eq!(created["can"]["publish"], true);

    let private_comment = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/entities/note/{note_id}/comments"),
            Some(json!({ "body": "should be hidden" })),
            Some(&reader),
            None,
        )
        .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(private_comment["error"]["code"], "not_found");

    let published = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/entities/note/{note_id}/publish"),
            None,
            Some(&author),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(published["status"], "pending");
    assert_eq!(published["kind"], "publish_request");
    assert_eq!(published["outdated"], false);
    assert_eq!(published["submitted_by"]["via_token"], false);
    let proposal_id = published["id"].as_str().expect("proposal id").to_owned();
    let proposal_updated_at = published["updated_at"]
        .as_str()
        .expect("updated_at")
        .to_owned();

    let self_review = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/proposals/{proposal_id}/approve"),
            Some(json!({ "expected_updated_at": proposal_updated_at, "verify": false })),
            Some(&author),
            None,
        )
        .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(self_review["error"]["code"], "forbidden");

    let stale = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/proposals/{proposal_id}/approve"),
            Some(json!({
                "expected_updated_at": "2020-01-01T00:00:00.000000Z",
                "verify": false
            })),
            Some(&contributor),
            None,
        )
        .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(stale["error"]["code"], "conflict");

    let approved = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/proposals/{proposal_id}/approve"),
            Some(json!({ "expected_updated_at": proposal_updated_at, "verify": true })),
            Some(&contributor),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(approved["status"], "approved");

    let visible = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/notes/{note_id}"),
            None,
            Some(&reader),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(visible["title"], "Private note");
    assert_eq!(visible["visibility"], "public");
    assert_eq!(visible["can"]["edit"], false);
    assert_eq!(visible["can"]["comment"], true);
    let public_updated_at = visible["updated_at"]
        .as_str()
        .expect("updated_at")
        .to_owned();

    let forbidden_edit = expect_json(
        api_call(
            &app,
            Method::PUT,
            &format!("/api/entities/note/{note_id}"),
            Some(json!({
                "expected_updated_at": public_updated_at,
                "data": { "title": "Reader rewrite" }
            })),
            Some(&reader),
            None,
        )
        .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(forbidden_edit["error"]["code"], "forbidden");

    let first = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/entities/note/{note_id}/comments"),
            Some(json!({ "body": "first" })),
            Some(&author),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let first_id = first["id"].as_str().expect("comment id").to_owned();
    let reply = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/entities/note/{note_id}/comments"),
            Some(json!({ "body": "second", "parent_id": first_id })),
            Some(&reader),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let reply_id = reply["id"].as_str().expect("reply id").to_owned();

    let thread = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/entities/note/{note_id}/comments"),
            None,
            Some(&reader),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let thread = thread.as_array().expect("comments");
    assert_eq!(thread.len(), 2);
    assert_eq!(thread[0]["body"], "first");
    assert_eq!(thread[1]["body"], "second");
    assert_eq!(thread[1]["parent_id"], first_id);

    for method in [Method::PATCH, Method::DELETE] {
        let rejected = expect_json(
            api_call(
                &app,
                method.clone(),
                &format!("/api/comments/{first_id}"),
                Some(json!({ "body": "hijack" })),
                Some(&reader),
                None,
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(rejected["error"]["code"], "forbidden");
    }

    let resolved = expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/comments/{first_id}/resolve"),
            None,
            Some(&contributor),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(resolved["resolved_at"].is_string());

    let author_view = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/notes/{note_id}"),
            None,
            Some(&author),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let editable_at = author_view["updated_at"]
        .as_str()
        .expect("updated_at")
        .to_owned();
    let edited = expect_json(
        api_call(
            &app,
            Method::PUT,
            &format!("/api/entities/note/{note_id}"),
            Some(json!({
                "expected_updated_at": editable_at,
                "data": { "title": "Edited note" }
            })),
            Some(&author),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(edited["title"], "Edited note");

    let revisions = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/entities/note/{note_id}/revisions"),
            None,
            Some(&admin),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let revisions = revisions.as_array().expect("revisions");
    let restorable = revisions
        .iter()
        .find(|revision| revision["can"]["restore"] == true)
        .expect("an administrator can restore a revision");
    let revision_id = restorable["id"].as_str().expect("revision id").to_owned();
    let detail = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/revisions/{revision_id}"),
            None,
            Some(&admin),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(detail.get("base").is_some());
    assert!(detail.get("after").is_some());

    expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/revisions/{revision_id}/revert"),
            None,
            Some(&admin),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let restored = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/notes/{note_id}"),
            None,
            Some(&author),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(restored["title"], "Private note");

    expect_json(
        api_call(
            &app,
            Method::DELETE,
            &format!("/api/entities/note/{note_id}"),
            None,
            Some(&admin),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/notes/{note_id}"),
            None,
            Some(&reader),
            None,
        )
        .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    let _ = reply_id;
}

#[tokio::test]
async fn mcp_tokens_follow_the_same_write_rules() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let admin = setup_admin(&app, &state).await;
    let author = invite_account(&app, &admin, "user", "author").await;
    let contributor = invite_account(&app, &admin, "contributor", "contributor").await;

    let author_token = token_for(
        &app,
        &author,
        "author-full",
        &["read", "write", "upload", "publish", "comment", "study"],
    )
    .await;
    let reader_token = token_for(&app, &author, "author-read", &["read"]).await;
    let reviewer_token = token_for(
        &app,
        &contributor,
        "reviewer-full",
        &[
            "read", "write", "upload", "publish", "comment", "study", "review",
        ],
    )
    .await;
    let admin_token = token_for(
        &app,
        &admin,
        "admin-full",
        &[
            "read", "write", "upload", "publish", "comment", "study", "review", "admin",
        ],
    )
    .await;

    let schema = tool_ok(
        &mcp_call(
            &app,
            &author_token,
            "schema_get",
            json!({ "section": "rules" }),
        )
        .await,
        "schema_get",
    );
    assert!(schema["permissions"]["personal"].as_str().is_some());
    assert!(schema["permissions"]["public"].as_str().is_some());
    let tools = schema["write_tools"].as_array().expect("write tools");
    assert!(tools.iter().any(|tool| tool == "entity_create"));
    assert!(tools.iter().any(|tool| tool == "comment_resolve"));

    let refused = tool_refused(
        &mcp_call(
            &app,
            &reader_token,
            "entity_create",
            json!({ "kind": "note", "data": { "subject": "physics", "title": "nope" } }),
        )
        .await,
        "entity_create",
    );
    assert!(
        refused.contains("cannot") || refused.contains("forbidden") || refused.contains("error")
    );

    let created = tool_ok(
        &mcp_call(
            &app,
            &author_token,
            "entity_create",
            json!({ "kind": "note", "data": { "subject": "physics", "title": "Token note" } }),
        )
        .await,
        "entity_create",
    );
    let note_id = created["id"].as_str().expect("note id").to_owned();
    let published = tool_ok(
        &mcp_call(
            &app,
            &author_token,
            "entity_publish",
            json!({ "kind": "note", "id": note_id }),
        )
        .await,
        "entity_publish",
    );
    let published_proposal = &published["proposal"];
    assert_eq!(published_proposal["status"], "pending");
    assert_eq!(published_proposal["submitted_by"]["via_token"], true);
    let proposal_id = published_proposal["id"]
        .as_str()
        .expect("proposal")
        .to_owned();
    let updated_at = published_proposal["updated_at"]
        .as_str()
        .expect("updated_at")
        .to_owned();

    let self_review = tool_refused(
        &mcp_call(
            &app,
            &author_token,
            "proposal_approve",
            json!({ "id": proposal_id, "expected_updated_at": updated_at }),
        )
        .await,
        "proposal_approve",
    );
    assert!(
        self_review.contains("own request") || self_review.contains("forbidden"),
        "{self_review}"
    );

    let stale = tool_refused(
        &mcp_call(
            &app,
            &reviewer_token,
            "proposal_approve",
            json!({
                "id": proposal_id,
                "expected_updated_at": "2020-01-01T00:00:00.000000Z"
            }),
        )
        .await,
        "proposal_approve",
    );
    assert!(
        stale.contains("expected_updated_at") || stale.contains("conflict"),
        "{stale}"
    );

    let approved = tool_ok(
        &mcp_call(
            &app,
            &reviewer_token,
            "proposal_approve",
            json!({ "id": proposal_id, "expected_updated_at": updated_at, "verify": false }),
        )
        .await,
        "proposal_approve",
    );
    assert_eq!(approved["proposal"]["status"], "approved");

    let read = tool_ok(
        &mcp_call(&app, &reviewer_token, "note_get", json!({ "id": note_id })).await,
        "note_get",
    );
    assert_eq!(
        read["note"]["title"].as_str().or(read["title"].as_str()),
        Some("Token note")
    );

    let edited_view = tool_ok(
        &mcp_call(&app, &author_token, "note_get", json!({ "id": note_id })).await,
        "note_get",
    );
    let current = edited_view["note"]["updated_at"]
        .as_str()
        .or(edited_view["updated_at"].as_str())
        .expect("updated_at")
        .to_owned();
    let saved = tool_ok(
        &mcp_call(
            &app,
            &author_token,
            "entity_update",
            json!({
                "kind": "note",
                "id": note_id,
                "expected_updated_at": current,
                "data": { "title": "Token edit" }
            }),
        )
        .await,
        "entity_update",
    );
    assert_eq!(saved["title"], "Token edit");

    let revisions = tool_ok(
        &mcp_call(
            &app,
            &admin_token,
            "revision_list",
            json!({ "kind": "note", "id": note_id }),
        )
        .await,
        "revision_list",
    );
    let revision_id = revisions["revisions"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["can"]["restore"] == true))
        .and_then(|item| item["id"].as_str())
        .expect("restorable revision")
        .to_owned();
    tool_ok(
        &mcp_call(
            &app,
            &admin_token,
            "revision_revert",
            json!({ "id": revision_id }),
        )
        .await,
        "revision_revert",
    );
    tool_ok(
        &mcp_call(
            &app,
            &admin_token,
            "entity_delete",
            json!({ "kind": "note", "id": note_id }),
        )
        .await,
        "entity_delete",
    );
}
