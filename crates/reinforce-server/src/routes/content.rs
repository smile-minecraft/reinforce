use std::collections::HashSet;
use std::io::SeekFrom;
use std::str::FromStr;

use axum::body::{Body, Bytes};
use axum::extract::rejection::BytesRejection;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::Role;
use reinforce_core::catalog_store;
use reinforce_core::content_store;
use reinforce_core::db::search::{self, SearchHit};
use reinforce_core::db::{quiz as quiz_store, subject_groups as subject_groups_store};
use reinforce_core::primitives::{CardStatus, ResourceKind, Visibility};
use reinforce_core::proposal::{
    ExpectedUpdatedAtIssue, PublishedEntityKind, PublishedEntityRef, ReviseEntityOptions,
    ReviseEntityOutcome, revise_published_entity,
};
use reinforce_core::validation::Actor;
use reinforce_core::{
    AnchorId, Edge, EdgeEndpoint, ExamSet, ExamSetId, GraphNode, KnowledgeCardId, Note, NoteId,
    QuestionCardId, QuestionGroup, QuestionGroupId, Resource, ResourceId, SubjectGroup,
    SubjectGroupId, Timestamp, UserId,
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::auth::{MaybeTokenPrincipal, Principal};
use crate::error::{ApiError, ApiResult, JsonBody, MultipartBody, PathParam, QueryParams};
use crate::state::AppState;
use crate::upload::{
    self, MAX_UPLOAD_BYTES, StagedFile, StagedWriter, UPLOAD_BODY_LIMIT, UploadCaller,
    UploadMetadata,
};

const MAX_VIEW_SETTINGS_BYTES: usize = 256 * 1024;
const MAX_CANVAS_NODES: usize = 2000;
const MIN_CANVAS_ZOOM: f64 = 0.1;
const MAX_CANVAS_ZOOM: f64 = 4.0;
const CANVAS_VERSION: u32 = 1;

pub fn router() -> Router<AppState> {
    // Only these read endpoints accept an agent token. Every other content
    // route below keeps the cookie-only Principal extractor.
    let reads = Router::new()
        .route("/notes", get(list_notes))
        .route("/notes/{id}", get(get_note))
        .route("/notes/{id}/edges", get(list_note_edges))
        .route("/knowledge_cards", get(list_knowledge_cards))
        .route("/knowledge_cards/{id}", get(get_knowledge_card))
        .route(
            "/knowledge_cards/{id}/questions",
            get(list_knowledge_card_questions),
        )
        .route("/questions", get(list_questions))
        .route("/questions/{id}", get(get_question))
        .route("/exam_sets", get(list_exam_sets))
        .route("/exam_sets/{id}", get(get_exam_set))
        .route("/question_groups", get(list_question_groups))
        .route("/question_groups/{id}", get(get_question_group))
        .route("/subject_groups", get(list_subject_groups))
        .route("/search", get(search_content))
        .route("/graph/{kind}/{id}/neighbors", get(graph_neighbors))
        .route("/resources/{id}", get(get_resource))
        .route("/resources/{id}/blob", get(stream_blob))
        .route("/anchors/{id}", get(get_anchor));

    Router::new()
        .merge(reads)
        .route(
            "/resources/upload",
            // The handler enforces the real per-file cap; this only lifts
            // axum's 2 MiB default so textbook-sized PDFs can reach it.
            post(upload_resource).layer(axum::extract::DefaultBodyLimit::max(UPLOAD_BODY_LIMIT)),
        )
        .route("/notes/{id}/view_settings", put(update_note_view_settings))
        .route("/entities/{kind}/{id}/revise", post(revise_entity))
        .route("/subject_groups", post(create_subject_group))
        .route(
            "/subject_groups/{id}",
            patch(update_subject_group).delete(delete_subject_group),
        )
}

#[derive(Debug, Deserialize, Default)]
struct ListQuery {
    subject: Option<String>,
    status: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
struct QuestionGroupQuery {
    #[serde(default)]
    exam_set_id: Option<ExamSetId>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct CreateSubjectGroupRequest {
    #[serde(default)]
    parent_id: Option<SubjectGroupId>,
    name: String,
    #[serde(default)]
    subjects: Vec<String>,
    #[serde(default)]
    sort_order: i32,
}

/// `parent_id` distinguishes "field absent" (`None`) from "explicitly null"
/// (`Some(None)`, which moves the group back to the top level).
fn deserialize_optional_parent<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<SubjectGroupId>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<SubjectGroupId>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
struct UpdateSubjectGroupRequest {
    #[serde(default, deserialize_with = "deserialize_optional_parent")]
    parent_id: Option<Option<SubjectGroupId>>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    subjects: Option<Vec<String>>,
    #[serde(default)]
    sort_order: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct GraphQuery {
    #[serde(default)]
    depth: Option<u32>,
    #[serde(default)]
    key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphPath {
    kind: String,
    id: String,
}

#[derive(Debug, Default)]
struct UploadFields {
    title: Option<String>,
    kind: Option<String>,
    page_count: Option<String>,
    width: Option<String>,
    height: Option<String>,
    license: Option<String>,
    attribution_url: Option<String>,
    attribution_notice: Option<String>,
    sensitivity: Option<String>,
    export_policy: Option<String>,
}

fn limit_of(value: Option<usize>) -> usize {
    value.unwrap_or(50).clamp(1, 200)
}

fn requested_status(query: &ListQuery, policy: &AccessPolicy) -> ApiResult<Option<CardStatus>> {
    let Some(raw) = query.status.as_deref() else {
        return Ok(None);
    };
    let status = CardStatus::from_str(raw)
        .map_err(|error| ApiError::bad_request("status", error.to_string()))?;
    // Status is not visibility: published rows are readable by everyone,
    // unfinished rows are a contributor's staging view. An archived list
    // with no subject stays a reviewer view. Kit proves a missing id is
    // really absent by listing `?subject=…&status=archived`; a contributor
    // write token has no review capability, but it can read archived rows
    // in a subject (the same rule as a single-card read). Row visibility
    // is still applied after this gate. Requiring review for that probe
    // makes every new push look hidden.
    let allowed = match status {
        CardStatus::Published => true,
        CardStatus::Draft | CardStatus::Staging => policy.base_role >= Role::Contributor,
        CardStatus::Archived => {
            policy.can_review_any_proposal()
                || (query.subject.is_some() && policy.base_role >= Role::Contributor)
        }
    };
    if !allowed {
        return Err(ApiError::forbidden(
            "learners can only read published content",
        ));
    }
    Ok(Some(status))
}

/// Status-aware read gate for rows that carry a card status. Visibility alone
/// would leak another account's public drafts: a non-owner may only read
/// published rows, while the owner and contributor-plus callers keep the
/// staging view already granted by `requested_status`.
fn readable_with_status(
    policy: &AccessPolicy,
    owner: &UserId,
    visibility: Visibility,
    status: CardStatus,
) -> bool {
    if !policy.can_read(owner, visibility) {
        return false;
    }
    if status == CardStatus::Published {
        return true;
    }
    owner == &policy.user_id || policy.base_role >= Role::Contributor
}

fn ensure_readable_with_status(
    policy: &AccessPolicy,
    owner: &UserId,
    visibility: Visibility,
    status: CardStatus,
) -> ApiResult<()> {
    if readable_with_status(policy, owner, visibility, status) {
        Ok(())
    } else {
        Err(ApiError::not_found("content"))
    }
}

/// A question group carries no status of its own: for a learner it is only
/// readable when at least one member question is readable. Owners and
/// contributor-plus callers keep the staging view.
fn group_readable(
    connection: &Connection,
    policy: &AccessPolicy,
    group: &QuestionGroup,
) -> ApiResult<bool> {
    if !policy.can_read(&group.owner_user_id, group.visibility) {
        return Ok(false);
    }
    if group.owner_user_id == policy.user_id || policy.base_role >= Role::Contributor {
        return Ok(true);
    }
    let mut statement = connection.prepare(
        "SELECT 1 FROM question_cards
         WHERE question_group_id = ?1 AND status = 'published'
           AND (visibility = 'public' OR owner_user_id = ?2)
         LIMIT 1",
    )?;
    let found = statement
        .query_row(rusqlite::params![group.id, policy.user_id], |row| {
            row.get::<_, i64>(0)
        })
        .optional()?;
    Ok(found.is_some())
}

/// One record as the API returns it: its own fields plus `owner` and `can`.
fn decorated<T: Serialize + ?Sized>(
    connection: &Connection,
    policy: &AccessPolicy,
    entity: &T,
    owner: &UserId,
    visibility: Visibility,
) -> ApiResult<Value> {
    Ok(catalog_store::view_value(
        connection, policy, entity, owner, visibility,
    )?)
}

/// Adds `owner` and `can` to a hand-built record.
fn decorate_value(
    connection: &Connection,
    policy: &AccessPolicy,
    value: &mut Value,
    owner: &UserId,
    visibility: Visibility,
) -> ApiResult<()> {
    catalog_store::attach_access(
        value,
        &catalog_store::access_view(connection, policy, owner, visibility)?,
    );
    Ok(())
}

async fn list_notes(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let subject = query.subject.clone();
    let status = requested_status(&query, &principal.policy)?;
    let limit = limit_of(query.limit);
    let policy = principal.policy;
    let notes = state
        .with_db(move |database| {
            let connection = database.connection();
            let rows = catalog_store::list_notes_for(
                connection,
                subject.as_deref(),
                status,
                limit,
                Some(&policy.user_id),
            )?;
            let mut results = Vec::with_capacity(rows.len());
            for note in &rows {
                if !readable_with_status(&policy, &note.owner_user_id, note.visibility, note.status)
                {
                    continue;
                }
                results.push(decorated(
                    connection,
                    &policy,
                    note,
                    &note.owner_user_id,
                    note.visibility,
                )?);
            }
            Ok(results)
        })
        .await?;
    Ok(Json(Value::Array(notes)))
}

async fn get_note(
    State(state): State<AppState>,
    PathParam(id): PathParam<NoteId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let note = state
        .with_db(move |database| {
            let connection = database.connection();
            let note = content_store::get_note(connection, &id)?
                .ok_or_else(|| ApiError::not_found("note"))?;
            ensure_readable_with_status(
                &policy,
                &note.owner_user_id,
                note.visibility,
                note.status,
            )?;
            decorated(
                connection,
                &policy,
                &note,
                &note.owner_user_id,
                note.visibility,
            )
        })
        .await?;
    Ok(Json(note))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateNoteViewSettingsRequest {
    canvas: CanvasViewSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasViewSettings {
    version: u32,
    nodes: Vec<CanvasNodeLayout>,
    viewport: CanvasViewport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasNodeLayout {
    card_id: KnowledgeCardId,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasViewport {
    x: f64,
    y: f64,
    zoom: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct FieldError {
    field: String,
    message: String,
}

fn invalid_view_settings(errors: Vec<FieldError>) -> ApiError {
    let summary = errors
        .first()
        .map(|first| format!("{}: {}", first.field, first.message))
        .unwrap_or_else(|| "view_settings: invalid canvas layout".to_owned());
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_request".to_owned(),
        message: summary,
        details: Some(json!({ "fields": errors })),
        diagnostic: None,
    }
}

fn validate_canvas_view_settings(
    canvas: &CanvasViewSettings,
    outline_cards: &HashSet<KnowledgeCardId>,
) -> std::result::Result<(), Vec<FieldError>> {
    let mut errors = Vec::new();

    if canvas.version != CANVAS_VERSION {
        errors.push(FieldError {
            field: "canvas.version".to_owned(),
            message: format!("must be {CANVAS_VERSION}"),
        });
    }

    if !canvas.viewport.x.is_finite() {
        errors.push(FieldError {
            field: "canvas.viewport.x".to_owned(),
            message: "must be a finite number".to_owned(),
        });
    }
    if !canvas.viewport.y.is_finite() {
        errors.push(FieldError {
            field: "canvas.viewport.y".to_owned(),
            message: "must be a finite number".to_owned(),
        });
    }
    if !canvas.viewport.zoom.is_finite()
        || !(MIN_CANVAS_ZOOM..=MAX_CANVAS_ZOOM).contains(&canvas.viewport.zoom)
    {
        errors.push(FieldError {
            field: "canvas.viewport.zoom".to_owned(),
            message: format!(
                "must be a finite number between {MIN_CANVAS_ZOOM} and {MAX_CANVAS_ZOOM}"
            ),
        });
    }

    if canvas.nodes.len() > MAX_CANVAS_NODES {
        errors.push(FieldError {
            field: "canvas.nodes".to_owned(),
            message: format!("must contain at most {MAX_CANVAS_NODES} nodes"),
        });
    }

    let mut seen_cards = HashSet::with_capacity(canvas.nodes.len().min(MAX_CANVAS_NODES));
    for (index, node) in canvas.nodes.iter().take(MAX_CANVAS_NODES).enumerate() {
        if !outline_cards.contains(&node.card_id) {
            errors.push(FieldError {
                field: format!("canvas.nodes[{index}].card_id"),
                message: "card_id is not referenced in this note's outline".to_owned(),
            });
        } else if !seen_cards.insert(node.card_id.clone()) {
            errors.push(FieldError {
                field: format!("canvas.nodes[{index}].card_id"),
                message: "duplicate card_id in canvas nodes".to_owned(),
            });
        }

        if !node.x.is_finite() {
            errors.push(FieldError {
                field: format!("canvas.nodes[{index}].x"),
                message: "must be a finite number".to_owned(),
            });
        }
        if !node.y.is_finite() {
            errors.push(FieldError {
                field: format!("canvas.nodes[{index}].y"),
                message: "must be a finite number".to_owned(),
            });
        }
        if !node.w.is_finite() || node.w <= 0.0 {
            errors.push(FieldError {
                field: format!("canvas.nodes[{index}].w"),
                message: "must be a finite number greater than 0".to_owned(),
            });
        }
        if !node.h.is_finite() || node.h <= 0.0 {
            errors.push(FieldError {
                field: format!("canvas.nodes[{index}].h"),
                message: "must be a finite number greater than 0".to_owned(),
            });
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

async fn update_note_view_settings(
    State(state): State<AppState>,
    PathParam(id): PathParam<NoteId>,
    principal: Principal,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<Note>> {
    let body = body.map_err(|error| {
        invalid_view_settings(vec![FieldError {
            field: "view_settings".to_owned(),
            message: format!("invalid or oversized payload: {error}"),
        }])
    })?;

    if body.len() > MAX_VIEW_SETTINGS_BYTES {
        return Err(invalid_view_settings(vec![FieldError {
            field: "view_settings".to_owned(),
            message: format!("payload exceeds {MAX_VIEW_SETTINGS_BYTES} bytes (256 KiB)"),
        }]));
    }

    let request: UpdateNoteViewSettingsRequest =
        serde_json::from_slice(&body).map_err(|error| {
            invalid_view_settings(vec![FieldError {
                field: "body".to_owned(),
                message: error.to_string(),
            }])
        })?;

    let policy = principal.policy;
    let updated = state
        .with_db(move |database| {
            let connection = database.connection();
            let mut note = content_store::get_note(connection, &id)?
                .ok_or_else(|| ApiError::not_found("note"))?;
            if !policy.can_edit_note_view_settings(&note.subject) {
                return Err(ApiError::forbidden(
                    "reviewer or owner access is required to update note view settings",
                ));
            }
            let outline_cards: HashSet<KnowledgeCardId> =
                note.outline_card_ids().into_iter().collect();

            if let Err(errors) = validate_canvas_view_settings(&request.canvas, &outline_cards) {
                return Err(invalid_view_settings(errors));
            }

            let mut merged = match note.view_settings {
                Value::Object(map) => map,
                _ => serde_json::Map::new(),
            };
            merged.insert("canvas".to_owned(), serde_json::to_value(&request.canvas)?);
            let next_settings = Value::Object(merged);
            let serialized = serde_json::to_vec(&next_settings)?;
            if serialized.len() > MAX_VIEW_SETTINGS_BYTES {
                return Err(invalid_view_settings(vec![FieldError {
                    field: "view_settings".to_owned(),
                    message: format!(
                        "merged view_settings exceeds {MAX_VIEW_SETTINGS_BYTES} bytes (256 KiB)"
                    ),
                }]));
            }

            let now = Timestamp::now();
            content_store::update_note_view_settings(connection, &id, &next_settings, now)?;
            note.view_settings = next_settings;
            note.updated_at = now;
            Ok(note)
        })
        .await?;

    Ok(Json(updated))
}

#[derive(Debug, Deserialize)]
struct ReviseEntityPath {
    kind: String,
    id: String,
}

#[derive(Debug, Deserialize)]
struct ReviseEntityRequest {
    #[serde(default)]
    expected_updated_at: Option<String>,
    data: Value,
    #[serde(default)]
    publish_now: bool,
}

#[derive(Debug, Serialize)]
struct ReviseEntityResponse {
    proposal: reinforce_core::Proposal,
    published: bool,
    applied: usize,
    entity: Value,
}

/// `POST /entities/{kind}/{id}/revise`
///
/// Revises one already published entity by merging the supplied fields into the
/// stored row. Cookie-only on purpose: a bearer token edits through the proposal
/// routes, and this path applies content immediately when the caller may
/// publish.
async fn revise_entity(
    State(state): State<AppState>,
    PathParam(path): PathParam<ReviseEntityPath>,
    principal: Principal,
    JsonBody(request): JsonBody<ReviseEntityRequest>,
) -> ApiResult<Json<ReviseEntityResponse>> {
    let kind = PublishedEntityKind::from_str(&path.kind)?;
    let target = PublishedEntityRef::parse(kind, &path.id)?;
    let expected_updated_at = match request.expected_updated_at.as_deref() {
        Some(text) => Some(
            Timestamp::from_str(text)
                .map_err(|error| ApiError::bad_request("expected_updated_at", error.to_string()))?,
        ),
        None => None,
    };
    let user_id = principal.user_id.clone();
    let policy = principal.policy.clone();
    let data = request.data;
    let publish_now = request.publish_now;
    let response = state
        .with_db(move |database| {
            // A browser session submits under its user name, exactly like the
            // proposal route; the owner keeps the owner actor.
            let actor = if policy.is_admin_session() {
                Actor::Owner
            } else {
                Actor::Agent {
                    name: format!("user:{user_id}"),
                }
            };
            let reviewer_name =
                reinforce_core::auth::user_by_id(database.connection(), &user_id)?
                    .map(|user| user.display_name)
                    .unwrap_or_else(|| format!("user:{user_id}"));
            let options = ReviseEntityOptions {
                actor: &actor,
                user_id: &user_id,
                reviewer_name: &reviewer_name,
                policy: &policy,
                publish_now,
                expected_updated_at,
            };
            let outcome = revise_published_entity(
                database.connection_mut(),
                options,
                &target,
                data,
            )?;
            match outcome {
                ReviseEntityOutcome::Revised {
                    proposal,
                    published,
                    applied,
                    entity,
                } => Ok(ReviseEntityResponse {
                    proposal: *proposal,
                    published,
                    applied,
                    entity,
                }),
                ReviseEntityOutcome::NotFound => Err(ApiError::not_found(kind.as_str())),
                ReviseEntityOutcome::Forbidden => Err(ApiError::forbidden(
                    "contributor access is required to stage a revision and reviewer access to publish it",
                )),
                ReviseEntityOutcome::Conflict { current_updated_at } => Err(ApiError {
                    details: Some(json!({ "current_updated_at": current_updated_at })),
                    ..ApiError::conflict(
                        "the entity changed since expected_updated_at; reload and retry",
                    )
                }),
                ReviseEntityOutcome::InvalidExpectedUpdatedAt(issue) => {
                    Err(ApiError::bad_request(
                        "expected_updated_at",
                        match issue {
                            ExpectedUpdatedAtIssue::Missing => {
                                "is required for this entity kind".to_owned()
                            }
                            ExpectedUpdatedAtIssue::Unsupported => {
                                "is not supported by this entity kind".to_owned()
                            }
                        },
                    ))
                }
                ReviseEntityOutcome::Rejected { errors } => Err(ApiError::validation(errors)),
            }
        })
        .await?;
    Ok(Json(response))
}

async fn list_note_edges(
    State(state): State<AppState>,
    PathParam(id): PathParam<NoteId>,
    principal: Principal,
) -> ApiResult<Json<Vec<Edge>>> {
    let policy = principal.policy;
    let edges = state
        .with_db(move |database| {
            let connection = database.connection();
            let note = content_store::get_note(connection, &id)?
                .ok_or_else(|| ApiError::not_found("note"))?;
            ensure_readable_with_status(
                &policy,
                &note.owner_user_id,
                note.visibility,
                note.status,
            )?;
            let card_ids = note.outline_card_ids();
            let edges = content_store::list_edges_between_cards(connection, &card_ids)?;
            let mut visible = Vec::with_capacity(edges.len());
            for edge in edges {
                if endpoint_is_visible(connection, &edge.from, &policy)?
                    && endpoint_is_visible(connection, &edge.to, &policy)?
                {
                    visible.push(edge);
                }
            }
            Ok(visible)
        })
        .await?;
    Ok(Json(edges))
}

async fn list_knowledge_cards(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let subject = query.subject.clone();
    let status = requested_status(&query, &principal.policy)?;
    let limit = limit_of(query.limit);
    let policy = principal.policy;
    let cards = state
        .with_db(move |database| {
            let connection = database.connection();
            let rows = catalog_store::list_knowledge_cards_for(
                connection,
                subject.as_deref(),
                status,
                limit,
                Some(&policy.user_id),
            )?;
            let mut results = Vec::with_capacity(rows.len());
            for card in &rows {
                if !readable_with_status(&policy, &card.owner_user_id, card.visibility, card.status)
                {
                    continue;
                }
                results.push(decorated(
                    connection,
                    &policy,
                    card,
                    &card.owner_user_id,
                    card.visibility,
                )?);
            }
            Ok(results)
        })
        .await?;
    Ok(Json(Value::Array(cards)))
}

async fn get_knowledge_card(
    State(state): State<AppState>,
    PathParam(id): PathParam<KnowledgeCardId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let card = state
        .with_db(move |database| {
            let connection = database.connection();
            let card = content_store::get_knowledge_card(connection, &id)?
                .ok_or_else(|| ApiError::not_found("knowledge card"))?;
            ensure_readable_with_status(
                &policy,
                &card.owner_user_id,
                card.visibility,
                card.status,
            )?;
            decorated(
                connection,
                &policy,
                &card,
                &card.owner_user_id,
                card.visibility,
            )
        })
        .await?;
    Ok(Json(card))
}

async fn list_questions(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    // The list endpoint filters by subject and status only; the question list
    // itself is scoped by the same SQL visibility condition as every other
    // read, so a private question never appears in another account's page.
    let subject = query.subject.clone();
    let status = requested_status(&query, &principal.policy)?;
    let limit = limit_of(query.limit);
    let policy = principal.policy;
    let cards = state
        .with_db(move |database| {
            let connection = database.connection();
            let rows = catalog_store::list_question_cards_for_subject(
                connection,
                subject.as_deref(),
                status,
                limit,
                Some(&policy.user_id),
            )?;
            let mut results = Vec::with_capacity(rows.len());
            for card in &rows {
                if !readable_with_status(&policy, &card.owner_user_id, card.visibility, card.status)
                {
                    continue;
                }
                results.push(decorated(
                    connection,
                    &policy,
                    card,
                    &card.owner_user_id,
                    card.visibility,
                )?);
            }
            Ok(results)
        })
        .await?;
    Ok(Json(Value::Array(cards)))
}

async fn get_question(
    State(state): State<AppState>,
    PathParam(id): PathParam<QuestionCardId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let card = state
        .with_db(move |database| {
            let connection = database.connection();
            let card = content_store::get_question_card(connection, &id)?
                .ok_or_else(|| ApiError::not_found("question card"))?;
            ensure_readable_with_status(
                &policy,
                &card.owner_user_id,
                card.visibility,
                card.status,
            )?;
            decorated(
                connection,
                &policy,
                &card,
                &card.owner_user_id,
                card.visibility,
            )
        })
        .await?;
    Ok(Json(card))
}

async fn list_knowledge_card_questions(
    State(state): State<AppState>,
    PathParam(id): PathParam<KnowledgeCardId>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let limit = limit_of(query.limit);
    let policy = principal.policy;
    let (question_ids, count) = state
        .with_db(move |database| {
            let connection = database.connection();
            let card = content_store::get_knowledge_card(connection, &id)?
                .ok_or_else(|| ApiError::not_found("knowledge card"))?;
            ensure_readable_with_status(
                &policy,
                &card.owner_user_id,
                card.visibility,
                card.status,
            )?;
            let ids = quiz_store::topic_question_ids(connection, std::slice::from_ref(&id), limit)?;
            let mut visible_ids = Vec::new();
            for qid in ids {
                if let Some(q) = content_store::get_question_card(connection, &qid)?
                    && readable_with_status(&policy, &q.owner_user_id, q.visibility, q.status)
                {
                    visible_ids.push(qid.as_str());
                }
            }
            let count = visible_ids.len();
            Ok((visible_ids, count))
        })
        .await?;
    Ok(Json(
        json!({ "question_ids": question_ids, "count": count }),
    ))
}

async fn list_question_groups(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<QuestionGroupQuery>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let exam_set_id = query.exam_set_id;
    let limit = limit_of(query.limit);
    let groups = state
        .with_db(move |database| {
            let connection = database.connection();
            let rows = catalog_store::list_question_groups_for(
                connection,
                exam_set_id.as_ref(),
                limit,
                Some(&policy.user_id),
            )?;
            let mut results = Vec::with_capacity(rows.len());
            for group in &rows {
                if !group_readable(connection, &policy, group)? {
                    continue;
                }
                results.push(decorated(
                    connection,
                    &policy,
                    group,
                    &group.owner_user_id,
                    group.visibility,
                )?);
            }
            Ok(results)
        })
        .await?;
    Ok(Json(Value::Array(groups)))
}

async fn get_question_group(
    State(state): State<AppState>,
    PathParam(id): PathParam<QuestionGroupId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let group = state
        .with_db(move |database| {
            let connection = database.connection();
            let group = content_store::get_question_group(connection, &id)?
                .ok_or_else(|| ApiError::not_found("question group"))?;
            if !group_readable(connection, &policy, &group)? {
                return Err(ApiError::not_found("question group"));
            }
            decorated(
                connection,
                &policy,
                &group,
                &group.owner_user_id,
                group.visibility,
            )
        })
        .await?;
    Ok(Json(group))
}

async fn list_subject_groups(
    State(state): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Vec<SubjectGroup>>> {
    let policy = principal.policy;
    let groups = state
        .with_db(move |database| {
            let all = subject_groups_store::list_subject_groups_for(
                database.connection(),
                Some(&policy.user_id),
            )?;
            Ok(all
                .into_iter()
                .map(|mut group| {
                    group
                        .subjects
                        .retain(|subject| policy.can_read_subject(subject));
                    group
                })
                .collect())
        })
        .await?;
    Ok(Json(groups))
}

async fn create_subject_group(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<CreateSubjectGroupRequest>,
) -> ApiResult<Json<SubjectGroup>> {
    if !principal
        .policy
        .can_edit_subject_group(request.parent_id.as_ref())
        || !request
            .subjects
            .iter()
            .all(|subject| principal.policy.can_review_proposal_for_subject(subject))
    {
        return Err(ApiError::forbidden(
            "reviewer or owner access is required to create subject groups",
        ));
    }
    let now = Timestamp::now();
    let group = state
        .with_db(move |database| {
            Ok(subject_groups_store::create_subject_group(
                database.connection(),
                request.parent_id.as_ref(),
                &request.name,
                &request.subjects,
                request.sort_order,
                None,
                now,
            )?)
        })
        .await?;
    Ok(Json(group))
}

async fn update_subject_group(
    State(state): State<AppState>,
    PathParam(id): PathParam<SubjectGroupId>,
    principal: Principal,
    JsonBody(request): JsonBody<UpdateSubjectGroupRequest>,
) -> ApiResult<Json<SubjectGroup>> {
    if !principal.policy.can_edit_subject_group(Some(&id)) {
        return Err(ApiError::forbidden(
            "reviewer or owner access is required to update subject groups",
        ));
    }
    if let Some(subjects) = &request.subjects
        && !subjects
            .iter()
            .all(|subject| principal.policy.can_review_proposal_for_subject(subject))
    {
        return Err(ApiError::forbidden(
            "reviewer access for all target subjects is required",
        ));
    }
    let now = Timestamp::now();
    let policy = principal.policy;
    let group = state
        .with_db(move |database| {
            let connection = database.connection();
            let existing = subject_groups_store::get_subject_group(connection, &id)?
                .ok_or_else(|| ApiError::not_found("subject group"))?;
            let parent_id = request
                .parent_id
                .unwrap_or_else(|| existing.parent_id.clone());
            if parent_id != existing.parent_id && !policy.can_edit_subject_group(parent_id.as_ref())
            {
                return Err(ApiError::forbidden(
                    "reviewer or owner access is required on the target parent subject group",
                ));
            }
            let name = request.name.unwrap_or(existing.name);
            let subjects = request.subjects.unwrap_or(existing.subjects);
            let sort_order = request.sort_order.unwrap_or(existing.sort_order);
            Ok(subject_groups_store::update_subject_group(
                connection,
                &id,
                subject_groups_store::SubjectGroupUpdate {
                    parent_id: parent_id.as_ref(),
                    name: &name,
                    subjects: &subjects,
                    sort_order,
                    owner_user_id: existing.owner_user_id.as_ref(),
                    now,
                },
            )?)
        })
        .await?;
    Ok(Json(group))
}

async fn delete_subject_group(
    State(state): State<AppState>,
    PathParam(id): PathParam<SubjectGroupId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    if !principal.policy.can_edit_subject_group(Some(&id)) {
        return Err(ApiError::forbidden(
            "reviewer or owner access is required to delete subject groups",
        ));
    }
    let deleted = state
        .with_db(move |database| {
            Ok(subject_groups_store::delete_subject_group(
                database.connection(),
                &id,
            )?)
        })
        .await?;
    Ok(Json(json!({ "ok": deleted })))
}

fn visible_exam_set(
    connection: &Connection,
    set: ExamSet,
    policy: &AccessPolicy,
) -> ApiResult<ExamSet> {
    if !policy.can_read(&set.owner_user_id, set.visibility) {
        return Err(ApiError::not_found("exam set"));
    }
    if policy.base_role >= Role::Contributor {
        return Ok(set);
    }
    let mut statement = connection.prepare(
        "SELECT 1 FROM question_cards
         WHERE exam_set_id = ?1 AND status = 'published'
           AND (visibility = 'public' OR owner_user_id = ?2)
         LIMIT 1",
    )?;
    let readable = statement
        .query_row(rusqlite::params![set.id, policy.user_id], |row| {
            row.get::<_, i64>(0)
        })
        .optional()?
        .is_some();
    if readable {
        Ok(set)
    } else {
        Err(ApiError::not_found("exam set"))
    }
}

async fn list_exam_sets(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<ListQuery>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let subject = query.subject.clone();
    let limit = limit_of(query.limit);
    let policy = principal.policy;
    let sets = state
        .with_db(move |database| {
            let connection = database.connection();
            let rows = catalog_store::list_exam_sets_for(
                connection,
                subject.as_deref(),
                limit.saturating_mul(4),
                Some(&policy.user_id),
            )?;
            let mut results = Vec::new();
            for summary in rows {
                if let Ok(set) = visible_exam_set(connection, summary.exam_set, &policy) {
                    results.push(decorated(
                        connection,
                        &policy,
                        &set,
                        &set.owner_user_id,
                        set.visibility,
                    )?);
                    if results.len() >= limit {
                        break;
                    }
                }
            }
            Ok(results)
        })
        .await?;
    Ok(Json(Value::Array(sets)))
}

async fn get_exam_set(
    State(state): State<AppState>,
    PathParam(id): PathParam<ExamSetId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let set = state
        .with_db(move |database| {
            let connection = database.connection();
            let set = content_store::get_exam_set(connection, &id)?
                .ok_or_else(|| ApiError::not_found("exam set"))
                .and_then(|set| visible_exam_set(connection, set, &policy))?;
            decorated(
                connection,
                &policy,
                &set,
                &set.owner_user_id,
                set.visibility,
            )
        })
        .await?;
    Ok(Json(set))
}

async fn search_content(
    State(state): State<AppState>,
    QueryParams(query): QueryParams<SearchQuery>,
    principal: Principal,
) -> ApiResult<Json<Vec<Value>>> {
    let term = query.q.trim().to_owned();
    if term.is_empty() {
        return Err(ApiError::bad_request("q", "cannot be empty"));
    }
    let limit = limit_of(query.limit);
    let policy = principal.policy;
    let hits = state
        .with_db(move |database| {
            let connection = database.connection();
            let mut results = Vec::new();
            let only_published =
                !policy.can_submit_any_proposal() && !policy.can_review_any_proposal();
            for hit in search::search_cards_for(
                connection,
                &term,
                limit.saturating_mul(4),
                only_published,
                Some(&policy.user_id),
            )? {
                match hit {
                    SearchHit::KnowledgeCard(id) => {
                        if let Some(card) = content_store::get_knowledge_card(connection, &id)?
                            && readable_with_status(
                                &policy,
                                &card.owner_user_id,
                                card.visibility,
                                card.status,
                            )
                        {
                            let mut value =
                                json!({ "kind": "knowledge_card", "id": id, "title": card.title });
                            decorate_value(
                                connection,
                                &policy,
                                &mut value,
                                &card.owner_user_id,
                                card.visibility,
                            )?;
                            results.push(value);
                        }
                    }
                    SearchHit::QuestionCard(id) => {
                        if let Some(card) = content_store::get_question_card(connection, &id)?
                            && readable_with_status(
                                &policy,
                                &card.owner_user_id,
                                card.visibility,
                                card.status,
                            )
                        {
                            let mut value = json!({
                                "kind": "question_card",
                                "id": id,
                                "title": card.stem_blocks,
                            });
                            decorate_value(
                                connection,
                                &policy,
                                &mut value,
                                &card.owner_user_id,
                                card.visibility,
                            )?;
                            results.push(value);
                        }
                    }
                }
                if results.len() >= limit {
                    break;
                }
            }
            let escaped = term
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let mut statement = connection.prepare(
                "SELECT id, title FROM notes
                 WHERE (title LIKE ?1 ESCAPE '\\' OR subject LIKE ?1 ESCAPE '\\')
                   AND (?3 = 1 OR status = 'published')
                   AND (visibility = 'public' OR owner_user_id = ?2)
                 ORDER BY id",
            )?;
            let notes = statement
                .query_map(
                    rusqlite::params![
                        format!("%{escaped}%"),
                        policy.user_id,
                        if only_published { 0 } else { 1 }
                    ],
                    |row| Ok((row.get::<_, NoteId>(0)?, row.get::<_, String>(1)?)),
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut note_count = 0_usize;
            for (id, title) in notes {
                if let Some(note) = content_store::get_note(connection, &id)?
                    && readable_with_status(
                        &policy,
                        &note.owner_user_id,
                        note.visibility,
                        note.status,
                    )
                {
                    let mut value = json!({ "kind": "note", "id": id, "title": title });
                    decorate_value(
                        connection,
                        &policy,
                        &mut value,
                        &note.owner_user_id,
                        note.visibility,
                    )?;
                    results.push(value);
                    note_count += 1;
                    if note_count >= limit {
                        break;
                    }
                }
            }
            Ok(results)
        })
        .await?;
    Ok(Json(hits))
}

async fn graph_neighbors(
    State(state): State<AppState>,
    PathParam(path): PathParam<GraphPath>,
    QueryParams(query): QueryParams<GraphQuery>,
    principal: Principal,
) -> ApiResult<Json<Vec<GraphNode>>> {
    let depth = query.depth.unwrap_or(1).min(16);
    let requested_key = query.key;
    let policy = principal.policy;
    let nodes = state
        .with_db(move |database| {
            let connection = database.connection();
            let endpoint = match path.kind.as_str() {
                "card" => EdgeEndpoint::Card {
                    id: path
                        .id
                        .parse::<KnowledgeCardId>()
                        .map_err(|_| ApiError::bad_request("id", "invalid id"))?,
                },
                "question" => EdgeEndpoint::Question {
                    id: path
                        .id
                        .parse::<QuestionCardId>()
                        .map_err(|_| ApiError::bad_request("id", "invalid id"))?,
                },
                "option" => {
                    let id = path
                        .id
                        .parse::<QuestionCardId>()
                        .map_err(|_| ApiError::bad_request("id", "invalid id"))?;
                    let key = match requested_key {
                        Some(key) => key,
                        None => content_store::get_question_card(connection, &id)?
                            .and_then(|card| card.options.first().map(|option| option.key.clone()))
                            .ok_or_else(|| ApiError::not_found("question option"))?,
                    };
                    EdgeEndpoint::Option { id, key }
                }
                other => {
                    return Err(ApiError::bad_request(
                        "kind",
                        format!("unknown endpoint kind {other}"),
                    ));
                }
            };
            if !endpoint_is_visible(connection, &endpoint, &policy)? {
                return Err(ApiError::not_found("content"));
            }
            let visible = |candidate: &EdgeEndpoint| {
                endpoint_is_visible(connection, candidate, &policy).unwrap_or(false)
            };
            search::graph_neighbors_filtered(connection, &endpoint, depth, visible)
                .map_err(Into::into)
        })
        .await?;
    Ok(Json(nodes))
}

fn endpoint_is_visible(
    connection: &Connection,
    endpoint: &EdgeEndpoint,
    policy: &AccessPolicy,
) -> ApiResult<bool> {
    let visible = |owner: &UserId, visibility: Visibility, status: CardStatus| {
        readable_with_status(policy, owner, visibility, status)
    };
    match endpoint {
        EdgeEndpoint::Card { id } => Ok(content_store::get_knowledge_card(connection, id)?
            .is_some_and(|card| visible(&card.owner_user_id, card.visibility, card.status))),
        EdgeEndpoint::Question { id } | EdgeEndpoint::Option { id, .. } => {
            Ok(content_store::get_question_card(connection, id)?
                .is_some_and(|card| visible(&card.owner_user_id, card.visibility, card.status)))
        }
    }
}

async fn get_resource(
    State(state): State<AppState>,
    PathParam(id): PathParam<ResourceId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let resource = state
        .with_db(move |database| {
            let connection = database.connection();
            let resource = content_store::get_resource(connection, &id)?
                .ok_or_else(|| ApiError::not_found("resource"))?;
            if !policy.can_read(&resource.owner_user_id, resource.visibility) {
                return Err(ApiError::not_found("resource"));
            }
            if !policy.can_preview_resource(connection, &resource.id)? {
                return Err(ApiError::forbidden("resource preview denied"));
            }
            decorated(
                connection,
                &policy,
                &resource,
                &resource.owner_user_id,
                resource.visibility,
            )
        })
        .await?;
    Ok(Json(resource))
}

async fn get_anchor(
    State(state): State<AppState>,
    PathParam(id): PathParam<AnchorId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let policy = principal.policy;
    let anchor = state
        .with_db(move |database| {
            let connection = database.connection();
            let anchor = content_store::get_anchor(connection, &id)?
                .ok_or_else(|| ApiError::not_found("anchor"))?;
            let resource = content_store::get_resource(connection, &anchor.resource_id)?
                .ok_or_else(|| ApiError::not_found("resource"))?;
            if !policy.can_read(&resource.owner_user_id, resource.visibility)
                || !policy.can_preview_resource(connection, &resource.id)?
            {
                return Err(ApiError::not_found("anchor"));
            }
            decorated(
                connection,
                &policy,
                &anchor,
                &resource.owner_user_id,
                resource.visibility,
            )
        })
        .await?;
    Ok(Json(anchor))
}

async fn upload_resource(
    State(state): State<AppState>,
    principal: Principal,
    MaybeTokenPrincipal(token_principal): MaybeTokenPrincipal,
    MultipartBody(mut multipart): MultipartBody,
) -> ApiResult<Json<Resource>> {
    if !principal.policy.can_upload() {
        return Err(ApiError::forbidden(
            "contributor access and the upload permission are required to upload resources",
        ));
    }
    let mut fields = UploadFields::default();
    let mut staged: Option<StagedFile> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request("multipart", error.to_string()))?
    {
        let name = field.name().unwrap_or_default().to_owned();
        if name == "file" {
            if staged.is_some() {
                return Err(ApiError::bad_request(
                    "file",
                    "only one file field is allowed",
                ));
            }
            let mut writer = StagedWriter::create(&state, MAX_UPLOAD_BYTES).await?;
            writer.write_field(field).await?;
            staged = Some(writer.finish().await?);
        } else {
            let text = field
                .text()
                .await
                .map_err(|error| ApiError::bad_request("multipart", error.to_string()))?;
            match name.as_str() {
                "title" => fields.title = Some(text),
                "kind" => fields.kind = Some(text),
                "page_count" => fields.page_count = Some(text),
                "width" => fields.width = Some(text),
                "height" => fields.height = Some(text),
                "license" => fields.license = Some(text),
                "attribution_url" => fields.attribution_url = Some(text),
                "attribution_notice" => fields.attribution_notice = Some(text),
                "sensitivity" => fields.sensitivity = Some(text),
                "export_policy" => fields.export_policy = Some(text),
                _ => {}
            }
        }
    }
    let Some(staged) = staged else {
        return Err(ApiError::bad_request("file", "missing file field"));
    };
    let kind = ResourceKind::from_str(fields.kind.as_deref().unwrap_or("image"))
        .map_err(|error| ApiError::bad_request("kind", error.to_string()))?;
    let sensitivity = fields
        .sensitivity
        .as_deref()
        .unwrap_or("normal")
        .parse()
        .map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("sensitivity", error.to_string())
        })?;
    let export_policy = fields
        .export_policy
        .as_deref()
        .unwrap_or("allow")
        .parse()
        .map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("export_policy", error.to_string())
        })?;
    let metadata = UploadMetadata {
        title: fields
            .title
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| ApiError::bad_request("title", "cannot be empty"))?,
        kind,
        mime: None,
        page_count: parse_optional_i64(fields.page_count.as_deref(), "page_count")?,
        width: parse_optional_i64(fields.width.as_deref(), "width")?,
        height: parse_optional_i64(fields.height.as_deref(), "height")?,
        license: fields.license,
        attribution_url: fields.attribution_url,
        attribution_notice: fields.attribution_notice,
        sensitivity,
        export_policy,
    };
    let caller = UploadCaller {
        policy: principal.policy,
        user_id: principal.user_id,
        token_id: token_principal
            .as_ref()
            .map(|token| token.1.token_id.clone()),
    };
    let stored = upload::commit(&state, caller, metadata, staged).await?;
    Ok(Json(stored))
}

fn parse_optional_i64(value: Option<&str>, field: &str) -> ApiResult<Option<i64>> {
    match value {
        None => Ok(None),
        Some(text) if text.trim().is_empty() => Ok(None),
        Some(text) => text
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| ApiError::bad_request(field, "must be an integer")),
    }
}

async fn stream_blob(
    State(state): State<AppState>,
    PathParam(id): PathParam<ResourceId>,
    principal: Principal,
    request: Request,
) -> ApiResult<Response> {
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let policy = principal.policy;
    let resource = state
        .with_db(move |database| {
            let resource = content_store::get_resource(database.connection(), &id)?
                .ok_or_else(|| ApiError::not_found("resource"))?;
            if !policy.can_read(&resource.owner_user_id, resource.visibility) {
                return Err(ApiError::not_found("resource"));
            }
            if !policy.can_preview_resource(database.connection(), &resource.id)? {
                return Err(ApiError::forbidden("resource preview denied"));
            }
            Ok(resource)
        })
        .await?;
    let path = state.blob_path(resource.sha256.as_str());
    if !path.exists() {
        return Err(ApiError::not_found("resource blob"));
    }
    let size = tokio::fs::metadata(&path).await?.len();
    let content_type = content_type_for(&resource);
    let (start, end, partial) = match range {
        None => (0_u64, size.saturating_sub(1), false),
        Some(header) => parse_range(&header, size).ok_or_else(|| {
            ApiError::new(
                StatusCode::from_u16(416).unwrap_or(StatusCode::BAD_REQUEST),
                "invalid_range",
                "requested range is not satisfiable",
            )
        })?,
    };
    let length = if size == 0 { 0 } else { end - start + 1 };
    let mut file = File::open(&path).await?;
    file.seek(SeekFrom::Start(start)).await?;
    let stream = ReaderStream::new(file.take(length));
    let status = if partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, "inline")
        .header("x-content-type-options", "nosniff")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length.to_string());
    if is_svg_resource(&resource) {
        builder = builder.header("content-security-policy", "sandbox");
    }
    if partial {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    builder
        .body(Body::from_stream(stream))
        .map_err(|error| ApiError::internal(format!("cannot build response: {error}")))
}

fn is_svg_resource(resource: &Resource) -> bool {
    resource.kind == ResourceKind::Image && resource.title.to_lowercase().ends_with(".svg")
}

fn content_type_for(resource: &Resource) -> HeaderValue {
    let mime = match resource.kind {
        ResourceKind::Image => {
            if is_svg_resource(resource) {
                "image/svg+xml"
            } else {
                "image/png"
            }
        }
        ResourceKind::Pdf => "application/pdf",
        ResourceKind::Audio => "audio/mpeg",
        ResourceKind::Video => "video/mp4",
        ResourceKind::Transcript | ResourceKind::Web => "text/plain; charset=utf-8",
    };
    HeaderValue::from_static(mime)
}

fn parse_range(header: &str, size: u64) -> Option<(u64, u64, bool)> {
    let spec = header.strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (start_text, end_text) = spec.split_once('-')?;
    if start_text.is_empty() {
        if end_text.is_empty() {
            return None;
        }
        let suffix = end_text.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((size.saturating_sub(suffix), size - 1, true));
    }
    let start = start_text.parse::<u64>().ok()?;
    if start >= size {
        return None;
    }
    let end = if end_text.is_empty() {
        size - 1
    } else {
        end_text.parse::<u64>().ok()?.min(size - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_canvas_rejects_non_finite_values_and_zoom_bounds() {
        let card_a = KnowledgeCardId::generate();
        let outline = HashSet::from([card_a.clone()]);

        let bad_canvas = CanvasViewSettings {
            version: 1,
            nodes: vec![CanvasNodeLayout {
                card_id: card_a,
                x: f64::NAN,
                y: f64::INFINITY,
                w: -10.0,
                h: f64::NEG_INFINITY,
            }],
            viewport: CanvasViewport {
                x: f64::INFINITY,
                y: f64::NAN,
                zoom: 4.5,
            },
        };

        let errors = validate_canvas_view_settings(&bad_canvas, &outline).unwrap_err();
        let fields: HashSet<&str> = errors.iter().map(|err| err.field.as_str()).collect();
        for expected in [
            "canvas.viewport.x",
            "canvas.viewport.y",
            "canvas.viewport.zoom",
            "canvas.nodes[0].x",
            "canvas.nodes[0].y",
            "canvas.nodes[0].w",
            "canvas.nodes[0].h",
        ] {
            assert!(
                fields.contains(expected),
                "expected field error {expected}, got {fields:?}"
            );
        }
    }
}
