//! Review policy, agent-token capabilities and the HTTP bearer allowlist.

use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_core::content::{Anchor, Resource};
use reinforce_core::content_store::{insert_anchor, upsert_resource};
use reinforce_core::primitives::{
    AnchorId, AnchorKind, ExportPolicy, KnowledgeCardId, ResourceId, ResourceKind, Sensitivity,
};
use reinforce_core::{ContentHash, Timestamp, subject_groups_store};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER_SETUP_TOKEN: &str = "review-policy-owner-token";
const OWNER_PASSWORD: &str = "owner-password";
const MEMBER_PASSWORD: &str = "member-password";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("reinforce-policy-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Env {
    dir: TempDir,
    app: Router<()>,
    state: AppState,
    owner_cookie: String,
    medicine: String,
}

async fn call(
    app: &Router<()>,
    method: Method,
    uri: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
    cookie: Option<&str>,
    bearer: Option<&str>,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1");
    if let Some(content_type) = content_type {
        builder = builder.header(header::CONTENT_TYPE, content_type);
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    app.clone()
        .oneshot(builder.body(Body::from(body)).expect("build request"))
        .await
        .expect("run request")
}

async fn read_json(response: axum::response::Response) -> Value {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).unwrap_or_else(
        |_| json!({ "status": status.as_u16(), "raw": String::from_utf8_lossy(&bytes) }),
    )
}

async fn expect_json(response: axum::response::Response, expected: StatusCode) -> Value {
    let status = response.status();
    let value = read_json(response).await;
    assert_eq!(status, expected, "unexpected status with body {value}");
    value
}

async fn json_call(
    app: &Router<()>,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> axum::response::Response {
    call(
        app,
        method,
        uri,
        body.as_ref().map(|_| "application/json"),
        body.map(|value| value.to_string().into_bytes())
            .unwrap_or_default(),
        cookie,
        None,
    )
    .await
}

async fn token_get(app: &Router<()>, uri: &str, token: &str) -> axum::response::Response {
    call(app, Method::GET, uri, None, Vec::new(), None, Some(token)).await
}

async fn token_post(
    app: &Router<()>,
    uri: &str,
    body: Value,
    token: &str,
) -> axum::response::Response {
    call(
        app,
        Method::POST,
        uri,
        Some("application/json"),
        body.to_string().into_bytes(),
        None,
        Some(token),
    )
    .await
}

fn multipart(fields: &[(&str, &str)], bytes: &[u8]) -> (String, Vec<u8>) {
    let boundary = "----reinforce-policy-boundary";
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"policy.svg\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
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
            plugins: None,
        };
        let state = AppState::open(&config).await.expect("open state");
        let app = reinforce_server::app(state.clone());
        let medicine = state
            .with_db(|database| {
                let group = subject_groups_store::create_subject_group(
                    database.connection(),
                    None,
                    "Medicine",
                    &["anatomy".to_owned()],
                    0,
                    Timestamp::now(),
                )?;
                Ok(group.id)
            })
            .await
            .expect("create subject group");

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
            json_call(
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
            dir,
            app,
            state,
            owner_cookie,
            medicine: medicine.as_str(),
        }
    }

    async fn invite_user(&self, role: &str, grants: Value, username: &str) -> String {
        let invite = expect_json(
            json_call(
                &self.app,
                Method::POST,
                "/api/auth/invites",
                Some(json!({ "role": role, "grants": grants })),
                Some(&self.owner_cookie),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let code = invite["code"].as_str().expect("invite code").to_owned();
        expect_json(
            json_call(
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

    /// A user whose only grant is reviewer on the Medicine subject group.
    async fn scoped_reviewer(&self, username: &str) -> String {
        let grants = json!([{
            "scope_kind": "subject_group",
            "scope_id": self.medicine,
            "role": "reviewer"
        }]);
        self.invite_user("none", grants, username).await
    }

    async fn create_token(&self, cookie: &str, body: Value) -> Value {
        expect_json(
            json_call(
                &self.app,
                Method::POST,
                "/api/auth/agent-tokens",
                Some(body),
                Some(cookie),
            )
            .await,
            StatusCode::OK,
        )
        .await
    }

    async fn set_review_required(&self, required: bool) {
        expect_json(
            json_call(
                &self.app,
                Method::PUT,
                "/api/settings",
                Some(json!({ "review_required": required })),
                Some(&self.owner_cookie),
            )
            .await,
            StatusCode::OK,
        )
        .await;
    }

    async fn upload(&self, token: &str, title: &str, bytes: &[u8]) -> axum::response::Response {
        let (content_type, body) = multipart(&[("title", title), ("kind", "image")], bytes);
        call(
            &self.app,
            Method::POST,
            "/api/resources/upload",
            Some(&content_type),
            body,
            None,
            Some(token),
        )
        .await
    }
}

async fn login(app: &Router<()>, username: &str, password: &str) -> String {
    let response = json_call(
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

fn card_batch(subject: &str, title: &str) -> Value {
    json!({
        "operations": [{
            "op": "knowledge_card",
            "data": {
                "id": "00000000-0000-7000-8000-000000000000",
                "subject": subject,
                "topics": [],
                "title": title,
                "blocks": [{"type": "markdown", "text": "body"}],
                "anchor_ids": [],
                "status": "draft",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        }]
    })
}

#[tokio::test]
async fn settings_default_to_review_required_and_only_the_owner_writes_them() {
    let env = Env::new().await;
    let settings = expect_json(
        json_call(
            &env.app,
            Method::GET,
            "/api/settings",
            None,
            Some(&env.owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        settings["review_required"],
        json!(true),
        "review defaults on"
    );

    env.set_review_required(false).await;
    let settings = expect_json(
        json_call(
            &env.app,
            Method::GET,
            "/api/settings",
            None,
            Some(&env.owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(settings["review_required"], json!(false));

    let member_cookie = env.scoped_reviewer("reviewer1").await;
    assert_eq!(
        json_call(
            &env.app,
            Method::PUT,
            "/api/settings",
            Some(json!({ "review_required": true })),
            Some(&member_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN,
        "a reviewer cannot change server settings"
    );

    let token = env
        .create_token(
            &env.owner_cookie,
            json!({ "name": "settings-bot", "permissions": ["read", "propose"] }),
        )
        .await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let response = call(
        &env.app,
        Method::PUT,
        "/api/settings",
        Some("application/json"),
        json!({ "review_required": true }).to_string().into_bytes(),
        None,
        Some(&token),
    )
    .await;
    assert!(
        response.status().is_client_error(),
        "an agent token must never write settings, got {}",
        response.status()
    );
}

#[tokio::test]
async fn token_permissions_cannot_exceed_the_holder_and_review_needs_an_owner() {
    let env = Env::new().await;
    let member = env.invite_user("member", json!([]), "plain-member").await;
    assert_eq!(
        json_call(
            &env.app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({ "name": "member-bot" })),
            Some(&member),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN,
        "a member cannot create tokens"
    );

    let reviewer = env.scoped_reviewer("reviewer2").await;
    assert_eq!(
        json_call(
            &env.app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "review-bot",
                "permissions": ["read", "propose", "review"]
            })),
            Some(&reviewer),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN,
        "only the owner may grant review"
    );
    assert_eq!(
        json_call(
            &env.app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "publish-bot",
                "permissions": ["read", "propose", "publish"]
            })),
            Some(&reviewer),
        )
        .await
        .status(),
        StatusCode::OK,
        "a reviewer may grant publish to their own token"
    );
    assert_eq!(
        json_call(
            &env.app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "bad-bot",
                "permissions": ["read", "run_plugins"]
            })),
            Some(&env.owner_cookie),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST,
        "unknown capabilities are rejected"
    );
    assert_eq!(
        json_call(
            &env.app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({ "name": "no-read", "permissions": ["propose"] })),
            Some(&env.owner_cookie),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST,
        "read is mandatory"
    );

    let created = env
        .create_token(
            &env.owner_cookie,
            json!({ "name": "review-owner-bot", "permissions": ["read", "propose", "review"] }),
        )
        .await;
    let id = created["id"].as_str().expect("token id").to_owned();
    assert_eq!(
        created["permissions"],
        json!(["read", "propose", "review"]),
        "permissions come back sorted and complete"
    );

    // A reviewer cannot widen their own token beyond what they hold, and only
    // the owner can hand out review afterwards.
    let reviewer_token = env
        .create_token(
            &reviewer,
            json!({
                "name": "reviewer-own",
                "permissions": ["read", "propose", "upload"]
            }),
        )
        .await;
    let reviewer_token_id = reviewer_token["id"].as_str().expect("id").to_owned();
    assert_eq!(
        json_call(
            &env.app,
            Method::PATCH,
            &format!("/api/auth/agent-tokens/{reviewer_token_id}"),
            Some(json!({ "permissions": ["read", "propose", "upload", "review"] })),
            Some(&reviewer),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN,
        "review stays owner-only on PATCH"
    );
    let patched = expect_json(
        json_call(
            &env.app,
            Method::PATCH,
            &format!("/api/auth/agent-tokens/{id}"),
            Some(json!({ "permissions": ["read", "propose", "review", "publish"] })),
            Some(&env.owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        patched["permissions"],
        json!(["read", "propose", "publish", "review"])
    );

    // A token is not a principal that can manage tokens.
    let owner_token = env
        .create_token(
            &env.owner_cookie,
            json!({ "name": "manager-bot", "permissions": ["read"] }),
        )
        .await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let response = call(
        &env.app,
        Method::GET,
        "/api/auth/agent-tokens",
        None,
        Vec::new(),
        None,
        Some(&owner_token),
    )
    .await;
    assert!(
        response.status().is_client_error(),
        "agent tokens cannot manage agent tokens, got {}",
        response.status()
    );
}

#[tokio::test]
async fn the_bearer_allowlist_accepts_only_the_documented_endpoints() {
    let env = Env::new().await;
    let read_token = env
        .create_token(
            &env.owner_cookie,
            json!({ "name": "read-bot", "permissions": ["read", "study"] }),
        )
        .await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let write_token = env
        .create_token(
            &env.owner_cookie,
            json!({
                "name": "write-bot",
                "permissions": ["read", "propose", "upload"]
            }),
        )
        .await["token"]
        .as_str()
        .expect("token")
        .to_owned();

    assert_eq!(
        token_get(&env.app, "/api/notes", &read_token)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        token_get(&env.app, "/api/subject_groups", &read_token)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        token_get(&env.app, "/api/search?q=body", &read_token)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        token_get(&env.app, "/api/proposals", &read_token)
            .await
            .status(),
        StatusCode::OK
    );

    // A read-only token cannot use the write endpoints.
    assert_eq!(
        token_post(
            &env.app,
            "/api/proposals",
            card_batch("anatomy", "nope"),
            &read_token
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let (content_type, bytes) =
        multipart(&[("title", "blocked.svg"), ("kind", "image")], b"blocked");
    assert_eq!(
        call(
            &env.app,
            Method::POST,
            "/api/resources/upload",
            Some(&content_type),
            bytes,
            None,
            Some(&read_token),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Everything outside the allowlist stays cookie-only.
    for (method, uri) in [
        (Method::GET, "/api/auth/session"),
        (Method::GET, "/api/settings"),
        (Method::POST, "/api/auth/invites"),
        (Method::GET, "/api/auth/agent-tokens"),
        (Method::PATCH, "/api/auth/agent-tokens/whatever"),
    ] {
        let response = call(
            &env.app,
            method.clone(),
            uri,
            None,
            Vec::new(),
            None,
            Some(&write_token),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {uri} must reject a bare agent token"
        );
    }
    let unknown_proposal = reinforce_core::ProposalId::generate();
    let response = call(
        &env.app,
        Method::POST,
        &format!("/api/proposals/{unknown_proposal}/approve"),
        Some("application/json"),
        json!({ "promote_verified": true }).to_string().into_bytes(),
        None,
        Some(&write_token),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // A bad token never authenticates.
    assert_eq!(
        token_get(&env.app, "/api/notes", "not-a-real-token")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Disabling the holder kills the token immediately.
    let holder_cookie = env.scoped_reviewer("disable-me").await;
    let doomed_token = env
        .create_token(
            &holder_cookie,
            json!({"name": "doomed-bot", "permissions": ["read", "propose"]}),
        )
        .await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    assert_eq!(
        token_get(&env.app, "/api/notes", &doomed_token)
            .await
            .status(),
        StatusCode::OK
    );
    let doomed_user = env
        .state
        .with_db({
            let bearer = hash_token(&doomed_token);
            move |database| {
                let connection = database.connection();
                let record =
                    reinforce_core::auth::resolve_agent_token_by_hash(connection, &bearer)?
                        .expect("token row");
                reinforce_core::auth::set_account_disabled(
                    connection,
                    &record.user_id,
                    Some(Timestamp::now()),
                )?;
                Ok(record.user_id)
            }
        })
        .await
        .expect("disable holder");
    assert_eq!(
        token_get(&env.app, "/api/notes", &doomed_token)
            .await
            .status(),
        StatusCode::UNAUTHORIZED,
        "a disabled holder loses every token at once"
    );
    env.state
        .with_db(move |database| {
            reinforce_core::auth::set_account_disabled(database.connection(), &doomed_user, None)?;
            Ok(())
        })
        .await
        .expect("reenable holder");

    // A cookie and a bearer together use the token's (narrower) policy.
    let reviewer_cookie = env.scoped_reviewer("reviewer3").await;
    let mixed = call(
        &env.app,
        Method::GET,
        "/api/proposals",
        None,
        Vec::new(),
        Some(&reviewer_cookie),
        Some(&read_token),
    )
    .await;
    assert_eq!(
        mixed.status(),
        StatusCode::OK,
        "the allowlisted read still works with a cookie present"
    );
}

#[tokio::test]
async fn a_token_upload_can_be_referenced_by_the_next_proposal() {
    let env = Env::new().await;
    let reviewer = env.scoped_reviewer("uploader").await;
    let created = env
        .create_token(
            &reviewer,
            json!({
                "name": "upload-bot",
                "permissions": ["read", "propose", "upload"]
            }),
        )
        .await;
    let token = created["token"].as_str().expect("token").to_owned();
    let token_id = created["id"].as_str().expect("token id").to_owned();

    let uploaded = expect_json(
        env.upload(&token, "diagram.svg", b"<svg>own</svg>").await,
        StatusCode::OK,
    )
    .await;
    // (a) The response is the complete resource JSON.
    for key in [
        "id",
        "kind",
        "title",
        "sha256",
        "byte_size",
        "page_count",
        "width",
        "height",
        "license",
        "attribution_url",
        "attribution_notice",
        "sensitivity",
        "export_policy",
        "created_at",
    ] {
        assert!(
            uploaded.get(key).is_some(),
            "resource JSON is missing {key}"
        );
    }
    let resource_id = uploaded["id"].as_str().expect("resource id").to_owned();

    let batch = json!({
        "operations": [
            {
                "op": "anchor",
                "temp_ref": "$a1",
                "data": {
                    "id": "$a1",
                    "resource_id": resource_id,
                    "anchor_kind": "pdf_page",
                    "pdf_page": 1,
                    "printed_page": 1,
                    "legend_pdf_page": null,
                    "rect": null,
                    "media_span": null
                }
            },
            {
                "op": "knowledge_card",
                "temp_ref": "$c1",
                "data": {
                    "id": "$c1",
                    "subject": "anatomy",
                    "topics": [],
                    "title": "Uses the fresh upload",
                    "blocks": [{"type": "markdown", "text": "see the diagram"}],
                    "anchor_ids": ["$a1"],
                    "status": "draft",
                    "verification": "unchecked",
                    "unsure_count": 0,
                    "metadata": {},
                    "created_at": "2026-01-01T00:00:00.000000Z",
                    "updated_at": "2026-01-01T00:00:00.000000Z"
                }
            }
        ]
    });
    let proposal = expect_json(
        token_post(&env.app, "/api/proposals", batch, &token).await,
        StatusCode::OK,
    )
    .await;
    // (a) The proposal JSON carries the full shape.
    for key in [
        "id",
        "target",
        "payload",
        "submitted_by",
        "submitted_by_user_id",
        "submitted_by_token_id",
        "status",
        "review_note",
        "created_at",
        "updated_at",
        "sync_cursor",
    ] {
        assert!(
            proposal.get(key).is_some(),
            "proposal JSON is missing {key}"
        );
    }
    assert_eq!(proposal["status"], json!("pending"));
    assert_eq!(
        proposal["submitted_by_token_id"],
        json!(token_id),
        "the submitting token is recorded on the proposal"
    );

    // (c) The same bytes upload to the same stored row.
    let again = expect_json(
        env.upload(&token, "diagram.svg", b"<svg>own</svg>").await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(again["id"].as_str(), Some(resource_id.as_str()));
    assert_eq!(again["sha256"], uploaded["sha256"]);
}

#[tokio::test]
async fn another_users_restricted_resource_cannot_be_reached_by_hash_or_id() {
    let env = Env::new().await;
    let sha = ContentHash::from_bytes(b"<svg>restricted</svg>");
    let stored = env
        .state
        .with_db({
            let sha = sha.clone();
            move |database| {
                let now = Timestamp::now();
                let connection = database.connection();
                let resource = Resource {
                    id: ResourceId::generate(),
                    kind: ResourceKind::Image,
                    title: "Owner-only Atlas Plate".into(),
                    sha256: sha.clone(),
                    byte_size: 21,
                    page_count: None,
                    width: None,
                    height: None,
                    license: None,
                    attribution_url: None,
                    attribution_notice: None,
                    sensitivity: Sensitivity::Restricted,
                    export_policy: ExportPolicy::OwnerOnly,
                    created_at: now,
                };
                upsert_resource(connection, &resource)?;
                insert_anchor(
                    connection,
                    &Anchor {
                        id: AnchorId::generate(),
                        resource_id: resource.id.clone(),
                        anchor_kind: AnchorKind::PdfPage,
                        pdf_page: Some(1),
                        printed_page: None,
                        legend_pdf_page: None,
                        rect: None,
                        media_span: None,
                    },
                )?;
                Ok(resource.id)
            }
        })
        .await
        .expect("seed restricted resource");
    let blob_dir = env.dir.0.join("blobs").join(&sha.as_str()[..2]);
    std::fs::create_dir_all(&blob_dir).expect("blob dir");
    std::fs::write(blob_dir.join(sha.as_str()), b"<svg>restricted</svg>").expect("blob");

    let member = env.scoped_reviewer("outsider").await;
    let token = env
        .create_token(
            &member,
            json!({
                "name": "outsider-bot",
                "permissions": ["read", "propose", "upload"]
            }),
        )
        .await["token"]
        .as_str()
        .expect("token")
        .to_owned();

    // Uploading identical bytes must not hand over the metadata.
    let response = env
        .upload(&token, "guessed.svg", b"<svg>restricted</svg>")
        .await;
    assert_eq!(
        response.status(),
        StatusCode::CONFLICT,
        "the hash must not unlock another owner's restricted resource"
    );

    // Nor may the proposal reference it by id.
    let batch = json!({
        "operations": [
            {
                "op": "anchor",
                "temp_ref": "$a1",
                "data": {
                    "id": "$a1",
                    "resource_id": stored.as_str(),
                    "anchor_kind": "pdf_page",
                    "pdf_page": 1,
                    "printed_page": 1,
                    "legend_pdf_page": null,
                    "rect": null,
                    "media_span": null
                }
            },
            {
                "op": "knowledge_card",
                "temp_ref": "$c1",
                "data": {
                    "id": "$c1",
                    "subject": "anatomy",
                    "topics": [],
                    "title": "Smuggle",
                    "blocks": [{"type": "markdown", "text": "body"}],
                    "anchor_ids": ["$a1"],
                    "status": "draft",
                    "verification": "unchecked",
                    "unsure_count": 0,
                    "metadata": {},
                    "created_at": "2026-01-01T00:00:00.000000Z",
                    "updated_at": "2026-01-01T00:00:00.000000Z"
                }
            }
        ]
    });
    assert_eq!(
        token_post(&env.app, "/api/proposals", batch, &token)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn direct_publish_upserts_a_known_uuid_and_pending_proposals_stay_visible() {
    let env = Env::new().await;
    let reviewer = env.scoped_reviewer("publisher").await;
    let created = env
        .create_token(
            &reviewer,
            json!({
                "name": "publish-bot",
                "permissions": ["read", "propose", "upload", "publish"]
            }),
        )
        .await;
    let token = created["token"].as_str().expect("token").to_owned();
    let token_id = created["id"].as_str().expect("token id").to_owned();
    let card_id = KnowledgeCardId::generate();

    // Review on: the batch waits and can be read back with its status.
    let mut batch = card_batch("anatomy", "First title");
    batch["operations"][0]["data"]["id"] = json!(card_id.as_str());
    let pending = expect_json(
        token_post(&env.app, "/api/proposals", batch.clone(), &token).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(pending["status"], json!("pending"));
    let pending_id = pending["id"].as_str().expect("proposal id").to_owned();
    let listed = expect_json(
        token_get(&env.app, "/api/proposals?status=pending", &token).await,
        StatusCode::OK,
    )
    .await;
    assert!(
        listed
            .as_array()
            .expect("list")
            .iter()
            .any(|entry| entry["id"] == json!(pending_id)),
        "a token can list its own pending proposals"
    );
    let fetched = expect_json(
        token_get(&env.app, &format!("/api/proposals/{pending_id}"), &token).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(fetched["status"], json!("pending"));
    assert_eq!(fetched["review_note"], json!(null));

    // A member who is neither contributor nor reviewer cannot list proposals.
    let plain = env.invite_user("member", json!([]), "plain-reader").await;
    assert_eq!(
        json_call(&env.app, Method::GET, "/api/proposals", None, Some(&plain))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // Review off: the same explicit id publishes and then upserts the row.
    env.set_review_required(false).await;
    let published = expect_json(
        token_post(&env.app, "/api/proposals", batch, &token).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(published["status"], json!("approved"));
    assert_eq!(
        published["reviewed_by_token_id"],
        json!(token_id),
        "the token id is recorded on an automatic publish"
    );
    let mut second = card_batch("anatomy", "Second title");
    second["operations"][0]["data"]["id"] = json!(card_id.as_str());
    let updated = expect_json(
        token_post(&env.app, "/api/proposals", second, &token).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["status"], json!("approved"));

    let stored = env
        .state
        .with_db({
            let card_id = card_id.clone();
            move |database| {
                Ok(reinforce_core::content_store::get_knowledge_card(
                    database.connection(),
                    &card_id,
                )?)
            }
        })
        .await
        .expect("read card")
        .expect("card exists");
    assert_eq!(stored.title, "Second title", "the explicit UUIDv7 upserts");
    let count: i64 = env
        .state
        .with_db({
            let id = card_id.as_str();
            move |database| {
                Ok(database.connection().query_row(
                    "SELECT COUNT(*) FROM knowledge_cards WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )?)
            }
        })
        .await
        .expect("count");
    assert_eq!(count, 1, "an upsert never duplicates the row");
}

impl Env {
    async fn patch_token(&self, cookie: &str, id: &str, body: Value) -> axum::response::Response {
        json_call(
            &self.app,
            Method::PATCH,
            &format!("/api/auth/agent-tokens/{id}"),
            Some(body),
            Some(cookie),
        )
        .await
    }

    async fn group(&self, name: &str, subjects: &[&str]) -> String {
        let name = name.to_owned();
        let subjects: Vec<String> = subjects.iter().map(|value| (*value).to_owned()).collect();
        self.state
            .with_db(move |database| {
                let group = subject_groups_store::create_subject_group(
                    database.connection(),
                    None,
                    &name,
                    &subjects,
                    0,
                    Timestamp::now(),
                )?;
                Ok(group.id.as_str())
            })
            .await
            .expect("create group")
    }
}

#[tokio::test]
async fn a_null_subject_group_clears_the_cap_and_a_missing_one_keeps_it() {
    let env = Env::new().await;
    let token = env
        .create_token(
            &env.owner_cookie,
            json!({ "name": "capped", "subject_group_id": env.medicine }),
        )
        .await;
    let id = token["id"].as_str().expect("id");
    let renamed = expect_json(
        env.patch_token(&env.owner_cookie, id, json!({ "name": "renamed" }))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(renamed["subject_group_id"], json!(env.medicine));
    let cleared = expect_json(
        env.patch_token(&env.owner_cookie, id, json!({ "subject_group_id": null }))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(cleared["subject_group_id"], Value::Null);
}

#[tokio::test]
async fn a_holder_may_narrow_but_never_widen_a_review_token() {
    let env = Env::new().await;
    let wide = env.group("Wide", &["anatomy", "law"]).await;
    let grants = json!([{ "scope_kind": "subject_group", "scope_id": wide, "role": "reviewer" }]);
    let reviewer = env.invite_user("none", grants, "holder").await;
    let token = env
        .create_token(
            &reviewer,
            json!({ "name": "bot", "subject_group_id": wide }),
        )
        .await;
    let id = token["id"].as_str().expect("id").to_owned();
    expect_json(
        env.patch_token(
            &env.owner_cookie,
            &id,
            json!({ "permissions": ["read", "propose", "review"] }),
        )
        .await,
        StatusCode::OK,
    )
    .await;

    // Keeping the review permission the owner granted is not granting it.
    expect_json(
        env.patch_token(&reviewer, &id, json!({ "permissions": ["read", "review"] }))
            .await,
        StatusCode::OK,
    )
    .await;

    let narrow = env.group("Narrow", &["anatomy"]).await;
    let grant = reinforce_core::auth::ScopeRole::Reviewer;
    let holder = token["user_id"].as_str().expect("user id").to_owned();
    for group in [narrow.clone()] {
        let holder = holder.clone();
        env.state
            .with_db(move |database| {
                reinforce_core::auth::upsert_user_grant(
                    database.connection(),
                    &holder.parse().expect("user id"),
                    reinforce_core::auth::ScopeKind::SubjectGroup,
                    &group,
                    grant,
                    None,
                    Timestamp::now(),
                )?;
                Ok(())
            })
            .await
            .expect("grant");
    }
    expect_json(
        env.patch_token(&reviewer, &id, json!({ "subject_group_id": narrow }))
            .await,
        StatusCode::OK,
    )
    .await;
    for wider in [json!(wide), Value::Null] {
        assert_eq!(
            env.patch_token(&reviewer, &id, json!({ "subject_group_id": wider }))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
}

fn image_card(resource_id: &str) -> Value {
    json!({ "operations": [{
        "op": "knowledge_card",
        "temp_ref": "$c1",
        "data": {
            "id": "$c1",
            "subject": "anatomy",
            "topics": [],
            "title": "Uses an upload",
            "blocks": [{ "type": "image", "resource_id": resource_id }],
            "anchor_ids": [],
            "status": "draft",
            "verification": "unchecked",
            "unsure_count": 0,
            "metadata": {},
            "created_at": "2026-01-01T00:00:00.000000Z",
            "updated_at": "2026-01-01T00:00:00.000000Z"
        }
    }] })
}

#[tokio::test]
async fn a_capped_token_references_its_own_upload_but_not_another_tokens() {
    let env = Env::new().await;
    let reviewer = env.scoped_reviewer("capped-uploader").await;
    let body = |name: &str| json!({ "name": name, "subject_group_id": env.medicine });
    let first = env.create_token(&reviewer, body("first")).await;
    let second = env.create_token(&reviewer, body("second")).await;
    let secret = |token: &Value| token["token"].as_str().expect("token").to_owned();

    let uploaded = expect_json(
        env.upload(&secret(&first), "own.svg", b"<svg>capped</svg>")
            .await,
        StatusCode::OK,
    )
    .await;
    let resource = uploaded["id"].as_str().expect("id");
    expect_json(
        token_post(
            &env.app,
            "/api/proposals",
            image_card(resource),
            &secret(&first),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        token_post(
            &env.app,
            "/api/proposals",
            image_card(resource),
            &secret(&second),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn two_users_can_upload_the_same_ordinary_image() {
    let env = Env::new().await;
    let mut ids = Vec::new();
    for name in ["first-user", "second-user"] {
        let cookie = env.scoped_reviewer(name).await;
        let token = env.create_token(&cookie, json!({ "name": name })).await;
        let secret = token["token"].as_str().expect("token");
        let uploaded = expect_json(
            env.upload(secret, "same.svg", b"<svg>same</svg>").await,
            StatusCode::OK,
        )
        .await;
        let id = uploaded["id"].as_str().expect("id").to_owned();
        expect_json(
            token_post(&env.app, "/api/proposals", image_card(&id), secret).await,
            StatusCode::OK,
        )
        .await;
        ids.push(id);
    }
    assert_eq!(ids[0], ids[1]);
}

#[tokio::test]
async fn single_mode_ignores_a_leftover_bearer_header() {
    let dir = TempDir::new();
    let state = AppState::open(&ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 0,
        db: dir.0.join("reinforce.db"),
        blobs: dir.0.join("blobs"),
        fonts: dir.0.join("fonts"),
        auth: AuthMode::Single,
        demo: false,
        plugins: None,
    })
    .await
    .expect("open state");
    let app = reinforce_server::app(state);
    let response = token_get(&app, "/api/notes", "left-over").await;
    expect_json(response, StatusCode::OK).await;
}
