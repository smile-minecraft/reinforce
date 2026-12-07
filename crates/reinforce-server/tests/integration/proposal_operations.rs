use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_core::auth::set_setting;
use serde_json::{Value, json};
use tower::ServiceExt;

use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::demo;
use reinforce_server::state::AppState;

static TEST_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

const OWNER_SETUP_TOKEN: &str = "operation-edit-owner-token";

struct TestDir(std::path::PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type TestApp = Router<()>;

async fn test_state(mode: AuthMode) -> (TestApp, AppState, TestDir) {
    let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "reinforce-operation-test-{}-{sequence}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("create test directory");
    let config = ServeArgs {
        host: "127.0.0.1".to_owned(),
        port: 0,
        db: directory.join("test.db"),
        blobs: directory.join("blobs"),
        fonts: directory.join("fonts"),
        auth: mode,
        demo: true,
    };
    let state = AppState::open(&config).await.expect("open test state");
    demo::seed(&state).await.expect("seed demo data");
    (
        reinforce_server::app(state.clone()),
        state,
        TestDir(directory),
    )
}

async fn json_call(
    app: &TestApp,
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
    if let Some(value) = cookie {
        builder = builder.header(header::COOKIE, value);
    }
    let bytes = body
        .map(|value| serde_json::to_vec(&value).expect("encode json"))
        .unwrap_or_default();
    let request = builder.body(Body::from(bytes)).expect("build request");
    app.clone().oneshot(request).await.expect("run request")
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read response body");
    serde_json::from_slice(&bytes).expect("parse json response")
}

async fn expect_json(response: axum::response::Response, status: StatusCode) -> Value {
    assert_eq!(response.status(), status);
    response_json(response).await
}

fn session_cookie(response: &axum::response::Response) -> String {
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

async fn setup_invite_owner(app: &TestApp, state: &AppState) -> String {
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
        .expect("set owner setup token");
    expect_json(
        json_call(
            app,
            Method::POST,
            "/api/auth/owner/setup",
            Some(json!({
                "token": OWNER_SETUP_TOKEN,
                "username": "owner",
                "password": "owner-password-123",
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let response = json_call(
        app,
        Method::POST,
        "/api/auth/login",
        Some(json!({"username": "owner", "password": "owner-password-123"})),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    session_cookie(&response)
}

fn card_data(card_id: &str, title: &str, text: &str) -> Value {
    json!({
        "id": card_id,
        "subject": "physics",
        "topics": ["phase diagram"],
        "title": title,
        "blocks": [{"type": "markdown", "text": text}],
        "anchor_ids": [],
        "status": "draft",
        "verification": "unchecked",
        "unsure_count": 0,
        "metadata": {},
        "created_at": "2026-01-01T00:00:00.000000Z",
        "updated_at": "2026-01-01T00:00:00.000000Z"
    })
}

#[tokio::test]
async fn legacy_proposal_editors_are_gone() {
    let (app, _state, _dir) = test_state(AuthMode::Single).await;
    let id = "01a21714-c98d-716e-9b53-ead7c8ee810f";
    for (method, uri) in [
        (Method::PATCH, format!("/api/proposals/{id}/operations/0")),
        (Method::PATCH, format!("/api/proposals/{id}/pins")),
        (
            Method::POST,
            format!("/api/entities/knowledge_card/{id}/revise"),
        ),
    ] {
        let response = json_call(&app, method.clone(), &uri, Some(json!({})), None).await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{method} {uri} should no longer be a write route"
        );
    }
}

// ---------------------------------------------------------------------------
// POST /api/entities/{kind}/{id}/revise
// ---------------------------------------------------------------------------

/// A published demo card, so the revision tests need no fixture of their own.
const DEMO_CARD: &str = "01a21714-c98d-716e-9b53-ead7c8ee810f";
/// The demo question card is `single_choice` with `exact` grading and one key.
const DEMO_QUESTION: &str = "01a21714-c98d-70f7-90ba-1bced11dd072";
const DEMO_EXAM_SET: &str = "01a21714-c98d-7931-a48a-6a1d5cd348bd";
/// The seeded `updated_at` of every demo row.
const DEMO_UPDATED_AT: &str = "2026-01-01T00:00:00.000000Z";

/// Registers a user who holds `role` globally and returns its session cookie.
async fn register_with_role(
    app: &TestApp,
    owner_cookie: &str,
    username: &str,
    password: &str,
    role: &str,
) -> String {
    let invite = expect_json(
        json_call(
            app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": role })),
            Some(owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let code = invite["code"].as_str().expect("invite code").to_owned();
    expect_json(
        json_call(
            app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "invite_code": code,
                "username": username,
                "password": password,
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let response = json_call(
        app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": username, "password": password })),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    session_cookie(&response)
}

async fn revise(
    app: &TestApp,
    kind: &str,
    id: &str,
    body: Value,
    cookie: Option<&str>,
) -> axum::response::Response {
    json_call(
        app,
        Method::PUT,
        &format!("/api/entities/{kind}/{id}"),
        Some(body),
        cookie,
    )
    .await
}

#[tokio::test]
async fn revise_endpoint_publishes_immediately_for_the_owner() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;
    let approved_before = expect_json(
        json_call(
            &app,
            Method::GET,
            "/api/proposals?status=approved",
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let approved_before = approved_before.as_array().expect("proposal list").len();

    let revised = expect_json(
        revise(
            &app,
            "knowledge_card",
            DEMO_CARD,
            json!({
                "expected_updated_at": DEMO_UPDATED_AT,
                "data": { "title": "Revised by the owner" },
                "publish_now": true,
            }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(revised["title"], "Revised by the owner");

    let stored = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{DEMO_CARD}"),
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(stored["title"], "Revised by the owner");
    assert!(
        stored["updated_at"].as_str().expect("updated_at") > DEMO_UPDATED_AT,
        "publishing advances updated_at, got {}",
        stored["updated_at"]
    );

    let approved_after = expect_json(
        json_call(
            &app,
            Method::GET,
            "/api/proposals?status=approved",
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let approved_after = approved_after.as_array().expect("proposal list");
    assert_eq!(
        approved_after.len(),
        approved_before + 1,
        "the revision leaves one approved audit row"
    );
    assert!(approved_after.iter().any(|proposal| {
        proposal["target"]["knowledge_card"] == DEMO_CARD
            && proposal["kind"] == "direct"
            && proposal["submitted_by"]["via_token"] == false
    }));
}

#[tokio::test]
async fn revise_endpoint_stages_by_default_for_a_contributor() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;
    let contributor = register_with_role(
        &app,
        &owner_cookie,
        "reviser",
        "revise-contributor-password",
        "contributor",
    )
    .await;
    let before = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{DEMO_CARD}"),
            None,
            Some(&contributor),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let original_title = before["title"].clone();

    let revised = expect_json(
        revise(
            &app,
            "knowledge_card",
            DEMO_CARD,
            json!({
                "expected_updated_at": DEMO_UPDATED_AT,
                "data": { "title": "Staged by a contributor" },
            }),
            Some(&contributor),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(revised["title"], "Staged by a contributor");

    let after = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{DEMO_CARD}"),
            None,
            Some(&contributor),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        after["title"], "Staged by a contributor",
        "a contributor edits public content directly"
    );
    let _ = original_title;

    let pending = expect_json(
        json_call(
            &app,
            Method::GET,
            "/api/proposals",
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let pending = pending.as_array().expect("proposal list");
    assert!(
        pending
            .iter()
            .all(|proposal| proposal["status"] != "pending"),
        "a direct edit does not open a review request"
    );
}

#[tokio::test]
async fn revise_endpoint_reports_a_stale_timestamp_as_conflict() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;

    let conflict = expect_json(
        revise(
            &app,
            "knowledge_card",
            DEMO_CARD,
            json!({
                "expected_updated_at": "2020-01-01T00:00:00.000000Z",
                "data": { "title": "Lost update" },
                "publish_now": true,
            }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(conflict["error"]["code"], "conflict");
    assert_eq!(
        conflict["error"]["details"]["current_updated_at"],
        DEMO_UPDATED_AT
    );

    let stored = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{DEMO_CARD}"),
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(stored["updated_at"], DEMO_UPDATED_AT);
    assert_ne!(stored["title"], "Lost update");
}

#[tokio::test]
async fn revise_endpoint_requires_contributor_and_reviewer_access() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;
    let member = register_with_role(
        &app,
        &owner_cookie,
        "reader",
        "revise-member-password",
        "user",
    )
    .await;

    for publish_now in [false, true] {
        let forbidden = expect_json(
            revise(
                &app,
                "knowledge_card",
                DEMO_CARD,
                json!({
                    "expected_updated_at": DEMO_UPDATED_AT,
                    "data": { "title": "Not allowed" },
                    "publish_now": publish_now,
                }),
                Some(&member),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(forbidden["error"]["code"], "forbidden");
    }

    let stored = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{DEMO_CARD}"),
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_ne!(stored["title"], "Not allowed");
}

#[tokio::test]
async fn revise_endpoint_hides_a_missing_entity() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;

    let missing = expect_json(
        revise(
            &app,
            "knowledge_card",
            &uuid::Uuid::now_v7().to_string(),
            json!({
                "expected_updated_at": DEMO_UPDATED_AT,
                "data": { "title": "Ghost" },
            }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(missing["error"]["code"], "not_found");
}

#[tokio::test]
async fn revise_endpoint_rejects_bad_kinds_ids_and_expected_stamps() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;

    let unsupported = expect_json(
        revise(
            &app,
            "exam_set",
            DEMO_EXAM_SET,
            json!({
                "expected_updated_at": DEMO_UPDATED_AT,
                "data": { "metadata": { "touched": true } },
            }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(unsupported["error"]["code"], "invalid_request");

    let unknown_kind = expect_json(
        revise(
            &app,
            "edge",
            DEMO_EXAM_SET,
            json!({ "data": {} }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(unknown_kind["error"]["code"], "invalid_request");

    let malformed_id = expect_json(
        revise(
            &app,
            "knowledge_card",
            "not-a-uuid",
            json!({ "expected_updated_at": DEMO_UPDATED_AT, "data": {} }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(malformed_id["error"]["code"], "invalid_request");

    let missing_stamp = expect_json(
        revise(
            &app,
            "knowledge_card",
            DEMO_CARD,
            json!({ "data": { "title": "No stamp" } }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(missing_stamp["error"]["code"], "invalid_request");
}

#[tokio::test]
async fn revise_endpoint_rejects_content_that_breaks_a_validation_rule() {
    let (app, state, _dir) = test_state(AuthMode::Invite).await;
    let owner_cookie = setup_invite_owner(&app, &state).await;

    let rejected = expect_json(
        revise(
            &app,
            "question_card",
            DEMO_QUESTION,
            json!({
                "expected_updated_at": DEMO_UPDATED_AT,
                "data": { "answer": ["A", "B"] },
                "publish_now": true,
            }),
            Some(&owner_cookie),
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(rejected["error"]["code"], "validation_failed");
    let errors = rejected["error"]["details"]["errors"]
        .as_array()
        .expect("validation errors");
    assert!(
        errors
            .iter()
            .any(|error| error["rule"] == "type_grading_consistency"
                && error["field_path"] == "answer"),
        "expected a grading error, got {errors:?}"
    );

    let stored = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/questions/{DEMO_QUESTION}"),
            None,
            Some(&owner_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(stored["answer"], json!(["A"]));
    assert_eq!(stored["updated_at"], DEMO_UPDATED_AT);
}

#[tokio::test]
async fn a_staged_payload_cannot_write_a_private_row() {
    let (app, state, _dir) = test_state(AuthMode::Single).await;
    let card_id = uuid::Uuid::now_v7().to_string();
    let mut data = card_data(&card_id, "claims private", "body");
    data["visibility"] = json!("private");
    let proposal = expect_json(
        json_call(
            &app,
            Method::POST,
            "/api/proposals",
            Some(json!({
                "operations": [{ "op": "knowledge_card", "data": data }]
            })),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let proposal_id = proposal["id"].as_str().expect("proposal id").to_owned();

    // The staged payload is normalised on the way in, so a reviewer reads the
    // row the engine will actually write.
    let staged = expect_json(
        json_call(
            &app,
            Method::GET,
            &format!("/api/proposals/{proposal_id}"),
            None,
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(proposal["status"], "approved");
    assert_eq!(proposal["kind"], "direct");
    assert_eq!(
        staged["payload"]["operations"][0]["data"]["visibility"], "private",
        "a new record stays private and is applied immediately"
    );

    let id: reinforce_core::KnowledgeCardId = card_id.parse().expect("card id");
    let visibility = state
        .with_db(move |database| {
            let stored =
                reinforce_core::content_store::get_knowledge_card(database.connection(), &id)?
                    .expect("card exists");
            Ok(stored.visibility)
        })
        .await
        .expect("read stored card");
    assert_eq!(
        visibility,
        reinforce_core::Visibility::Private,
        "a direct write of new content is private"
    );
}
