//! Library tree for the reader-facing folder sidebar.
//!
//! Two trees share one table: the public folder tree curated by contributors
//! (`owner_user_id IS NULL`) and each account's private folders. The tree
//! endpoint returns them separately — flat folder lists plus flat entry
//! lists — so a client can render "shared" and "my library" without guessing
//! ownership, and the folder endpoints only ever touch the caller's own
//! private folders: another account's folder answers 404, the same reply an
//! unknown id gets.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use reinforce_core::catalog_store::{self, ContentOwnerView, ExamSetSummary};
use reinforce_core::content::{ContentBlock, ExamSet};
use reinforce_core::subject_groups_store::{self, SubjectGroup};
use reinforce_core::{
    KnowledgeCard, Note, QuestionCard, SubjectGroupId, Timestamp, UserId, Visibility,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::Principal;
use crate::error::{ApiError, ApiResult, JsonBody, PathParam};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/library/tree", get(tree))
        .route("/library/folders", post(create_folder))
        .route(
            "/library/folders/{id}",
            patch(update_folder).delete(delete_folder),
        )
}

/// One folder of a library tree, in the flat wire shape the client renders
/// (nesting by `parent_id` is the client's job).
#[derive(Debug, Serialize)]
struct LibraryFolder {
    id: SubjectGroupId,
    parent_id: Option<SubjectGroupId>,
    name: String,
    sort_order: i32,
    subjects: Vec<String>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<SubjectGroup> for LibraryFolder {
    fn from(group: SubjectGroup) -> Self {
        Self {
            id: group.id,
            parent_id: group.parent_id,
            name: group.name,
            sort_order: group.sort_order,
            subjects: group.subjects,
            created_at: group.created_at,
            updated_at: group.updated_at,
        }
    }
}

/// One content record of a library tree. `exam_set_id` is set only for
/// question cards that belong to an exam set; `updated_at` falls back to the
/// epoch timestamp for exam sets, which carry no update time of their own.
#[derive(Debug, Serialize)]
struct LibraryEntry {
    kind: &'static str,
    id: String,
    title: String,
    subject: String,
    exam_set_id: Option<String>,
    visibility: Visibility,
    owner: ContentOwnerView,
    updated_at: Timestamp,
}

/// One half of the tree response: the folders and entries visible as public
/// content, or the caller's own private ones.
#[derive(Debug, Serialize)]
struct LibraryTree {
    folders: Vec<LibraryFolder>,
    entries: Vec<LibraryEntry>,
}

/// Cap on the per-kind rows folded into one tree response; the store already
/// clamps its own list limits to this same bound.
const TREE_ENTRY_LIMIT: usize = 1000;

/// A question card's display title, from its markdown stem, mirroring the
/// client's own rendering of the same text.
fn question_title(card: &QuestionCard) -> String {
    let text = card
        .stem_blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Markdown { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['#', '*', '_', '`', '>', '[', ']'], "");
    let text = text.trim();
    if text.chars().count() > 80 {
        let head: String = text.chars().take(79).collect();
        format!("{head}…")
    } else {
        text.to_owned()
    }
}

fn entry_from_note(note: Note, owner: ContentOwnerView) -> LibraryEntry {
    LibraryEntry {
        kind: "note",
        id: note.id.to_string(),
        title: note.title,
        subject: note.subject,
        exam_set_id: None,
        visibility: note.visibility,
        owner,
        updated_at: note.updated_at,
    }
}

fn entry_from_card(card: KnowledgeCard, owner: ContentOwnerView) -> LibraryEntry {
    LibraryEntry {
        kind: "knowledge_card",
        id: card.id.to_string(),
        title: card.title,
        subject: card.subject,
        exam_set_id: None,
        visibility: card.visibility,
        owner,
        updated_at: card.updated_at,
    }
}

fn entry_from_exam_set(summary: ExamSetSummary, owner: ContentOwnerView) -> LibraryEntry {
    let ExamSet {
        id,
        subject,
        title,
        visibility,
        ..
    } = summary.exam_set;
    LibraryEntry {
        kind: "exam_set",
        id: id.to_string(),
        title,
        subject,
        exam_set_id: None,
        visibility,
        owner,
        updated_at: Timestamp::unix_epoch(),
    }
}

fn entry_from_question(card: QuestionCard, owner: ContentOwnerView) -> LibraryEntry {
    LibraryEntry {
        kind: "question_card",
        id: card.id.to_string(),
        title: question_title(&card),
        subject: card.subject,
        exam_set_id: card.exam_set_id.as_ref().map(ToString::to_string),
        visibility: card.visibility,
        owner,
        updated_at: card.updated_at,
    }
}

/// Folds the four content kinds the caller may read into library entries,
/// resolving each owner once per distinct account.
fn collect_entries(
    connection: &rusqlite::Connection,
    viewer: &UserId,
) -> reinforce_core::Result<Vec<LibraryEntry>> {
    let mut entries = Vec::new();
    let mut owners: HashMap<UserId, ContentOwnerView> = HashMap::new();
    let mut owner_of = |owner: &UserId| -> reinforce_core::Result<ContentOwnerView> {
        if let Some(cached) = owners.get(owner) {
            return Ok(cached.clone());
        }
        let view = catalog_store::owner_view(connection, owner)?;
        owners.insert(owner.clone(), view.clone());
        Ok(view)
    };
    for note in
        catalog_store::list_notes_for(connection, None, None, TREE_ENTRY_LIMIT, Some(viewer))?
    {
        let owner = owner_of(&note.owner_user_id)?;
        entries.push(entry_from_note(note, owner));
    }
    for card in catalog_store::list_knowledge_cards_for(
        connection,
        None,
        None,
        TREE_ENTRY_LIMIT,
        Some(viewer),
    )? {
        let owner = owner_of(&card.owner_user_id)?;
        entries.push(entry_from_card(card, owner));
    }
    for summary in
        catalog_store::list_exam_sets_for(connection, None, TREE_ENTRY_LIMIT, Some(viewer))?
    {
        let owner = owner_of(&summary.exam_set.owner_user_id)?;
        entries.push(entry_from_exam_set(summary, owner));
    }
    for card in catalog_store::list_question_cards_for_subject(
        connection,
        None,
        None,
        TREE_ENTRY_LIMIT,
        Some(viewer),
    )? {
        let owner = owner_of(&card.owner_user_id)?;
        entries.push(entry_from_question(card, owner));
    }
    Ok(entries)
}

#[derive(Debug, Deserialize)]
struct CreateFolderRequest {
    name: String,
    #[serde(default)]
    parent_id: Option<SubjectGroupId>,
    #[serde(default)]
    subjects: Vec<String>,
    #[serde(default)]
    sort_order: Option<i32>,
}

/// `parent_id` is tri-state through the double option: a missing field keeps
/// the current parent, an explicit `null` moves the folder to the root, and
/// a value sets a new parent.
#[derive(Debug, Deserialize)]
struct UpdateFolderRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_parent_id")]
    parent_id: Option<Option<SubjectGroupId>>,
    #[serde(default)]
    subjects: Option<Vec<String>>,
    #[serde(default)]
    sort_order: Option<i32>,
}

/// Reads the field so a present null stays distinct from an absent one:
/// serde's plain default collapses both into None.
fn deserialize_parent_id<'de, D>(
    deserializer: D,
) -> Result<Option<Option<SubjectGroupId>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<SubjectGroupId>::deserialize(deserializer)?;
    Ok(Some(value))
}

/// Returns the shared tree and the caller's private tree, each as flat folder
/// and entry lists: public rows go to "public", the caller's own private rows
/// to "mine".
async fn tree(State(state): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    let user_id = principal.user_id;
    let viewer = user_id.clone();
    let (public_folders, mine_folders, entries) = state
        .with_db(move |database| {
            let connection = database.connection();
            let groups = subject_groups_store::list_subject_groups_for(connection, Some(&viewer))?;
            let (public, mine): (Vec<SubjectGroup>, Vec<SubjectGroup>) = groups
                .into_iter()
                .partition(|group| group.owner_user_id.is_none());
            Ok((
                public.into_iter().map(LibraryFolder::from).collect(),
                mine.into_iter().map(LibraryFolder::from).collect(),
                collect_entries(connection, &viewer)?,
            ))
        })
        .await?;
    let mut public_entries = Vec::new();
    let mut mine_entries = Vec::new();
    for entry in entries {
        if entry.visibility == Visibility::Public {
            public_entries.push(entry);
        } else if entry.owner.id == user_id {
            mine_entries.push(entry);
        }
    }
    Ok(Json(json!({
        "public": LibraryTree {
            folders: public_folders,
            entries: public_entries,
        },
        "mine": LibraryTree {
            folders: mine_folders,
            entries: mine_entries,
        },
    })))
}

/// Loads one folder the caller owns. A folder of the public tree, another
/// account's folder and a missing id all answer 404 the same way.
fn owned_folder(
    connection: &rusqlite::Connection,
    id: &SubjectGroupId,
    owner: &UserId,
) -> ApiResult<SubjectGroup> {
    let group = subject_groups_store::get_subject_group(connection, id)?
        .ok_or_else(|| ApiError::not_found("folder"))?;
    if group.owner_user_id.as_ref() != Some(owner) {
        return Err(ApiError::not_found("folder"));
    }
    Ok(group)
}

async fn create_folder(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(request): JsonBody<CreateFolderRequest>,
) -> ApiResult<(StatusCode, Json<SubjectGroup>)> {
    let owner = principal.user_id;
    let now = Timestamp::now();
    let group = state
        .with_db(move |database| {
            let connection = database.connection();
            if let Some(parent_id) = request.parent_id.as_ref() {
                // A private folder may only nest under another folder of the
                // same account, never inside the shared tree.
                owned_folder(connection, parent_id, &owner)?;
            }
            Ok(subject_groups_store::create_subject_group(
                connection,
                request.parent_id.as_ref(),
                &request.name,
                &request.subjects,
                request.sort_order.unwrap_or(0),
                Some(&owner),
                now,
            )?)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(group)))
}

async fn update_folder(
    State(state): State<AppState>,
    PathParam(id): PathParam<SubjectGroupId>,
    principal: Principal,
    JsonBody(request): JsonBody<UpdateFolderRequest>,
) -> ApiResult<Json<SubjectGroup>> {
    let owner = principal.user_id;
    let now = Timestamp::now();
    let group = state
        .with_db(move |database| {
            let connection = database.connection();
            let existing = owned_folder(connection, &id, &owner)?;
            // A missing parent_id keeps the current parent; an explicit null
            // clears it. A new parent must be the caller's own folder — the
            // store then also rejects a move under the folder itself or one
            // of its descendants.
            let owned_parent;
            let parent_id = match &request.parent_id {
                Some(Some(parent)) => {
                    owned_parent = parent.clone();
                    Some(&owned_parent)
                }
                Some(None) => None,
                None => existing.parent_id.as_ref(),
            };
            if let Some(parent) = parent_id {
                owned_folder(connection, parent, &owner)?;
            }
            Ok(subject_groups_store::update_subject_group(
                connection,
                &id,
                subject_groups_store::SubjectGroupUpdate {
                    parent_id,
                    name: request.name.as_deref().unwrap_or(&existing.name),
                    subjects: request.subjects.as_deref().unwrap_or(&existing.subjects),
                    sort_order: request.sort_order.unwrap_or(existing.sort_order),
                    owner_user_id: Some(&owner),
                    now,
                },
            )?)
        })
        .await?;
    Ok(Json(group))
}

async fn delete_folder(
    State(state): State<AppState>,
    PathParam(id): PathParam<SubjectGroupId>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let owner = principal.user_id;
    let now = Timestamp::now();
    let deleted = state
        .with_db(move |database| {
            let connection = database.connection();
            let existing = owned_folder(connection, &id, &owner)?;
            // Children survive: they move up to the deleted folder's parent
            // instead of being cascaded away with it.
            subject_groups_store::reparent_children(
                connection,
                &id,
                existing.parent_id.as_ref(),
                now,
            )?;
            Ok(subject_groups_store::delete_subject_group(connection, &id)?)
        })
        .await?;
    Ok(Json(json!({ "ok": deleted })))
}
