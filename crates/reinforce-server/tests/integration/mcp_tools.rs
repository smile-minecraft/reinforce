//! End-to-end tests for the full MCP toolset, driven through the real
//! Streamable HTTP transport and a real token, so every tool is exercised the
//! way a remote agent calls it.

use std::collections::BTreeSet;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_core::auth::{
    AgentPermission, Role, ScopeKind, ScopeRole, create_user, insert_credential, set_setting,
    upsert_user_grant,
};
use reinforce_core::subject_groups_store::create_subject_group;
use reinforce_core::{SubjectGroupId, Timestamp, UserId};
use reinforce_server::auth::{create_agent_token_for_user, hash_token};
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

static TEST_SEQUENCE: AtomicUsize = AtomicUsize::new(0);
const OWNER_SETUP_TOKEN: &str = "mcp-tools-owner-token";
const OWNER_PASSWORD: &str = "mcp-tools-owner-password";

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
    science: SubjectGroupId,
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
        plugins: None,
    };
    let state = AppState::open(&config).await.expect("open state");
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

    let (contributor, outsider, moderator, science) = state
        .with_db({
            let owner = owner.clone();
            move |database| {
                let connection = database.connection_mut();
                let now = Timestamp::now();
                let science = create_subject_group(
                    connection,
                    None,
                    "Science",
                    &["physics".to_owned(), "chemistry".to_owned()],
                    0,
                    now,
                )?;
                create_subject_group(
                    connection,
                    None,
                    "Humanities",
                    &["history".to_owned()],
                    0,
                    now,
                )?;
                let contributor = create_user(connection, "contributor", now)?;
                insert_credential(connection, &contributor, "writer", "hash", Role::None, now)?;
                for subject in ["physics", "chemistry", "history"] {
                    upsert_user_grant(
                        connection,
                        &contributor,
                        ScopeKind::Subject,
                        subject,
                        ScopeRole::Contributor,
                        Some(&owner),
                        now,
                    )?;
                }
                let outsider = create_user(connection, "outsider", now)?;
                insert_credential(connection, &outsider, "outsider", "hash", Role::None, now)?;
                let moderator = create_user(connection, "moderator", now)?;
                insert_credential(connection, &moderator, "moderator", "hash", Role::None, now)?;
                upsert_user_grant(
                    connection,
                    &moderator,
                    ScopeKind::SubjectGroup,
                    &science.id.as_str(),
                    ScopeRole::Reviewer,
                    Some(&owner),
                    now,
                )?;
                Ok((contributor, outsider, moderator, science.id))
            }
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
        science,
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
        group: Option<&SubjectGroupId>,
    ) -> String {
        let user = user.clone();
        let name = name.to_owned();
        let permissions = permissions(items);
        let group = group.cloned();
        self.state
            .with_db(move |database| {
                Ok(create_agent_token_for_user(
                    database.connection(),
                    &user,
                    Some(&name),
                    permissions,
                    group.as_ref(),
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
                AgentPermission::Propose,
                AgentPermission::Upload,
                AgentPermission::Study,
            ],
            None,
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
                AgentPermission::Propose,
                AgentPermission::Publish,
                AgentPermission::Upload,
                AgentPermission::Study,
            ],
            None,
        )
        .await
    }

    /// Moderator token with review rights on the Science group only.
    async fn reviewer_token(&self) -> String {
        self.mint(
            &self.moderator,
            "reviewer",
            &[AgentPermission::Read, AgentPermission::Review],
            Some(&self.science),
        )
        .await
    }

    /// Token with read only: every write, review and study tool must refuse it.
    async fn reader_token(&self) -> String {
        self.mint(&self.outsider, "reader", &[AgentPermission::Read], None)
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
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(session) = session {
            builder = builder.header("mcp-session-id", session);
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
        init.headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .expect("session id")
            .to_owned()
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
            "status": "draft",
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
            None,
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
            };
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
