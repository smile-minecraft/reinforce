//! Sidebar comment threads anchored to content entities.
//!
//! Comments attach to public content by `(entity_kind, entity_id)`; the
//! kind uses the proposal target wire names (for example `knowledge_card`).
//! A reply is a comment with `parent_id` set and must belong to the same
//! entity as its parent. Rows are soft-deleted: the thread structure is
//! preserved and listings simply skip tombstones.

use rusqlite::{Connection, OptionalExtension, params};

use crate::CommentId;
use crate::content::{Comment, TextQuoteSelector};
use crate::primitives::{Error, Result, UserId};
use crate::timestamp::Timestamp;

const COMMENT_COLUMNS: &str =
    "id, entity_kind, entity_id, parent_id, author_user_id, author_token_id, body,\n     anchor_json, resolved_at, resolved_by_user_id, created_at, updated_at, deleted_at";

fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn map_comment_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Comment> {
    let anchor_json: Option<String> = row.get(7)?;
    let anchor: Option<TextQuoteSelector> = match &anchor_json {
        Some(raw) => Some(
            serde_json::from_str(raw)
                .map_err(|error| rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(Error::from(error))))?,
        ),
        None => None,
    };
    Ok(Comment {
        id: row.get(0)?,
        entity_kind: row.get(1)?,
        entity_id: row.get(2)?,
        parent_id: row.get(3)?,
        author_user_id: row.get(4)?,
        author_token_id: row.get(5)?,
        body: row.get(6)?,
        anchor,
        resolved_at: row.get(8)?,
        resolved_by_user_id: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        deleted_at: row.get(12)?,
    })
}

/// Stores a new comment (or reply). A reply's parent must already exist and
/// belong to the same entity, so a thread can never straddle two documents.
pub fn insert_comment(connection: &Connection, comment: &Comment) -> Result<()> {
    if let Some(parent_id) = &comment.parent_id {
        let parent = get_comment(connection, parent_id)?
            .ok_or_else(|| Error::InvalidValue("parent_id", format!("comment {parent_id} does not exist")))?;
        if parent.entity_kind != comment.entity_kind || parent.entity_id != comment.entity_id {
            return Err(Error::InvalidValue(
                "parent_id",
                "a reply must belong to the same entity as its parent".to_owned(),
            ));
        }
        if parent.is_deleted() {
            return Err(Error::InvalidValue(
                "parent_id",
                "cannot reply to a deleted comment".to_owned(),
            ));
        }
    }
    connection.execute(
        &format!(
            "INSERT INTO comments ({COMMENT_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
        ),
        params![
            comment.id,
            comment.entity_kind,
            comment.entity_id,
            comment.parent_id,
            comment.author_user_id,
            comment.author_token_id,
            comment.body,
            comment.anchor.as_ref().map(|anchor| to_json(anchor)).transpose()?,
            comment.resolved_at,
            comment.resolved_by_user_id,
            comment.created_at,
            comment.updated_at,
            comment.deleted_at,
        ],
    )?;
    Ok(())
}

/// Reads one comment by id, including soft-deleted tombstones.
pub fn get_comment(connection: &Connection, id: &CommentId) -> Result<Option<Comment>> {
    connection
        .query_row(
            &format!("SELECT {COMMENT_COLUMNS} FROM comments WHERE id = ?1"),
            params![id],
            map_comment_row,
        )
        .optional()
        .map_err(Into::into)
}

/// Lists the visible (not soft-deleted) comments on one entity, oldest first.
pub fn list_comments(
    connection: &Connection,
    entity_kind: &str,
    entity_id: &str,
) -> Result<Vec<Comment>> {
    let mut statement = connection.prepare(
        &format!(
            "SELECT {COMMENT_COLUMNS} FROM comments
             WHERE entity_kind = ?1 AND entity_id = ?2 AND deleted_at IS NULL
             ORDER BY created_at, id"
        ),
    )?;
    let rows = statement.query_map(params![entity_kind, entity_id], map_comment_row)?;
    rows.collect::<std::result::Result<Vec<_>, rusqlite::Error>>()
        .map_err(Into::into)
}

/// Marks a comment resolved by `resolver`, stamping both the time and the
/// account so the thread records who closed it. Returns `Ok(false)` when no
/// such comment exists.
pub fn resolve_comment(
    connection: &Connection,
    id: &CommentId,
    resolver: &UserId,
    now: Timestamp,
) -> Result<bool> {
    let changed = connection.execute(
        "UPDATE comments
         SET resolved_at = ?2, resolved_by_user_id = ?3, updated_at = ?4
         WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now, resolver, now],
    )?;
    Ok(changed > 0)
}

/// Clears a comment's resolved state. Returns `Ok(false)` when no such
/// comment exists.
pub fn reopen_comment(
    connection: &Connection,
    id: &CommentId,
    now: Timestamp,
) -> Result<bool> {
    let changed = connection.execute(
        "UPDATE comments
         SET resolved_at = NULL, resolved_by_user_id = NULL, updated_at = ?2
         WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    Ok(changed > 0)
}

/// Soft-deletes a comment: the row stays (with `deleted_at` set) so replies
/// keep their parent, but listings hide it. Returns `Ok(false)` when no such
/// comment exists or it was already deleted.
pub fn soft_delete_comment(
    connection: &Connection,
    id: &CommentId,
    now: Timestamp,
) -> Result<bool> {
    let changed = connection.execute(
        "UPDATE comments
         SET deleted_at = ?2, updated_at = ?2
         WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now],
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use crate::db::auth::{create_user, insert_credential, Role};

    fn comment(
        author: &UserId,
        now: Timestamp,
        entity_id: &str,
        parent_id: Option<CommentId>,
        body: &str,
    ) -> Comment {
        Comment {
            id: CommentId::generate(),
            entity_kind: "knowledge_card".to_owned(),
            entity_id: entity_id.to_owned(),
            parent_id,
            author_user_id: author.clone(),
            author_token_id: None,
            body: body.to_owned(),
            anchor: Some(TextQuoteSelector {
                field: Some("blocks".to_owned()),
                block_index_hint: Some(2),
                exact: "粒線體".to_owned(),
                prefix: Some("細胞的".to_owned()),
                suffix: Some("運輸".to_owned()),
            }),
            resolved_at: None,
            resolved_by_user_id: None,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }
    }

    #[test]
    fn comment_thread_create_reply_resolve_and_soft_delete() {
        let database = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let author = create_user(database.connection(), "alice", now).unwrap();
        insert_credential(
            database.connection(),
            &author,
            "alice",
            "hash",
            Role::User,
            now,
        )
        .unwrap();
        let entity = crate::KnowledgeCardId::generate().as_str();

        let root = comment(&author, now, &entity, None, "這段需要補來源");
        insert_comment(database.connection(), &root).unwrap();
        let reply = comment(
            &author,
            now.plus_days(0.01),
            &entity,
            Some(root.id.clone()),
            "我去找了，補在下面",
        );
        insert_comment(database.connection(), &reply).unwrap();

        let listed = list_comments(database.connection(), "knowledge_card", &entity).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, root.id);
        assert_eq!(
            listed[0].anchor.as_ref().map(|anchor| anchor.exact.as_str()),
            Some("粒線體")
        );
        assert!(listed[1].is_reply());

        // A reply cannot jump to another entity.
        let stray = comment(
            &author,
            now,
            &crate::KnowledgeCardId::generate().as_str(),
            Some(root.id.clone()),
            "串台",
        );
        assert!(insert_comment(database.connection(), &stray).is_err());

        assert!(resolve_comment(database.connection(), &root.id, &author, now).unwrap());
        let resolved = get_comment(database.connection(), &root.id)
            .unwrap()
            .expect("root comment");
        assert!(resolved.is_resolved());
        assert_eq!(resolved.resolved_by_user_id.as_ref(), Some(&author));

        assert!(reopen_comment(database.connection(), &root.id, now.plus_days(0.02)).unwrap());
        assert!(
            !get_comment(database.connection(), &root.id)
                .unwrap()
                .expect("root comment")
                .is_resolved()
        );

        assert!(soft_delete_comment(database.connection(), &reply.id, now).unwrap());
        assert!(!soft_delete_comment(database.connection(), &reply.id, now).unwrap());
        let listed = list_comments(database.connection(), "knowledge_card", &entity).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, root.id);
        let tombstone = get_comment(database.connection(), &reply.id)
            .unwrap()
            .expect("tombstone row kept");
        assert!(tombstone.is_deleted());
        assert!(insert_comment(
            database.connection(),
            &comment(
                &author,
                now,
                &entity,
                Some(reply.id.clone()),
                "回已刪的串",
            ),
        )
        .is_err());
    }
}
