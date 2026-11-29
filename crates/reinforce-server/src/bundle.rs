//! Reader for the public newline-delimited bundle format.
//!
//! A bundle is either a `bundle.jsonl` file or a directory containing
//! `bundle.jsonl` and an optional `assets/` folder. The format itself is
//! documented in `BUNDLE_FORMAT.md` next to this crate.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use reinforce_core::{BatchOperation, ContentHash, OperationKind};
use serde_json::Value;

use crate::error::{ApiError, ApiResult};

pub const BUNDLE_FILE: &str = "bundle.jsonl";
pub const ASSETS_DIR: &str = "assets";

/// A content-addressed file discovered under `assets/`.
#[derive(Debug, Clone)]
pub struct AssetFile {
    pub hash: ContentHash,
    pub source: PathBuf,
}

/// Reads every non-empty line as one batch operation.
pub fn read_operations(path: &Path) -> ApiResult<Vec<BatchOperation>> {
    let file = bundle_file(path);
    let content = std::fs::read_to_string(&file).map_err(|error| {
        ApiError::bad_request(BUNDLE_FILE, format!("{}: {error}", file.display()))
    })?;
    let mut operations = Vec::new();
    for (index, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let operation = serde_json::from_str::<BatchOperation>(line).map_err(|error| {
            ApiError::bad_request(
                format!("{BUNDLE_FILE} line {}", index + 1),
                error.to_string(),
            )
        })?;
        operations.push(operation);
    }
    Ok(operations)
}

/// Locates `bundle.jsonl` for both accepted input shapes.
pub fn bundle_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join(BUNDLE_FILE)
    } else {
        path.to_path_buf()
    }
}

/// Assets live beside `bundle.jsonl` for directory inputs, or in `assets/`
/// next to a single file input. A missing directory means no binary payloads.
pub fn assets_dir(path: &Path) -> Option<PathBuf> {
    let root = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    let directory = root.join(ASSETS_DIR);
    directory.is_dir().then_some(directory)
}

/// Layout shared with `reinforce serve` uploads.
pub fn blob_path(root: &Path, hash: &str) -> PathBuf {
    let prefix = hash.get(..2).unwrap_or("xx");
    root.join(prefix).join(hash)
}

/// Collects regular files below `directory` in a deterministic order. Symlinks
/// are never followed, whether they point at files or directories, so a bundle
/// cannot publish bytes that live outside its own tree.
fn collect_asset_files(directory: &Path, files: &mut Vec<PathBuf>) -> ApiResult<()> {
    let mut entries = std::fs::read_dir(directory)
        .map_err(|error| ApiError::bad_request(ASSETS_DIR, error.to_string()))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| ApiError::bad_request(ASSETS_DIR, error.to_string()))
        })
        .collect::<ApiResult<Vec<_>>>()?;
    entries.sort();
    for path in entries {
        let file_type = std::fs::symlink_metadata(&path)
            .map_err(|error| ApiError::bad_request(ASSETS_DIR, error.to_string()))?
            .file_type();
        if file_type.is_dir() {
            collect_asset_files(&path, files)?;
        } else if file_type.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

/// Hashes every regular file below `assets/` and keeps the ones referenced by a
/// resource operation, once per digest. Unreferenced files are ignored so a
/// bundle can carry extra source material without publishing it.
pub fn referenced_assets(path: &Path, operations: &[BatchOperation]) -> ApiResult<Vec<AssetFile>> {
    let Some(directory) = assets_dir(path) else {
        return Ok(Vec::new());
    };
    let required: BTreeSet<String> = operations
        .iter()
        .filter(|operation| operation.kind() == OperationKind::Resource)
        .filter_map(|operation| operation.data().get("sha256").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    if required.is_empty() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_asset_files(&directory, &mut files)?;
    let mut seen = BTreeSet::new();
    let mut assets = Vec::new();
    for file in files {
        let bytes = std::fs::read(&file)
            .map_err(|error| ApiError::bad_request(ASSETS_DIR, error.to_string()))?;
        let hash = ContentHash::from_bytes(&bytes);
        if required.contains(hash.as_str()) && seen.insert(hash.as_str().to_owned()) {
            assets.push(AssetFile { hash, source: file });
        }
    }
    Ok(assets)
}

/// Counts the distinct image resources whose digest is neither one of the
/// bundle's assets nor a blob already stored, so imports can report missing
/// artwork without failing metadata-only bundles.
pub fn missing_image_assets(
    blobs: &Path,
    operations: &[BatchOperation],
    assets: &[AssetFile],
) -> usize {
    let available: BTreeSet<&str> = assets.iter().map(|asset| asset.hash.as_str()).collect();
    let mut missing = BTreeSet::new();
    for operation in operations
        .iter()
        .filter(|operation| operation.kind() == OperationKind::Resource)
    {
        let data = operation.data();
        if data.get("kind").and_then(Value::as_str) != Some("image") {
            continue;
        }
        let Some(sha256) = data.get("sha256").and_then(Value::as_str) else {
            continue;
        };
        if available.contains(sha256) || blob_path(blobs, sha256).is_file() {
            continue;
        }
        missing.insert(sha256);
    }
    missing.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_operation(sha256: &str) -> BatchOperation {
        BatchOperation::new(
            OperationKind::Resource,
            None,
            serde_json::json!({"kind": "image", "sha256": sha256}),
        )
    }

    fn document_operation(sha256: &str) -> BatchOperation {
        BatchOperation::new(
            OperationKind::Resource,
            None,
            serde_json::json!({"kind": "pdf", "sha256": sha256}),
        )
    }

    #[test]
    fn missing_assets_directory_yields_no_assets() {
        let path = Path::new("does-not-exist/bundle.jsonl");
        assert_eq!(assets_dir(path), None);
    }

    #[test]
    fn missing_image_assets_counts_each_digest_once() {
        let sha256 = "ab".repeat(32);
        let operations = vec![
            image_operation(&sha256),
            image_operation(&sha256),
            document_operation(&"cd".repeat(32)),
        ];
        let count = missing_image_assets(Path::new("empty-blob-store"), &operations, &[]);
        assert_eq!(count, 1);
    }
}
