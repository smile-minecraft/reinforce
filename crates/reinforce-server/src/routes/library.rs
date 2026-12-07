//! Library tree for the reader-facing folder sidebar.
//!
//! Two trees share one table: the public folder tree curated by contributors
//! (`owner_user_id IS NULL`) and each account's private folders. The tree
//! endpoint returns them separately so a client can render "shared" and "my
//! folders" without guessing ownership, and the folder endpoints only ever
//! touch the caller's own private folders — another account's folder answers
//! 404, the same reply an unknown id gets.

use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use reinforce_core::subject_groups_store::{self, SubjectGroup};
use reinforce_core::{SubjectGroupId, Timestamp, UserId};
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
            patch(rename_folder).delete(delete_folder),
        )
}

/// One folder as the tree endpoint renders it.
#[derive(Debug, Serialize)]
struct FolderNode {
    id: SubjectGroupId,
    parent_id: Option<SubjectGroupId>,
    name: String,
    sort_order: i32,
    subjects: Vec<String>,
    children: Vec<FolderNode>,
}

#[derive(Debug, Deserialize)]
struct CreateFolderRequest {
    name: String,
    #[serde(default)]
    parent_id: Option<SubjectGroupId>,
    #[serde(default)]
    sort_order: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct RenameFolderRequest {
    name: String,
    #[serde(default)]
    sort_order: Option<i32>,
}

/// Nests one group and its descendants; the store already orders siblings by
/// `sort_order`, name and id.
fn build_node(
    group: SubjectGroup,
    children: &mut BTreeMap<String, Vec<SubjectGroup>>,
    depth: usize,
) -> FolderNode {
    let mut kids = Vec::new();
    // The foreign key forbids orphaned parents, so this guard only protects
    // against a corrupt store that would otherwise recurse forever.
    if depth < 64
        && let Some(list) = children.remove(&group.id.to_string())
    {
        for child in list {
            kids.push(build_node(child, children, depth + 1));
        }
    }
    FolderNode {
        id: group.id,
        parent_id: group.parent_id,
        name: group.name,
        sort_order: group.sort_order,
        subjects: group.subjects,
        children: kids,
    }
}

/// Splits the folders of one tree into roots and children, then nests them.
fn folder_tree(groups: Vec<SubjectGroup>) -> Vec<FolderNode> {
    let known: Vec<String> = groups.iter().map(|group| group.id.to_string()).collect();
    let mut roots = Vec::new();
    let mut children: BTreeMap<String, Vec<SubjectGroup>> = BTreeMap::new();
    for group in groups {
        match group.parent_id.as_ref() {
            Some(parent) if known.iter().any(|id| id.as_str() == parent.as_str()) => {
                children.entry(parent.to_string()).or_default().push(group);
            }
            _ => roots.push(group),
        }
    }
    roots
        .into_iter()
        .map(|group| build_node(group, &mut children, 0))
        .collect()
}

/// Returns the shared tree and the caller's private tree.
async fn tree(State(state): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    let user_id = principal.user_id;
    let groups = state
        .with_db(move |database| {
            Ok(subject_groups_store::list_subject_groups_for(
                database.connection(),
                Some(&user_id),
            )?)
        })
        .await?;
    let (public, mine): (Vec<SubjectGroup>, Vec<SubjectGroup>) = groups
        .into_iter()
        .partition(|group| group.owner_user_id.is_none());
    Ok(Json(json!({
        "public": folder_tree(public),
        "mine": folder_tree(mine),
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
                &[],
                request.sort_order.unwrap_or(0),
                Some(&owner),
                now,
            )?)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(group)))
}

async fn rename_folder(
    State(state): State<AppState>,
    PathParam(id): PathParam<SubjectGroupId>,
    principal: Principal,
    JsonBody(request): JsonBody<RenameFolderRequest>,
) -> ApiResult<Json<SubjectGroup>> {
    let owner = principal.user_id;
    let now = Timestamp::now();
    let group = state
        .with_db(move |database| {
            let connection = database.connection();
            let existing = owned_folder(connection, &id, &owner)?;
            Ok(subject_groups_store::update_subject_group(
                connection,
                &id,
                subject_groups_store::SubjectGroupUpdate {
                    parent_id: existing.parent_id.as_ref(),
                    name: &request.name,
                    subjects: &existing.subjects,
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
