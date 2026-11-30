//! Emptying the disposable sections of a root.
//!
//! Only the *contents* of `cache/` and `tmp/` are ever touched. Deletion walks
//! the tree itself instead of using `remove_dir_all` so that links are removed
//! as links and never followed, and every removal re-checks that its parent is
//! still inside the opened root.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::platform;
use crate::root::{self, GC_SECTIONS, Root};
use crate::workspace::display_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GcKind {
    File,
    Directory,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GcItem {
    /// Root-relative path with forward slashes.
    pub path: String,
    pub kind: GcKind,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct PlannedEntry {
    relative: PathBuf,
    pub item: GcItem,
}

/// Something deliberately kept, with the reason shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Retention {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct GcPlan {
    pub entries: Vec<PlannedEntry>,
    pub retained: Vec<Retention>,
}

impl GcPlan {
    pub fn items(&self) -> Vec<GcItem> {
        self.entries
            .iter()
            .map(|entry| entry.item.clone())
            .collect()
    }

    pub fn bytes(&self) -> u64 {
        self.entries.iter().map(|entry| entry.item.bytes).sum()
    }
}

/// True when at least one engine environment exists, which makes `cache/uv`
/// the only source for an offline rebuild after the root moves.
fn engines_need_the_uv_cache(root: &Root) -> Option<usize> {
    let engines = root.path.join("engines");
    let entries = fs::read_dir(&engines).ok()?;
    let count = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter(|entry| entry.path().join("environment.toml").is_file())
        .count();
    (count > 0).then_some(count)
}

/// Lists what would be deleted. Nothing is written. `cache/uv` is kept while any
/// engine environment exists, unless the caller explicitly asks for it.
pub fn plan(root: &Root, include_uv_cache: bool) -> Result<GcPlan> {
    let mut planned = GcPlan::default();
    for name in GC_SECTIONS {
        let section = root.path.join(name);
        let metadata = match fs::symlink_metadata(&section) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::io(section.display(), error)),
        };
        if platform::is_link_like(&metadata) {
            return Err(Error::Environment(format!(
                "{} is a symbolic link or junction; refusing to empty it. Replace it with a real directory and retry",
                section.display()
            )));
        }
        if !metadata.is_dir() {
            return Err(Error::Environment(format!(
                "{} is not a directory; the root layout is damaged",
                section.display()
            )));
        }
        let canonical = platform::canonicalize(&section)
            .map_err(|error| Error::io(section.display(), error))?;
        if !canonical.starts_with(&root.path) {
            return Err(Error::Environment(format!(
                "{} resolves outside the root {}; refusing to empty it",
                section.display(),
                root.path.display()
            )));
        }
        let mut entries = fs::read_dir(&section)
            .map_err(|error| Error::io(section.display(), error))?
            .map(|entry| entry.map_err(|error| Error::io(section.display(), error)))
            .collect::<Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        let environment_count = engines_need_the_uv_cache(root);
        for entry in entries {
            let path = entry.path();
            if name == "cache"
                && entry.file_name() == "uv"
                && !include_uv_cache
                && environment_count.is_some()
            {
                planned.retained.push(Retention {
                    path: display_path(&root.path, &path),
                    reason: format!(
                        "kept because {} engine environment(s) need it for an offline rebuild after the root moves; pass --include-uv-cache to delete it",
                        environment_count.unwrap_or(0)
                    ),
                });
                continue;
            }
            let usage = root::measure_entry(&path)?;
            planned.entries.push(PlannedEntry {
                relative: PathBuf::from(name).join(entry.file_name()),
                item: GcItem {
                    path: display_path(&root.path, &path),
                    kind: kind_of(&path)?,
                    bytes: usage.bytes,
                },
            });
        }
    }
    planned
        .entries
        .sort_by(|left, right| left.item.path.cmp(&right.item.path));
    Ok(planned)
}

fn kind_of(path: &Path) -> Result<GcKind> {
    let metadata = fs::symlink_metadata(path).map_err(|error| Error::io(path.display(), error))?;
    if platform::is_link_like(&metadata) {
        Ok(GcKind::Link)
    } else if metadata.is_dir() {
        Ok(GcKind::Directory)
    } else {
        Ok(GcKind::File)
    }
}

/// Deletes every planned entry. Already-missing entries are skipped, so
/// re-running a plan converges instead of failing.
pub fn apply(root: &Root, plan: &GcPlan) -> Result<Vec<GcItem>> {
    let mut removed = Vec::new();
    for entry in &plan.entries {
        let path = root.path.join(&entry.relative);
        if remove_entry(root, &path)? {
            removed.push(entry.item.clone());
        }
    }
    Ok(removed)
}

/// Removes one path inside the root, never following links and never leaving
/// the root. Used by `gc`, `env remove` and by installation retries.
pub fn remove_tree(root: &Root, path: &Path) -> Result<()> {
    remove_entry(root, path).map(|_| ())
}

fn remove_entry(root: &Root, path: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    guard_inside(root, path)?;
    if platform::is_link_like(&metadata) {
        // Only the link itself is removed; the target is never visited.
        platform::remove_link(path, &metadata).map_err(|error| Error::io(path.display(), error))?;
        return Ok(true);
    }
    if metadata.is_dir() {
        let mut entries = fs::read_dir(path)
            .map_err(|error| Error::io(path.display(), error))?
            .map(|entry| entry.map_err(|error| Error::io(path.display(), error)))
            .collect::<Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            remove_entry(root, &entry.path())?;
        }
    }
    guard_inside(root, path)?;
    let result = if metadata.is_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|error| Error::io(path.display(), error))?;
    Ok(true)
}

/// Confirms that the entry's parent still resolves inside the root before it is
/// removed. The entry itself is never canonicalized, because that would follow
/// the very link being deleted.
fn guard_inside(root: &Root, path: &Path) -> Result<()> {
    let parent = path.parent().ok_or_else(|| {
        Error::Environment(format!(
            "refusing to delete {}: it has no parent directory",
            path.display()
        ))
    })?;
    let canonical =
        platform::canonicalize(parent).map_err(|error| Error::io(parent.display(), error))?;
    if !canonical.starts_with(&root.path) {
        return Err(Error::Environment(format!(
            "refusing to delete {}: {} resolves outside the root {}",
            path.display(),
            parent.display(),
            root.path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_sums_bytes_without_following_links() {
        let directory = tempfile::tempdir().expect("temp dir");
        let cache = directory.path().join("cache");
        fs::create_dir_all(cache.join("nested")).expect("create cache");
        fs::write(cache.join("a.txt"), [b'x'; 10]).expect("write file");
        fs::write(cache.join("nested/b.txt"), [b'y'; 20]).expect("write file");

        let usage = root::measure_directory(&cache).expect("measure");
        assert_eq!(usage.files, 2);
        assert_eq!(usage.directories, 1);
        assert_eq!(usage.bytes, 30);
    }
}
