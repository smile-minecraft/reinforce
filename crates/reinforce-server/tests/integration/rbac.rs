use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_core::content::{Anchor, KnowledgeCard, Resource};
use reinforce_core::content_store::{insert_anchor, insert_knowledge_card, upsert_resource};
use reinforce_core::primitives::{
    AnchorId, AnchorKind, CardStatus, ExportPolicy, KnowledgeCardId, ResourceId, ResourceKind,
    Sensitivity, Verification,
};
use reinforce_core::{ContentHash, Timestamp, subject_groups_store};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("reinforce-rbac-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    seed_test_owner(&state).await;
    (reinforce_server::app(state.clone()), state)
}

async fn api_call(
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
        && let Ok(value) = serde_json::from_str(data)
    {
        return value;
    }
    serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": text.into_owned() }))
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
        .expect("cookie utf8")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned()
}

async fn setup_and_login_owner(app: &Router<()>, state: &AppState) -> String {
    let setup_token = "owner-setup-secret-token";
    let token_hash = hash_token(setup_token);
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
                "token": setup_token,
                "username": "owner",
                "password": "owner-password-123"
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;

    let response = api_call(
        app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "owner", "password": "owner-password-123" })),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    extract_cookie(&response)
}

async fn mcp_call(app: &Router<()>, token: &str, body: Value) -> axum::response::Response {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::HOST, "127.0.0.1")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .expect("build mcp request");
    app.clone().oneshot(request).await.expect("run mcp request")
}

/// Initializes the transport and calls one tool, returning the response status
/// and body.
async fn mcp_initialize_and_tool(
    app: &Router<()>,
    token: &str,
    tool_name: &str,
    arguments: Value,
) -> (StatusCode, Value) {
    // A stateless transport answers every request on its own, so the handshake
    // and the call share nothing but the bearer token.
    let init = mcp_call(
        app,
        token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "rbac-test", "version": "0.1.0" }
            }
        }),
    )
    .await;
    if init.status() != StatusCode::OK {
        let status = init.status();
        return (status, read_json(init).await);
    }

    let response = mcp_call(
        app,
        token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments
            }
        }),
    )
    .await;
    let status = response.status();
    (status, read_json(response).await)
}

#[tokio::test]
async fn global_roles_restricted_preview_and_bound_mcp_tokens() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner_cookie = setup_and_login_owner(&app, &state).await;

    // Seed two subject groups (Medicine -> Clinical) and an unrelated subject (law),
    // plus an owner_only resource referenced by an anatomy card.
    let blobs_root = dir.0.join("blobs");
    let (_med_group_id, _clinical_group_id, _anatomy_card_id, law_card_id, restricted_res_id) =
        state
            .with_db(move |database| {
                let conn = database.connection();
                let now = Timestamp::now();
                let med = subject_groups_store::create_subject_group(
                    conn,
                    None,
                    "Medicine",
                    &["anatomy".into()],
                    0,
                    None,
                    now,
                )?;
                let clinical = subject_groups_store::create_subject_group(
                    conn,
                    Some(&med.id),
                    "Clinical",
                    &["cardiology".into()],
                    0,
                    None,
                    now,
                )?;

                let pdf_bytes = b"%PDF-1.4 secret textbook bytes";
                let sha = ContentHash::from_bytes(pdf_bytes);
                let blob_dir = blobs_root.join(&sha.as_str()[..2]);
                std::fs::create_dir_all(&blob_dir).unwrap();
                std::fs::write(blob_dir.join(sha.as_str()), pdf_bytes).unwrap();

                let resource = Resource {
                    id: ResourceId::generate(),
                    kind: ResourceKind::Pdf,
                    title: "Proprietary Atlas".into(),
                    sha256: sha,
                    byte_size: pdf_bytes.len() as i64,
                    page_count: Some(12),
                    width: None,
                    height: None,
                    license: None,
                    attribution_url: None,
                    attribution_notice: None,
                    sensitivity: Sensitivity::Restricted,
                    export_policy: ExportPolicy::OwnerOnly,
                    created_at: now,

                    owner_user_id: test_owner_id(),
                    visibility: reinforce_core::Visibility::Public,
                };
                upsert_resource(conn, &resource)?;

                let anchor = Anchor {
                    id: AnchorId::generate(),
                    resource_id: resource.id.clone(),
                    anchor_kind: AnchorKind::PdfPage,
                    pdf_page: Some(2),
                    printed_page: Some(2),
                    legend_pdf_page: None,
                    rect: None,
                    media_span: None,
                };
                insert_anchor(conn, &anchor)?;

                let anatomy_card = KnowledgeCard {
                    id: KnowledgeCardId::generate(),
                    subject: "anatomy".into(),
                    topics: vec![],
                    title: "Heart Valves".into(),
                    blocks: vec![],
                    anchor_ids: vec![anchor.id.clone()],
                    status: CardStatus::Published,
                    verification: Verification::Verified,
                    unsure_count: 0,
                    metadata: json!({}),
                    created_at: now,
                    updated_at: now,

                    owner_user_id: test_owner_id(),
                    visibility: reinforce_core::Visibility::Public,
                };
                insert_knowledge_card(conn, &anatomy_card)?;

                let law_card = KnowledgeCard {
                    id: KnowledgeCardId::generate(),
                    subject: "law".into(),
                    topics: vec![],
                    title: "Contract Formation".into(),
                    blocks: vec![],
                    anchor_ids: vec![],
                    status: CardStatus::Published,
                    verification: Verification::Verified,
                    unsure_count: 0,
                    metadata: json!({}),
                    created_at: now,
                    updated_at: now,

                    owner_user_id: test_owner_id(),
                    visibility: reinforce_core::Visibility::Public,
                };
                insert_knowledge_card(conn, &law_card)?;

                Ok((
                    med.id,
                    clinical.id,
                    anatomy_card.id,
                    law_card.id,
                    resource.id,
                ))
            })
            .await
            .expect("seed data");

    // 1. Owner invites alice as a site-wide contributor (roles are global
    //    in the v2 model; there are no per-subject grants to template).
    let contrib_invite = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({
                "role": "contributor",
                "note": "Medicine contributors"
            })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(contrib_invite["role"], "contributor");

    // Owner can list invites and revoke an extra invite.
    let temp_invite = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": "user" })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let listed_invites = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/auth/invites",
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed_invites["invites"].as_array().unwrap().len(), 2);
    expect_json(
        api_call(
            &app,
            Method::DELETE,
            &format!("/api/auth/invites/{}", temp_invite["id"].as_str().unwrap()),
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;

    // Register & login contributor (alice).
    let alice_reg = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "invite_code": contrib_invite["code"],
                "username": "alice",
                "password": "alice-password-123"
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let alice_id = alice_reg["user_id"].as_str().unwrap().to_owned();
    let alice_login = api_call(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "alice", "password": "alice-password-123" })),
        None,
    )
    .await;
    assert_eq!(alice_login.status(), StatusCode::OK);
    let alice_cookie = extract_cookie(&alice_login);

    // Register & login a plain user (bob).
    let bob_invite = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": "user" })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "invite_code": bob_invite["code"],
                "username": "bob",
                "password": "bob-password-123"
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let bob_login = api_call(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "bob", "password": "bob-password-123" })),
        None,
    )
    .await;
    let bob_cookie = extract_cookie(&bob_login);

    // 2. No subject isolation any more: published content is readable by
    //    every account, contributor and plain user alike.
    let alice_cards = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/knowledge_cards",
            None,
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(alice_cards.as_array().unwrap().len(), 2);
    assert_eq!(
        api_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{law_card_id}"),
            None,
            Some(&alice_cookie),
        )
        .await
        .status(),
        StatusCode::OK
    );

    // 3. Restricted resource (owner_only):
    //    - alice can preview inline through the readable public card (200)
    //    - bob previews it too: the referencing card is public site-wide
    //    - alice's sync snapshot excludes the owner_only resource bytes!
    let alice_blob = api_call(
        &app,
        Method::GET,
        &format!("/api/resources/{restricted_res_id}/blob"),
        None,
        Some(&alice_cookie),
    )
    .await;
    assert_eq!(alice_blob.status(), StatusCode::OK);
    assert_eq!(
        alice_blob
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        Some("inline")
    );
    assert_eq!(
        api_call(
            &app,
            Method::GET,
            &format!("/api/resources/{restricted_res_id}/blob"),
            None,
            Some(&bob_cookie),
        )
        .await
        .status(),
        StatusCode::OK,
        "bob previews through the same public reference"
    );
    let alice_sync = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/sync/content",
            None,
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(alice_sync["assets"].as_array().unwrap().is_empty());

    // 4. Contributor proposal permissions are site-wide:
    //    - alice can submit cardiology and law proposals alike
    //    - alice cannot approve her own proposal
    let make_card_op = |subject: &str| {
        json!({
            "operations": [{
                "op": "knowledge_card",
                "temp_ref": "$c1",
                "data": {
                    "id": "$c1",
                    "subject": subject,
                    "topics": [],
                    "title": format!("{subject} draft"),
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
    };
    let alice_proposal = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(make_card_op("cardiology")),
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let proposal_id = alice_proposal["id"].as_str().unwrap().to_owned();
    assert_eq!(alice_proposal["submitted_by_user_id"], alice_id);

    // Law proposals are equally submittable by a contributor now.
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(make_card_op("law")),
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    // Approving her own proposal stays forbidden: self-review is banned
    // by account, contributor standing notwithstanding.
    assert_eq!(
        api_call(
            &app,
            Method::POST,
            &format!("/api/proposals/{proposal_id}/approve"),
            Some(json!({ "promote_verified": true })),
            Some(&alice_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // 5. User-bound MCP agent tokens:
    //    - bob (plain user) may hold tokens, but cannot grant review
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({ "name": "bob-bot" })),
            Some(&bob_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        api_call(
            &app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "bob-review-bot",
                "permissions": ["read", "review"]
            })),
            Some(&bob_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    //    - alice (contributor) creates a read_only token and a propose token
    let ro_token = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "alice-ro",
                "scope": "read_only"
            })),
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let propose_token = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "alice-writer",
                "scope": "propose"
            })),
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await["token"]
        .as_str()
        .unwrap()
        .to_owned();

    // read_only token can search both subjects and cannot submit proposals.
    let (status, search_res) =
        mcp_initialize_and_tool(&app, &ro_token, "card_search", json!({ "q": "Heart" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        search_res["result"]["structuredContent"]["hits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (_, law_search) =
        mcp_initialize_and_tool(&app, &ro_token, "card_search", json!({ "q": "Contract" })).await;
    assert_eq!(
        law_search["result"]["structuredContent"]["hits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (_, ro_submit) = mcp_initialize_and_tool(
        &app,
        &ro_token,
        "proposal_submit_batch",
        make_card_op("cardiology"),
    )
    .await;
    assert!(ro_submit["error"].is_object());

    // The propose token submits in any subject; there is no cap to escape.
    let (_, clinical_submit) = mcp_initialize_and_tool(
        &app,
        &propose_token,
        "proposal_submit_batch",
        make_card_op("cardiology"),
    )
    .await;
    assert_eq!(
        clinical_submit["result"]["structuredContent"]["proposal"]["submitted_by_user_id"],
        alice_id
    );
    let (_, anatomy_submit) = mcp_initialize_and_tool(
        &app,
        &propose_token,
        "proposal_submit_batch",
        make_card_op("anatomy"),
    )
    .await;
    assert_eq!(
        anatomy_submit["result"]["structuredContent"]["proposal"]["submitted_by_user_id"],
        alice_id
    );

    // Non-owner token cannot read owner's study_weakness_report.
    let (_, cross_weakness) = mcp_initialize_and_tool(
        &app,
        &ro_token,
        "study_weakness_report",
        json!({ "user_id": state.owner_id.as_str() }),
    )
    .await;
    assert!(cross_weakness["error"].is_object());

    // 6. Account management: the owner (a different account) approves
    //    alice's proposal; contributor standing alone never lifts the
    //    self-review ban.
    expect_json(
        api_call(
            &app,
            Method::POST,
            &format!("/api/proposals/{proposal_id}/approve"),
            Some(json!({ "promote_verified": true })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;

    // 7. Password change for alice works and old password stops working.
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/password",
            Some(json!({
                "current_password": "alice-password-123",
                "new_password": "alice-new-password-456"
            })),
            Some(&alice_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        api_call(
            &app,
            Method::POST,
            "/api/auth/login",
            Some(json!({ "username": "alice", "password": "alice-password-123" })),
            None,
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );

    // 8. Disabling alice immediately invalidates both her session cookie and her MCP token.
    expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/auth/users/{alice_id}"),
            Some(json!({ "disabled": true })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        api_call(
            &app,
            Method::GET,
            "/api/auth/session",
            None,
            Some(&alice_cookie)
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let (mcp_status, _) =
        mcp_initialize_and_tool(&app, &propose_token, "card_search", json!({ "q": "Heart" })).await;
    assert_eq!(mcp_status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rbac_security_regressions() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner_cookie = setup_and_login_owner(&app, &state).await;

    let (med_id, clinical_id) = state
        .with_db(move |database| {
            let conn = database.connection();
            let now = Timestamp::now();
            let med = subject_groups_store::create_subject_group(
                conn,
                None,
                "Medicine",
                &["anatomy".into()],
                0,
                None,
                now,
            )?;
            let clinical = subject_groups_store::create_subject_group(
                conn,
                Some(&med.id),
                "Clinical",
                &["cardiology".into()],
                0,
                None,
                now,
            )?;
            Ok((med.id, clinical.id))
        })
        .await
        .expect("seed groups");

    // Create a site-wide contributor (carol).
    let invite = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": "contributor" })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let carol_id = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "invite_code": invite["code"],
                "username": "carol",
                "password": "carol-password-123"
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await["user_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let carol_login = api_call(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "carol", "password": "carol-password-123" })),
        None,
    )
    .await;
    let carol_cookie = extract_cookie(&carol_login);

    // 1. A contributor may reparent Clinical to the root (folder editing
    //    is contributor-and-up site-wide; there is no per-group grant).
    assert_eq!(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/subject_groups/{clinical_id}"),
            Some(json!({ "parent_id": null })),
            Some(&carol_cookie),
        )
        .await
        .status(),
        StatusCode::OK
    );
    // Renaming while keeping the same parent is likewise allowed.
    assert_eq!(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/subject_groups/{clinical_id}"),
            Some(json!({ "parent_id": null, "name": "Clinical Updated" })),
            Some(&carol_cookie),
        )
        .await
        .status(),
        StatusCode::OK
    );
    let _ = med_id;

    // 2. Owner creates a law proposal and an MCP token; the token (acting
    //    for the owner account) sees the owner's own law proposal.
    let law_proposal = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [{
                    "op": "knowledge_card",
                    "temp_ref": "$law1",
                    "data": {
                        "id": "$law1",
                        "subject": "law",
                        "topics": [],
                        "title": "Secret Law Draft",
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
            })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let law_proposal_id = law_proposal["id"].as_str().unwrap().to_owned();

    let owner_token = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/agent-tokens",
            Some(json!({
                "name": "owner-writer",
                "scope": "propose"
            })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, list_res) = mcp_initialize_and_tool(
        &app,
        &owner_token,
        "proposal_list",
        json!({ "status": "pending" }),
    )
    .await;
    let pending = list_res["result"]["structuredContent"]["proposals"]
        .as_array()
        .unwrap();
    assert!(
        pending
            .iter()
            .any(|proposal| proposal["id"] == json!(law_proposal_id)),
        "{list_res}"
    );
    let (_, get_res) = mcp_initialize_and_tool(
        &app,
        &owner_token,
        "proposal_get",
        json!({ "id": law_proposal_id }),
    )
    .await;
    assert_eq!(
        get_res["result"]["structuredContent"]["proposal"]["id"],
        json!(law_proposal_id)
    );

    // 3. An unscoped resource-only batch from an admin token stages fine
    //    (contributor standing covers unscoped operations).
    let (_, unscoped_submit) = mcp_initialize_and_tool(
        &app,
        &owner_token,
        "proposal_submit_batch",
        json!({
            "operations": [{
                "op": "resource",
                "temp_ref": "$r1",
                "data": {
                    "id": "$r1",
                    "kind": "pdf",
                    "title": "Unscoped",
                    "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                    "byte_size": 10,
                    "sensitivity": "normal",
                    "export_policy": "allow",
                    "created_at": "2026-01-01T00:00:00.000000Z"
                }
            }]
        }),
    )
    .await;
    assert!(unscoped_submit.get("error").is_none(), "{unscoped_submit}");

    // 4. Demoting a contributor revokes their ability to edit their own pending proposal.
    let carol_prop = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [{
                    "op": "knowledge_card",
                    "temp_ref": "$c1",
                    "data": {
                        "id": "$c1",
                        "subject": "cardiology",
                        "topics": [],
                        "title": "ECG",
                        "blocks": [{"type": "markdown", "text": "v1"}],
                        "anchor_ids": [],
                        "status": "draft",
                        "verification": "unchecked",
                        "unsure_count": 0,
                        "metadata": {},
                        "created_at": "2026-01-01T00:00:00.000000Z",
                        "updated_at": "2026-01-01T00:00:00.000000Z"
                    }
                }]
            })),
            Some(&carol_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let carol_prop_id = carol_prop["id"].as_str().unwrap().to_owned();

    // 5. Atomic update_user_route: an unknown role variant is rejected
    //    before anything changes.
    assert_eq!(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/auth/users/{carol_id}"),
            Some(json!({ "role": "member" })),
            Some(&owner_cookie),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    let carol_after_failed = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/auth/users/{carol_id}"),
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(carol_after_failed["role"], "contributor");

    // Now validly demote carol to plain user -> cannot edit pending proposal anymore.
    expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/auth/users/{carol_id}"),
            Some(json!({ "role": "user" })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/proposals/{carol_prop_id}/operations/0"),
            Some(json!({
                "data": {
                    "id": "$c1",
                    "subject": "cardiology",
                    "topics": [],
                    "title": "ECG v2",
                    "blocks": [{"type": "markdown", "text": "v2"}],
                    "anchor_ids": [],
                    "status": "draft",
                    "verification": "unchecked",
                    "unsure_count": 0,
                    "metadata": {},
                    "created_at": "2026-01-01T00:00:00.000000Z",
                    "updated_at": "2026-01-01T00:00:00.000000Z"
                }
            })),
            Some(&carol_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn proposal_resource_and_media_smuggling_blocked() {
    use reinforce_core::content::{Edge, EdgeEndpoint, ExamSet, QuestionGroup};
    use reinforce_core::content_store::{insert_edge, insert_exam_set, insert_question_group};
    use reinforce_core::primitives::{EdgeId, EdgeType, ExamSetId, QuestionGroupId, SourceKind};

    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let owner_cookie = setup_and_login_owner(&app, &state).await;

    let (
        anatomy_res_id,
        anatomy_res_sha,
        anatomy_anchor_id,
        anatomy_edge_id,
        anatomy_exam_set_id,
        anatomy_qgroup_id,
        law_card_a_id,
        law_card_b_id,
    ) = state
        .with_db(move |database| {
            let conn = database.connection();
            let now = Timestamp::now();

            let sha = ContentHash::from_bytes(b"secret-anatomy-pdf");
            let res = Resource {
                id: ResourceId::generate(),
                kind: ResourceKind::Pdf,
                title: "Anatomy Atlas".into(),
                sha256: sha.clone(),
                byte_size: 18,
                page_count: Some(5),
                width: None,
                height: None,
                license: None,
                attribution_url: None,
                attribution_notice: None,
                sensitivity: Sensitivity::Restricted,
                export_policy: ExportPolicy::OwnerOnly,
                created_at: now,
                owner_user_id: test_owner_id(),
                // Private: dave must not preview it directly or by reference.
                visibility: reinforce_core::Visibility::Private,
            };
            upsert_resource(conn, &res)?;

            let anchor = Anchor {
                id: AnchorId::generate(),
                resource_id: res.id.clone(),
                anchor_kind: AnchorKind::PdfPage,
                pdf_page: Some(1),
                printed_page: Some(1),
                legend_pdf_page: None,
                rect: None,
                media_span: None,
            };
            insert_anchor(conn, &anchor)?;

            let anatomy_card_1 = KnowledgeCard {
                id: KnowledgeCardId::generate(),
                subject: "anatomy".into(),
                topics: vec![],
                title: "Aorta".into(),
                blocks: vec![],
                anchor_ids: vec![anchor.id.clone()],
                status: CardStatus::Published,
                verification: Verification::Verified,
                unsure_count: 0,
                metadata: json!({}),
                created_at: now,
                updated_at: now,

                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Private,
            };
            let anatomy_card_2 = KnowledgeCard {
                id: KnowledgeCardId::generate(),
                subject: "anatomy".into(),
                topics: vec![],
                title: "Vena Cava".into(),
                blocks: vec![],
                anchor_ids: vec![],
                status: CardStatus::Published,
                verification: Verification::Verified,
                unsure_count: 0,
                metadata: json!({}),
                created_at: now,
                updated_at: now,

                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Private,
            };
            insert_knowledge_card(conn, &anatomy_card_1)?;
            insert_knowledge_card(conn, &anatomy_card_2)?;

            let edge = Edge {
                id: EdgeId::generate(),
                edge_type: EdgeType::ConfusableWith,
                from: EdgeEndpoint::Card {
                    id: anatomy_card_1.id.clone(),
                },
                to: EdgeEndpoint::Card {
                    id: anatomy_card_2.id.clone(),
                },
                created_at: now,
            };
            insert_edge(conn, &edge)?;

            let exam_set = ExamSet {
                id: ExamSetId::generate(),
                subject: "anatomy".into(),
                title: "Anatomy Midterm".into(),
                source_kind: SourceKind::QuestionBank,
                exam_year: None,
                source_resource_id: None,
                expected_questions: None,
                metadata: json!({}),
                is_complete: false,

                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Public,
            };
            insert_exam_set(conn, &exam_set)?;

            let qgroup = QuestionGroup {
                id: QuestionGroupId::generate(),
                exam_set_id: Some(exam_set.id.clone()),
                title: Some("Anatomy Case".into()),
                shared_stem_blocks: vec![],

                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Public,
            };
            insert_question_group(conn, &qgroup)?;

            let law_a = KnowledgeCard {
                id: KnowledgeCardId::generate(),
                subject: "law".into(),
                topics: vec![],
                title: "Tort".into(),
                blocks: vec![],
                anchor_ids: vec![],
                status: CardStatus::Published,
                verification: Verification::Verified,
                unsure_count: 0,
                metadata: json!({}),
                created_at: now,
                updated_at: now,

                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Public,
            };
            let law_b = KnowledgeCard {
                id: KnowledgeCardId::generate(),
                subject: "law".into(),
                topics: vec![],
                title: "Contract".into(),
                blocks: vec![],
                anchor_ids: vec![],
                status: CardStatus::Published,
                verification: Verification::Verified,
                unsure_count: 0,
                metadata: json!({}),
                created_at: now,
                updated_at: now,

                owner_user_id: test_owner_id(),
                visibility: reinforce_core::Visibility::Public,
            };
            insert_knowledge_card(conn, &law_a)?;
            insert_knowledge_card(conn, &law_b)?;

            Ok((
                res.id,
                sha.as_str().to_owned(),
                anchor.id,
                edge.id,
                exam_set.id,
                qgroup.id,
                law_a.id,
                law_b.id,
            ))
        })
        .await
        .expect("seed fixtures");

    // Register a site-wide contributor (dave).
    let invite = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": "contributor" })),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "invite_code": invite["code"],
                "username": "dave",
                "password": "dave-password-123"
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let dave_login = api_call(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "dave", "password": "dave-password-123" })),
        None,
    )
    .await;
    let dave_cookie = extract_cookie(&dave_login);

    // Blocker 1: smuggling an existing OwnerOnly Resource (by id or sha256) in a law batch
    // to downgrade export_policy or unlock preview must be rejected.
    assert_eq!(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [
                    {
                        "op": "resource",
                        "data": {
                            "id": anatomy_res_id.as_str(),
                            "kind": "pdf",
                            "title": "Downgraded",
                            "sha256": anatomy_res_sha,
                            "byte_size": 18,
                            "sensitivity": "normal",
                            "export_policy": "allow",
                            "created_at": "2026-01-01T00:00:00.000000Z"
                        }
                    },
                    {
                        "op": "knowledge_card",
                        "temp_ref": "$law_c",
                        "data": {
                            "id": "$law_c",
                            "subject": "law",
                            "topics": [],
                            "title": "Smuggled",
                            "blocks": [{"type": "markdown", "text": "x"}],
                            "anchor_ids": [],
                            "status": "draft",
                            "verification": "unchecked",
                            "unsure_count": 0,
                            "metadata": {},
                            "created_at": "2026-01-01T00:00:00.000000Z",
                            "updated_at": "2026-01-01T00:00:00.000000Z"
                        }
                    }
                ]
            })),
            Some(&dave_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Blocker 2: law reviewer creates a valid law proposal, then tries to edit_operation
    // to inject anatomy's unauthorized anchor_id -> must be rejected (403).
    let valid_law_prop = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [{
                    "op": "knowledge_card",
                    "temp_ref": "$law_edit",
                    "data": {
                        "id": "$law_edit",
                        "subject": "law",
                        "topics": [],
                        "title": "Valid Law",
                        "blocks": [{"type": "markdown", "text": "v1"}],
                        "anchor_ids": [],
                        "status": "draft",
                        "verification": "unchecked",
                        "unsure_count": 0,
                        "metadata": {},
                        "created_at": "2026-01-01T00:00:00.000000Z",
                        "updated_at": "2026-01-01T00:00:00.000000Z"
                    }
                }]
            })),
            Some(&dave_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let prop_id = valid_law_prop["id"].as_str().unwrap();
    assert_eq!(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/proposals/{prop_id}/operations/0"),
            Some(json!({
                "data": {
                    "id": valid_law_prop["payload"]["operations"][0]["id"],
                    "subject": "law",
                    "topics": [],
                    "title": "Valid Law",
                    "blocks": [{"type": "markdown", "text": "v2"}],
                    "anchor_ids": [anatomy_anchor_id.as_str()],
                    "status": "draft",
                    "verification": "unchecked",
                    "unsure_count": 0,
                    "metadata": {},
                    "created_at": "2026-01-01T00:00:00.000000Z",
                    "updated_at": "2026-01-01T00:00:00.000000Z"
                }
            })),
            Some(&dave_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Subject-scoped hijack rules are gone with the grants model: a
    // contributor may stage an edge overwrite across subjects (the
    // write-engine follow-up owns endpoint-integrity rules). The
    // resource/media guards above are the ones that remain.
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [{
                    "op": "edge",
                    "data": {
                        "id": anatomy_edge_id.as_str(),
                        "edge_type": "confusable_with",
                        "from": { "kind": "card", "id": law_card_a_id.as_str() },
                        "to": { "kind": "card", "id": law_card_b_id.as_str() },
                        "created_at": "2026-01-01T00:00:00.000000Z"
                    }
                }]
            })),
            Some(&dave_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;

    // Attaching a law QuestionCard to an existing anatomy ExamSet or
    // QuestionGroup likewise stages under the global-role model.
    expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [{
                    "op": "question_card",
                    "temp_ref": "$q1",
                    "data": {
                        "id": "$q1",
                        "exam_set_id": anatomy_exam_set_id.as_str(),
                        "question_group_id": anatomy_qgroup_id.as_str(),
                        "question_no": 1,
                        "subject": "law",
                        "topics": [],
                        "stem_blocks": [{"type": "markdown", "text": "Q?"}],
                        "explanation_blocks": [],
                        "anchor_ids": [],
                        "question_type": "single_choice",
                        "grading_mode": "exact",
                        "options": [
                            {"key": "A", "content": "a", "explanation": null, "linked_card_ids": []},
                            {"key": "B", "content": "b", "explanation": null, "linked_card_ids": []}
                        ],
                        "answer": ["A"],
                        "accepted_answers": [],
                        "answer_source_kind": "official",
                        "answer_basis": null,
                        "duplicate_question_id": null,
                        "status": "draft",
                        "verification": "unchecked",
                        "unsure_count": 0,
                        "metadata": {},
                        "created_at": "2026-01-01T00:00:00.000000Z",
                        "updated_at": "2026-01-01T00:00:00.000000Z"
                    }
                }]
            })),
            Some(&dave_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
}
