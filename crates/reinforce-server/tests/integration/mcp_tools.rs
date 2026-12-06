//! End-to-end tests for the full MCP toolset, driven through the real
//! Streamable HTTP transport and a real token, so every tool is exercised the
//! way a remote agent calls it.

use std::collections::BTreeSet;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_core::auth::{
    AgentPermission, Role, create_user, insert_credential, set_setting,
};
use reinforce_core::subject_groups_store::create_subject_group;
use reinforce_core::{Timestamp, UserId};
use reinforce_server::auth::{create_agent_token_for_user, hash_token};
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

static TEST_SEQUENCE: AtomicUsize = AtomicUsize::new(0);
const OWNER_SETUP_TOKEN: &str = "mcp-tools-owner-token";
const OWNER_PASSWORD: &str = "mcp-tools-owner-password";

/// Session id every request after the handshake replays.
///
/// The transport is stateless: `initialize` issues no session, and a client
/// holding an id from an earlier deployment must not be turned away with 404,
/// so the suite sends a stale one on purpose.
const STALE_SESSION: &str = "7f9c4f0e-0000-4000-8000-0123456789ab";

/// A 1x1 PNG: only the magic bytes matter to the MIME check.
const PNG_BYTES: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89,
];
/// A JPEG header, used to prove a declared PNG is refused.
const JPEG_BYTES: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];

struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new() -> Self {
        let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "reinforce-mcp-tools-{}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("create test directory");
        Self(directory)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Env {
    /// Kept alive so the database and blob directory outlive the fixture.
    _directory: TestDir,
    app: Router<()>,
    state: AppState,
    owner_cookie: String,
    owner: UserId,
    contributor: UserId,
    outsider: UserId,
    moderator: UserId,
}


fn test_owner_id() -> reinforce_core::UserId {
    "01900000-0000-7000-8000-000000000901"
        .parse()
        .expect("static test owner id")
}

/// Directly seeded rows stamp this fixed account as owner; the INSERT
/// needs the users row to exist for the v10 foreign key. No credential
/// is seeded: setup flows must still see an unconfigured site.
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

async fn request(
    app: &Router<()>,
    method: Method,
    uri: &str,
    body: Value,
    headers: &[(&str, String)],
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1")
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    app.clone()
        .oneshot(
            builder
                .body(Body::from(body.to_string()))
                .expect("build request"),
        )
        .await
        .expect("run request")
}

async fn json_body(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let text = String::from_utf8_lossy(&bytes);
    if let Some(data) = text
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .next_back()
        && let Ok(value) = serde_json::from_str(data)
    {
        return value;
    }
    serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": text.to_string() }))
}

async fn cookie(response: &axum::response::Response) -> String {
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("cookie text")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

async fn env() -> Env {
    let directory = TestDir::new();
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 0,
        db: directory.0.join("test.db"),
        blobs: directory.0.join("blobs"),
        fonts: directory.0.join("fonts"),
        auth: AuthMode::Invite,
        demo: false,
    };
    let state = AppState::open(&config).await.expect("open state");
    seed_test_owner(&state).await;
    let app = reinforce_server::app(state.clone());
    state
        .with_db(move |database| {
            set_setting(
                database.connection(),
                "owner_setup_token_hash",
                &hash_token(OWNER_SETUP_TOKEN),
            )?;
            Ok(())
        })
        .await
        .expect("owner setup token");
    let setup = request(
        &app,
        Method::POST,
        "/api/auth/owner/setup",
        json!({"token": OWNER_SETUP_TOKEN, "username": "owner", "password": OWNER_PASSWORD}),
        &[],
    )
    .await;
    assert_eq!(setup.status(), StatusCode::OK);
    let login = request(
        &app,
        Method::POST,
        "/api/auth/login",
        json!({"username": "owner", "password": OWNER_PASSWORD}),
        &[],
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let owner_cookie = cookie(&login).await;
    let owner = state
        .with_db(|database| {
            let id: String = database.connection().query_row(
                "SELECT user_id FROM credentials WHERE username = 'owner'",
                [],
                |row| row.get(0),
            )?;
            Ok(id.parse::<UserId>()?)
        })
        .await
        .expect("owner id");

    let (contributor, outsider, moderator) = state
        .with_db(move |database| {
                let connection = database.connection_mut();
                let now = Timestamp::now();
                create_subject_group(
                    connection,
                    None,
                    "Science",
                    &["physics".to_owned(), "chemistry".to_owned()],
                    0,
                    None,
                    now,
                )?;
                create_subject_group(
                    connection,
                    None,
                    "Humanities",
                    &["history".to_owned()],
                    0,
                    None,
                    now,
                )?;
                let contributor = create_user(connection, "contributor", now)?;
                insert_credential(connection, &contributor, "writer", "hash", Role::Contributor, now)?;
                let outsider = create_user(connection, "outsider", now)?;
                insert_credential(connection, &outsider, "outsider", "hash", Role::User, now)?;
                let moderator = create_user(connection, "moderator", now)?;
                insert_credential(connection, &moderator, "moderator", "hash", Role::Contributor, now)?;
                Ok((contributor, outsider, moderator))
        })
        .await
        .expect("seed users");

    Env {
        _directory: directory,
        app,
        state,
        owner_cookie,
        owner,
        contributor,
        outsider,
        moderator,
    }
}

fn permissions(items: &[AgentPermission]) -> BTreeSet<AgentPermission> {
    items.iter().copied().collect()
}

impl Env {
    async fn mint(
        &self,
        user: &UserId,
        name: &str,
        items: &[AgentPermission],
    ) -> String {
        let user = user.clone();
        let name = name.to_owned();
        let permissions = permissions(items);
        self.state
            .with_db(move |database| {
                Ok(create_agent_token_for_user(
                    database.connection(),
                    &user,
                    Some(&name),
                    permissions,
                )?
                .token)
            })
            .await
            .expect("create token")
    }

    /// Contributor token with upload and propose, no subject cap.
    async fn writer_token(&self) -> String {
        self.mint(
            &self.contributor,
            "writer",
            &[
                AgentPermission::Read,
                AgentPermission::Write,
                AgentPermission::Upload,
                AgentPermission::Study,
            ],
        )
        .await
    }

    /// Owner token that may publish directly when review is disabled.
    async fn publisher_token(&self) -> String {
        self.mint(
            &self.owner,
            "publisher",
            &[
                AgentPermission::Read,
                AgentPermission::Write,
                AgentPermission::Publish,
                AgentPermission::Upload,
                AgentPermission::Study,
            ],
        )
        .await
    }

    /// Moderator token with review rights on the Science group only.
    async fn reviewer_token(&self) -> String {
        self.mint(
            &self.moderator,
            "reviewer",
            &[AgentPermission::Read, AgentPermission::Review],
        )
        .await
    }

    /// Token with read only: every write, review and study tool must refuse it.
    async fn reader_token(&self) -> String {
        self.mint(&self.outsider, "reader", &[AgentPermission::Read])
            .await
    }

    async fn set_review_required(&self, required: bool) {
        let response = request(
            &self.app,
            Method::PUT,
            "/api/settings",
            json!({"review_required": required}),
            &[(header::COOKIE.as_str(), self.owner_cookie.clone())],
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    async fn mcp_post(
        &self,
        body: Value,
        token: Option<&str>,
        session: Option<&str>,
    ) -> axum::response::Response {
        self.mcp_post_as(body, token, session, "127.0.0.1", &[])
            .await
    }

    /// Like [`Self::mcp_post`], with an explicit Host header and extra request
    /// headers so reverse-proxy configurations can be reproduced.
    async fn mcp_post_as(
        &self,
        body: Value,
        token: Option<&str>,
        session: Option<&str>,
        host: &str,
        extra: &[(&str, &str)],
    ) -> axum::response::Response {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, host)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(session) = session {
            builder = builder.header("mcp-session-id", session);
        }
        for (name, value) in extra {
            builder = builder.header(*name, *value);
        }
        self.app
            .clone()
            .oneshot(
                builder
                    .body(Body::from(body.to_string()))
                    .expect("build request"),
            )
            .await
            .expect("run request")
    }

    /// Runs the handshake and returns the stale session id that every later
    /// request replays.
    async fn session(&self, token: &str) -> String {
        let init = self
            .mcp_post(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": {},
                        "clientInfo": {"name": "mcp-tools-test", "version": "1.0"}
                    }
                }),
                Some(token),
                None,
            )
            .await;
        assert_eq!(init.status(), StatusCode::OK, "initialize failed");
        assert_eq!(
            init.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("application/json"),
            "a stateless initialize answers with JSON, not an SSE stream"
        );
        assert!(
            init.headers().get("mcp-session-id").is_none(),
            "a stateless server issues no session id"
        );
        STALE_SESSION.to_owned()
    }

    /// Calls one tool and returns the whole JSON-RPC body so a test can assert
    /// on both success (`result`) and refusal (`error`).
    async fn call(&self, token: &str, session: &str, tool: &str, arguments: Value) -> Value {
        let response = self
            .mcp_post(
                json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": {"name": tool, "arguments": arguments},
                }),
                Some(token),
                Some(session),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK, "tools/call transport");
        json_body(response).await
    }

    async fn call_ok(&self, token: &str, session: &str, tool: &str, arguments: Value) -> Value {
        let body = self.call(token, session, tool, arguments).await;
        assert!(body.get("error").is_none(), "{tool} failed: {body}");
        let result = &body["result"];
        assert_ne!(
            result["isError"],
            json!(true),
            "{tool} returned a tool error: {result}"
        );
        result["structuredContent"].clone()
    }

    /// Asserts the call was refused, whether the server answered with a JSON-RPC
    /// error or a tool error result.
    async fn call_refused(
        &self,
        token: &str,
        session: &str,
        tool: &str,
        arguments: Value,
    ) -> Value {
        let body = self.call(token, session, tool, arguments).await;
        let refused = body.get("error").is_some()
            || body["result"]["isError"] == json!(true)
            || body.get("result").is_none();
        assert!(refused, "{tool} was not refused: {body}");
        body
    }

    async fn upload_ticket(&self, token: &str, session: &str, arguments: Value) -> Value {
        self.call_ok(token, session, "resource_upload_begin", arguments)
            .await
    }

    /// PUTs raw bytes to a one-time upload URL.
    async fn put_upload(&self, token: &str, path: &str, bytes: &[u8]) -> axum::response::Response {
        self.app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(path)
                    .header(header::HOST, "127.0.0.1")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(bytes.to_vec()))
                    .expect("build upload request"),
            )
            .await
            .expect("run upload request")
    }

    async fn submit_batch(&self, token: &str, session: &str, operations: Value) -> Value {
        let body = self
            .call(
                token,
                session,
                "proposal_submit_batch",
                json!({ "operations": operations }),
            )
            .await;
        assert!(body.get("error").is_none(), "submit failed: {body}");
        body["result"].clone()
    }
}

fn card_operation(temp_ref: &str, subject: &str, title: &str) -> Value {
    json!({
        "op": "knowledge_card",
        "temp_ref": temp_ref,
        "data": {
            "id": temp_ref,
            "subject": subject,
            "title": title,
            "topics": [],
            "blocks": [{"type": "markdown", "text": "Body text."}],
            "anchor_ids": [],
            "status": "draft",
            "verification": "unchecked",
            "unsure_count": 0,
            "metadata": {},
            "created_at": "2026-01-01T00:00:00.000000Z",
            "updated_at": "2026-01-01T00:00:00.000000Z"
        }
    })
}

fn question_operation(
    temp_ref: &str,
    subject: &str,
    stem: &str,
    exam_set: Option<&str>,
    group: Option<&str>,
    status: &str,
) -> Value {
    json!({
        "op": "question_card",
        "temp_ref": temp_ref,
        "data": {
            "id": temp_ref,
            "exam_set_id": exam_set,
            "question_group_id": group,
            "question_no": null,
            "subject": subject,
            "topics": ["mechanics"],
            "stem_blocks": [{"type": "markdown", "text": stem}],
            "explanation_blocks": [],
            "anchor_ids": [],
            "question_type": "single_choice",
            "grading_mode": "exact",
            "options": [
                {"key": "A", "content": "alpha", "explanation": null, "linked_card_ids": []},
                {"key": "B", "content": "beta", "explanation": null, "linked_card_ids": []}
            ],
            "answer": ["A"],
            "accepted_answers": [],
            "answer_source_kind": "original_authored",
            "answer_basis": "The documented answer key.",
            "duplicate_question_id": null,
            "status": status,
            "verification": "unchecked",
            "unsure_count": 0,
            "metadata": {},
            "created_at": "2026-01-01T00:00:00.000000Z",
            "updated_at": "2026-01-01T00:00:00.000000Z"
        }
    })
}

fn exam_set_operation(temp_ref: &str, subject: &str, title: &str) -> Value {
    json!({
        "op": "exam_set",
        "temp_ref": temp_ref,
        "data": {
            "id": temp_ref,
            "subject": subject,
            "title": title,
            "source_kind": "original",
            "exam_year": null,
            "source_resource_id": null,
            "expected_questions": null,
            "metadata": {},
            "is_complete": false
        }
    })
}

fn group_operation(temp_ref: &str, exam_set: &str, title: &str) -> Value {
    json!({
        "op": "question_group",
        "temp_ref": temp_ref,
        "data": {
            "id": temp_ref,
            "exam_set_id": exam_set,
            "title": title,
            "shared_stem_blocks": [{"type": "markdown", "text": "Shared passage."}]
        }
    })
}

fn image_resource_operation(temp_ref: &str, sha256: &str) -> Value {
    json!({
        "op": "resource",
        "temp_ref": temp_ref,
        "data": {
            "id": temp_ref,
            "kind": "image",
            "title": "Uploaded figure",
            "sha256": sha256,
            "byte_size": 10,
            "page_count": null,
            "width": 1,
            "height": 1,
            "license": null,
            "attribution_url": null,
            "attribution_notice": null,
            "sensitivity": "normal",
            "export_policy": "allow",
            "created_at": "2026-01-01T00:00:00.000000Z"
        }
    })
}

#[tokio::test]
async fn tool_catalog_is_listed_over_http() {
    let env = env().await;
    let token = env.reader_token().await;
    let session = env.session(&token).await;
    let body = env
        .mcp_post(
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            Some(&token),
            Some(&session),
        )
        .await;
    assert_eq!(body.status(), StatusCode::OK);
    let listed = json_body(body).await;
    let tools = listed["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 32);
    for name in [
        "resource_upload",
        "resource_upload_begin",
        "resource_read_content",
        "schema_get",
        "proposal_validate",
        "question_list",
        "exam_set_get",
        "question_group_get",
        "question_find_similar",
        "proposal_withdraw",
        "proposal_revise",
        "entity_patch",
        "content_audit",
        "proposal_publish",
        "proposal_approve",
        "proposal_reject",
        "study_history",
        "study_due_list",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == name),
            "missing {name}"
        );
    }
    let schema = env
        .call_ok(
            &token,
            &session,
            "schema_get",
            json!({"section": "operations"}),
        )
        .await;
    assert!(schema["operations"]["question_card"].is_object());
    assert_eq!(schema["example_batch"].as_array().map(Vec::len), Some(8));
}

#[tokio::test]
async fn a_sessionless_client_lists_and_calls_tools() {
    let env = env().await;
    let token = env.writer_token().await;

    // Neither a handshake nor a session header is needed: each request carries
    // its own bearer, so a distributed proxy can route every call to a
    // different instance.
    let listed = env
        .mcp_post(
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(
        listed
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    let listed = json_body(listed).await;
    assert_eq!(listed["result"]["tools"].as_array().map(Vec::len), Some(32));

    let validated = env
        .mcp_post(
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "proposal_validate",
                    "arguments": {
                        "operations": [card_operation("$card_1", "physics", "Sessionless")]
                    }
                }
            }),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(validated.status(), StatusCode::OK);
    let validated = json_body(validated).await;
    assert!(
        validated.get("error").is_none(),
        "validate failed: {validated}"
    );
    assert_ne!(
        validated["result"]["isError"],
        json!(true),
        "validate was refused: {validated}"
    );
}

/// Sha256 of the documented PNG bytes, as the store would compute it.
fn png_sha256() -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(PNG_BYTES);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[tokio::test]
async fn upload_read_validate_publish_and_read_back_end_to_end() {
    let env = env().await;
    let token = env.publisher_token().await;
    let session = env.session(&token).await;

    let ticket = env
        .upload_ticket(
            &token,
            &session,
            json!({
                "title": "Cell figure",
                "kind": "image",
                "mime": "image/png",
                "max_bytes": 4096,
                "width": 1,
                "height": 1,
                "license": "CC0-1.0",
            }),
        )
        .await;
    let path = ticket["upload_path"]
        .as_str()
        .expect("upload path")
        .to_owned();
    assert_eq!(ticket["single_use"], json!(true));
    assert_eq!(ticket["mime"], json!("image/png"));
    assert!(ticket["expires_at"].is_string());

    let stored = env.put_upload(&token, &path, PNG_BYTES).await;
    assert_eq!(stored.status(), StatusCode::OK, "upload failed");
    let resource = json_body(stored).await;
    let resource_id = resource["id"].as_str().expect("resource id").to_owned();
    assert_eq!(resource["sha256"], json!(png_sha256()));
    assert_eq!(resource["kind"], json!("image"));

    // The URL is single use: a replay cannot store a second file.
    let replay = env.put_upload(&token, &path, PNG_BYTES).await;
    assert_eq!(replay.status(), StatusCode::GONE);

    let content = env
        .call_ok(
            &token,
            &session,
            "resource_read_content",
            json!({"resource_id": resource_id}),
        )
        .await;
    assert_eq!(content["mime"], json!("image/png"));
    assert_eq!(content["resource_id"], json!(resource_id));

    let operations = json!([
        {
            "op": "exam_set",
            "temp_ref": "$exam",
            "data": {
                "id": "$exam",
                "subject": "physics",
                "title": "Figure round",
                "source_kind": "original",
                "exam_year": null,
                "source_resource_id": null,
                "expected_questions": null,
                "metadata": {},
                "is_complete": false
            }
        },
        {
            "op": "question_card",
            "temp_ref": "$q",
            "data": {
                "id": "$q",
                "exam_set_id": "$exam",
                "question_group_id": null,
                "question_no": 1,
                "subject": "physics",
                "topics": ["mechanics"],
                "stem_blocks": [
                    {"type": "image", "resource_id": resource_id, "alt": "cell", "caption": null},
                    {"type": "markdown", "text": "Which structure is shown?"}
                ],
                "explanation_blocks": [],
                "anchor_ids": [],
                "question_type": "image_qa",
                "grading_mode": "exact",
                "options": [],
                "answer": ["mitochondrion"],
                "accepted_answers": [],
                "answer_source_kind": "original_authored",
                "answer_basis": "The label matches the organelle.",
                "duplicate_question_id": null,
                "status": "published",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        }
    ]);

    let validated = env
        .call_ok(
            &token,
            &session,
            "proposal_validate",
            json!({"operations": operations}),
        )
        .await;
    assert_eq!(validated["valid"], json!(true));
    assert_eq!(validated["operations"], json!(2));

    env.set_review_required(false).await;
    let submitted = env.submit_batch(&token, &session, operations).await;
    assert_eq!(submitted["isError"], json!(false));
    let structured = &submitted["structuredContent"];
    assert_eq!(structured["published"], json!(true), "{structured}");
    assert_eq!(structured["applied"], json!(2));
    let listed = env
        .call_ok(
            &token,
            &session,
            "question_list",
            json!({"subject": "physics"}),
        )
        .await;
    let question_id = listed["questions"][0]["id"]
        .as_str()
        .expect("published question id")
        .to_owned();

    let fetched = env
        .call_ok(&token, &session, "question_get", json!({"id": question_id}))
        .await;
    assert_eq!(fetched["question"]["answer"], json!(["mitochondrion"]));
    assert_eq!(
        fetched["question"]["stem_blocks"][0]["resource_id"],
        json!(resource_id)
    );
    env.set_review_required(true).await;
}

#[tokio::test]
async fn upload_url_rejects_expiry_oversize_mime_and_foreign_tokens() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;

    // Expired: the row stops matching as soon as expires_at passes.
    let expired = env
        .upload_ticket(
            &writer,
            &session,
            json!({"title": "Late", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let expired_path = expired["upload_path"].as_str().expect("path").to_owned();
    env.state
        .with_db(move |database| {
            database.connection().execute(
                "UPDATE upload_tickets SET expires_at = '2000-01-01T00:00:00.000000Z'",
                [],
            )?;
            Ok(())
        })
        .await
        .expect("expire ticket");
    assert_eq!(
        env.put_upload(&writer, &expired_path, PNG_BYTES)
            .await
            .status(),
        StatusCode::GONE
    );

    // Oversized: the ticket caps the stream before it is stored.
    let small = env
        .upload_ticket(
            &writer,
            &session,
            json!({"title": "Small", "kind": "image", "mime": "image/png", "max_bytes": 8}),
        )
        .await;
    let small_path = small["upload_path"].as_str().expect("path").to_owned();
    assert_eq!(
        env.put_upload(&writer, &small_path, PNG_BYTES)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    // MIME: bytes must match the declared type.
    let mismatched = env
        .upload_ticket(
            &writer,
            &session,
            json!({"title": "Wrong type", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let mismatched_path = mismatched["upload_path"].as_str().expect("path").to_owned();
    assert_eq!(
        env.put_upload(&writer, &mismatched_path, JPEG_BYTES)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    // Another token of the same account may not redeem it either.
    let shared = env
        .upload_ticket(
            &writer,
            &session,
            json!({"title": "Bound", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let shared_path = shared["upload_path"].as_str().expect("path").to_owned();
    let other_token = env
        .mint(
            &env.contributor,
            "second-writer",
            &[AgentPermission::Read, AgentPermission::Upload],
        )
        .await;
    assert_eq!(
        env.put_upload(&other_token, &shared_path, PNG_BYTES)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // Revoking the token invalidates every outstanding URL it minted.
    let revoked = env
        .upload_ticket(
            &writer,
            &session,
            json!({"title": "Revoked", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let revoked_path = revoked["upload_path"].as_str().expect("path").to_owned();
    let revoke = request(
        &env.app,
        Method::DELETE,
        "/api/auth/agent-tokens",
        json!({"token": writer}),
        &[(header::COOKIE.as_str(), env.owner_cookie.clone())],
    )
    .await;
    assert_eq!(revoke.status(), StatusCode::OK);
    assert_eq!(
        env.put_upload(&writer, &revoked_path, PNG_BYTES)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn inline_upload_and_permission_denials() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;
    let encoded = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(PNG_BYTES)
    };
    let uploaded = env
        .call_ok(
            &writer,
            &session,
            "resource_upload",
            json!({
                "title": "Inline figure",
                "kind": "image",
                "mime": "image/png",
                "data_base64": encoded,
                "width": 1,
                "height": 1,
            }),
        )
        .await;
    assert_eq!(uploaded["resource"]["kind"], json!("image"));
    assert_eq!(uploaded["resource"]["sha256"], json!(png_sha256()));

    let invalid = env
        .call_refused(
            &writer,
            &session,
            "resource_upload",
            json!({"title": "Broken", "kind": "image", "data_base64": "not-base64!"}),
        )
        .await;
    assert!(invalid.get("error").is_some() || invalid["result"]["isError"] == json!(true));

    // A read-only token cannot upload, mint URLs or submit.
    let reader = env.reader_token().await;
    let reader_session = env.session(&reader).await;
    for (tool, arguments) in [
        (
            "resource_upload_begin",
            json!({"title": "x", "kind": "image", "mime": "image/png"}),
        ),
        (
            "resource_upload",
            json!({"title": "x", "data_base64": encoded, "kind": "image"}),
        ),
        (
            "proposal_submit_batch",
            json!({"operations": [card_operation("$c", "physics", "Denied")]}),
        ),
        (
            "proposal_validate",
            json!({"operations": [card_operation("$c", "physics", "Denied")]}),
        ),
    ] {
        env.call_refused(&reader, &reader_session, tool, arguments)
            .await;
    }
}

#[tokio::test]
async fn agent_batches_must_reference_uploaded_image_blobs() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;
    let missing_sha = "11".repeat(32);

    // A brand-new image resource without bytes is rejected by the media gate.
    let staged = json!([
        image_resource_operation("$img", &missing_sha),
        {
            "op": "knowledge_card",
            "temp_ref": "$card",
            "data": {
                "id": "$card",
                "subject": "physics",
                "title": "Figure card",
                "topics": [],
                "blocks": [{"type": "image", "resource_id": "$img", "alt": "figure", "caption": null}],
                "anchor_ids": [],
                "status": "draft",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        }
    ]);
    let body = env
        .call(
            &writer,
            &session,
            "proposal_validate",
            json!({"operations": staged}),
        )
        .await;
    let errors = body["result"]["structuredContent"]["errors"]
        .as_array()
        .expect("validation errors");
    assert!(
        errors.iter().any(|error| error["rule"] == "media_blob"),
        "{body}"
    );
    let submit = env
        .call(
            &writer,
            &session,
            "proposal_submit_batch",
            json!({"operations": staged}),
        )
        .await;
    assert_eq!(submit["result"]["isError"], json!(true), "{submit}");
    assert_eq!(
        submit["result"]["structuredContent"]["error"],
        json!("validation_failed")
    );

    // An existing image resource whose blob is gone is refused too, even when
    // the caller is the uploader and may preview it.
    let contributor = env.contributor.clone();
    let resource_id = env
        .state
        .with_db(move |database| {
            let connection = database.connection();
            let resource = reinforce_core::Resource {
                id: reinforce_core::ResourceId::generate(),
                kind: reinforce_core::primitives::ResourceKind::Image,
                title: "Lost figure".to_owned(),
                sha256: reinforce_core::ContentHash::from_bytes(b"lost-bytes"),
                byte_size: 10,
                page_count: None,
                width: Some(1),
                height: Some(1),
                license: None,
                attribution_url: None,
                attribution_notice: None,
                sensitivity: reinforce_core::primitives::Sensitivity::Normal,
                export_policy: reinforce_core::primitives::ExportPolicy::Allow,
                created_at: Timestamp::now(),
            
                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Public,};
            let id = reinforce_core::content_store::store_resource(connection, &resource)?;
            reinforce_core::content_store::record_resource_upload(
                connection,
                &id,
                &contributor,
                None,
                Timestamp::now(),
            )?;
            Ok(id.as_str())
        })
        .await
        .expect("seed resource");
    let referencing = json!([
        {
            "op": "knowledge_card",
            "temp_ref": "$card",
            "data": {
                "id": "$card",
                "subject": "physics",
                "title": "Lost figure card",
                "topics": [],
                "blocks": [{"type": "image", "resource_id": resource_id, "alt": "lost", "caption": null}],
                "anchor_ids": [],
                "status": "draft",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        }
    ]);
    let body = env
        .call(
            &writer,
            &session,
            "proposal_validate",
            json!({"operations": referencing}),
        )
        .await;
    let errors = body["result"]["structuredContent"]["errors"]
        .as_array()
        .expect("validation errors");
    assert!(
        errors
            .iter()
            .any(|error| error["rule"] == "media_blob"
                && error["field_path"] == "blocks[0].resource_id"),
        "{body}"
    );
}

impl Env {
    /// Creates one more contributor account with a write token.
    async fn extra_writer(&self, name: &str, _subject: &str) -> String {
        let name = name.to_owned();
        self.state
            .with_db(move |database| {
                let connection = database.connection_mut();
                let now = Timestamp::now();
                let user = create_user(connection, &name, now)?;
                insert_credential(connection, &user, &name, "hash", Role::Contributor, now)?;
                Ok(create_agent_token_for_user(
                    connection,
                    &user,
                    Some(&name),
                    permissions(&[
                        AgentPermission::Read,
                        AgentPermission::Write,
                        AgentPermission::Upload,
                    ]),
                )?
                .token)
            })
            .await
            .expect("extra writer")
    }

    async fn publish_batch(&self, token: &str, session: &str, operations: Value) -> Value {
        self.set_review_required(false).await;
        let submitted = self.submit_batch(token, session, operations).await;
        self.set_review_required(true).await;
        submitted["structuredContent"].clone()
    }
}

#[tokio::test]
async fn question_read_tools_respect_visibility() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let session = env.session(&publisher).await;
    let operations = json!([
        exam_set_operation("$exam", "physics", "Mechanics"),
        group_operation("$group", "$exam", "Passage"),
        question_operation(
            "$q1",
            "physics",
            "A block slides down a frictionless ramp with constant acceleration.",
            Some("$exam"),
            Some("$group"),
            "published"
        ),
        question_operation(
            "$q2",
            "physics",
            "A block slides down a frictionless ramp and speeds up. Which quantity grows?",
            Some("$exam"),
            Some("$group"),
            "published"
        ),
        question_operation(
            "$q3",
            "history",
            "Which treaty ended the war in 1919?",
            None,
            None,
            "published"
        ),
    ]);
    let published = env.publish_batch(&publisher, &session, operations).await;
    assert_eq!(published["published"], json!(true), "{published}");
    assert_eq!(published["applied"], json!(5));

    let physics = env
        .call_ok(
            &publisher,
            &session,
            "question_list",
            json!({"subject": "physics", "limit": 10}),
        )
        .await;
    let questions = physics["questions"].as_array().expect("questions");
    assert_eq!(questions.len(), 2);
    let first = questions[0]["id"].as_str().expect("question id").to_owned();
    let exam_id = questions[0]["exam_set_id"]
        .as_str()
        .expect("exam set")
        .to_owned();
    let group_id = questions[0]["question_group_id"]
        .as_str()
        .expect("group")
        .to_owned();

    let exam = env
        .call_ok(&publisher, &session, "exam_set_get", json!({"id": exam_id}))
        .await;
    assert_eq!(exam["exam_set"]["title"], json!("Mechanics"));
    assert_eq!(exam["questions"].as_array().map(Vec::len), Some(2));
    assert_eq!(exam["question_groups"][0]["id"], json!(group_id));

    let group = env
        .call_ok(
            &publisher,
            &session,
            "question_group_get",
            json!({"id": group_id}),
        )
        .await;
    assert_eq!(group["questions"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        group["question_group"]["shared_stem_blocks"][0]["text"],
        json!("Shared passage.")
    );

    let similar = env
        .call_ok(
            &publisher,
            &session,
            "question_find_similar",
            json!({"question_id": first, "limit": 5}),
        )
        .await;
    let matches = similar["questions"].as_array().expect("similar");
    assert_eq!(matches.len(), 1, "{similar}");
    assert_ne!(matches[0]["id"], json!(first));
    assert_eq!(matches[0]["shared_topics"][0], json!("mechanics"));

    let similar_text = env
        .call_ok(
            &publisher,
            &session,
            "question_find_similar",
            json!({"text": "frictionless ramp", "subject": "physics"}),
        )
        .await;
    assert_eq!(similar_text["questions"].as_array().map(Vec::len), Some(2));

    // Subject caps are gone: a reader token of the contributor account
    // sees the history question exactly like physics.
    let reader = env
        .mint(
            &env.contributor,
            "reader",
            &[AgentPermission::Read],
        )
        .await;
    let reader_session = env.session(&reader).await;
    let history = env
        .call_ok(
            &reader,
            &reader_session,
            "question_list",
            json!({"subject": "history"}),
        )
        .await;
    assert_eq!(history["questions"].as_array().map(Vec::len), Some(1));

    // Published content is readable by every account; the outsider's
    // token lists it and may fetch the set and group.
    let outsider = env.reader_token().await;
    let outsider_session = env.session(&outsider).await;
    let all = env
        .call_ok(&outsider, &outsider_session, "question_list", json!({}))
        .await;
    assert_eq!(all["questions"].as_array().map(Vec::len), Some(3));
    env.call_ok(
        &outsider,
        &outsider_session,
        "exam_set_get",
        json!({"id": exam_id}),
    )
    .await;
    env.call_ok(
        &outsider,
        &outsider_session,
        "question_group_get",
        json!({"id": group["question_group"]["id"]}),
    )
    .await;
}

#[tokio::test]
async fn study_tools_only_read_the_token_holders_own_data() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let session = env.session(&publisher).await;
    let published = env
        .publish_batch(
            &publisher,
            &session,
            json!([
                question_operation(
                    "$p1",
                    "physics",
                    "Which law relates force and acceleration?",
                    None,
                    None,
                    "published"
                ),
                question_operation(
                    "$h1",
                    "history",
                    "Which treaty ended the war in 1919?",
                    None,
                    None,
                    "published"
                ),
            ]),
        )
        .await;
    assert_eq!(published["published"], json!(true), "{published}");

    let question_ids = env
        .state
        .with_db(|database| {
            let mut statement = database
                .connection()
                .prepare("SELECT id, subject FROM question_cards")?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
        .expect("question ids");
    let (physics_id, history_id) = question_ids
        .iter()
        .find(|(_, subject)| subject == "physics")
        .map(|(id, _)| id.clone())
        .zip(
            question_ids
                .iter()
                .find(|(_, subject)| subject == "history")
                .map(|(id, _)| id.clone()),
        )
        .expect("both questions");

    let contributor = env.contributor.clone();
    let (physics_attempt, history_attempt) = (physics_id.clone(), history_id.clone());
    env.state
        .with_db(move |database| {
            let connection = database.connection();
            let now = Timestamp::now();
            for (index, (card_id, correct)) in [(physics_attempt, true), (history_attempt, false)]
                .into_iter()
                .enumerate()
            {
                connection.execute(
                    "INSERT INTO attempt_logs (
                         id, user_id, card_id, direction, session_mode, submitted_payload,
                         is_correct, duration_ms, confidence, error_tags_json, created_at,
                         sync_cursor, affects_scheduling
                     ) VALUES (?1, ?2, ?3, 'default', 'daily_due', '{}', ?4, 1200, 'certain',
                               '[]', ?5, ?6, 1)",
                    rusqlite::params![
                        uuid::Uuid::now_v7().to_string(),
                        contributor,
                        card_id,
                        i64::from(correct),
                        now.as_str(),
                        i64::try_from(index + 1).expect("small index")
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .expect("seed attempts");

    // Subject caps are gone: the student's token sees due cards across
    // subjects, exactly like the uncapped token below.
    let capped = env
        .mint(
            &env.contributor,
            "student",
            &[AgentPermission::Read, AgentPermission::Study],
        )
        .await;
    let capped_session = env.session(&capped).await;
    let due = env
        .call_ok(&capped, &capped_session, "study_due_list", json!({}))
        .await;
    let due_questions = due["questions"].as_array().expect("due");
    assert_eq!(due_questions.len(), 2, "{due}");
    assert!(
        due_questions
            .iter()
            .any(|question| question["subject"] == json!("physics"))
            && due_questions
                .iter()
                .any(|question| question["subject"] == json!("history")),
        "{due}"
    );

    let history = env
        .call_ok(
            &capped,
            &capped_session,
            "study_history",
            json!({"limit": 10}),
        )
        .await;
    let attempts = history["attempts"].as_array().expect("attempts");
    assert_eq!(attempts.len(), 2, "{history}");
    assert!(
        attempts
            .iter()
            .any(|attempt| attempt["card_id"] == json!(physics_id)
                && attempt["is_correct"] == json!(true)),
        "{history}"
    );

    // Without a subject cap the same account sees both subjects.
    let uncapped = env
        .mint(
            &env.contributor,
            "uncapped-student",
            &[AgentPermission::Read, AgentPermission::Study],
        )
        .await;
    let uncapped_session = env.session(&uncapped).await;
    let all_history = env
        .call_ok(
            &uncapped,
            &uncapped_session,
            "study_history",
            json!({"limit": 10}),
        )
        .await;
    assert_eq!(all_history["attempts"].as_array().map(Vec::len), Some(2));

    // A token without the study capability is refused by both tools.
    let reader = env.reader_token().await;
    let reader_session = env.session(&reader).await;
    env.call_refused(&reader, &reader_session, "study_history", json!({}))
        .await;
    env.call_refused(&reader, &reader_session, "study_due_list", json!({}))
        .await;
}

#[tokio::test]
async fn proposal_withdraw_and_revise_only_touch_the_callers_own_pending_work() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;
    let submitted = env
        .submit_batch(
            &writer,
            &session,
            json!([card_operation("$c1", "physics", "First draft")]),
        )
        .await;
    let proposal = &submitted["structuredContent"]["proposal"];
    let id = proposal["id"].as_str().expect("proposal id").to_owned();
    let updated = proposal["updated_at"]
        .as_str()
        .expect("updated at")
        .to_owned();
    assert_eq!(proposal["submitted_by"], json!("agent:writer"));

    let stale = env
        .call(
            &writer,
            &session,
            "proposal_revise",
            json!({
                "id": id,
                "expected_updated_at": "1970-01-01T00:00:00.000000Z",
                "operations": [card_operation("$c1", "physics", "Stale write")],
            }),
        )
        .await;
    assert!(stale.get("error").is_some(), "{stale}");

    let revised = env
        .call_ok(
            &writer,
            &session,
            "proposal_revise",
            json!({
                "id": id,
                "expected_updated_at": updated,
                "operations": [card_operation("$c1", "physics", "Revised draft")],
            }),
        )
        .await;
    assert_eq!(revised["revised"], json!(true));
    let new_updated = revised["proposal"]["updated_at"]
        .as_str()
        .expect("new updated at")
        .to_owned();
    assert!(new_updated > updated);
    assert_eq!(revised["proposal"]["submitted_by"], json!("agent:writer"));

    // Subject caps are gone: the same account's other write token may
    // move the proposal into another subject.
    let capped = env
        .mint(
            &env.contributor,
            "capped-writer",
            &[AgentPermission::Read, AgentPermission::Write],
        )
        .await;
    let capped_session = env.session(&capped).await;
    let moved = env
        .call_ok(
            &capped,
            &capped_session,
            "proposal_revise",
            json!({
                "id": id,
                "expected_updated_at": new_updated,
                "operations": [card_operation("$c1", "history", "Moved subject")],
            }),
        )
        .await;
    assert_eq!(moved["revised"], json!(true));
    let new_updated = moved["proposal"]["updated_at"]
        .as_str()
        .expect("updated at")
        .to_owned();

    // Another account can neither revise nor withdraw it, and gets the same
    // answer as for a proposal that does not exist.
    let other = env.extra_writer("other-writer", "physics").await;
    let other_session = env.session(&other).await;
    let foreign_revise = env
        .call_refused(
            &other,
            &other_session,
            "proposal_revise",
            json!({
                "id": id,
                "expected_updated_at": new_updated,
                "operations": [card_operation("$c1", "physics", "Hijacked")],
            }),
        )
        .await;
    assert!(
        foreign_revise["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not found"))
    );
    env.call_refused(
        &other,
        &other_session,
        "proposal_withdraw",
        json!({"id": id, "expected_updated_at": new_updated}),
    )
    .await;

    let withdrawn = env
        .call_ok(
            &writer,
            &session,
            "proposal_withdraw",
            json!({"id": id, "expected_updated_at": new_updated}),
        )
        .await;
    assert_eq!(withdrawn["withdrawn"], json!(true));
    assert_eq!(withdrawn["proposal"]["status"], json!("withdrawn"));

    let fetched = env
        .call_ok(&writer, &session, "proposal_get", json!({"id": id}))
        .await;
    assert_eq!(
        fetched["proposal"]["review_note"],
        json!("withdrawn by the submitter")
    );
    // A withdrawn proposal is no longer pending.
    env.call_refused(
        &writer,
        &session,
        "proposal_withdraw",
        json!({"id": id, "expected_updated_at": new_updated}),
    )
    .await;
    env.call_refused(
        &writer,
        &session,
        "proposal_revise",
        json!({
            "id": id,
            "expected_updated_at": new_updated,
            "operations": [card_operation("$c1", "physics", "Too late")],
        }),
    )
    .await;
}

#[tokio::test]
async fn entity_patch_merges_fields_and_guards_versions() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let publisher_session = env.session(&publisher).await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;

    let published = env
        .publish_batch(
            &publisher,
            &publisher_session,
            json!([card_operation("$pub", "physics", "Original title")]),
        )
        .await;
    assert_eq!(published["published"], json!(true), "{published}");

    let search = env
        .call_ok(
            &writer,
            &session,
            "card_search",
            json!({"q": "Original title"}),
        )
        .await;
    let card_id = search["hits"][0]["id"]
        .as_str()
        .expect("card id")
        .to_owned();
    let card = env
        .call_ok(&writer, &session, "card_get", json!({"id": card_id}))
        .await;
    let updated = card["card"]["updated_at"]
        .as_str()
        .expect("updated at")
        .to_owned();

    let conflict = env
        .call(
            &writer,
            &session,
            "entity_patch",
            json!({
                "kind": "knowledge_card",
                "id": card_id,
                "expected_updated_at": "1970-01-01T00:00:00.000000Z",
                "patch": {"title": "Too old"},
            }),
        )
        .await;
    assert!(conflict.get("error").is_some(), "{conflict}");

    for patch in [json!({"verification": "verified"}), json!({"id": card_id})] {
        let refused = env
            .call(
                &writer,
                &session,
                "entity_patch",
                json!({
                    "kind": "knowledge_card",
                    "id": card_id,
                    "expected_updated_at": updated,
                    "patch": patch,
                }),
            )
            .await;
        assert!(refused.get("error").is_some(), "{refused}");
    }

    let unknown = env
        .call(
            &writer,
            &session,
            "entity_patch",
            json!({
                "kind": "knowledge_card",
                "id": card_id,
                "expected_updated_at": updated,
                "patch": {"nonsense": true},
            }),
        )
        .await;
    assert!(unknown.get("error").is_some(), "{unknown}");

    let patched = env
        .call_ok(
            &writer,
            &session,
            "entity_patch",
            json!({
                "kind": "knowledge_card",
                "id": card_id,
                "expected_updated_at": updated,
                "patch": {"title": "Patched title"},
            }),
        )
        .await;
    assert_eq!(patched["published"], json!(false));
    let operations = &patched["proposal"]["payload"];
    assert!(
        operations.to_string().contains("Patched title"),
        "{patched}"
    );
    // The stored entity is untouched until a reviewer approves the proposal.
    let after = env
        .call_ok(&writer, &session, "card_get", json!({"id": card_id}))
        .await;
    assert_eq!(after["card"]["title"], json!("Original title"));
}

#[tokio::test]
async fn review_tools_enforce_permissions_self_review_and_stale_versions() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;
    let reviewer = env.reviewer_token().await;
    let reviewer_session = env.session(&reviewer).await;

    let first = env
        .submit_batch(
            &writer,
            &session,
            json!([card_operation("$r1", "physics", "Review me")]),
        )
        .await;
    let first_proposal = &first["structuredContent"]["proposal"];
    let first_id = first_proposal["id"].as_str().expect("id").to_owned();
    let first_updated = first_proposal["updated_at"]
        .as_str()
        .expect("updated at")
        .to_owned();

    // The submitting token cannot approve its own work.
    env.call_refused(
        &writer,
        &session,
        "proposal_approve",
        json!({"id": first_id, "expected_updated_at": first_updated}),
    )
    .await;
    // A read-only token has no review capability.
    let reader = env.reader_token().await;
    let reader_session = env.session(&reader).await;
    env.call_refused(
        &reader,
        &reader_session,
        "proposal_approve",
        json!({"id": first_id, "expected_updated_at": first_updated}),
    )
    .await;

    let approved = env
        .call_ok(
            &reviewer,
            &reviewer_session,
            "proposal_approve",
            json!({"id": first_id, "expected_updated_at": first_updated}),
        )
        .await;
    assert_eq!(approved["approved"], json!(true));
    assert_eq!(approved["applied"], json!(1));
    assert_eq!(approved["proposal"]["status"], json!("approved"));

    // Nothing pending is left, so a stale timestamp is the only thing to check.
    let second = env
        .submit_batch(
            &writer,
            &session,
            json!([card_operation("$r2", "physics", "Reject me")]),
        )
        .await;
    let second_proposal = &second["structuredContent"]["proposal"];
    let second_id = second_proposal["id"].as_str().expect("id").to_owned();
    env.call_refused(
        &reviewer,
        &reviewer_session,
        "proposal_approve",
        json!({"id": second_id, "expected_updated_at": "1970-01-01T00:00:00.000000Z"}),
    )
    .await;
    // A rejection needs a note, so the schema refuses a missing one.
    let no_note = env
        .call_refused(
            &reviewer,
            &reviewer_session,
            "proposal_reject",
            json!({"id": second_id, "expected_updated_at": "1970-01-01T00:00:00.000000Z"}),
        )
        .await;
    assert!(
        no_note["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("note")),
        "{no_note}"
    );

    let rejected = env
        .call_ok(
            &reviewer,
            &reviewer_session,
            "proposal_reject",
            json!({
                "id": second_id,
                "expected_updated_at": second["structuredContent"]["proposal"]["updated_at"],
                "note": "The answer basis is too thin.",
            }),
        )
        .await;
    assert_eq!(rejected["rejected"], json!(true));
    assert_eq!(
        rejected["proposal"]["review_note"],
        json!("The answer basis is too thin.")
    );

    // Review scope is site-wide: the reviewer approves history too.
    let outside = env
        .submit_batch(
            &writer,
            &session,
            json!([card_operation("$r3", "history", "Any subject")]),
        )
        .await;
    let outside_proposal = &outside["structuredContent"]["proposal"];
    let outside_id = outside_proposal["id"].as_str().expect("id").to_owned();
    let outside_updated = outside_proposal["updated_at"].as_str().expect("at");
    let approved_outside = env
        .call_ok(
            &reviewer,
            &reviewer_session,
            "proposal_approve",
            json!({"id": outside_id, "expected_updated_at": outside_updated}),
        )
        .await;
    assert_eq!(approved_outside["approved"], json!(true));
}

#[tokio::test]
async fn publish_tool_requires_review_off_ownership_and_permission() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let publisher_session = env.session(&publisher).await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;

    let pending = env
        .submit_batch(
            &publisher,
            &publisher_session,
            json!([card_operation("$p1", "physics", "Publish me")]),
        )
        .await;
    let proposal = &pending["structuredContent"]["proposal"];
    let id = proposal["id"].as_str().expect("id").to_owned();
    assert_eq!(pending["structuredContent"]["published"], json!(false));

    // Review is still required, so direct publishing is refused.
    env.call_refused(
        &publisher,
        &publisher_session,
        "proposal_publish",
        json!({"id": id}),
    )
    .await;

    env.set_review_required(false).await;
    // Someone else's token cannot publish it, and gets the same answer as for a
    // proposal that does not exist.
    let foreign = env
        .call_refused(&writer, &session, "proposal_publish", json!({"id": id}))
        .await;
    assert!(
        foreign["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not found"))
    );

    let published = env
        .call_ok(
            &publisher,
            &publisher_session,
            "proposal_publish",
            json!({"id": id}),
        )
        .await;
    assert_eq!(published["published"], json!(true));
    assert_eq!(published["applied"], json!(1));

    let reader = env.reader_token().await;
    let reader_session = env.session(&reader).await;
    env.call_refused(
        &reader,
        &reader_session,
        "proposal_publish",
        json!({"id": id}),
    )
    .await;
    env.set_review_required(true).await;
}

#[tokio::test]
async fn content_audit_reports_missing_blobs_unparsed_and_unlinked_content() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let session = env.session(&publisher).await;

    let resource = json!({
        "op": "resource",
        "temp_ref": "$pdf",
        "data": {
            "id": "$pdf",
            "kind": "pdf",
            "title": "Unparsed textbook",
            "sha256": "22".repeat(32),
            "byte_size": 100,
            "page_count": 0,
            "width": null,
            "height": null,
            "license": null,
            "attribution_url": null,
            "attribution_notice": null,
            "sensitivity": "normal",
            "export_policy": "allow",
            "created_at": "2026-01-01T00:00:00.000000Z"
        }
    });
    let published = env
        .publish_batch(
            &publisher,
            &session,
            json!([
                resource,
                question_operation(
                    "$q",
                    "physics",
                    "Which quantity is conserved?",
                    None,
                    None,
                    "published"
                )
            ]),
        )
        .await;
    assert_eq!(published["published"], json!(true), "{published}");

    // An uploaded but unreferenced image is reported as unlinked.
    let ticket = env
        .upload_ticket(
            &publisher,
            &session,
            json!({"title": "Orphan figure", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let path = ticket["upload_path"].as_str().expect("path").to_owned();
    assert_eq!(
        env.put_upload(&publisher, &path, PNG_BYTES).await.status(),
        StatusCode::OK
    );

    // An image that a card, a group stem and a question really reference is
    // linked, so the audit must leave it alone.
    let linked_ticket = env
        .upload_ticket(
            &publisher,
            &session,
            json!({"title": "Linked figure", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let linked_path = linked_ticket["upload_path"]
        .as_str()
        .expect("path")
        .to_owned();
    let linked_bytes = png_of_size(PNG_BYTES.len() + 1);
    let stored = env
        .put_upload(&publisher, &linked_path, &linked_bytes)
        .await;
    assert_eq!(stored.status(), StatusCode::OK);
    let linked_id = json_body(stored).await["id"]
        .as_str()
        .expect("linked resource id")
        .to_owned();
    let linked = env
        .publish_batch(
            &publisher,
            &session,
            json!([
                exam_set_operation("$linked_exam", "physics", "Linked exam"),
                {
                    "op": "knowledge_card",
                    "temp_ref": "$linked_card",
                    "data": {
                        "id": "$linked_card",
                        "subject": "physics",
                        "title": "Linked figure card",
                        "topics": [],
                        "blocks": [{"type": "image", "resource_id": linked_id, "alt": "linked", "caption": null}],
                        "anchor_ids": [],
                        "status": "published",
                        "verification": "unchecked",
                        "unsure_count": 0,
                        "metadata": {},
                        "created_at": "2026-01-01T00:00:00.000000Z",
                        "updated_at": "2026-01-01T00:00:00.000000Z"
                    }
                },
                {
                    "op": "question_group",
                    "temp_ref": "$linked_group",
                    "data": {
                        "id": "$linked_group",
                        "exam_set_id": "$linked_exam",
                        "title": "Linked passage",
                        "shared_stem_blocks": [
                            {"type": "image", "resource_id": linked_id, "alt": "passage", "caption": null}
                        ]
                    }
                },
                question_operation(
                    "$linked_question",
                    "physics",
                    "Which structure is linked?",
                    Some("$linked_exam"),
                    Some("$linked_group"),
                    "published"
                )
            ]),
        )
        .await;
    assert_eq!(linked["published"], json!(true), "{linked}");

    let audit = env
        .call_ok(&publisher, &session, "content_audit", json!({"limit": 50}))
        .await;
    let issues = audit["issues"].as_array().expect("issues");
    for kind in [
        "missing_blob",
        "empty_parse",
        "unlinked_image",
        "missing_source",
    ] {
        assert!(
            issues.iter().any(|issue| issue["kind"] == json!(kind)),
            "missing {kind}: {audit}"
        );
    }
    assert_eq!(audit["truncated"], json!(false));
    assert!(
        !issues.iter().any(
            |issue| issue["kind"] == json!("unlinked_image") && issue["id"] == json!(linked_id)
        ),
        "a referenced image must not be reported as unlinked: {audit}"
    );

    // The reader token previews public content, so it sees the warehouse
    // issues — but the publisher's unreferenced private upload stays
    // invisible, so no `unlinked_image` issue appears for it.
    let reader = env.reader_token().await;
    let reader_session = env.session(&reader).await;
    let hidden = env
        .call_ok(&reader, &reader_session, "content_audit", json!({}))
        .await;
    let hidden_issues = hidden["issues"].as_array().expect("issues");
    assert_eq!(hidden_issues.len(), 3, "{hidden}");
    assert!(
        hidden_issues
            .iter()
            .any(|issue| issue["kind"] == json!("missing_blob")),
        "{hidden}"
    );
    assert!(
        !hidden_issues
            .iter()
            .any(|issue| issue["kind"] == json!("unlinked_image")),
        "a private upload must not leak into another account's audit: {hidden}"
    );
}

#[tokio::test]
async fn http_proposals_through_a_token_record_the_token_name() {
    let env = env().await;
    let writer = env.writer_token().await;
    let response = request(
        &env.app,
        Method::POST,
        "/api/proposals",
        json!({"operations": [card_operation("$h", "physics", "HTTP proposal")]}),
        &[(header::AUTHORIZATION.as_str(), format!("Bearer {writer}"))],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let proposal = json_body(response).await;
    assert_eq!(proposal["submitted_by"], json!("agent:writer"));
    assert_eq!(proposal["status"], json!("pending"));
}

#[tokio::test]
async fn remaining_tools_refuse_callers_without_access() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let publisher_session = env.session(&publisher).await;

    // One uploaded image plus one published question to point at.
    let ticket = env
        .upload_ticket(
            &publisher,
            &publisher_session,
            json!({"title": "Private figure", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let path = ticket["upload_path"].as_str().expect("path").to_owned();
    let stored = env.put_upload(&publisher, &path, PNG_BYTES).await;
    assert_eq!(stored.status(), StatusCode::OK);
    let resource_id = json_body(stored).await["id"]
        .as_str()
        .expect("resource id")
        .to_owned();
    let published = env
        .publish_batch(
            &publisher,
            &publisher_session,
            json!([question_operation(
                "$q",
                "physics",
                "Which law relates force and acceleration?",
                None,
                None,
                "published"
            )]),
        )
        .await;
    assert_eq!(published["published"], json!(true), "{published}");
    let question_id = env
        .state
        .with_db(|database| {
            Ok(database
                .connection()
                .query_row("SELECT id FROM question_cards", [], |row| {
                    row.get::<_, String>(0)
                })?)
        })
        .await
        .expect("question id");

    let outsider = env.reader_token().await;
    let outsider_session = env.session(&outsider).await;

    // A caller without preview access cannot read the private bytes.
    env.call_refused(
        &outsider,
        &outsider_session,
        "resource_read_content",
        json!({"resource_id": resource_id}),
    )
    .await;
    // Published questions are readable site-wide, so similarity search
    // works for the outsider too (and finds no neighbours here).
    let similar = env
        .call_ok(
            &outsider,
            &outsider_session,
            "question_find_similar",
            json!({"question_id": question_id}),
        )
        .await;
    assert_eq!(similar["questions"].as_array().map(Vec::len), Some(0));
    env.call_refused(
        &outsider,
        &outsider_session,
        "proposal_get",
        json!({"id": "01930000-0000-7000-8000-000000000000"}),
    )
    .await;

    // A read-only token may read the entity but may not patch it.
    let writer = env.writer_token().await;
    let writer_session = env.session(&writer).await;
    let search = env
        .call_ok(
            &writer,
            &writer_session,
            "card_search",
            json!({"q": "force and acceleration"}),
        )
        .await;
    assert!(
        search["hits"]
            .as_array()
            .is_some_and(|hits| !hits.is_empty())
    );
    env.call_refused(
        &outsider,
        &outsider_session,
        "entity_patch",
        json!({
            "kind": "question_card",
            "id": question_id,
            "patch": {"topics": ["changed"]},
        }),
    )
    .await;
}

#[tokio::test]
async fn narrowing_a_token_immediately_invalidates_its_upload_url() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;
    let ticket = env
        .upload_ticket(
            &writer,
            &session,
            json!({"title": "Narrowed", "kind": "image", "mime": "image/png", "max_bytes": 1024}),
        )
        .await;
    let path = ticket["upload_path"].as_str().expect("path").to_owned();

    let tokens = request(
        &env.app,
        Method::GET,
        "/api/auth/agent-tokens?all=true",
        json!({}),
        &[(header::COOKIE.as_str(), env.owner_cookie.clone())],
    )
    .await;
    assert_eq!(tokens.status(), StatusCode::OK);
    let listed = json_body(tokens).await;
    let token_id = listed["tokens"]
        .as_array()
        .expect("tokens")
        .iter()
        .find(|token| token["name"] == json!("writer"))
        .and_then(|token| token["id"].as_str())
        .expect("writer token id")
        .to_owned();

    let patched = request(
        &env.app,
        Method::PATCH,
        &format!("/api/auth/agent-tokens/{token_id}"),
        json!({"permissions": ["read", "write"]}),
        &[(header::COOKIE.as_str(), env.owner_cookie.clone())],
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK);

    // The URL is still unexpired and unused, but the live token lost `upload`.
    assert_eq!(
        env.put_upload(&writer, &path, PNG_BYTES).await.status(),
        StatusCode::FORBIDDEN
    );
}

/// A PNG payload of exactly `bytes` length that still passes the magic check.
fn png_of_size(bytes: usize) -> Vec<u8> {
    let mut buffer = vec![0_u8; bytes];
    let prefix = PNG_BYTES.len().min(bytes);
    buffer[..prefix].copy_from_slice(&PNG_BYTES[..prefix]);
    buffer
}

/// A question operation with explicit topics and numbering, so paging and
/// similarity tests control the display order.
fn topic_question(
    temp_ref: &str,
    subject: &str,
    stem: &str,
    topics: &[&str],
    question_no: u32,
    status: &str,
) -> Value {
    let mut operation = question_operation(temp_ref, subject, stem, None, None, status);
    operation["data"]["topics"] = json!(topics);
    operation["data"]["question_no"] = json!(question_no);
    operation
}

impl Env {
    /// Stored id of a named agent token.
    async fn token_id(&self, name: &str) -> String {
        let name = name.to_owned();
        self.state
            .with_db(move |database| {
                Ok(database.connection().query_row(
                    "SELECT id FROM agent_tokens WHERE name = ?1",
                    [name],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await
            .expect("token id")
    }

    /// A read-only learner account.
    async fn member_token(&self, name: &str, _subject: &str) -> String {
        let name = name.to_owned();
        self.state
            .with_db(move |database| {
                let connection = database.connection_mut();
                let now = Timestamp::now();
                let user = create_user(connection, &name, now)?;
                insert_credential(connection, &user, &name, "hash", Role::User, now)?;
                Ok(create_agent_token_for_user(
                    connection,
                    &user,
                    Some(&name),
                    permissions(&[AgentPermission::Read]),
                )?
                .token)
            })
            .await
            .expect("member token")
    }
}

#[tokio::test]
async fn revision_is_persisted_and_stales_the_previous_reviewer() {
    let env = env().await;
    let writer = env.writer_token().await;
    let writer_session = env.session(&writer).await;
    let reviewer = env.reviewer_token().await;
    let reviewer_session = env.session(&reviewer).await;

    let submitted = env
        .submit_batch(
            &writer,
            &writer_session,
            json!([card_operation("$c1", "physics", "Draft title")]),
        )
        .await;
    let proposal = &submitted["structuredContent"]["proposal"];
    let id = proposal["id"].as_str().expect("id").to_owned();
    let original_updated = proposal["updated_at"]
        .as_str()
        .expect("updated at")
        .to_owned();
    let original_target = proposal["target"]["knowledge_card"]
        .as_str()
        .expect("first target")
        .to_owned();
    assert_eq!(
        proposal["submitted_by_token_id"],
        json!(env.token_id("writer").await)
    );

    let revised = env
        .call_ok(
            &writer,
            &writer_session,
            "proposal_revise",
            json!({
                "id": id,
                "expected_updated_at": original_updated,
                "operations": [card_operation("$c1", "physics", "Revised title")],
            }),
        )
        .await;
    assert_eq!(revised["revised"], json!(true));
    let revised_updated = revised["proposal"]["updated_at"]
        .as_str()
        .expect("new updated at")
        .to_owned();
    assert!(revised_updated > original_updated);

    // Read the row back from the store: the tool echo is not the evidence.
    let fetched = env
        .call_ok(&writer, &writer_session, "proposal_get", json!({"id": id}))
        .await;
    let stored = &fetched["proposal"];
    assert_eq!(stored["status"], json!("pending"));
    let payload = stored["payload"].to_string();
    assert!(payload.contains("Revised title"), "{stored}");
    assert!(!payload.contains("Draft title"), "{stored}");
    assert_eq!(stored["updated_at"], json!(revised_updated));
    assert_eq!(stored["submitted_by"], json!("agent:writer"));
    assert_eq!(
        stored["submitted_by_token_id"],
        json!(env.token_id("writer").await)
    );
    let revised_target = stored["target"]["knowledge_card"]
        .as_str()
        .expect("revised target")
        .to_owned();
    assert_ne!(revised_target, original_target);

    // A reviewer holding the pre-revision timestamp must not approve.
    env.call_refused(
        &reviewer,
        &reviewer_session,
        "proposal_approve",
        json!({"id": id, "expected_updated_at": original_updated}),
    )
    .await;
    // The approval that does go through applies the new content.
    let approved = env
        .call_ok(
            &reviewer,
            &reviewer_session,
            "proposal_approve",
            json!({"id": id, "expected_updated_at": revised_updated}),
        )
        .await;
    assert_eq!(approved["approved"], json!(true), "{approved}");
    let card = env
        .call_ok(
            &writer,
            &writer_session,
            "card_get",
            json!({"id": revised_target}),
        )
        .await;
    assert_eq!(card["card"]["title"], json!("Revised title"));
    env.call_refused(
        &writer,
        &writer_session,
        "card_get",
        json!({"id": original_target}),
    )
    .await;
}

#[tokio::test]
async fn revision_moves_self_review_to_the_submitting_account() {
    let env = env().await;
    let first = env
        .mint(
            &env.moderator,
            "reviewer-first",
            &[
                AgentPermission::Read,
                AgentPermission::Write,
                AgentPermission::Review,
            ],
        )
        .await;
    let first_session = env.session(&first).await;
    let second = env
        .mint(
            &env.moderator,
            "reviewer-second",
            &[
                AgentPermission::Read,
                AgentPermission::Write,
                AgentPermission::Review,
            ],
        )
        .await;
    let second_session = env.session(&second).await;

    let submitted = env
        .submit_batch(
            &first,
            &first_session,
            json!([card_operation("$r", "physics", "First version")]),
        )
        .await;
    let proposal = &submitted["structuredContent"]["proposal"];
    let id = proposal["id"].as_str().expect("id").to_owned();
    let updated = proposal["updated_at"].as_str().expect("at").to_owned();
    let first_token = env.token_id("reviewer-first").await;
    let second_token = env.token_id("reviewer-second").await;
    assert_eq!(proposal["submitted_by_token_id"], json!(first_token));

    // Another token of the same account may revise it.
    let revised = env
        .call_ok(
            &second,
            &second_session,
            "proposal_revise",
            json!({
                "id": id,
                "expected_updated_at": updated,
                "operations": [card_operation("$r", "physics", "Second version")],
            }),
        )
        .await;
    let revised_updated = revised["proposal"]["updated_at"]
        .as_str()
        .expect("new at")
        .to_owned();
    let fetched = env
        .call_ok(&first, &first_session, "proposal_get", json!({"id": id}))
        .await;
    assert_eq!(
        fetched["proposal"]["submitted_by"],
        json!("agent:reviewer-second")
    );
    assert_eq!(
        fetched["proposal"]["submitted_by_token_id"],
        json!(second_token)
    );

    // The revising token is now the submitter and may not approve its own work.
    let self_review = env
        .call_refused(
            &second,
            &second_session,
            "proposal_approve",
            json!({"id": id, "expected_updated_at": revised_updated}),
        )
        .await;
    assert!(
        self_review["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not allowed to review")),
        "{self_review}"
    );
    // The ban follows the account, not the token: the first token may
    // not approve either, even though the second token submitted the
    // revision. An owner's token (another account) may.
    let same_account = env.call_refused(
        &first,
        &first_session,
        "proposal_approve",
        json!({"id": id, "expected_updated_at": revised_updated}),
    )
    .await;
    assert!(
        same_account["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not allowed to review")),
        "{same_account}"
    );
    let owner_token = env
        .mint(
            &env.owner,
            "owner-reviewer",
            &[AgentPermission::Read, AgentPermission::Review],
        )
        .await;
    let owner_session = env.session(&owner_token).await;
    let approved = env
        .call_ok(
            &owner_token,
            &owner_session,
            "proposal_approve",
            json!({"id": id, "expected_updated_at": revised_updated}),
        )
        .await;
    assert_eq!(approved["approved"], json!(true), "{approved}");
}

#[tokio::test]
async fn proposal_edits_need_write_permission() {
    let env = env().await;
    let writer = env.writer_token().await;
    let writer_session = env.session(&writer).await;

    let submitted = env
        .submit_batch(
            &writer,
            &writer_session,
            json!([card_operation("$own", "physics", "Owned draft")]),
        )
        .await;
    let proposal = &submitted["structuredContent"]["proposal"];
    let id = proposal["id"].as_str().expect("id").to_owned();
    let updated = proposal["updated_at"].as_str().expect("at").to_owned();

    // A read-only token of the same account may not edit the row it owns.
    let read_only = env
        .mint(
            &env.contributor,
            "read-only-same-account",
            &[AgentPermission::Read],
        )
        .await;
    let read_only_session = env.session(&read_only).await;
    let refused = env
        .call_refused(
            &read_only,
            &read_only_session,
            "proposal_withdraw",
            json!({"id": id, "expected_updated_at": updated}),
        )
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not found")),
        "{refused}"
    );
    env.call_refused(
        &read_only,
        &read_only_session,
        "proposal_revise",
        json!({
            "id": id,
            "expected_updated_at": updated,
            "operations": [card_operation("$own", "physics", "Read-only rewrite")],
        }),
    )
    .await;
    let fetched = env
        .call_ok(&writer, &writer_session, "proposal_get", json!({"id": id}))
        .await;
    assert_eq!(fetched["proposal"]["status"], json!("pending"));
    assert!(
        fetched["proposal"]["payload"]
            .to_string()
            .contains("Owned draft")
    );

    // Subject caps are gone: another write token of the same account may
    // revise and withdraw the history proposal.
    let outside = env
        .submit_batch(
            &writer,
            &writer_session,
            json!([card_operation("$hist", "history", "Outside the old cap")]),
        )
        .await;
    let outside_proposal = &outside["structuredContent"]["proposal"];
    let outside_id = outside_proposal["id"].as_str().expect("id").to_owned();
    let outside_updated = outside_proposal["updated_at"]
        .as_str()
        .expect("at")
        .to_owned();
    let editor = env
        .mint(
            &env.contributor,
            "editor",
            &[AgentPermission::Read, AgentPermission::Write],
        )
        .await;
    let editor_session = env.session(&editor).await;
    let revised = env
        .call_ok(
            &editor,
            &editor_session,
            "proposal_revise",
            json!({
                "id": outside_id,
                "expected_updated_at": outside_updated,
                "operations": [card_operation("$inside", "physics", "Revised title")],
            }),
        )
        .await;
    let revised_updated = revised["proposal"]["updated_at"]
        .as_str()
        .expect("at")
        .to_owned();
    let withdrawn = env
        .call_ok(
            &editor,
            &editor_session,
            "proposal_withdraw",
            json!({"id": outside_id, "expected_updated_at": revised_updated}),
        )
        .await;
    assert_eq!(withdrawn["withdrawn"], json!(true), "{withdrawn}");
    assert_eq!(withdrawn["proposal"]["status"], json!("withdrawn"));

    // The version guard is mandatory now.
    env.call_refused(
        &writer,
        &writer_session,
        "proposal_withdraw",
        json!({"id": id}),
    )
    .await;
}

#[tokio::test]
async fn http_bearer_proposals_enforce_the_media_blob_gate() {
    let env = env().await;
    let writer = env.writer_token().await;
    let missing_sha = "33".repeat(32);
    let operations = json!([
        image_resource_operation("$img", &missing_sha),
        {
            "op": "knowledge_card",
            "temp_ref": "$card",
            "data": {
                "id": "$card",
                "subject": "physics",
                "title": "HTTP figure",
                "topics": [],
                "blocks": [{"type": "image", "resource_id": "$img", "alt": "figure", "caption": null}],
                "anchor_ids": [],
                "status": "draft",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        }
    ]);

    // A token submission goes through the same media gate as /mcp.
    let refused = request(
        &env.app,
        Method::POST,
        "/api/proposals",
        json!({"operations": operations}),
        &[(header::AUTHORIZATION.as_str(), format!("Bearer {writer}"))],
    )
    .await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(refused).await;
    assert_eq!(body["error"]["code"], json!("validation_failed"), "{body}");
    assert!(
        body["error"]["details"].to_string().contains("media_blob"),
        "{body}"
    );

    // A browser session keeps the previous behaviour: offline bundle imports
    // register their blobs outside this gate.
    let accepted = request(
        &env.app,
        Method::POST,
        "/api/proposals",
        json!({"operations": operations}),
        &[(header::COOKIE.as_str(), env.owner_cookie.clone())],
    )
    .await;
    let status = accepted.status();
    let body = json_body(accepted).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn inline_upload_accepts_a_seven_mib_file_and_explains_the_cap() {
    use base64::Engine;

    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;

    let seven_mib = png_of_size(7 * 1024 * 1024);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&seven_mib);
    let uploaded = env
        .call_ok(
            &writer,
            &session,
            "resource_upload",
            json!({
                "title": "Seven MiB figure",
                "kind": "image",
                "mime": "image/png",
                "data_base64": encoded,
                "width": 1,
                "height": 1,
            }),
        )
        .await;
    assert_eq!(uploaded["resource"]["byte_size"], json!(7 * 1024 * 1024));

    // Above the documented 8 MiB cap the tool answers clearly instead of the
    // transport truncating the request.
    let nine_mib = png_of_size(9 * 1024 * 1024);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&nine_mib);
    let refused = env
        .call_refused(
            &writer,
            &session,
            "resource_upload",
            json!({
                "title": "Too large",
                "kind": "image",
                "mime": "image/png",
                "data_base64": encoded,
            }),
        )
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("8 MiB")),
        "{refused}"
    );

    // A body above the transport allowance is refused before dispatch.
    let huge = "x".repeat(17 * 1024 * 1024);
    let response = env
        .mcp_post(
            json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {"padding": huge}}),
            Some(&writer),
            Some(&session),
        )
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn upload_ticket_urls_are_absolute_only_for_trusted_transports() {
    let env = env().await;
    let writer = env.writer_token().await;
    let session = env.session(&writer).await;
    let body = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {
            "name": "resource_upload_begin",
            "arguments": {
                "title": "Origin check",
                "kind": "image",
                "mime": "image/png",
                "max_bytes": 1024,
            },
        },
    });

    // A public host without TLS gets no absolute URL: the agent must not be told
    // to send its bearer token over cleartext.
    let public = env
        .mcp_post_as(
            body.clone(),
            Some(&writer),
            Some(&session),
            "reinforce.example.org",
            &[],
        )
        .await;
    assert_eq!(public.status(), StatusCode::OK);
    let public = json_body(public).await;
    let result = public["result"]["structuredContent"].clone();
    let path = result["upload_path"].as_str().expect("path").to_owned();
    assert!(
        path.starts_with("/api/resources/upload-tickets/"),
        "{public}"
    );
    assert_eq!(result["upload_url"], json!(path));

    // Behind a TLS-terminating proxy the forwarded scheme is honoured.
    let proxied = env
        .mcp_post_as(
            body.clone(),
            Some(&writer),
            Some(&session),
            "reinforce.example.org",
            &[("x-forwarded-proto", "https")],
        )
        .await;
    let proxied = json_body(proxied).await;
    let proxied_result = &proxied["result"]["structuredContent"];
    assert_eq!(
        proxied_result["upload_url"],
        json!(format!(
            "https://reinforce.example.org{}",
            proxied_result["upload_path"]
                .as_str()
                .expect("proxied path")
        ))
    );

    // A forwarded http scheme on a public host is refused like plain http.
    let cleartext = env
        .mcp_post_as(
            body.clone(),
            Some(&writer),
            Some(&session),
            "reinforce.example.org",
            &[("x-forwarded-proto", "http")],
        )
        .await;
    let cleartext = json_body(cleartext).await;
    assert_eq!(
        cleartext["result"]["structuredContent"]["upload_url"],
        cleartext["result"]["structuredContent"]["upload_path"]
    );

    // Loopback keeps the plain-http absolute URL it always had.
    let loopback = env
        .mcp_post_as(body, Some(&writer), Some(&session), "127.0.0.1:3000", &[])
        .await;
    let loopback = json_body(loopback).await;
    assert!(
        loopback["result"]["structuredContent"]["upload_url"]
            .as_str()
            .is_some_and(
                |url| url.starts_with("http://127.0.0.1:3000/api/resources/upload-tickets/")
            ),
        "{loopback}"
    );
}

#[tokio::test]
async fn question_list_filters_before_it_pages() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let session = env.session(&publisher).await;

    // The display order lists the 295 history rows before the 5 physics
    // rows; subject caps no longer hide any of them from a reader token.
    let mut operations = Vec::new();
    for number in 1..=295_u32 {
        operations.push(topic_question(
            &format!("$h{number}"),
            "history",
            &format!("History question {number}"),
            &["needle"],
            number,
            "published",
        ));
    }
    for number in 296..=300_u32 {
        operations.push(topic_question(
            &format!("$p{number}"),
            "physics",
            &format!("Physics question {number}"),
            &["needle"],
            number,
            "published",
        ));
    }
    let published = env
        .publish_batch(&publisher, &session, json!(operations))
        .await;
    assert_eq!(published["applied"], json!(300), "{published}");

    let capped = env
        .mint(
            &env.contributor,
            "capped-list",
            &[AgentPermission::Read],
        )
        .await;
    let capped_session = env.session(&capped).await;
    let page = env
        .call_ok(
            &capped,
            &capped_session,
            "question_list",
            json!({"topic": "needle", "limit": 10}),
        )
        .await;
    assert_eq!(page["matching"], json!(300), "{page}");
    assert_eq!(page["questions"].as_array().map(Vec::len), Some(10));
    assert_eq!(page["has_more"], json!(true));
    assert!(
        page["questions"]
            .as_array()
            .is_some_and(|questions| questions
                .iter()
                .all(|question| question["subject"] == json!("history"))),
        "{page}"
    );

    // Paging counts visible matches only, and a huge offset must not overflow.
    let first_page = env
        .call_ok(
            &capped,
            &capped_session,
            "question_list",
            json!({"topic": "needle", "limit": 3, "offset": 0}),
        )
        .await;
    assert_eq!(first_page["matching"], json!(300));
    assert_eq!(first_page["returned"], json!(3));
    assert_eq!(first_page["has_more"], json!(true));
    let last_page = env
        .call_ok(
            &capped,
            &capped_session,
            "question_list",
            json!({"topic": "needle", "limit": 3, "offset": 298}),
        )
        .await;
    assert_eq!(last_page["returned"], json!(2));
    assert_eq!(last_page["has_more"], json!(false));
    let beyond = env
        .call_ok(
            &capped,
            &capped_session,
            "question_list",
            json!({"topic": "needle", "limit": 10, "offset": 9007199254740991_u64}),
        )
        .await;
    assert_eq!(beyond["returned"], json!(0));
    assert_eq!(beyond["matching"], json!(300));
    assert_eq!(beyond["has_more"], json!(false));

    // An uncapped caller sees the whole matching set.
    let all = env
        .call_ok(
            &publisher,
            &session,
            "question_list",
            json!({"topic": "needle", "limit": 200}),
        )
        .await;
    assert_eq!(all["matching"], json!(300));
    assert_eq!(all["returned"], json!(200));
    assert_eq!(all["has_more"], json!(true));
    let tail = env
        .call_ok(
            &publisher,
            &session,
            "question_list",
            json!({"topic": "needle", "limit": 10, "offset": 295}),
        )
        .await;
    assert_eq!(tail["returned"], json!(5));
    assert_eq!(tail["has_more"], json!(false));
}

#[tokio::test]
async fn question_similarity_matches_chinese_bigrams_across_the_catalogue() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let session = env.session(&publisher).await;

    let target_stem = "粒線體是細胞進行有氧呼吸的主要場所，能產生大量能量";
    let mut operations = Vec::new();
    for number in 1..=599_u32 {
        operations.push(topic_question(
            &format!("$f{number}"),
            "physics",
            &format!("Filler question number {number}"),
            &[],
            number,
            "published",
        ));
    }
    operations.push(topic_question(
        "$target",
        "physics",
        target_stem,
        &["細胞生物學"],
        600,
        "published",
    ));
    // A near-duplicate the Science-capped token cannot see.
    operations.push(topic_question(
        "$hidden",
        "history",
        "粒線體是細胞進行有氧呼吸的主要場所，能產生大量能量。",
        &[],
        601,
        "published",
    ));
    let published = env
        .publish_batch(&publisher, &session, json!(operations))
        .await;
    assert_eq!(published["applied"], json!(601), "{published}");

    let (target_id, hidden_id) = env
        .state
        .with_db(|database| {
            let mut statement = database.connection().prepare(
                "SELECT id, question_no FROM question_cards WHERE question_no IN (600, 601)",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let target = rows
                .iter()
                .find(|(_, number)| *number == 600)
                .map(|(id, _)| id.clone())
                .expect("target question");
            let hidden = rows
                .iter()
                .find(|(_, number)| *number == 601)
                .map(|(id, _)| id.clone())
                .expect("hidden question");
            Ok((target, hidden))
        })
        .await
        .expect("question ids");

    // A slightly different Chinese wording still ranks the stored question.
    let query = "粒線體是細胞進行有氧呼吸的主要場所，可產生大量能量";
    let similar = env
        .call_ok(
            &publisher,
            &session,
            "question_find_similar",
            json!({"text": query, "subject": "physics", "limit": 5}),
        )
        .await;
    let matches = similar["questions"].as_array().expect("matches");
    assert_eq!(matches.len(), 1, "{similar}");
    assert_eq!(matches[0]["id"], json!(target_id));
    assert_ne!(matches[0]["id"], json!(hidden_id));

    // The near-duplicate in another subject is found when that subject is named.
    let by_id = env
        .call_ok(
            &publisher,
            &session,
            "question_find_similar",
            json!({"question_id": target_id, "subject": "history", "limit": 5}),
        )
        .await;
    let matches = by_id["questions"].as_array().expect("matches");
    assert_eq!(matches.len(), 1, "{by_id}");
    assert_eq!(matches[0]["id"], json!(hidden_id));

    // Subject caps are gone: the reader token finds the history
    // near-duplicate by id and by text alike.
    let capped = env
        .mint(
            &env.contributor,
            "capped-similar",
            &[AgentPermission::Read],
        )
        .await;
    let capped_session = env.session(&capped).await;
    let capped_by_id = env
        .call_ok(
            &capped,
            &capped_session,
            "question_find_similar",
            json!({"question_id": target_id, "subject": "history", "limit": 5}),
        )
        .await;
    let by_id_matches = capped_by_id["questions"].as_array().expect("matches");
    assert_eq!(by_id_matches.len(), 1, "{capped_by_id}");
    assert_eq!(by_id_matches[0]["id"], json!(hidden_id));
    let capped_text = env
        .call_ok(
            &capped,
            &capped_session,
            "question_find_similar",
            json!({"text": query, "limit": 5}),
        )
        .await;
    let visible = capped_text["questions"].as_array().expect("matches");
    assert_eq!(visible.len(), 2, "{capped_text}");
    assert!(
        visible
            .iter()
            .any(|question| question["id"] == json!(target_id))
            && visible
                .iter()
                .any(|question| question["id"] == json!(hidden_id)),
        "{capped_text}"
    );
}

#[tokio::test]
async fn exam_set_get_hides_question_groups_without_readable_questions() {
    let env = env().await;
    let publisher = env.publisher_token().await;
    let session = env.session(&publisher).await;

    let mut open_question = topic_question(
        "$q_open",
        "physics",
        "Published member question",
        &[],
        1,
        "published",
    );
    open_question["data"]["exam_set_id"] = json!("$exam");
    open_question["data"]["question_group_id"] = json!("$open");
    let mut closed_question = topic_question(
        "$q_closed",
        "physics",
        "Draft member question",
        &[],
        2,
        "draft",
    );
    closed_question["data"]["exam_set_id"] = json!("$exam");
    closed_question["data"]["question_group_id"] = json!("$closed");
    let published = env
        .publish_batch(
            &publisher,
            &session,
            json!([
                exam_set_operation("$exam", "physics", "Group visibility"),
                group_operation("$open", "$exam", "Readable passage"),
                group_operation("$closed", "$exam", "Draft only passage"),
                open_question,
                closed_question
            ]),
        )
        .await;
    assert_eq!(published["applied"], json!(5), "{published}");

    let exam_id = env
        .state
        .with_db(|database| {
            Ok(database.connection().query_row(
                "SELECT id FROM exam_sets WHERE title = 'Group visibility'",
                [],
                |row| row.get::<_, String>(0),
            )?)
        })
        .await
        .expect("exam set id");

    let learner = env.member_token("learner", "physics").await;
    let learner_session = env.session(&learner).await;
    let exam = env
        .call_ok(
            &learner,
            &learner_session,
            "exam_set_get",
            json!({"id": exam_id}),
        )
        .await;
    let groups = exam["question_groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1, "{exam}");
    assert_eq!(groups[0]["title"], json!("Readable passage"));

    // A contributor still sees both groups.
    let full = env
        .call_ok(&publisher, &session, "exam_set_get", json!({"id": exam_id}))
        .await;
    assert_eq!(full["question_groups"].as_array().map(Vec::len), Some(2));
}
