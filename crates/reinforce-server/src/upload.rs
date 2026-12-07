//! Shared resource upload path.
//!
//! Three callers store files: the multipart `POST /api/resources/upload`
//! endpoint, the base64 `resource_upload` MCP tool and the one-time upload URL
//! behind `resource_upload_begin`. All of them stream bytes into a temporary
//! file below the blob directory while hashing them, then hand that staging
//! area to [`commit`], which owns deduplication, blob placement and upload
//! provenance.

use std::path::{Path, PathBuf};

use axum::extract::multipart::Field;
use futures_util::StreamExt;
use reinforce_core::access::AccessPolicy;
use reinforce_core::primitives::{ExportPolicy, ResourceKind, Sensitivity, UserId};
use reinforce_core::{ContentHash, Resource, Timestamp, content_store};
use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Hard cap for one uploaded file.
pub const MAX_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;
/// Request body allowance for uploads: the file cap plus room for multipart framing.
pub const UPLOAD_BODY_LIMIT: usize = MAX_UPLOAD_BYTES as usize + 1024 * 1024;
/// Inline base64 uploads stay small on purpose; larger files use
/// `resource_upload_begin` and the returned URL.
pub const MAX_INLINE_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;
/// Largest image `resource_read_content` returns as MCP image content.
pub const MAX_IMAGE_CONTENT_BYTES: u64 = 8 * 1024 * 1024;
/// Default and maximum lifetime of a one-time upload URL.
pub const DEFAULT_TICKET_SECONDS: i64 = 900;
pub const MAX_TICKET_SECONDS: i64 = 3600;

/// Declared metadata for a new resource, already parsed into domain types.
#[derive(Debug, Clone)]
pub struct UploadMetadata {
    pub title: String,
    pub kind: ResourceKind,
    /// When set, the stored bytes must match this MIME type.
    pub mime: Option<String>,
    pub page_count: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub license: Option<String>,
    pub attribution_url: Option<String>,
    pub attribution_notice: Option<String>,
    pub sensitivity: Sensitivity,
    pub export_policy: ExportPolicy,
}

impl UploadMetadata {
    pub fn new(title: String, kind: ResourceKind) -> Self {
        Self {
            title,
            kind,
            mime: None,
            page_count: None,
            width: None,
            height: None,
            license: None,
            attribution_url: None,
            attribution_notice: None,
            sensitivity: Sensitivity::Normal,
            export_policy: ExportPolicy::Allow,
        }
    }
}

/// Who is storing the file, for the access checks and provenance row.
#[derive(Debug, Clone)]
pub struct UploadCaller {
    pub policy: AccessPolicy,
    pub user_id: UserId,
    pub token_id: Option<String>,
}

pub struct TempUpload(Option<PathBuf>);

impl TempUpload {
    pub fn new(root: &Path) -> Self {
        Self(Some(
            root.join(format!(".upload-{}", AppState::new_session_id())),
        ))
    }

    pub fn path(&self) -> Option<&Path> {
        self.0.as_deref()
    }

    async fn publish(&mut self, target: &Path) -> ApiResult<()> {
        let Some(path) = self.0.clone() else {
            return Ok(());
        };
        if target.exists() {
            tokio::fs::remove_file(&path).await?;
        } else {
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::rename(&path, target).await?;
        }
        self.0 = None;
        Ok(())
    }
}

impl Drop for TempUpload {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Streams bytes into a temporary blob file while hashing them.
pub struct StagedWriter {
    file: File,
    hasher: Sha256,
    size: u64,
    limit: u64,
    head: Vec<u8>,
    temp: TempUpload,
}

/// A completely written temporary file, ready to be committed.
pub struct StagedFile {
    pub sha256: ContentHash,
    pub size: u64,
    /// The leading bytes, kept so the caller can verify the declared MIME type
    /// without re-reading the file.
    pub head: Vec<u8>,
    temp: TempUpload,
}

impl StagedWriter {
    pub async fn create(state: &AppState, limit: u64) -> ApiResult<Self> {
        let temp = TempUpload::new(&state.blobs);
        let path = temp
            .path()
            .ok_or_else(|| ApiError::internal("missing upload path"))?
            .to_path_buf();
        let file = File::create(&path).await?;
        Ok(Self {
            file,
            hasher: Sha256::new(),
            size: 0,
            limit: limit.min(MAX_UPLOAD_BYTES),
            head: Vec::with_capacity(32),
            temp,
        })
    }

    /// Appends one chunk, refusing to exceed the configured cap.
    pub async fn write(&mut self, chunk: &[u8]) -> ApiResult<()> {
        if self.size + chunk.len() as u64 > self.limit {
            return Err(ApiError::bad_request(
                "file",
                format!("upload exceeds the {} byte limit", self.limit),
            ));
        }
        if self.head.len() < 32 {
            let take = (32 - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
        }
        self.hasher.update(chunk);
        self.file.write_all(chunk).await?;
        self.size += chunk.len() as u64;
        Ok(())
    }

    pub async fn write_field(&mut self, mut field: Field<'_>) -> ApiResult<()> {
        while let Some(chunk) = field.next().await {
            let chunk = chunk.map_err(|error| ApiError::bad_request("file", error.to_string()))?;
            self.write(&chunk).await?;
        }
        Ok(())
    }

    pub async fn finish(mut self) -> ApiResult<StagedFile> {
        self.file.flush().await?;
        drop(self.file);
        let digest = self.hasher.finalize();
        let hash = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let sha256 = hash
            .parse::<ContentHash>()
            .map_err(|error: reinforce_core::Error| ApiError::from(error))?;
        Ok(StagedFile {
            sha256,
            size: self.size,
            head: self.head,
            temp: self.temp,
        })
    }
}

/// Returns the MIME type the leading bytes declare, when the format is known.
pub fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF8") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
        return Some("audio/wav");
    }
    if bytes.starts_with(b"%PDF") {
        return Some("application/pdf");
    }
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return Some("video/mp4");
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("video/webm");
    }
    if bytes.starts_with(b"OggS") {
        return Some("audio/ogg");
    }
    if bytes.starts_with(b"ID3") || bytes.starts_with(&[0xFF, 0xFB]) {
        return Some("audio/mpeg");
    }
    None
}

fn base_mime(mime: &str) -> &str {
    mime.split(';').next().unwrap_or(mime).trim()
}

/// Whether a declared MIME type is acceptable for the resource kind.
pub fn mime_allowed_for_kind(kind: ResourceKind, mime: &str) -> bool {
    let mime = base_mime(mime);
    match kind {
        ResourceKind::Image => matches!(
            mime,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ),
        ResourceKind::Pdf => mime == "application/pdf",
        ResourceKind::Audio => mime.starts_with("audio/"),
        ResourceKind::Video => mime.starts_with("video/"),
        ResourceKind::Transcript => {
            matches!(mime, "text/plain" | "text/vtt" | "application/x-subrip")
        }
        ResourceKind::Web => matches!(mime, "text/html" | "text/plain"),
    }
}

/// Parses and validates a declared MIME type against the kind, returning the
/// normalised value.
pub fn check_declared_mime(kind: ResourceKind, mime: &str) -> ApiResult<String> {
    let mime = base_mime(mime).to_ascii_lowercase();
    if !mime_allowed_for_kind(kind, &mime) {
        return Err(ApiError::bad_request(
            "mime",
            format!("{mime} is not accepted for a {} resource", kind.as_str()),
        ));
    }
    Ok(mime)
}

/// Confirms that the stored bytes match the declared MIME type.
pub fn check_stored_mime(declared: &str, bytes: &[u8]) -> ApiResult<()> {
    let declared = base_mime(declared).to_ascii_lowercase();
    match sniff_mime(bytes) {
        Some(actual) => {
            if actual == declared {
                Ok(())
            } else {
                Err(ApiError::bad_request(
                    "file",
                    format!("file content is {actual}, not the declared {declared}"),
                ))
            }
        }
        // Text formats have no reliable magic bytes: keep the text/* promise.
        None if declared.starts_with("text/") || declared == "application/x-subrip" => Ok(()),
        None => Err(ApiError::bad_request(
            "file",
            format!("cannot verify that the file content is {declared}"),
        )),
    }
}

/// Moves a staged file into the content-addressed store and returns the stored
/// resource row. Re-uploading identical bytes returns the existing row and only
/// records provenance; a file the caller cannot preview is refused unless it is
/// an ordinary one.
pub async fn commit(
    state: &AppState,
    caller: UploadCaller,
    metadata: UploadMetadata,
    mut staged: StagedFile,
) -> ApiResult<Resource> {
    if staged.size == 0 {
        return Err(ApiError::bad_request("file", "file is empty"));
    }
    if metadata.title.trim().is_empty() {
        return Err(ApiError::bad_request("title", "cannot be empty"));
    }
    if metadata.width.is_some_and(|value| value <= 0) {
        return Err(ApiError::bad_request("width", "must be greater than zero"));
    }
    if metadata.height.is_some_and(|value| value <= 0) {
        return Err(ApiError::bad_request("height", "must be greater than zero"));
    }
    if metadata.page_count.is_some_and(|value| value < 0) {
        return Err(ApiError::bad_request("page_count", "must not be negative"));
    }

    let resource = Resource {
        id: reinforce_core::ResourceId::generate(),
        kind: metadata.kind,
        title: metadata.title.trim().to_owned(),
        sha256: staged.sha256.clone(),
        byte_size: i64::try_from(staged.size)
            .map_err(|_| ApiError::bad_request("file", "too large"))?,
        page_count: metadata.page_count,
        width: metadata.width,
        height: metadata.height,
        license: metadata.license,
        attribution_url: metadata.attribution_url,
        attribution_notice: metadata.attribution_notice,
        sensitivity: metadata.sensitivity,
        export_policy: metadata.export_policy,
        created_at: Timestamp::now(),
        owner_user_id: caller.user_id.clone(),
        visibility: reinforce_core::Visibility::Private,
    };
    let target = state.blob_path(resource.sha256.as_str());
    staged.temp.publish(&target).await?;

    let is_owner = caller.policy.is_admin_session();
    let policy = caller.policy.clone();
    let user_id = caller.user_id.clone();
    let token_id = caller.token_id.clone();
    state
        .with_db(move |database| {
            let connection = database.connection();
            let existing =
                content_store::find_resource_by_sha256(connection, resource.sha256.as_str())?;
            if let Some(existing) = existing
                && !is_owner
            {
                // Re-uploading the same bytes returns the stored row, but the
                // content hash must never become a way to open another
                // account's private file: a row this caller may not read is a
                // conflict, not a share. Ordinary (non-restricted) images are
                // shareable by hash so two contributors uploading the same
                // bytes converge on one row; restricted rows stay closed.
                let restricted =
                    existing.sensitivity == reinforce_core::primitives::Sensitivity::Restricted;
                if restricted
                    && (!policy.can_read(&existing.owner_user_id, existing.visibility)
                        || !policy.can_preview_resource(connection, &existing.id)?)
                {
                    return Err(ApiError::conflict(
                        "a resource with identical content already exists and you cannot access it",
                    ));
                }
                // Record this caller as an uploader via the same token so
                // preview/reference checks pass for the convergent row.
                content_store::record_resource_upload(
                    connection,
                    &existing.id,
                    &user_id,
                    token_id.as_deref(),
                    resource.created_at,
                )?;
                return Ok(existing);
            }
            let id = content_store::store_resource(connection, &resource)?;
            content_store::record_resource_upload(
                connection,
                &id,
                &user_id,
                token_id.as_deref(),
                resource.created_at,
            )?;
            content_store::get_resource(connection, &id)?
                .ok_or_else(|| ApiError::not_found("resource"))
        })
        .await
}

/// Reads one blob for `resource_read_content`, refusing files above `limit`.
pub async fn read_blob_limited(
    state: &AppState,
    resource: &Resource,
    limit: u64,
) -> ApiResult<Vec<u8>> {
    let path = state.blob_path(resource.sha256.as_str());
    let metadata = tokio::fs::metadata(&path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found("resource blob")
        } else {
            ApiError::from(error)
        }
    })?;
    if metadata.len() > limit {
        return Err(ApiError::bad_request(
            "resource_id",
            format!("the file is larger than the {limit} byte preview limit"),
        ));
    }
    Ok(tokio::fs::read(&path).await?)
}

/// Declared metadata for a one-time upload URL, before parsing.
#[derive(Debug, Clone)]
pub struct TicketDraft {
    pub title: String,
    pub kind: ResourceKind,
    pub mime: String,
    pub max_bytes: Option<u64>,
    pub expires_in_secs: Option<i64>,
    pub page_count: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub license: Option<String>,
    pub attribution_url: Option<String>,
    pub attribution_notice: Option<String>,
    pub sensitivity: Option<String>,
    pub export_policy: Option<String>,
}

/// A minted ticket: the plaintext secret that only appears in the URL, and the
/// stored row that keeps its hash.
#[derive(Debug, Clone)]
pub struct IssuedTicket {
    pub secret: String,
    pub ticket: reinforce_core::upload_store::UploadTicket,
    pub max_bytes: u64,
}

pub fn parse_sensitivity(value: Option<&str>) -> ApiResult<Sensitivity> {
    value
        .unwrap_or("normal")
        .parse::<Sensitivity>()
        .map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("sensitivity", error.to_string())
        })
}

pub fn parse_export_policy(value: Option<&str>) -> ApiResult<ExportPolicy> {
    value
        .unwrap_or("allow")
        .parse::<ExportPolicy>()
        .map_err(|error: reinforce_core::Error| {
            ApiError::bad_request("export_policy", error.to_string())
        })
}

fn trimmed(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Validates a draft and stores its ticket row. The caller must already have
/// checked the upload capability.
pub async fn issue_ticket(
    state: &AppState,
    user_id: &UserId,
    token_id: Option<&str>,
    draft: TicketDraft,
) -> ApiResult<IssuedTicket> {
    let title = draft.title.trim().to_owned();
    if title.is_empty() {
        return Err(ApiError::bad_request("title", "cannot be empty"));
    }
    let mime = check_declared_mime(draft.kind, &draft.mime)?;
    let max_bytes = draft
        .max_bytes
        .unwrap_or(MAX_INLINE_UPLOAD_BYTES)
        .clamp(1, MAX_UPLOAD_BYTES);
    let seconds = draft
        .expires_in_secs
        .unwrap_or(DEFAULT_TICKET_SECONDS)
        .clamp(1, MAX_TICKET_SECONDS);
    let now = Timestamp::now();
    let secret = crate::auth::random_token(32);
    let ticket_hash = crate::auth::hash_token(&secret);
    let row = reinforce_core::upload_store::UploadTicket {
        ticket_hash,
        user_id: user_id.clone(),
        token_id: token_id.unwrap_or_default().to_owned(),
        kind: draft.kind,
        title,
        mime,
        max_bytes: i64::try_from(max_bytes)
            .map_err(|_| ApiError::bad_request("max_bytes", "is too large"))?,
        page_count: draft.page_count,
        width: draft.width,
        height: draft.height,
        license: trimmed(draft.license),
        attribution_url: trimmed(draft.attribution_url),
        attribution_notice: trimmed(draft.attribution_notice),
        sensitivity: parse_sensitivity(draft.sensitivity.as_deref())?,
        export_policy: parse_export_policy(draft.export_policy.as_deref())?,
        created_at: now,
        expires_at: now.plus_days(f64::from(u32::try_from(seconds).unwrap_or(1)) / 86_400.0),
    };
    let inserted = row.clone();
    state
        .with_db(move |database| {
            let connection = database.connection();
            reinforce_core::upload_store::insert_upload_ticket(connection, &inserted)?;
            let _ = reinforce_core::upload_store::purge_expired_upload_tickets(connection, now);
            Ok(())
        })
        .await?;
    Ok(IssuedTicket {
        secret,
        ticket: row,
        max_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AuthMode, ServeArgs};

    #[tokio::test]
    async fn inline_commit_stores_an_image_and_dedups() {
        let root = std::env::temp_dir().join(format!("reinforce-upload-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).expect("temp root");
        let state = AppState::open(&ServeArgs {
            host: "127.0.0.1".to_owned(),
            port: 0,
            db: root.join("test.db"),
            blobs: root.join("blobs"),
            fonts: root.join("fonts"),
            auth: AuthMode::Single,
            demo: false,
        })
        .await
        .expect("state");
        let png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut writer = StagedWriter::create(&state, 1024).await.expect("writer");
        writer.write(png).await.expect("write");
        let staged = writer.finish().await.expect("finish");
        let caller = UploadCaller {
            policy: AccessPolicy::owner(state.owner_id.clone()),
            user_id: state.owner_id.clone(),
            token_id: None,
        };
        let first = commit(
            &state,
            caller.clone(),
            UploadMetadata::new("Figure".to_owned(), ResourceKind::Image),
            staged,
        )
        .await
        .map_err(|error| format!("{} / {:?}", error.message, error.diagnostic));
        let first = first.expect("first upload");
        assert!(state.blob_path(first.sha256.as_str()).is_file());

        let mut writer = StagedWriter::create(&state, 1024).await.expect("writer");
        writer.write(png).await.expect("write");
        let staged = writer.finish().await.expect("finish");
        let second = commit(
            &state,
            caller,
            UploadMetadata::new("Figure again".to_owned(), ResourceKind::Image),
            staged,
        )
        .await
        .map_err(|error| format!("{} / {:?}", error.message, error.diagnostic))
        .expect("second upload");
        assert_eq!(second.id, first.id, "identical bytes return the stored row");
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
