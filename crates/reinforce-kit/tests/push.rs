//! End-to-end `push` against a real invite-mode server on a loopback port.
//!
//! Every test starts `reinforce-server` with a temporary database and blob
//! store, creates the owner and one agent token, then runs the built
//! `reinforce-kit` binary against it. Nothing here talks to a remote server or
//! to the real keychain: the token always comes from `REINFORCE_TOKEN`, and
//! `login`/`logout` are covered by unit tests with an in-memory store.

mod support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use support::*;

const OWNER_SETUP_TOKEN: &str = "push-owner-setup-token";
const OWNER_PASSWORD: &str = "owner-password";
const MEMBER_PASSWORD: &str = "member-password";

/// Injection points for the two interruption tests. Each fault fires once.
#[derive(Default)]
struct Fault(AtomicU8);

const FAULT_NONE: u8 = 0;
const FAULT_PROPOSAL_AFTER_APPLY: u8 = 1;
const FAULT_PROPOSAL_BEFORE_APPLY: u8 = 2;
const FAULT_UPLOAD_AFTER_APPLY: u8 = 3;

async fn fault_layer(State(fault): State<Arc<Fault>>, request: Request, next: Next) -> Response {
    let mode = fault.0.load(Ordering::SeqCst);
    let path = request.uri().path().to_owned();
    let target = request.method() == axum::http::Method::POST
        && match mode {
            FAULT_PROPOSAL_AFTER_APPLY | FAULT_PROPOSAL_BEFORE_APPLY => path == "/api/proposals",
            FAULT_UPLOAD_AFTER_APPLY => path == "/api/resources/upload",
            _ => false,
        };
    if !target {
        return next.run(request).await;
    }
    fault.0.store(FAULT_NONE, Ordering::SeqCst);
    if mode == FAULT_PROPOSAL_BEFORE_APPLY {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    // The handler already committed; the client only loses the response.
    let _applied = next.run(request).await;
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

struct Harness {
    state: AppState,
    origin: String,
    token: String,
    owner_cookie: String,
    member_cookie: String,
    fault: Arc<Fault>,
    server: tokio::task::JoinHandle<()>,
    directory: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Harness {
    async fn start(review_required: bool) -> Self {
        let directory = tempdir("push-server");
        let config = ServeArgs {
            host: "127.0.0.1".to_owned(),
            port: 0,
            db: directory.path().join("reinforce.db"),
            blobs: directory.path().join("blobs"),
            fonts: directory.path().join("fonts"),
            auth: AuthMode::Invite,
            demo: false,
        };
        let state = AppState::open(&config).await.expect("open state");
        let _group_id = state
            .with_db(|database| {
                let group = reinforce_core::subject_groups_store::create_subject_group(
                    database.connection(),
                    None,
                    "Medicine",
                    &["physiology".to_owned()],
                    0,
                    None,
                    reinforce_core::Timestamp::now(),
                )?;
                Ok(group.id.as_str().to_owned())
            })
            .await
            .expect("subject group");
        let setup_hash = reinforce_server::auth::hash_token(OWNER_SETUP_TOKEN);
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
            .expect("setup token");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("address"));
        let fault = Arc::new(Fault::default());
        let app = reinforce_server::app(state.clone())
            .layer(middleware::from_fn_with_state(fault.clone(), fault_layer));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let mut harness = Self {
            state,
            origin,
            token: String::new(),
            owner_cookie: String::new(),
            member_cookie: String::new(),
            fault,
            server,
            directory,
        };
        harness.owner_cookie = harness.owner_login().await;
        harness.set_review_required(review_required).await;
        harness.member_cookie = harness.register_member().await;
        // Tokens act for their account. Approvals use the owner's session,
        // so the push token belongs to a different (contributor) account:
        // self-review is blocked by account identity in the v2 model.
        harness.token = harness.member_token().await;
        harness
    }

    async fn owner_login(&self) -> String {
        let setup = json!({
            "token": OWNER_SETUP_TOKEN,
            "username": "owner",
            "password": OWNER_PASSWORD
        });
        let (status, _, _) = http(
            "POST",
            &format!("{}/api/auth/owner/setup", self.origin),
            Some(setup),
            None,
            None,
        )
        .await;
        assert_eq!(status, 200, "owner setup");
        let (status, _, cookie) = http(
            "POST",
            &format!("{}/api/auth/login", self.origin),
            Some(json!({"username": "owner", "password": OWNER_PASSWORD})),
            None,
            None,
        )
        .await;
        assert_eq!(status, 200, "owner login");
        cookie.expect("owner cookie")
    }

    async fn set_review_required(&self, required: bool) {
        let (status, _, _) = http(
            "PUT",
            &format!("{}/api/settings", self.origin),
            Some(json!({"review_required": required})),
            Some(&self.owner_cookie),
            None,
        )
        .await;
        assert_eq!(status, 200, "settings");
    }

    async fn register_member(&self) -> String {
        // Global roles replaced subject grants: the pusher is a site-wide
        // contributor, bounded only by its token capabilities.
        let (status, invite, _) = http(
            "POST",
            &format!("{}/api/auth/invites", self.origin),
            Some(json!({"role": "contributor"})),
            Some(&self.owner_cookie),
            None,
        )
        .await;
        assert_eq!(status, 200, "invite: {invite}");
        let code = invite["code"].as_str().expect("invite code").to_owned();
        let (status, body, _) = http(
            "POST",
            &format!("{}/api/auth/register", self.origin),
            Some(json!({
                "invite_code": code,
                "username": "member",
                "password": MEMBER_PASSWORD
            })),
            None,
            None,
        )
        .await;
        assert_eq!(status, 200, "register: {body}");
        let (status, _, cookie) = http(
            "POST",
            &format!("{}/api/auth/login", self.origin),
            Some(json!({"username": "member", "password": MEMBER_PASSWORD})),
            None,
            None,
        )
        .await;
        assert_eq!(status, 200, "member login");
        cookie.expect("member cookie")
    }

    async fn create_token_with(&self, cookie: &str, permissions: &[&str]) -> String {
        let (status, body, _) = http(
            "POST",
            &format!("{}/api/auth/agent-tokens", self.origin),
            Some(json!({ "name": "kit-bot", "permissions": permissions })),
            Some(cookie),
            None,
        )
        .await;
        assert_eq!(status, 200, "create token: {body}");
        body["token"].as_str().expect("token").to_owned()
    }

    async fn create_token(&self, cookie: &str) -> String {
        // Publishing the workspace needs `publish`. Without it the server
        // treats a batch as a private direct write, which is not the review
        // flow these tests follow.
        self.create_token_with(cookie, &["read", "write", "upload", "publish"])
            .await
    }

    async fn member_token(&self) -> String {
        self.create_token(&self.member_cookie.clone()).await
    }

    async fn settings(&self) -> Value {
        let (status, body, _) = http(
            "GET",
            &format!("{}/api/settings", self.origin),
            None,
            Some(&self.owner_cookie),
            None,
        )
        .await;
        assert_eq!(status, 200, "settings: {body}");
        body
    }

    async fn proposal_total(&self) -> usize {
        self.proposals("pending").await.len()
            + self.proposals("approved").await.len()
            + self.proposals("rejected").await.len()
    }

    /// The operations recorded in the single pending intent, if any.
    fn pending_intent_operations(workspace: &Path) -> Vec<Value> {
        let text = fs::read_to_string(workspace.join(".kit/state.json")).expect("state file");
        let state: Value = serde_json::from_str(&text).expect("state json");
        let mut operations = Vec::new();
        for server in state["servers"].as_object().expect("servers").values() {
            for intent in server["intents"].as_object().expect("intents").values() {
                operations.extend(intent["operations"].as_array().cloned().unwrap_or_default());
            }
        }
        operations
    }

    fn kit(&self, workspace: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
            .current_dir(workspace)
            .env("REINFORCE_TOKEN", &self.token)
            .env(
                "REINFORCE_KIT_CONFIG",
                self.directory.path().join("kit-config.json"),
            )
            .args(args)
            .output()
            .expect("run reinforce-kit")
    }

    fn push(&self, workspace: &Path) -> Output {
        self.kit(
            workspace,
            &["push", ".", "--server", &self.origin, "--json"],
        )
    }

    fn status(&self, workspace: &Path) -> Output {
        self.kit(
            workspace,
            &["status", ".", "--server", &self.origin, "--json"],
        )
    }

    fn pull_status(&self, workspace: &Path) -> Output {
        self.kit(
            workspace,
            &["pull-status", ".", "--server", &self.origin, "--json"],
        )
    }

    async fn proposals(&self, status: &str) -> Vec<Value> {
        let (code, body, _) = http(
            "GET",
            &format!("{}/api/proposals?status={status}", self.origin),
            None,
            None,
            Some(&self.token),
        )
        .await;
        assert_eq!(code, 200, "list proposals: {body}");
        body.as_array().cloned().unwrap_or_default()
    }

    async fn approve(&self, proposal: &str) {
        let (status, body, _) = http(
            "POST",
            &format!("{}/api/proposals/{proposal}/approve", self.origin),
            Some(json!({"promote_verified": false})),
            Some(&self.owner_cookie),
            None,
        )
        .await;
        assert_eq!(status, 200, "approve: {body}");
    }

    async fn reject(&self, proposal: &str, note: &str) {
        let (status, body, _) = http(
            "POST",
            &format!("{}/api/proposals/{proposal}/reject", self.origin),
            Some(json!({"review_note": note})),
            Some(&self.owner_cookie),
            None,
        )
        .await;
        assert_eq!(status, 200, "reject: {body}");
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body, _) = http(
            "GET",
            &format!("{}{path}", self.origin),
            None,
            None,
            Some(&self.token),
        )
        .await;
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    }

    /// A remote edit made by a separate proposal, approved immediately.
    async fn edit_remote_card(&self, id: &str, title: &str) {
        let batch = json!({"operations": [{
            "op": "knowledge_card",
            "data": {
                "id": id,
                "subject": "physiology",
                "topics": [],
                "title": title,
                "blocks": [{"type": "markdown", "text": "remote edit"}],
                "anchor_ids": [],
                "status": "draft",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        }]});
        let (status, body, _) = http(
            "POST",
            &format!("{}/api/proposals", self.origin),
            Some(batch),
            None,
            Some(&self.token),
        )
        .await;
        assert_eq!(status, 200, "remote edit: {body}");
        // A new public row waits for review. Editing a row that is already
        // public is a direct write and is already applied.
        if body["status"] == "pending" {
            let proposal = body["id"].as_str().expect("proposal id").to_owned();
            self.approve(&proposal).await;
        } else {
            assert_eq!(
                body["status"], "approved",
                "a public edit applies directly: {body}"
            );
        }
    }

    async fn resource_count(&self) -> i64 {
        self.state
            .with_db(|database| {
                let count = database
                    .connection()
                    .query_row("SELECT COUNT(*) FROM resources", [], |row| row.get(0))
                    .map_err(reinforce_core::Error::from)?;
                Ok(count)
            })
            .await
            .expect("count resources")
    }
}

/// An optional request header value.
type Header<'a> = Option<&'a str>;

/// One blocking HTTP call against the test server.
async fn http(
    method: &str,
    url: &str,
    body: Option<Value>,
    cookie: Header<'_>,
    token: Header<'_>,
) -> (u16, Value, Option<String>) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    macro_rules! headers {
        ($request:expr) => {{
            let mut request = $request.header("content-type", "application/json");
            if let Some(cookie) = cookie {
                request = request.header("cookie", cookie);
            }
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            request
        }};
    }
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let sent = match method {
        "GET" => headers!(agent.get(url)).call(),
        "POST" => headers!(agent.post(url)).send(payload.as_bytes()),
        "PUT" => headers!(agent.put(url)).send(payload.as_bytes()),
        _ => panic!("unsupported method {method}"),
    };
    let response = match sent {
        Ok(response) => response,
        Err(error) => panic!("{method} {url}: {error}"),
    };
    let status = response.status().as_u16();
    let cookie = response
        .headers()
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or_default().to_owned());
    let mut response = response;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_vec()
        .unwrap_or_default();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, cookie)
}

fn fixture(directory: &tempfile::TempDir) -> std::path::PathBuf {
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    workspace
}

fn push_json(output: &Output) -> Value {
    stdout_json(output)
}

fn card_id(workspace: &Path, key: &str) -> String {
    // The compiled id is deterministic; read it back through a build-free check
    // by running the binary once is unnecessary. Derive it from the same rules
    // the kit uses instead: namespace + kind + key.
    let manifest =
        fs::read_to_string(workspace.join("reinforce-workspace.toml")).expect("manifest");
    let namespace = manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("namespace = \""))
        .and_then(|value| value.strip_suffix('"'))
        .expect("namespace")
        .to_owned();
    let created_at = manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("created_at = \""))
        .and_then(|value| value.strip_suffix('"'))
        .expect("created_at")
        .to_owned();
    let created_at: reinforce_core::Timestamp = created_at.parse().expect("timestamp");
    let datetime = created_at.as_datetime();
    let millis = datetime.unix_timestamp() * 1_000 + i64::from(datetime.nanosecond() / 1_000_000);
    let namespace: uuid::Uuid = namespace.parse().expect("uuid");
    reinforce_kit::id::stable_id(&namespace, millis, "card", key).to_string()
}

/// Replaces a line in an entity file and fails if the old text is absent.
fn edit(path: &Path, from: &str, to: &str) {
    let body = fs::read_to_string(path).expect("read entity");
    let next = body.replace(from, to);
    assert_ne!(body, next, "{} must contain {from:?}", path.display());
    fs::write(path, next).expect("write entity");
}

fn assert_no_token_anywhere(token: &str, workspace: &Path, output: &Output) {
    for (label, bytes) in [
        ("stdout", output.stdout.as_slice()),
        ("stderr", output.stderr.as_slice()),
    ] {
        assert!(
            !String::from_utf8_lossy(bytes).contains(token),
            "the token must not appear on {label}"
        );
    }
    let mut stack = vec![workspace.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(&directory).expect("read workspace") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let bytes = fs::read(&path).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(token),
                "{} must not contain the token",
                path.display()
            );
        }
    }
}

fn proposal_ids(json: &Value) -> Vec<String> {
    json["batches"]
        .as_array()
        .map(|batches| {
            batches
                .iter()
                .filter_map(|batch| batch["proposal"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_uploads_review_reads_back_and_never_resends() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-first");
    let workspace = fixture(&directory);

    let output = server.push(&workspace);
    assert_eq!(output.status.code(), Some(0), "push: {output:?}");
    let json = push_json(&output);
    assert_eq!(json["ok"], true, "push json: {json}");
    assert_eq!(json["status"], "pending", "push json: {json}");
    assert_eq!(json["uploaded"], 2, "two image blobs: {json}");
    assert!(!json["batches"].as_array().expect("batches").is_empty());
    assert_no_token_anywhere(&server.token, &workspace, &output);

    // Nothing has been applied yet: the proposals wait for review.
    let pending = server.proposals("pending").await;
    let ids = proposal_ids(&json);
    assert_eq!(pending.len(), ids.len(), "one pending proposal per batch");
    let entities: Vec<String> = pending
        .iter()
        .flat_map(|proposal| {
            proposal["payload"]["operations"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|operation| operation["id"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        entities.len(),
        20,
        "the 18 workspace entities plus the two private uploads the public batch carries: {entities:?}"
    );

    // The same content is not submitted twice while it is pending.
    let again = server.push(&workspace);
    assert_eq!(again.status.code(), Some(0), "second push: {again:?}");
    assert!(
        push_json(&again)["batches"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "a pending proposal must not be resent: {again:?}"
    );
    assert_eq!(server.proposals("pending").await.len(), ids.len());

    for id in &ids {
        server.approve(id).await;
    }
    let status = server.status(&workspace);
    assert_eq!(status.status.code(), Some(0), "status: {status:?}");
    let status = push_json(&status);
    assert_eq!(status["status"], "up-to-date", "status: {status}");
    assert_eq!(status["unchanged"], 20, "every entity matches: {status}");

    // A third push has nothing to do and creates no proposal.
    let third = server.push(&workspace);
    assert_eq!(third.status.code(), Some(0), "third push: {third:?}");
    let third = push_json(&third);
    assert!(third["batches"].as_array().is_none_or(Vec::is_empty));
    assert_eq!(third["uploaded"], 0);
    // Two images were uploaded and the PDF is metadata only; the row for the
    // PDF exists once its proposal is approved, and there is never a duplicate.
    assert_eq!(server.resource_count().await, 3, "no duplicate resources");

    // Group questions and image references survived the round trip.
    let cards = server
        .get("/api/knowledge_cards?subject=physiology&limit=200")
        .await;
    assert_eq!(cards.as_array().expect("cards").len(), 4);
    let questions = server
        .get("/api/questions?subject=physiology&limit=200")
        .await;
    assert_eq!(questions.as_array().expect("questions").len(), 3);
    for question in questions.as_array().expect("questions") {
        let blocks = question["stem_blocks"].as_array().expect("stem blocks");
        if blocks.iter().any(|block| block["type"] == "image") {
            let resource = blocks
                .iter()
                .find_map(|block| block["resource_id"].as_str())
                .expect("image resource id");
            let stored = server.get(&format!("/api/resources/{resource}")).await;
            assert_eq!(stored["kind"], "image");
        }
    }
    let groups = server.get("/api/question_groups?limit=200").await;
    assert!(groups.is_array());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_changed_card_is_sent_and_updates_the_same_id() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-one-card");
    let workspace = fixture(&directory);
    let first = server.push(&workspace);
    assert_eq!(first.status.code(), Some(0), "first push: {first:?}");
    for id in proposal_ids(&push_json(&first)) {
        server.approve(&id).await;
    }
    assert_eq!(server.proposals("pending").await.len(), 0);
    let before = server.proposals("approved").await.len();

    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"Updated Membrane basics\"",
    );
    let pushed = server.push(&workspace);
    assert_eq!(pushed.status.code(), Some(0), "push: {pushed:?}");
    let json = push_json(&pushed);
    let batches = json["batches"].as_array().expect("batches");
    assert_eq!(batches.len(), 1, "exactly one proposal: {json}");
    assert_eq!(batches[0]["operations"], 1, "exactly one operation: {json}");
    assert_eq!(batches[0]["entities"], json!(["card/basics"]));
    assert_eq!(json["uploaded"], 0);
    assert_eq!(
        batches[0]["status"], "approved",
        "editing published content applies directly: {json}"
    );
    assert_eq!(
        server.proposals("approved").await.len(),
        before + 1,
        "one proposal was added"
    );
    let card = server
        .get(&format!(
            "/api/knowledge_cards/{}",
            card_id(&workspace, "basics")
        ))
        .await;
    assert!(
        card["title"]
            .as_str()
            .is_some_and(|title| title.starts_with("Updated ")),
        "the same id now holds the new title: {card}"
    );
    let status = server.status(&workspace);
    assert_eq!(push_json(&status)["unchanged"], 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_sends_nothing_and_a_remote_only_change_is_skipped() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-conflict");
    let workspace = fixture(&directory);
    let first = server.push(&workspace);
    for id in proposal_ids(&push_json(&first)) {
        server.approve(&id).await;
    }
    let approved = server.proposals("approved").await.len();
    let id = card_id(&workspace, "basics");

    // Remote edit only: the local file is untouched, so push skips it.
    server.edit_remote_card(&id, "Remote only").await;
    let skipped = server.push(&workspace);
    assert_eq!(
        skipped.status.code(),
        Some(0),
        "remote-only push: {skipped:?}"
    );
    let json = push_json(&skipped);
    assert!(
        json["batches"].as_array().is_none_or(Vec::is_empty),
        "nothing to send: {json}"
    );
    assert!(
        json["remote_changes"]
            .as_array()
            .is_some_and(|changes| changes
                .iter()
                .any(|change| change["entity"] == "card/basics")),
        "the remote change is reported: {json}"
    );
    let card = server.get(&format!("/api/knowledge_cards/{id}")).await;
    assert_eq!(
        card["title"], "Remote only",
        "the local copy never overwrote it"
    );

    // Both sides changed: exit 4 and not a single request that writes.
    server.edit_remote_card(&id, "Remote again").await;
    let proposals_before = server.proposals("approved").await.len();
    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"Local again\"",
    );
    let conflicted = server.push(&workspace);
    assert_eq!(
        conflicted.status.code(),
        Some(4),
        "conflict: {conflicted:?}"
    );
    let json = push_json(&conflicted);
    assert_eq!(json["status"], "conflict");
    assert!(
        json["conflicts"]
            .as_array()
            .is_some_and(|conflicts| conflicts
                .iter()
                .any(|change| change["entity"] == "card/basics")),
        "{json}"
    );
    assert_eq!(
        server.proposals("approved").await.len(),
        proposals_before,
        "no proposal was submitted"
    );
    let card = server.get(&format!("/api/knowledge_cards/{id}")).await;
    assert_eq!(card["title"], "Remote again");
    assert!(approved > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_uploads_and_proposals_converge_without_duplicates() {
    // 1. The server stores the blob, the client never sees the answer.
    let server = Harness::start(true).await;
    let directory = tempdir("push-interrupt-upload");
    let workspace = fixture(&directory);
    server
        .fault
        .0
        .store(FAULT_UPLOAD_AFTER_APPLY, Ordering::SeqCst);
    let failed = server.push(&workspace);
    assert_eq!(
        failed.status.code(),
        Some(3),
        "upload interruption: {failed:?}"
    );
    let retried = server.push(&workspace);
    assert_eq!(retried.status.code(), Some(0), "retry: {retried:?}");
    // Two blobs exist; the metadata-only PDF row waits for approval, so a
    // duplicate upload would show up as a fourth row.
    assert_eq!(server.resource_count().await, 2, "no duplicate resources");

    // 2. The server stores the proposal, the client never sees the answer; the
    // rerun must adopt it instead of submitting the same content again.
    let server = Harness::start(true).await;
    let directory = tempdir("push-interrupt-proposal");
    let workspace = fixture(&directory);
    server
        .fault
        .0
        .store(FAULT_PROPOSAL_AFTER_APPLY, Ordering::SeqCst);
    let failed = server.push(&workspace);
    assert_eq!(
        failed.status.code(),
        Some(3),
        "proposal interruption: {failed:?}"
    );
    let reached = server.proposals("pending").await;
    assert_eq!(reached.len(), 1, "the batch reached the server");
    let reached_id = reached[0]["id"].as_str().expect("id").to_owned();
    assert_eq!(server.proposal_total().await, 1);
    let retried = server.push(&workspace);
    assert_eq!(retried.status.code(), Some(0), "retry: {retried:?}");
    let json = push_json(&retried);
    assert!(
        json["proposals"]
            .as_array()
            .is_some_and(|proposals| proposals
                .iter()
                .any(|proposal| proposal["id"] == json!(reached_id))),
        "the interrupted batch is adopted during reconciliation, not resubmitted: {json}"
    );
    assert!(
        json["batches"].as_array().is_none_or(Vec::is_empty),
        "nothing is submitted twice: {json}"
    );
    assert_eq!(
        server.proposal_total().await,
        1,
        "exactly one proposal exists, never a duplicate: {json}"
    );

    // A third run writes nothing and the state is stable.
    let third = server.push(&workspace);
    assert_eq!(third.status.code(), Some(0), "third push: {third:?}");
    let third = push_json(&third);
    assert!(third["batches"].as_array().is_none_or(Vec::is_empty));
    assert_eq!(third["uploaded"], 0);
    assert_eq!(server.proposal_total().await, 1, "no further proposals");
    let status = server.status(&workspace);
    assert_eq!(status.status.code(), Some(0), "status: {status:?}");
    assert_eq!(push_json(&status)["status"], "pending");
    assert!(
        push_json(&status)["pending"]
            .as_array()
            .is_some_and(|pending| pending.len() == 1),
        "the proposal stays recorded: {status:?}"
    );

    // 3. Nothing reached the server at all: the same batch is submitted once.
    let server = Harness::start(true).await;
    let directory = tempdir("push-interrupt-before");
    let workspace = fixture(&directory);
    server
        .fault
        .0
        .store(FAULT_PROPOSAL_BEFORE_APPLY, Ordering::SeqCst);
    let failed = server.push(&workspace);
    assert_eq!(failed.status.code(), Some(3), "before apply: {failed:?}");
    assert_eq!(server.proposals("pending").await.len(), 0);
    let retried = server.push(&workspace);
    assert_eq!(retried.status.code(), Some(0), "retry: {retried:?}");
    let sent = push_json(&retried)["batches"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    assert!(sent > 0);
    assert_eq!(
        server.proposal_total().await,
        sent,
        "every intended batch is sent exactly once"
    );
    let third = server.push(&workspace);
    assert_eq!(third.status.code(), Some(0), "third push: {third:?}");
    assert!(
        push_json(&third)["batches"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert_eq!(server.proposal_total().await, sent, "no new proposal");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejection_keeps_its_reason_and_unchanged_content_is_not_resent() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-reject");
    let workspace = fixture(&directory);
    let first = server.push(&workspace);
    assert_eq!(first.status.code(), Some(0), "push: {first:?}");
    let ids = proposal_ids(&push_json(&first));
    assert_eq!(ids.len(), 1, "the whole batch is one proposal");
    server.reject(&ids[0], "Please cite the source.").await;

    let pulled = server.pull_status(&workspace);
    assert_eq!(pulled.status.code(), Some(0), "pull-status: {pulled:?}");
    let json = push_json(&pulled);
    assert_eq!(json["status"], "rejected");
    assert!(
        json["rejected"].as_array().is_some_and(|rejected| rejected
            .iter()
            .any(|item| item["note"] == "Please cite the source.")),
        "the review note is reported: {json}"
    );
    let human = server.kit(
        &workspace,
        &["pull-status", ".", "--server", &server.origin],
    );
    assert!(
        String::from_utf8_lossy(&human.stderr).contains("Please cite the source."),
        "the review note is shown to a human too: {human:?}"
    );

    // Content unchanged since the rejection: nothing is resubmitted, and the
    // run says so instead of claiming the workspace is in sync.
    let resend = server.push(&workspace);
    assert_eq!(resend.status.code(), Some(0), "push: {resend:?}");
    let json = push_json(&resend);
    assert_eq!(json["status"], "rejected", "{json}");
    assert!(
        json["batches"].as_array().is_none_or(Vec::is_empty),
        "a rejected, unchanged proposal is not resent: {json}"
    );
    let human = server.kit(&workspace, &["push", ".", "--server", &server.origin]);
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(
        !stderr.contains("already in sync"),
        "a rejected workspace is not reported as synced: {stderr}"
    );
    assert!(stderr.contains("rejected"), "{stderr}");

    // Editing one member revives the whole unpublished batch: the card cannot
    // be sent without the anchors and entities it references.
    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"Membrane basics, now cited\"",
    );
    let resend = server.push(&workspace);
    assert_eq!(resend.status.code(), Some(0), "push after edit: {resend:?}");
    let json = push_json(&resend);
    let batches = json["batches"].as_array().expect("batches");
    assert_eq!(batches.len(), 1, "one corrected batch: {json}");
    assert_eq!(
        batches[0]["entities"].as_array().map(Vec::len),
        Some(18),
        "every unpublished member of the rejected proposal travels again: {json}"
    );
    let new_id = batches[0]["proposal"].as_str().expect("id").to_owned();
    assert!(!ids.contains(&new_id));
    server.approve(&new_id).await;
    let status = server.status(&workspace);
    assert_eq!(push_json(&status)["status"], "up-to-date");
    assert_eq!(push_json(&status)["unchanged"], 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_publish_token_publishes_without_review() {
    let mut server = Harness::start(false).await;
    // Direct publishing needs review to be off and a token that may both
    // write and publish. The owner can edit any public row, so the batch is
    // applied immediately instead of waiting in the review queue.
    assert_eq!(server.settings().await["review_required"], false);
    server.token = server
        .create_token_with(
            &server.owner_cookie.clone(),
            &["read", "write", "upload", "publish"],
        )
        .await;
    let directory = tempdir("push-direct");
    let workspace = fixture(&directory);
    let output = server.push(&workspace);
    assert_eq!(output.status.code(), Some(0), "push: {output:?}");
    let json = push_json(&output);
    assert_eq!(json["uploaded"], 2);
    for batch in json["batches"].as_array().expect("batches") {
        assert_eq!(batch["status"], "approved", "directly published: {batch}");
    }
    assert_eq!(server.proposals("pending").await.len(), 0);
    // The final status is settled immediately: every entity matches, nothing
    // waits for review, and a later edit is a single update.
    let status = push_json(&server.status(&workspace));
    assert_eq!(status["status"], "up-to-date", "{status}");
    assert_eq!(status["unchanged"], 20, "{status}");
    assert!(
        status["notes"].as_array().is_none_or(|notes| notes
            .iter()
            .all(|note| !note.as_str().unwrap_or_default().contains("waiting"))),
        "a directly published batch leaves nothing waiting: {status}"
    );
    assert!(status["pending"].as_array().is_none_or(Vec::is_empty));

    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"Published edit\"",
    );
    // The run that publishes the edit is `done`, in JSON and for a human: the
    // change was sent, not skipped.
    let human = server.kit(&workspace, &["push", ".", "--server", &server.origin]);
    assert_eq!(human.status.code(), Some(0), "edited push: {human:?}");
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(stderr.contains("pushed 1 change(s)"), "{stderr}");
    assert!(!stderr.contains("were not sent"), "{stderr}");
    let status = push_json(&server.status(&workspace));
    assert_eq!(status["unchanged"], 20, "{status}");

    let again = server.push(&workspace);
    assert!(
        push_json(&again)["batches"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "nothing left to push"
    );
    assert_eq!(server.resource_count().await, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_kit_resyncs_identical_content_and_conflicts_without_a_baseline() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-delete-kit");
    let workspace = fixture(&directory);
    let first = server.push(&workspace);
    for id in proposal_ids(&push_json(&first)) {
        server.approve(&id).await;
    }
    let approved = server.proposals("approved").await.len();

    fs::remove_dir_all(workspace.join(".kit")).expect("delete .kit");
    let resync = server.push(&workspace);
    assert_eq!(resync.status.code(), Some(0), "resync: {resync:?}");
    let json = push_json(&resync);
    assert!(
        json["batches"].as_array().is_none_or(Vec::is_empty),
        "identical remote content is adopted without a proposal: {json}"
    );
    assert_eq!(push_json(&resync)["conflicts"].as_array(), None);
    assert_eq!(server.proposals("approved").await.len(), approved);

    // Without a baseline, different remote content is a conflict, never an
    // overwrite.
    fs::remove_dir_all(workspace.join(".kit")).expect("delete .kit again");
    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"No baseline\"",
    );
    let conflicted = server.push(&workspace);
    assert_eq!(
        conflicted.status.code(),
        Some(4),
        "conflict: {conflicted:?}"
    );
    assert_eq!(
        server.proposals("approved").await.len(),
        approved,
        "nothing was submitted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subject_scoped_token_submits_content_with_its_own_image() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-scoped");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    fs::create_dir_all(workspace.join("assets")).expect("assets");
    let image = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
    image
        .save(workspace.join("assets/fig.png"))
        .expect("write png");
    fs::create_dir_all(workspace.join("content/resources")).expect("resources dir");
    fs::create_dir_all(workspace.join("content/cards")).expect("cards dir");
    fs::write(
        workspace.join("content/resources/fig.toml"),
        "kind = \"image\"\nfile = \"assets/fig.png\"\ntitle = \"Scoped figure\"\n",
    )
    .expect("resource");
    fs::write(
        workspace.join("content/cards/scoped.toml"),
        r#"title = "Scoped card"
status = "published"

[[blocks]]
type = "image"
resource_id = "$resource/fig"
alt = "Scoped figure"
caption = "Figure 1"
"#,
    )
    .expect("card");

    let token = server.member_token().await;
    let output = Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
        .current_dir(&workspace)
        .env("REINFORCE_TOKEN", &token)
        .env(
            "REINFORCE_KIT_CONFIG",
            directory.path().join("kit-config.json"),
        )
        .args(["push", ".", "--server", &server.origin, "--json"])
        .output()
        .expect("run kit");
    assert_eq!(output.status.code(), Some(0), "scoped push: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["uploaded"], 1, "{json}");
    assert_no_token_anywhere(&token, &workspace, &output);
    let pending = {
        let (code, body, _) = http(
            "GET",
            &format!("{}/api/proposals?status=pending", server.origin),
            None,
            None,
            Some(&token),
        )
        .await;
        assert_eq!(code, 200, "{body}");
        body.as_array().cloned().unwrap_or_default()
    };
    assert_eq!(pending.len(), 1, "one proposal: {pending:?}");
    let proposal = pending[0]["id"].as_str().expect("id").to_owned();
    server.approve(&proposal).await;
    let card = server
        .get(&format!(
            "/api/knowledge_cards/{}",
            card_id(&workspace, "scoped")
        ))
        .await;
    let blocks = card["blocks"].as_array().expect("blocks");
    assert_eq!(blocks[0]["type"], "image");
    assert!(
        blocks[0]["resource_id"].as_str().is_some(),
        "the image reference resolved: {card}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_batch_is_not_adopted_from_another_token() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-foreign");
    let workspace = fixture(&directory);
    let first = server.push(&workspace);
    assert_eq!(first.status.code(), Some(0), "first push: {first:?}");
    for id in proposal_ids(&push_json(&first)) {
        server.approve(&id).await;
    }
    let baseline = server.proposal_total().await;
    let state = fs::read_to_string(workspace.join(".kit/state.json")).expect("state");
    assert!(
        state.contains("token_id"),
        "the submitting token id is recorded: {state}"
    );

    // Interrupt before the server applies the batch, then have another token
    // submit exactly the recorded operations.
    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"Edited while interrupted\"",
    );
    server
        .fault
        .0
        .store(FAULT_PROPOSAL_BEFORE_APPLY, Ordering::SeqCst);
    let failed = server.push(&workspace);
    assert_eq!(failed.status.code(), Some(3), "interrupted: {failed:?}");
    let operations = Harness::pending_intent_operations(&workspace);
    assert!(!operations.is_empty(), "the intent was recorded");
    let foreign_token = server.member_token().await;
    let (status, foreign, _) = http(
        "POST",
        &format!("{}/api/proposals", server.origin),
        Some(json!({ "operations": operations })),
        None,
        Some(&foreign_token),
    )
    .await;
    assert_eq!(status, 200, "foreign proposal: {foreign}");
    assert_eq!(
        foreign["status"], "approved",
        "editing public content applies directly and is not a proposal to adopt: {foreign}"
    );
    let foreign_id = foreign["id"].as_str().expect("id").to_owned();
    assert_eq!(server.proposal_total().await, baseline + 1);

    let retried = server.push(&workspace);
    assert_eq!(retried.status.code(), Some(0), "retry: {retried:?}");
    let submitted = proposal_ids(&push_json(&retried));
    assert!(
        submitted.is_empty(),
        "the edit is already stored, so this token neither resends it nor adopts the other token's write: {submitted:?}"
    );
    assert!(
        !push_json(&retried).to_string().contains(&foreign_id),
        "another token's write is not recorded as this run's proposal"
    );
    assert_eq!(
        server.proposal_total().await,
        baseline + 1,
        "no second proposal is created for content the server already holds"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edges_rely_on_the_baseline_and_are_never_silently_reported_as_synced() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-edges");
    let workspace = fixture(&directory);
    let first = server.push(&workspace);
    assert_eq!(first.status.code(), Some(0), "first push: {first:?}");
    for id in proposal_ids(&push_json(&first)) {
        server.approve(&id).await;
    }
    let synced = server.proposal_total().await;

    // The .kit baseline makes every edge unchanged: a rerun must neither send
    // nor report an edge change.
    let steady = server.push(&workspace);
    assert_eq!(steady.status.code(), Some(0), "steady push: {steady:?}");
    let json = push_json(&steady);
    assert!(json["batches"].as_array().is_none_or(Vec::is_empty));
    assert!(
        json["changes"]
            .as_array()
            .is_none_or(|changes| changes.iter().all(|change| !change["entity"]
                .as_str()
                .unwrap_or_default()
                .starts_with("edge/"))),
        "no edge operation is resent: {json}"
    );
    assert_eq!(server.proposal_total().await, synced);

    // Without .kit the server cannot be read for edges, so they must be
    // reported as skipped rather than as already synced.
    fs::remove_dir_all(workspace.join(".kit")).expect("delete .kit");
    let resync = server.push(&workspace);
    assert_eq!(resync.status.code(), Some(0), "resync: {resync:?}");
    let json = push_json(&resync);
    assert_eq!(json["status"], "skipped", "not reported as synced: {json}");
    let human = server.kit(&workspace, &["push", ".", "--server", &server.origin]);
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(!stderr.contains("already in sync"), "{stderr}");
    assert!(
        stderr.contains("6 change(s) were not sent"),
        "the two re-uploaded images are not counted as unsent: {stderr}"
    );
    let notes = json["notes"].to_string();
    for edge in ["edge/figures-confusable", "edge/q1-tests-basics"] {
        assert!(notes.contains(edge), "the skipped edge is named: {json}");
    }
    assert!(
        json["conflicts"].as_array().is_none_or(Vec::is_empty),
        "a lost baseline is not a conflict: {json}"
    );
    assert_eq!(server.proposal_total().await, synced);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_that_is_not_uploaded_is_refused_before_the_proposal() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-metadata-image");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    fs::create_dir_all(workspace.join("assets")).expect("assets");
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
    image
        .save(workspace.join("assets/fig.png"))
        .expect("write png");
    fs::create_dir_all(workspace.join("content/resources")).expect("resources");
    fs::create_dir_all(workspace.join("content/cards")).expect("cards");
    fs::write(
        workspace.join("content/resources/fig.toml"),
        "kind = \"image\"\nfile = \"assets/fig.png\"\nupload = false\n",
    )
    .expect("resource");
    fs::write(
        workspace.join("content/cards/uses.toml"),
        r#"title = "Uses the figure"
status = "published"

[[blocks]]
type = "image"
resource_id = "$resource/fig"
alt = "figure"
"#,
    )
    .expect("card");

    let output = kitchen_push(&server, &workspace);
    assert_eq!(output.status.code(), Some(3), "refused: {output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("upload = false"),
        "{output:?}"
    );
    assert_eq!(server.proposal_total().await, 0);
    assert_eq!(server.resource_count().await, 0);
}

/// Runs push against a workspace with a token from `server`.
fn kitchen_push(server: &Harness, workspace: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
        .current_dir(workspace)
        .env("REINFORCE_TOKEN", &server.token)
        .env(
            "REINFORCE_KIT_CONFIG",
            server.directory.path().join("cfg.json"),
        )
        .args(["push", ".", "--server", &server.origin, "--json"])
        .output()
        .expect("run kit")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_cards_are_packed_into_one_proposal() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-packed");
    let workspace = fixture(&directory);
    for index in 0..40 {
        fs::write(
            workspace.join(format!("content/cards/x{index}.toml")),
            format!("title = \"t{index}\"\ntopics = []\n\n[[blocks]]\ntype = \"markdown\"\ntext = \"b\"\n"),
        )
        .expect("extra card");
    }
    let output = server.push(&workspace);
    assert_eq!(output.status.code(), Some(0), "push: {output:?}");
    let json = push_json(&output);
    let batches = json["batches"].as_array().expect("batches");
    assert_eq!(
        batches.len(),
        1,
        "independent components are packed into one proposal: {json}"
    );
    assert_eq!(
        batches[0]["operations"], 58,
        "every changed entity is in that proposal: {json}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_connected_group_is_sent_whole_under_the_request_limit() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-large-group");
    let workspace = fixture(&directory);
    // Just under the request limit: above the packing target, below 2 MiB.
    let big = "x".repeat(9500);
    let mut note = String::from("title = \"big note\"\nstatus = \"published\"\n");
    for index in 0..180 {
        fs::write(
            workspace.join(format!("content/cards/y{index}.toml")),
            format!("title = \"t{index}\"\ntopics = []\n\n[[blocks]]\ntype = \"markdown\"\ntext = \"{big}\"\n"),
        )
        .expect("big card");
        note.push_str(&format!(
            "\n[[outline]]\ntype = \"card_ref\"\ncard_id = \"$card/y{index}\"\n"
        ));
    }
    fs::write(workspace.join("content/notes/bign.toml"), note).expect("note");

    let output = server.push(&workspace);
    assert_eq!(output.status.code(), Some(0), "push: {output:?}");
    let json = push_json(&output);
    let batches = json["batches"].as_array().expect("batches");
    let group = batches
        .iter()
        .find(|batch| {
            batch["entities"]
                .as_array()
                .is_some_and(|entities| entities.iter().any(|entity| entity == "note/bign"))
        })
        .expect("the connected group is one request");
    assert!(
        group["bytes"].as_u64().unwrap_or(0) > 256 * 1024,
        "the request is above the packing target: {json}"
    );
    assert!(
        group["operations"].as_u64().unwrap_or(0) >= 41,
        "the note and its cards travel together: {json}"
    );
    for batch in batches {
        server
            .approve(batch["proposal"].as_str().expect("id"))
            .await;
    }
    let status = push_json(&server.status(&workspace));
    assert_eq!(status["unchanged"], 201, "{status}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_group_above_the_request_limit_is_sent_in_dependency_order() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-split-group");
    let workspace = fixture(&directory);
    let big = "y".repeat(8000);
    let mut note = String::from("title = \"huge note\"\nstatus = \"published\"\n");
    for index in 0..260 {
        fs::write(
            workspace.join(format!("content/cards/z{index}.toml")),
            format!("title = \"t{index}\"\ntopics = []\n\n[[blocks]]\ntype = \"markdown\"\ntext = \"{big}\"\n"),
        )
        .expect("huge card");
        note.push_str(&format!(
            "\n[[outline]]\ntype = \"card_ref\"\ncard_id = \"$card/z{index}\"\n"
        ));
    }
    fs::write(workspace.join("content/notes/hugen.toml"), note).expect("note");

    let output = server.push(&workspace);
    assert_eq!(output.status.code(), Some(0), "push: {output:?}");
    let json = push_json(&output);
    let batches = json["batches"].as_array().expect("batches");
    assert!(batches.len() > 1, "the group is split: {json}");
    assert!(
        json["waiting"]
            .as_array()
            .is_some_and(|waiting| waiting.iter().any(|item| item["entities"]
                .as_array()
                .is_some_and(|entities| entities.iter().any(|entity| entity == "note/hugen")))),
        "the referrer waits for its cards to be approved: {json}"
    );
    for batch in batches {
        let entities = batch["entities"].as_array().expect("entities");
        assert!(
            !entities.iter().any(|entity| entity == "note/hugen"),
            "the note is not sent before its cards are published: {batch}"
        );
    }

    // Approve every part; the note and any card chunk that shared a request
    // with it follow on the next runs.
    for proposal in server.proposals("pending").await {
        server.approve(proposal["id"].as_str().expect("id")).await;
    }
    let second = server.push(&workspace);
    assert_eq!(second.status.code(), Some(0), "second push: {second:?}");
    let json = push_json(&second);
    let batches = json["batches"].as_array().expect("batches");
    assert!(
        !batches.is_empty()
            && batches.iter().any(|batch| batch["entities"]
                .as_array()
                .is_some_and(|entities| entities.iter().any(|entity| entity == "note/hugen"))),
        "the note is sent once its cards are published: {json}"
    );
    for batch in batches {
        server
            .approve(batch["proposal"].as_str().expect("id"))
            .await;
    }
    let third = server.push(&workspace);
    assert_eq!(third.status.code(), Some(0), "third push: {third:?}");
    let json = push_json(&third);
    assert!(
        json["batches"].as_array().is_none_or(Vec::is_empty),
        "{json}"
    );
    assert_eq!(json["status"], "up-to-date", "{json}");
    assert_eq!(json["unchanged"], 281, "{json}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_connected_group_converges_without_a_deadlock() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-oversized-group");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    for relative in [
        "assets",
        "content/resources",
        "content/anchors",
        "content/cards",
        "content/exam_sets",
        "content/groups",
        "content/questions",
        "content/notes",
        "content/edges",
    ] {
        fs::create_dir_all(workspace.join(relative)).expect("directory");
    }
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([4, 5, 6, 255]));
    image.save(workspace.join("assets/fig.png")).expect("png");
    fs::write(
        workspace.join("content/resources/fig.toml"),
        "kind = \"image\"\nfile = \"assets/fig.png\"\ntitle = \"Figure\"\n",
    )
    .expect("resource");
    fs::write(
        workspace.join("content/anchors/a.toml"),
        "resource_id = \"$resource/fig\"\nanchor_kind = \"rect\"\nrect = { x = 0.0, y = 0.0, w = 1.0, h = 1.0 }\n",
    )
    .expect("anchor");
    let body = "z".repeat(8500);
    for index in 0..250 {
        fs::write(
            workspace.join(format!("content/cards/c{index}.toml")),
            format!(
                "title = \"c{index}\"\ntopics = []\nanchor_ids = [\"$anchor/a\"]\nstatus = \"published\"\n\n[[blocks]]\ntype = \"markdown\"\ntext = \"{body}\"\n"
            ),
        )
        .expect("card");
    }
    fs::write(
        workspace.join("content/exam_sets/s.toml"),
        "title = \"S\"\nsource_kind = \"original\"\n",
    )
    .expect("exam set");
    fs::write(
        workspace.join("content/groups/g.toml"),
        "exam_set_id = \"$exam_set/s\"\ntitle = \"G\"\n\n[[shared_stem_blocks]]\ntype = \"markdown\"\ntext = \"shared\"\n",
    )
    .expect("group");
    for index in 0..3 {
        let image_block = if index == 0 {
            "\n[[stem_blocks]]\ntype = \"image\"\nresource_id = \"$resource/fig\"\nalt = \"fig\"\n"
        } else {
            ""
        };
        fs::write(
            workspace.join(format!("content/questions/q{index}.toml")),
            format!(
                "exam_set_id = \"$exam_set/s\"\nquestion_group_id = \"$group/g\"\nquestion_no = {}\nquestion_type = \"short_answer\"\ngrading_mode = \"any_accepted\"\nanswer = [\"x\"]\nanswer_source_kind = \"original_authored\"\nanswer_basis = \"authored\"\nstatus = \"published\"\n\n[[stem_blocks]]\ntype = \"markdown\"\ntext = \"question {index}\"\n{image_block}",
                index + 1
            ),
        )
        .expect("question");
    }
    let mut note = String::from("title = \"N\"\nstatus = \"published\"\n");
    for index in 0..5 {
        note.push_str(&format!(
            "\n[[outline]]\ntype = \"card_ref\"\ncard_id = \"$card/c{index}\"\n"
        ));
    }
    fs::write(workspace.join("content/notes/n.toml"), note).expect("note");
    fs::write(
        workspace.join("content/edges/e0.toml"),
        "edge_type = \"tests\"\n\n[from]\nkind = \"question\"\nid = \"$question/q0\"\n\n[to]\nkind = \"card\"\nid = \"$card/c0\"\n",
    )
    .expect("edge");
    fs::write(
        workspace.join("content/edges/e1.toml"),
        "edge_type = \"prerequisite\"\n\n[from]\nkind = \"card\"\nid = \"$card/c0\"\n\n[to]\nkind = \"card\"\nid = \"$card/c1\"\n",
    )
    .expect("edge");
    fs::write(
        workspace.join("content/edges/e2.toml"),
        "edge_type = \"confusable_with\"\n\n[from]\nkind = \"card\"\nid = \"$card/c2\"\n\n[to]\nkind = \"question\"\nid = \"$question/q1\"\n",
    )
    .expect("edge");

    // The group is larger than one request; every round must make progress
    // until everything is published.
    let mut rounds = 0;
    loop {
        let output = server.push(&workspace);
        assert_eq!(output.status.code(), Some(0), "round {rounds}: {output:?}");
        let json = push_json(&output);
        if json["status"] == "up-to-date" {
            assert_eq!(json["unchanged"], 261, "{json}");
            break;
        }
        let batches = json["batches"].as_array().cloned().unwrap_or_default();
        assert!(
            !batches.is_empty(),
            "round {rounds} sent nothing and is not up to date: {json}"
        );
        for batch in batches {
            server
                .approve(batch["proposal"].as_str().expect("id"))
                .await;
        }
        rounds += 1;
        assert!(rounds < 15, "did not converge after {rounds} rounds");
    }
    assert!(rounds >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edited_intent_is_settled_before_new_content_is_sent() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-intent-edit");
    let workspace = fixture(&directory);
    server
        .fault
        .0
        .store(FAULT_PROPOSAL_AFTER_APPLY, Ordering::SeqCst);
    let failed = server.push(&workspace);
    assert_eq!(failed.status.code(), Some(3), "interrupted: {failed:?}");
    let reached = server.proposals("pending").await;
    assert_eq!(reached.len(), 1);
    let reached_id = reached[0]["id"].as_str().expect("id").to_owned();

    // Change the content before retrying: the lost proposal must still be
    // recorded, and the new version must wait for it.
    edit(
        &workspace.join("content/cards/basics.toml"),
        "\"Membrane basics\"",
        "\"Changed after interrupt\"",
    );
    let retried = server.push(&workspace);
    assert_eq!(retried.status.code(), Some(0), "retry: {retried:?}");
    let json = push_json(&retried);
    assert!(
        json["batches"].as_array().is_none_or(Vec::is_empty),
        "the changed content waits for the recovered proposal: {json}"
    );
    assert_eq!(json["status"], "waiting", "{json}");
    assert!(
        json["waiting"]
            .as_array()
            .is_some_and(|waiting| waiting.iter().any(|item| item["proposals"]
                .as_array()
                .is_some_and(|proposals| proposals.contains(&json!(reached_id))))),
        "the recovered proposal is named as the blocker: {json}"
    );
    assert_eq!(server.proposal_total().await, 1, "no overlapping proposal");

    server.approve(&reached_id).await;
    let third = server.push(&workspace);
    assert_eq!(third.status.code(), Some(0), "third push: {third:?}");
    let json = push_json(&third);
    let batches = json["batches"].as_array().expect("batches");
    assert_eq!(batches.len(), 1, "the new version follows: {json}");
    assert_eq!(batches[0]["entities"], json!(["card/basics"]));
    assert_eq!(server.proposal_total().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remembered_origin_never_receives_the_environment_token() {
    let directory = tempdir("push-evil-origin");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    // A listener that only records whether anything connected.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("address");
    let connected = Arc::new(AtomicU8::new(0));
    let flag = connected.clone();
    let watcher = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(700);
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok(_) => {
                    flag.store(1, Ordering::SeqCst);
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => return,
            }
        }
    });
    let manifest =
        fs::read_to_string(workspace.join("reinforce-workspace.toml")).expect("manifest");
    let namespace = manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("namespace = \""))
        .and_then(|value| value.strip_suffix('"'))
        .expect("namespace");
    let state = json!({
        "format": 1,
        "namespace": namespace,
        "servers": { format!("http://{address}"): {} }
    });
    fs::write(
        workspace.join(".kit/state.json"),
        serde_json::to_string(&state).expect("state"),
    )
    .expect("write state");

    let output = Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
        .current_dir(&workspace)
        .env("REINFORCE_TOKEN", "0123456789abcdef0123456789abcdef")
        .env("REINFORCE_KIT_CONFIG", directory.path().join("cfg.json"))
        .args(["push", ".", "--json"])
        .output()
        .expect("run kit");
    watcher.join().expect("watcher");
    assert_eq!(output.status.code(), Some(3), "refused: {output:?}");
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("system keychain"), "{text}");
    assert!(text.contains("REINFORCE_SERVER"), "{text}");
    assert_eq!(
        connected.load(Ordering::SeqCst),
        0,
        "the environment token must never reach a remembered origin"
    );
    assert!(!text.contains("0123456789abcdef"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resource_the_token_may_not_read_stops_the_comparison() {
    // A server that serves one card whose image the token may not read: the
    // comparison must stop with that error instead of calling the content
    // different.
    let directory = tempdir("push-denied-resource");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    fs::create_dir_all(workspace.join("content/cards")).expect("cards");
    fs::write(
        workspace.join("content/cards/scoped.toml"),
        "title = \"Scoped card\"\nstatus = \"published\"\n\n[[blocks]]\ntype = \"markdown\"\ntext = \"body\"\n",
    )
    .expect("card");
    let id = card_id(&workspace, "scoped");
    let restricted = "00000000-0000-7000-8000-0000000000aa".to_owned();
    let card = json!({
        "id": id,
        "subject": "physiology",
        "topics": [],
        "title": "Remote card",
        "blocks": [{
            "type": "image",
            "resource_id": restricted,
            "alt": "restricted",
            "caption": null
        }],
        "anchor_ids": [],
        "status": "published",
        "verification": "unchecked",
        "unsure_count": 0,
        "metadata": {},
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z"
    });
    let card_path = format!("/api/knowledge_cards/{id}");
    let resource_path = format!("/api/resources/{restricted}");
    let app = Router::new()
        .route(
            &card_path,
            axum::routing::get(move || {
                let card = card.clone();
                async move { axum::Json(card) }
            }),
        )
        .route(
            &resource_path,
            axum::routing::get(|| async {
                (
                    StatusCode::FORBIDDEN,
                    axum::Json(json!({"error": {"code": "forbidden"}})),
                )
            }),
        )
        .fallback(|| async { (StatusCode::NOT_FOUND, axum::Json(json!({}))) });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let output = Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
        .current_dir(&workspace)
        .env("REINFORCE_TOKEN", "0123456789abcdef0123456789abcdef")
        .env("REINFORCE_KIT_CONFIG", directory.path().join("cfg.json"))
        .args(["status", ".", "--server", &origin, "--json"])
        .output()
        .expect("run kit");
    server.abort();
    assert_eq!(output.status.code(), Some(3), "denied: {output:?}");
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("may not read resource"),
        "the permission error is reported instead of a false comparison: {text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_push_cannot_take_the_workspace_lock() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-lock");
    let workspace = fixture(&directory);
    let lock_path = workspace.join(".kit/push.lock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .expect("lock file");
    fs4::FileExt::try_lock(&lock).expect("take the lock");
    let output = server.push(&workspace);
    assert_eq!(output.status.code(), Some(3), "locked: {output:?}");
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("another reinforce-kit push"), "{text}");
    fs4::FileExt::unlock(&lock).expect("unlock");
    drop(lock);
    let after = server.push(&workspace);
    assert_eq!(after.status.code(), Some(0), "after release: {after:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_http_off_loopback_and_redirects_are_refused() {
    let server = Harness::start(true).await;
    let directory = tempdir("push-transport");
    let workspace = fixture(&directory);

    let refused = server.kit(
        &workspace,
        &["push", ".", "--server", "http://example.test", "--json"],
    );
    assert_eq!(refused.status.code(), Some(2), "plain http: {refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stdout).contains("plain HTTP"),
        "{refused:?}"
    );

    // A loopback server that answers every request with a redirect.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let redirector = tokio::spawn(async move {
        let app = Router::new().fallback(|| async {
            (
                StatusCode::FOUND,
                [("location", "https://elsewhere.example/api")],
            )
        });
        let _ = axum::serve(listener, app).await;
    });
    let output = server.kit(&workspace, &["push", ".", "--server", &origin, "--json"]);
    redirector.abort();
    assert_eq!(output.status.code(), Some(3), "redirect: {output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("redirects are never followed"),
        "{output:?}"
    );
}
