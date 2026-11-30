//! The `reinforce-workspace.toml` manifest.

use std::fs;
use std::path::{Path, PathBuf};

use reinforce_core::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::workspace::{self, display_path};

pub const WORKSPACE_FILE: &str = "reinforce-workspace.toml";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    format: u32,
    namespace: String,
    created_at: String,
    #[serde(default)]
    subject: String,
}

/// An opened workspace. `created_at` is the single timestamp every entity in
/// this phase is stamped with, so re-running `build` never changes a bundle.
pub struct Workspace {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub namespace: Uuid,
    pub created_at: Timestamp,
    pub created_at_millis: i64,
    pub subject: String,
}

fn parse_manifest(text: &str, path: &Path) -> Result<ManifestFile> {
    toml::from_str::<ManifestFile>(text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a valid workspace manifest: {error}",
            path.display()
        ))
    })
}

fn created_at_millis(created_at: Timestamp) -> i64 {
    let datetime = created_at.as_datetime();
    datetime.unix_timestamp() * 1_000 + i64::from(datetime.nanosecond() / 1_000_000)
}

impl Workspace {
    /// Opens an existing workspace directory. The manifest is required: the
    /// toolkit never guesses a namespace, because guessing would silently
    /// change every entity id.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let directory = path.as_ref();
        if !directory.is_dir() {
            return Err(Error::Environment(format!(
                "{} is not a reinforce-kit workspace: not a directory",
                directory.display()
            )));
        }
        if !directory.join(WORKSPACE_FILE).is_file() {
            return Err(Error::Environment(format!(
                "{} is not a reinforce-kit workspace: missing {}",
                directory.display(),
                WORKSPACE_FILE
            )));
        }
        let root = crate::platform::canonicalize(directory)
            .map_err(|error| Error::io(directory.display(), error))?;
        // Built from the canonical root, not the caller's spelling, so the
        // manifest path and every diagnostic go through the same normalization
        // as the rest of the workspace.
        let manifest_path = root.join(WORKSPACE_FILE);
        let text = fs::read_to_string(&manifest_path)
            .map_err(|error| Error::io(manifest_path.display(), error))?;
        let manifest = parse_manifest(&text, &manifest_path)?;
        if manifest.format != FORMAT_VERSION {
            return Err(Error::Environment(format!(
                "{}: unsupported format {}; this build supports {FORMAT_VERSION}",
                display_path(&root, &manifest_path),
                manifest.format
            )));
        }
        let namespace = Uuid::parse_str(&manifest.namespace).map_err(|_| {
            Error::Environment(format!(
                "{}: namespace `{}` is not a UUID",
                display_path(&root, &manifest_path),
                manifest.namespace
            ))
        })?;
        if namespace.get_version_num() != 7 {
            return Err(Error::Environment(format!(
                "{}: namespace `{}` is not a UUIDv7",
                display_path(&root, &manifest_path),
                manifest.namespace
            )));
        }
        let created_at = manifest.created_at.parse::<Timestamp>().map_err(|_| {
            Error::Environment(format!(
                "{}: created_at `{}` is not an RFC3339 timestamp",
                display_path(&root, &manifest_path),
                manifest.created_at
            ))
        })?;
        Ok(Self {
            root,
            manifest_path,
            namespace,
            created_at,
            created_at_millis: created_at_millis(created_at),
            subject: manifest.subject,
        })
    }

    /// Creates the workspace layout when the manifest is missing. Existing
    /// files are never overwritten; re-running `init` only fills in missing
    /// directories.
    pub fn init(path: impl AsRef<Path>, subject: Option<String>) -> Result<(Self, bool)> {
        let directory = path.as_ref();
        fs::create_dir_all(directory).map_err(|error| Error::io(directory.display(), error))?;
        for relative in workspace::workspace_dirs() {
            let target = directory.join(relative);
            fs::create_dir_all(&target).map_err(|error| Error::io(target.display(), error))?;
        }
        let manifest_path = directory.join(WORKSPACE_FILE);
        let created = !manifest_path.exists();
        if created {
            let manifest = ManifestFile {
                format: FORMAT_VERSION,
                namespace: Uuid::now_v7().to_string(),
                created_at: Timestamp::now().to_string(),
                subject: subject.unwrap_or_default(),
            };
            let text = toml::to_string_pretty(&manifest).map_err(|error| {
                Error::Environment(format!("cannot serialize workspace manifest: {error}"))
            })?;
            fs::write(&manifest_path, text)
                .map_err(|error| Error::io(manifest_path.display(), error))?;
        }
        Ok((Self::open(directory)?, created))
    }

    pub fn content_dir(&self, kind: workspace::Kind) -> PathBuf {
        self.root.join(workspace::CONTENTS_DIR).join(kind.dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_at_millis_truncates_to_milliseconds() {
        let timestamp: Timestamp = "2026-01-01T00:00:00.123456Z".parse().expect("timestamp");
        assert_eq!(created_at_millis(timestamp), 1_767_225_600_123);
    }
}
