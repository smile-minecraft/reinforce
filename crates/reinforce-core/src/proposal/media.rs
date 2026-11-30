//! Agent-only media gate.
//!
//! A batch may only reference image material that actually exists in blob
//! storage. Validation of the typed graph already rejects unknown resource ids,
//! but a resource row can exist while its bytes were never uploaded (for
//! example when an agent invents a sha256). Humans and offline bundle imports
//! keep their previous behaviour: only the MCP validate/submit/revise paths
//! call this gate.

use std::path::{Path, PathBuf};

use crate::content::ContentBlock;
use crate::primitives::{ResourceId, ResourceKind, Result};
use crate::validation::{
    Snapshot, Staged, StoreView, ValidationError, ValidationRule, resource_for,
};

/// Location of one blob inside the content-addressed store.
pub fn blob_path(blobs_root: &Path, sha256: &str) -> PathBuf {
    let prefix = sha256.get(..2).unwrap_or("xx");
    blobs_root.join(prefix).join(sha256)
}

fn check_blocks<T>(
    snapshot: &Snapshot,
    view: &dyn StoreView,
    blobs_root: &Path,
    entry: &Staged<T>,
    blocks: &[ContentBlock],
    prefix: &str,
    errors: &mut Vec<ValidationError>,
) -> Result<()> {
    for (index, block) in blocks.iter().enumerate() {
        let (resource_id, field) = match block {
            ContentBlock::ImageOcclusion { resource_id, .. } => {
                (resource_id, format!("{prefix}[{index}].resource_id"))
            }
            ContentBlock::Image { resource_id, .. } => {
                (resource_id, format!("{prefix}[{index}].resource_id"))
            }
            ContentBlock::InteractivePins {
                resource_id,
                overlay_resource_id,
                ..
            } => {
                if let Some(overlay_id) = overlay_resource_id {
                    check_one(
                        snapshot,
                        view,
                        blobs_root,
                        entry,
                        overlay_id,
                        format!("{prefix}[{index}].overlay_resource_id"),
                        errors,
                    )?;
                }
                (resource_id, format!("{prefix}[{index}].resource_id"))
            }
            _ => continue,
        };
        check_one(
            snapshot,
            view,
            blobs_root,
            entry,
            resource_id,
            field,
            errors,
        )?;
    }
    Ok(())
}

fn check_one<T>(
    snapshot: &Snapshot,
    view: &dyn StoreView,
    blobs_root: &Path,
    entry: &Staged<T>,
    resource_id: &ResourceId,
    field_path: String,
    errors: &mut Vec<ValidationError>,
) -> Result<()> {
    // Unknown resources are reported by referential integrity instead, so this
    // gate never duplicates that error.
    let Some(resource) = resource_for(snapshot, view, resource_id)? else {
        return Ok(());
    };
    if blob_path(blobs_root, resource.sha256.as_str()).is_file() {
        return Ok(());
    }
    errors.push(entry.error(
        ValidationRule::MediaBlob,
        field_path,
        format!(
            "resource {resource_id} has no stored blob for sha256 {}; upload the file with resource_upload or resource_upload_begin first",
            resource.sha256
        ),
    ));
    Ok(())
}

/// Reports every image reference in the batch whose bytes are missing from
/// `blobs_root`, including image resources the batch itself introduces.
pub fn media_blob_errors(
    snapshot: &Snapshot,
    view: &dyn StoreView,
    blobs_root: &Path,
) -> Result<Vec<ValidationError>> {
    let mut errors = Vec::new();

    for entry in &snapshot.resources {
        if entry.value.kind != ResourceKind::Image {
            continue;
        }
        if blob_path(blobs_root, entry.value.sha256.as_str()).is_file() {
            continue;
        }
        errors.push(entry.error(
            ValidationRule::MediaBlob,
            "sha256",
            format!(
                "image resource {} has no stored blob for sha256 {}; upload the file before adding the resource",
                entry.value.id, entry.value.sha256
            ),
        ));
    }

    for entry in &snapshot.knowledge_cards {
        check_blocks(
            snapshot,
            view,
            blobs_root,
            entry,
            &entry.value.blocks,
            "blocks",
            &mut errors,
        )?;
    }
    for entry in &snapshot.question_cards {
        check_blocks(
            snapshot,
            view,
            blobs_root,
            entry,
            &entry.value.stem_blocks,
            "stem_blocks",
            &mut errors,
        )?;
        check_blocks(
            snapshot,
            view,
            blobs_root,
            entry,
            &entry.value.explanation_blocks,
            "explanation_blocks",
            &mut errors,
        )?;
    }
    for entry in &snapshot.question_groups {
        check_blocks(
            snapshot,
            view,
            blobs_root,
            entry,
            &entry.value.shared_stem_blocks,
            "shared_stem_blocks",
            &mut errors,
        )?;
    }

    Ok(errors)
}
