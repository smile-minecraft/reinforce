//! One-time upload tickets.
//!
//! `resource_upload_begin` hands an MCP client a short-lived URL instead of
//! asking it to inline a large base64 payload. The row never stores the secret
//! itself, only its SHA-256 hash, and it records the account and token the URL
//! is bound to plus the declared metadata and hard limits. Consuming a ticket
//! deletes it in the same statement, so a replayed URL can never store a second
//! file even when two requests arrive at once.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Timestamp;
use crate::content::Resource;
use crate::primitives::{Error, ExportPolicy, ResourceKind, Result, Sensitivity, UserId};

#[derive(Debug, Clone, PartialEq)]
pub struct UploadTicket {
    pub ticket_hash: String,
    pub user_id: UserId,
    pub token_id: String,
    pub kind: ResourceKind,
    pub title: String,
    pub mime: String,
    pub max_bytes: i64,
    pub page_count: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub license: Option<String>,
    pub attribution_url: Option<String>,
    pub attribution_notice: Option<String>,
    pub sensitivity: Sensitivity,
    pub export_policy: ExportPolicy,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

impl UploadTicket {
    /// Builds the resource row this ticket describes once its bytes are stored.
    pub fn resource(
        &self,
        id: crate::ResourceId,
        sha256: crate::ContentHash,
        byte_size: i64,
    ) -> Resource {
        Resource {
            id,
            kind: self.kind,
            title: self.title.clone(),
            sha256,
            byte_size,
            page_count: self.page_count,
            width: self.width,
            height: self.height,
            license: self.license.clone(),
            attribution_url: self.attribution_url.clone(),
            attribution_notice: self.attribution_notice.clone(),
            sensitivity: self.sensitivity,
            export_policy: self.export_policy,
            created_at: Timestamp::now(),
            // An upload starts as the uploader's private content; it joins
            // the public warehouse only when published content references it.
            owner_user_id: self.user_id.clone(),
            visibility: crate::Visibility::Private,
        }
    }
}

pub fn insert_upload_ticket(connection: &Connection, ticket: &UploadTicket) -> Result<()> {
    connection.execute(
        "INSERT INTO upload_tickets (
             ticket_hash, user_id, token_id, kind, title, mime, max_bytes, page_count,
             width, height, license, attribution_url, attribution_notice, sensitivity,
             export_policy, created_at, expires_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            ticket.ticket_hash,
            ticket.user_id,
            ticket.token_id,
            ticket.kind,
            ticket.title,
            ticket.mime,
            ticket.max_bytes,
            ticket.page_count,
            ticket.width,
            ticket.height,
            ticket.license,
            ticket.attribution_url,
            ticket.attribution_notice,
            ticket.sensitivity,
            ticket.export_policy,
            ticket.created_at,
            ticket.expires_at,
        ],
    )?;
    Ok(())
}

/// Reads a ticket without consuming it, used to authorize a caller against the
/// binding before the single-use row is deleted.
pub fn peek_upload_ticket(
    connection: &Connection,
    ticket_hash: &str,
    now: Timestamp,
) -> Result<Option<UploadTicket>> {
    connection
        .query_row(
            "SELECT ticket_hash, user_id, token_id, kind, title, mime, max_bytes,
                    page_count, width, height, license, attribution_url,
                    attribution_notice, sensitivity, export_policy, created_at, expires_at
             FROM upload_tickets WHERE ticket_hash = ?1 AND expires_at > ?2",
            params![ticket_hash, now],
            |row| {
                Ok(UploadTicket {
                    ticket_hash: row.get(0)?,
                    user_id: row.get(1)?,
                    token_id: row.get(2)?,
                    kind: row.get(3)?,
                    title: row.get(4)?,
                    mime: row.get(5)?,
                    max_bytes: row.get(6)?,
                    page_count: row.get(7)?,
                    width: row.get(8)?,
                    height: row.get(9)?,
                    license: row.get(10)?,
                    attribution_url: row.get(11)?,
                    attribution_notice: row.get(12)?,
                    sensitivity: row.get(13)?,
                    export_policy: row.get(14)?,
                    created_at: row.get(15)?,
                    expires_at: row.get(16)?,
                })
            },
        )
        .optional()
        .map_err(Error::from)
}

/// Deletes the ticket and returns it, or `None` when it never existed, was
/// already consumed, or has expired. The delete is the atomic consume step:
/// exactly one concurrent caller can ever observe a row.
pub fn consume_upload_ticket(
    connection: &Connection,
    ticket_hash: &str,
    now: Timestamp,
) -> Result<Option<UploadTicket>> {
    connection
        .query_row(
            "DELETE FROM upload_tickets
             WHERE ticket_hash = ?1 AND expires_at > ?2
             RETURNING ticket_hash, user_id, token_id, kind, title, mime, max_bytes,
                       page_count, width, height, license, attribution_url,
                       attribution_notice, sensitivity, export_policy, created_at, expires_at",
            params![ticket_hash, now],
            |row| {
                Ok(UploadTicket {
                    ticket_hash: row.get(0)?,
                    user_id: row.get(1)?,
                    token_id: row.get(2)?,
                    kind: row.get(3)?,
                    title: row.get(4)?,
                    mime: row.get(5)?,
                    max_bytes: row.get(6)?,
                    page_count: row.get(7)?,
                    width: row.get(8)?,
                    height: row.get(9)?,
                    license: row.get(10)?,
                    attribution_url: row.get(11)?,
                    attribution_notice: row.get(12)?,
                    sensitivity: row.get(13)?,
                    export_policy: row.get(14)?,
                    created_at: row.get(15)?,
                    expires_at: row.get(16)?,
                })
            },
        )
        .optional()
        .map_err(Error::from)
}

/// Removes tickets whose lifetime has passed. Called opportunistically so the
/// table cannot grow without bound in a long-running process.
pub fn purge_expired_upload_tickets(connection: &Connection, now: Timestamp) -> Result<usize> {
    Ok(connection.execute(
        "DELETE FROM upload_tickets WHERE expires_at <= ?1",
        params![now],
    )?)
}
