//! Cross-entry-point isolation for the permissions v2 read rule.
//!
//! One private row set owned by account A is pushed through every read surface
//! the server exposes over HTTP: content reads, list pages, full-text search,
//! the sync snapshot, study sessions and the library tree. B (plain user), the
//! contributor and the admin must see nothing of it and answer 404, while A
//! sees its own rows with the access view attached. A public row then checks
//! the other direction: everybody reads it and the capability table follows
//! the role matrix.

use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use reinforce_core::content::{
    ExamSet, KnowledgeCard, Note, QuestionCard, QuestionGroup, QuestionOption, Resource,
};
use reinforce_core::content_store;
use reinforce_core::primitives::{
    AnswerSourceKind, CardStatus, ExportPolicy, GradingMode, QuestionType, ResourceKind,
    Sensitivity, SourceKind, Verification,
};
use reinforce_core::{ContentBlock, ContentHash, Timestamp, UserId, Visibility};
use reinforce_server::auth::hash_token;
use reinforce_server::config::{AuthMode, ServeArgs};
use reinforce_server::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

const PRIVATE_NOTE: &str = "01a30000-0000-7000-8000-000000000101";
const PRIVATE_CARD: &str = "01a30000-0000-7000-8000-000000000102";
const PRIVATE_SET: &str = "01a30000-0000-7000-8000-000000000103";
const PRIVATE_GROUP: &str = "01a30000-0000-7000-8000-000000000104";
const PRIVATE_QUESTION: &str = "01a30000-0000-7000-8000-000000000105";
const PRIVATE_RESOURCE: &str = "01a30000-0000-7000-8000-000000000106";
const PUBLIC_CARD: &str = "01a30000-0000-7000-8000-000000000107";

/// A word that only exists inside A's private rows, long enough for the FTS
/// branch of the search endpoint.
const PRIVATE_TERM: &str = "zzprivatezz";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("reinforce-visibility-{}", uuid::Uuid::now_v7()));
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
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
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
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "login {username}");
    extract_cookie(&response)
}

/// Creates the site administrator through the first-run setup token.
async fn setup_admin(app: &TestApp, state: &AppState) -> String {
    const SETUP_TOKEN: &str = "visibility-setup-token";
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
        )
        .await,
        StatusCode::OK,
    )
    .await;
    login(app, "admin", ADMIN_PASSWORD).await
}

/// Invites one account with the given role and returns its id and session.
async fn invite_account(
    app: &TestApp,
    admin_cookie: &str,
    role: &str,
    username: &str,
) -> (UserId, String) {
    let password = format!("{username}-password-1");
    let invite = expect_json(
        api_call(
            app,
            Method::POST,
            "/api/auth/invites",
            Some(json!({ "role": role })),
            Some(admin_cookie),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let code = invite["code"].as_str().expect("invite code").to_owned();
    let registered = expect_json(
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
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let user_id = registered["user_id"]
        .as_str()
        .expect("registered user id")
        .parse()
        .expect("user id");
    let cookie = login(app, username, &password).await;
    (user_id, cookie)
}

fn stamp() -> Timestamp {
    "2026-02-01T00:00:00.000000Z".parse().expect("timestamp")
}

fn knowledge_card(id: &str, title: &str, owner: &UserId, visibility: Visibility) -> KnowledgeCard {
    KnowledgeCard {
        id: id.parse().expect("card id"),
        subject: "physics".to_owned(),
        topics: Vec::new(),
        title: title.to_owned(),
        blocks: vec![ContentBlock::Markdown {
            text: format!("{title} body"),
        }],
        anchor_ids: Vec::new(),
        status: CardStatus::Published,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: stamp(),
        updated_at: stamp(),
        owner_user_id: owner.clone(),
        visibility,
    }
}

/// Seeds A's private content plus one public card A owns, all in one write.
async fn seed_content(state: &AppState, owner: &UserId) {
    let owner = owner.clone();
    state
        .with_db(move |database| {
            let connection = database.connection();
            content_store::upsert_resource(
                connection,
                &Resource {
                    id: PRIVATE_RESOURCE.parse().expect("resource id"),
                    kind: ResourceKind::Image,
                    title: "private figure".to_owned(),
                    sha256: ContentHash::from_bytes(PRIVATE_RESOURCE.as_bytes()),
                    byte_size: 64,
                    page_count: None,
                    width: None,
                    height: None,
                    license: None,
                    attribution_url: None,
                    attribution_notice: None,
                    sensitivity: Sensitivity::Normal,
                    export_policy: ExportPolicy::Allow,
                    created_at: stamp(),
                    owner_user_id: owner.clone(),
                    visibility: Visibility::Private,
                },
            )?;
            content_store::insert_note(
                connection,
                &Note {
                    id: PRIVATE_NOTE.parse().expect("note id"),
                    subject: "physics".to_owned(),
                    title: format!("{PRIVATE_TERM} note"),
                    outline: Vec::new(),
                    view_settings: json!({}),
                    status: CardStatus::Published,
                    created_at: stamp(),
                    updated_at: stamp(),
                    owner_user_id: owner.clone(),
                    visibility: Visibility::Private,
                },
            )?;
            content_store::insert_knowledge_card(
                connection,
                &knowledge_card(
                    PRIVATE_CARD,
                    &format!("{PRIVATE_TERM} card"),
                    &owner,
                    Visibility::Private,
                ),
            )?;
            content_store::insert_exam_set(
                connection,
                &ExamSet {
                    id: PRIVATE_SET.parse().expect("set id"),
                    subject: "physics".to_owned(),
                    title: "private exam set".to_owned(),
                    source_kind: SourceKind::PastExam,
                    exam_year: None,
                    source_resource_id: None,
                    expected_questions: Some(1),
                    metadata: json!({}),
                    is_complete: true,
                    owner_user_id: owner.clone(),
                    visibility: Visibility::Private,
                },
            )?;
            content_store::insert_question_group(
                connection,
                &QuestionGroup {
                    id: PRIVATE_GROUP.parse().expect("group id"),
                    exam_set_id: Some(PRIVATE_SET.parse().expect("set id")),
                    title: Some("private group".to_owned()),
                    shared_stem_blocks: Vec::new(),
                    owner_user_id: owner.clone(),
                    visibility: Visibility::Private,
                },
            )?;
            content_store::insert_question_card(
                connection,
                &QuestionCard {
                    id: PRIVATE_QUESTION.parse().expect("question id"),
                    exam_set_id: Some(PRIVATE_SET.parse().expect("set id")),
                    question_group_id: Some(PRIVATE_GROUP.parse().expect("group id")),
                    question_no: Some(1),
                    subject: "physics".to_owned(),
                    topics: Vec::new(),
                    stem_blocks: vec![ContentBlock::Markdown {
                        text: format!("{PRIVATE_TERM} question"),
                    }],
                    explanation_blocks: Vec::new(),
                    anchor_ids: Vec::new(),
                    question_type: QuestionType::SingleChoice,
                    grading_mode: GradingMode::Exact,
                    options: vec![
                        QuestionOption {
                            key: "A".to_owned(),
                            content: "solid".to_owned(),
                            explanation: None,
                            linked_card_ids: Vec::new(),
                        },
                        QuestionOption {
                            key: "B".to_owned(),
                            content: "liquid".to_owned(),
                            explanation: None,
                            linked_card_ids: Vec::new(),
                        },
                    ],
                    answer: vec!["A".to_owned()],
                    accepted_answers: Vec::new(),
                    answer_source_kind: AnswerSourceKind::Official,
                    answer_basis: None,
                    duplicate_question_id: None,
                    status: CardStatus::Published,
                    verification: Verification::Unchecked,
                    unsure_count: 0,
                    metadata: json!({}),
                    created_at: stamp(),
                    updated_at: stamp(),
                    owner_user_id: owner.clone(),
                    visibility: Visibility::Private,
                },
            )?;
            content_store::insert_knowledge_card(
                connection,
                &knowledge_card(
                    PUBLIC_CARD,
                    &format!("{PRIVATE_TERM} public card"),
                    &owner,
                    Visibility::Public,
                ),
            )?;
            Ok(())
        })
        .await
        .expect("seed content");
}

fn entry_of<'a>(tree: &'a Value, side: &str, id: &str) -> Option<&'a Value> {
    tree[side]["entries"]
        .as_array()
        .expect("tree side holds an entries array")
        .iter()
        .find(|entry| entry["id"] == id)
}

fn ids_of(value: &Value, key: &str) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("expected an array, got {value}"))
        .iter()
        .filter_map(|row| row[key].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn private_rows_stay_with_their_owner_on_every_read_surface() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let admin_cookie = setup_admin(&app, &state).await;
    let (alice_id, alice_cookie) = invite_account(&app, &admin_cookie, "user", "alice").await;
    let (_, bob_cookie) = invite_account(&app, &admin_cookie, "user", "bob").await;
    let (_, contributor_cookie) = invite_account(&app, &admin_cookie, "contributor", "carol").await;
    seed_content(&state, &alice_id).await;

    let outsiders: Vec<(&str, &String)> = vec![
        ("bob", &bob_cookie),
        ("contributor", &contributor_cookie),
        ("admin", &admin_cookie),
    ];

    // Every single-record read answers 404 for an account that does not own
    // the row, whether the caller is a plain user or an administrator.
    for (label, cookie) in &outsiders {
        for (kind, id) in [
            ("notes", PRIVATE_NOTE),
            ("knowledge_cards", PRIVATE_CARD),
            ("questions", PRIVATE_QUESTION),
            ("exam_sets", PRIVATE_SET),
            ("question_groups", PRIVATE_GROUP),
            ("resources", PRIVATE_RESOURCE),
        ] {
            let response = api_call(
                &app,
                Method::GET,
                &format!("/api/{kind}/{id}"),
                None,
                Some(cookie.as_str()),
            )
            .await;
            assert_eq!(
                response.status(),
                StatusCode::NOT_FOUND,
                "{label} must not read A's private {kind}"
            );
        }
    }

    // The owner reads the same rows with the access view attached.
    let note = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/notes/{PRIVATE_NOTE}"),
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(note["visibility"], "private");
    assert_eq!(note["owner"]["id"], alice_id.to_string());
    assert!(
        note["owner"]["display_name"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
    );
    assert_eq!(note["can"]["edit"], true);
    assert_eq!(note["can"]["delete"], true);
    assert_eq!(note["can"]["publish"], true);
    assert_eq!(note["can"]["comment"], false);
    assert_eq!(note["can"]["review"], false);

    // List pages never mix another account's private rows in.
    for (label, cookie) in &outsiders {
        for (kind, private_id) in [
            ("knowledge_cards", PRIVATE_CARD),
            ("notes", PRIVATE_NOTE),
            ("questions", PRIVATE_QUESTION),
            ("exam_sets", PRIVATE_SET),
            ("question_groups", PRIVATE_GROUP),
        ] {
            let page = expect_json(
                api_call(
                    &app,
                    Method::GET,
                    &format!("/api/{kind}"),
                    None,
                    Some(cookie.as_str()),
                )
                .await,
                StatusCode::OK,
            )
            .await;
            assert!(
                !ids_of(&page, "id").contains(&private_id.to_owned()),
                "{label} must not list A's private {kind}: {page}"
            );
        }
    }
    let alice_cards = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/knowledge_cards",
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(ids_of(&alice_cards, "id").contains(&PRIVATE_CARD.to_owned()));
    let alice_entry = alice_cards
        .as_array()
        .expect("cards")
        .iter()
        .find(|card| card["id"] == PRIVATE_CARD)
        .expect("owner sees the private card");
    assert_eq!(alice_entry["visibility"], "private");

    // Full-text search follows the same rule in both the FTS and LIKE branch.
    for term in [PRIVATE_TERM, "zzprivate"] {
        for (label, cookie) in &outsiders {
            let hits = expect_json(
                api_call(
                    &app,
                    Method::GET,
                    &format!("/api/search?q={term}"),
                    None,
                    Some(cookie.as_str()),
                )
                .await,
                StatusCode::OK,
            )
            .await;
            assert!(
                !ids_of(&hits, "id").contains(&PRIVATE_CARD.to_owned()),
                "{label} must not search A's private card: {hits}"
            );
            assert!(
                !ids_of(&hits, "id").contains(&PRIVATE_NOTE.to_owned()),
                "{label} must not search A's private note: {hits}"
            );
        }
    }
    let alice_hits = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/search?q={PRIVATE_TERM}"),
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let hit = alice_hits
        .as_array()
        .expect("hits")
        .iter()
        .find(|hit| hit["id"] == PRIVATE_CARD)
        .expect("owner searches their own card");
    assert_eq!(hit["visibility"], "private");
    assert_eq!(hit["owner"]["id"], alice_id.to_string());
    assert!(hit["can"]["edit"].as_bool().expect("can.edit"));

    // The offline snapshot carries A's private rows to A only.
    let alice_snapshot = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/sync/content",
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let bundle = alice_snapshot["bundle_jsonl"]
        .as_str()
        .expect("snapshot bundle");
    assert!(
        bundle.contains(PRIVATE_CARD),
        "the owner's snapshot carries their card"
    );
    for (label, cookie) in &outsiders {
        let snapshot = expect_json(
            api_call(
                &app,
                Method::GET,
                "/api/sync/content",
                None,
                Some(cookie.as_str()),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let bundle = snapshot["bundle_jsonl"].as_str().expect("snapshot bundle");
        for private_id in [PRIVATE_NOTE, PRIVATE_CARD, PRIVATE_QUESTION] {
            assert!(
                !bundle.contains(private_id),
                "{label} must not sync A's private row {private_id}"
            );
        }
    }

    // A study session cannot be built on a row the caller cannot read.
    let session_body = json!({
        "mode": "topic_drill",
        "question_ids": [PRIVATE_QUESTION],
    });
    let denied = api_call(
        &app,
        Method::POST,
        "/api/study/sessions",
        Some(session_body.clone()),
        Some(bob_cookie.as_str()),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::NOT_FOUND);
    let denied = api_call(
        &app,
        Method::POST,
        "/api/study/sessions",
        Some(session_body.clone()),
        Some(contributor_cookie.as_str()),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::NOT_FOUND);
    let own = api_call(
        &app,
        Method::POST,
        "/api/study/sessions",
        Some(session_body),
        Some(alice_cookie.as_str()),
    )
    .await;
    let status = own.status();
    let body = read_json(own).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the owner studies their private question: {body}"
    );

    // Private folders live in their owner's tree only.
    let created = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/library/folders",
            Some(json!({
                "name": "alice shelf",
                "subjects": ["physics", "chemistry"],
            })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    let folder_id = created["id"].as_str().expect("folder id").to_owned();
    assert_eq!(created["owner_user_id"], alice_id.to_string());
    assert_eq!(
        created["subjects"],
        json!(["chemistry", "physics"]),
        "create stores the requested subjects (normalized): {created}"
    );
    let alice_tree = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/library/tree",
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(
        ids_of(&alice_tree["mine"]["folders"], "id").contains(&folder_id),
        "the owner's tree holds their folder: {alice_tree}"
    );
    // The tree folds the caller's own private rows into mine.entries with the
    // access view attached, and public rows into public.entries. Nothing
    // private of A reaches B's tree on either side.
    for (kind, private_id) in [
        ("note", PRIVATE_NOTE),
        ("knowledge_card", PRIVATE_CARD),
        ("exam_set", PRIVATE_SET),
        ("question_card", PRIVATE_QUESTION),
    ] {
        let entry = entry_of(&alice_tree, "mine", private_id)
            .unwrap_or_else(|| panic!("{kind} is in the owner's mine.entries: {alice_tree}"));
        assert_eq!(entry["kind"], kind, "entry kind: {entry}");
        assert_eq!(entry["visibility"], "private", "entry visibility: {entry}");
        assert_eq!(
            entry["owner"]["id"],
            alice_id.to_string(),
            "entry owner: {entry}"
        );
        assert!(
            entry["owner"]["display_name"]
                .as_str()
                .is_some_and(|name| !name.is_empty()),
            "entry owner display name: {entry}"
        );
        assert_eq!(entry["subject"], "physics", "entry subject: {entry}");
        assert!(
            entry["updated_at"]
                .as_str()
                .is_some_and(|at| !at.is_empty()),
            "entry updated_at: {entry}"
        );
    }
    let question = entry_of(&alice_tree, "mine", PRIVATE_QUESTION).expect("question entry");
    assert_eq!(
        question["exam_set_id"],
        json!(PRIVATE_SET),
        "question carries its exam set: {question}"
    );
    assert_eq!(
        question["title"],
        format!("{PRIVATE_TERM} question"),
        "question title comes from its stem: {question}"
    );
    let public_card = entry_of(&alice_tree, "public", PUBLIC_CARD)
        .unwrap_or_else(|| panic!("public card is in public.entries: {alice_tree}"));
    assert_eq!(
        public_card["kind"], "knowledge_card",
        "public entry kind: {public_card}"
    );
    assert_eq!(
        public_card["visibility"], "public",
        "public entry visibility: {public_card}"
    );
    assert!(entry_of(&alice_tree, "public", PRIVATE_CARD).is_none());
    assert!(entry_of(&alice_tree, "mine", PUBLIC_CARD).is_none());
    let bob_tree = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/library/tree",
            None,
            Some(bob_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(
        !ids_of(&bob_tree["mine"]["folders"], "id").contains(&folder_id),
        "another account's private folder stays out of the tree: {bob_tree}"
    );
    for private_id in [PRIVATE_NOTE, PRIVATE_CARD, PRIVATE_SET, PRIVATE_QUESTION] {
        assert!(
            entry_of(&bob_tree, "mine", private_id).is_none()
                && entry_of(&bob_tree, "public", private_id).is_none(),
            "A's private entry {private_id} stays out of B's tree: {bob_tree}"
        );
    }
    for (label, cookie) in &outsiders {
        let renamed = api_call(
            &app,
            Method::PATCH,
            &format!("/api/library/folders/{folder_id}"),
            Some(json!({ "name": "stolen" })),
            Some(cookie.as_str()),
        )
        .await;
        assert_eq!(
            renamed.status(),
            StatusCode::NOT_FOUND,
            "{label} must not rename A's folder"
        );
        let deleted = api_call(
            &app,
            Method::DELETE,
            &format!("/api/library/folders/{folder_id}"),
            None,
            Some(cookie.as_str()),
        )
        .await;
        assert_eq!(
            deleted.status(),
            StatusCode::NOT_FOUND,
            "{label} must not delete A's folder"
        );
    }
    let renamed = expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/library/folders/{folder_id}"),
            Some(json!({ "name": "alice shelf v2", "subjects": ["biology"] })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        renamed["name"], "alice shelf v2",
        "rename applies: {renamed}"
    );
    assert_eq!(
        renamed["subjects"],
        json!(["biology"]),
        "subjects update: {renamed}"
    );

    // A folder may nest under another folder of the same account, move back
    // out to the root, and never under itself, a descendant, or a folder of
    // the shared tree.
    let child = expect_json(
        api_call(
            &app,
            Method::POST,
            "/api/library/folders",
            Some(json!({ "name": "alice child", "parent_id": folder_id })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(
        child["parent_id"], folder_id,
        "child nests under its parent: {child}"
    );
    let child_id = child["id"].as_str().expect("child folder id").to_owned();
    let moved = expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/library/folders/{folder_id}"),
            Some(json!({ "parent_id": child_id })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(
        moved["error"]["code"], "invalid_request",
        "cycle move is rejected: {moved}"
    );
    let rooted = expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/library/folders/{child_id}"),
            Some(json!({ "parent_id": null })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(
        rooted["parent_id"].is_null(),
        "explicit null clears the parent: {rooted}"
    );
    let nested = expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/library/folders/{child_id}"),
            Some(json!({ "parent_id": folder_id })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        nested["parent_id"], folder_id,
        "re-nesting applies: {nested}"
    );
    expect_json(
        api_call(
            &app,
            Method::PATCH,
            &format!("/api/library/folders/{child_id}"),
            Some(json!({ "parent_id": child_id })),
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    expect_json(
        api_call(
            &app,
            Method::DELETE,
            &format!("/api/library/folders/{child_id}"),
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    expect_json(
        api_call(
            &app,
            Method::DELETE,
            &format!("/api/library/folders/{folder_id}"),
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
}

#[tokio::test]
async fn public_rows_report_owner_visibility_and_capabilities() {
    let dir = TempDir::new();
    let (app, state) = invite_app(&dir).await;
    let admin_cookie = setup_admin(&app, &state).await;
    let (alice_id, alice_cookie) = invite_account(&app, &admin_cookie, "user", "alice").await;
    let (_, bob_cookie) = invite_account(&app, &admin_cookie, "user", "bob").await;
    let (_, contributor_cookie) = invite_account(&app, &admin_cookie, "contributor", "carol").await;
    seed_content(&state, &alice_id).await;

    let reader_view = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{PUBLIC_CARD}"),
            None,
            Some(bob_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(reader_view["visibility"], "public");
    assert_eq!(reader_view["owner"]["id"], alice_id.to_string());
    assert_eq!(reader_view["can"]["edit"], false);
    assert_eq!(reader_view["can"]["delete"], false);
    assert_eq!(reader_view["can"]["publish"], false);
    assert_eq!(reader_view["can"]["comment"], true);
    assert_eq!(reader_view["can"]["review"], false);

    let owner_view = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{PUBLIC_CARD}"),
            None,
            Some(alice_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(owner_view["can"]["edit"], true);
    assert_eq!(owner_view["can"]["delete"], false);
    assert_eq!(owner_view["can"]["comment"], true);

    let contributor_view = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{PUBLIC_CARD}"),
            None,
            Some(contributor_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(contributor_view["can"]["edit"], true);
    assert_eq!(contributor_view["can"]["review"], true);
    assert_eq!(contributor_view["can"]["delete"], false);

    let admin_view = expect_json(
        api_call(
            &app,
            Method::GET,
            &format!("/api/knowledge_cards/{PUBLIC_CARD}"),
            None,
            Some(admin_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(admin_view["can"]["edit"], true);
    assert_eq!(admin_view["can"]["delete"], true);
    assert_eq!(admin_view["can"]["review"], true);

    // A public row is part of every snapshot and every search result.
    for (label, cookie) in [
        ("bob", bob_cookie.as_str()),
        ("alice", alice_cookie.as_str()),
        ("contributor", contributor_cookie.as_str()),
        ("admin", admin_cookie.as_str()),
    ] {
        let snapshot = expect_json(
            api_call(&app, Method::GET, "/api/sync/content", None, Some(cookie)).await,
            StatusCode::OK,
        )
        .await;
        assert!(
            snapshot["bundle_jsonl"]
                .as_str()
                .is_some_and(|bundle| bundle.contains(PUBLIC_CARD)),
            "{label} receives the public card in the snapshot"
        );
        let hits = expect_json(
            api_call(
                &app,
                Method::GET,
                &format!("/api/search?q={PRIVATE_TERM}"),
                None,
                Some(cookie),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let hit = hits
            .as_array()
            .expect("hits")
            .iter()
            .find(|hit| hit["id"] == PUBLIC_CARD)
            .unwrap_or_else(|| panic!("{label} searches the public card: {hits}"));
        assert_eq!(hit["visibility"], "public");
        assert_eq!(hit["owner"]["id"], alice_id.to_string());
    }

    // The library tree separates the shared tree from the caller's folders.
    let tree = expect_json(
        api_call(
            &app,
            Method::GET,
            "/api/library/tree",
            None,
            Some(bob_cookie.as_str()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(
        tree["public"]["folders"].as_array().is_some()
            && tree["public"]["entries"].as_array().is_some(),
        "public tree holds folders and entries arrays: {tree}"
    );
    assert!(
        tree["mine"]["folders"].as_array().is_some()
            && tree["mine"]["entries"].as_array().is_some(),
        "private tree holds folders and entries arrays: {tree}"
    );
    let public_card = entry_of(&tree, "public", PUBLIC_CARD)
        .unwrap_or_else(|| panic!("public card is in public.entries: {tree}"));
    assert_eq!(
        public_card["visibility"], "public",
        "public entry visibility: {public_card}"
    );
    assert_eq!(
        public_card["owner"]["id"],
        alice_id.to_string(),
        "public entry owner: {public_card}"
    );
    assert!(entry_of(&tree, "mine", PUBLIC_CARD).is_none());
    assert!(entry_of(&tree, "public", PRIVATE_CARD).is_none());
}
