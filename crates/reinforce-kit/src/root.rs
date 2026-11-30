//! The isolated root directory: layout, manifest, opening rules and the
//! filesystem probes that decide what may be stored where.
//!
//! A root is one directory, usually on a large or external drive, that holds
//! everything the toolkit owns:
//!
//! ```text
//! reinforce-root.toml  engines/ runtimes/ models/ cache/ workspaces/ logs/ tmp/ home/
//! ```
//!
//! `reinforce-root.toml` carries a `root_id`, and the per-user settings file
//! remembers the same id. Opening a root verifies both, so a disconnected drive
//! or a different root mounted at the same path fails immediately and never
//! creates anything. Every command that writes inside a root goes through
//! [`Root::open`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fs4::available_space;
use reinforce_core::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::platform;

pub const ROOT_FILE: &str = "reinforce-root.toml";
pub const ROOT_FORMAT: u32 = 1;

/// Directories `root init` creates, in display order.
pub const SECTIONS: [&str; 8] = [
    "engines",
    "runtimes",
    "models",
    "cache",
    "workspaces",
    "logs",
    "tmp",
    "home",
];

/// The only directories `gc` may empty.
pub const GC_SECTIONS: [&str; 2] = ["cache", "tmp"];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RootFile {
    format: u32,
    root_id: String,
    created_at: String,
}

/// An opened root. The path is canonical, so containment checks compare like
/// with like.
#[derive(Debug, Clone)]
pub struct Root {
    pub path: PathBuf,
    pub root_id: Uuid,
    pub created_at: Timestamp,
}

pub struct InitOutcome {
    pub root: Root,
    pub replaced: bool,
}

impl Root {
    /// The single entry point for commands that need the active root.
    pub fn open() -> Result<Self> {
        let config = Config::load()?.ok_or_else(|| {
            Error::Environment(
                "no root directory is configured; run `reinforce-kit root init <path>` first"
                    .to_owned(),
            )
        })?;
        Self::open_at(&config.root, Some(config.root_id))
    }

    /// Opens the root at `path`. When `expected` is given, the manifest id must
    /// match it, which distinguishes "the drive is not connected" from "another
    /// root is mounted at this path".
    pub fn open_at(path: &Path, expected: Option<Uuid>) -> Result<Self> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Error::Environment(format!(
                    "root directory {} is not available: {error}. If it lives on an external drive, connect the drive; otherwise run `reinforce-kit root use <path>` to select another root",
                    path.display()
                )));
            }
            Err(error) => return Err(Error::io(path.display(), error)),
        };
        if !metadata.is_dir() {
            return Err(Error::Environment(format!(
                "{} exists but is not a directory; the configured root is unavailable",
                path.display()
            )));
        }
        let canonical =
            platform::canonicalize(path).map_err(|error| Error::io(path.display(), error))?;
        let manifest_path = canonical.join(ROOT_FILE);
        if !manifest_path.is_file() {
            return Err(Error::Environment(format!(
                "{} is not a reinforce-kit root: missing {ROOT_FILE}",
                canonical.display()
            )));
        }
        let text = fs::read_to_string(&manifest_path)
            .map_err(|error| Error::io(manifest_path.display(), error))?;
        let file: RootFile = toml::from_str(&text).map_err(|error| {
            Error::Environment(format!(
                "{} is not a valid root manifest: {error}",
                manifest_path.display()
            ))
        })?;
        if file.format != ROOT_FORMAT {
            return Err(Error::Environment(format!(
                "{}: unsupported root format {}; this build supports {ROOT_FORMAT}",
                manifest_path.display(),
                file.format
            )));
        }
        let root_id = config::parse_root_id(&file.root_id, &manifest_path)?;
        if let Some(expected) = expected {
            if expected != root_id {
                return Err(Error::Environment(format!(
                    "{} holds a different root: its root_id {root_id} does not match the configured {expected}. Connect the original root, or run `reinforce-kit root use <path>` to switch",
                    canonical.display()
                )));
            }
        }
        let created_at = file.created_at.parse::<Timestamp>().map_err(|_| {
            Error::Environment(format!(
                "{}: created_at `{}` is not an RFC3339 timestamp",
                manifest_path.display(),
                file.created_at
            ))
        })?;
        Ok(Self {
            path: canonical,
            root_id,
            created_at,
        })
    }

    /// Creates a new root at `path`. The target must be new or empty and must
    /// not already be a root, and only the last path component may be missing:
    /// the toolkit never creates parent directories, because an unmounted
    /// external drive must not silently turn into a new tree on the internal
    /// disk. Switching away from another active root needs `replace`, which is
    /// checked before anything is created; the old root's content is never
    /// touched.
    pub fn init(path: &Path, replace: bool) -> Result<InitOutcome> {
        let existing = Config::load()?;

        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|error| Error::io(".", error))?
                .join(path)
        };

        let (target, missing) = match fs::metadata(&absolute) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(Error::Environment(format!(
                        "{} exists and is not a directory; choose a new or empty directory",
                        absolute.display()
                    )));
                }
                if absolute.join(ROOT_FILE).is_file() {
                    return Err(Error::Environment(format!(
                        "{} is already a reinforce-kit root; run `reinforce-kit root use {}` to make it active",
                        absolute.display(),
                        absolute.display()
                    )));
                }
                let mut entries = fs::read_dir(&absolute)
                    .map_err(|error| Error::io(absolute.display(), error))?;
                if entries.next().is_some() {
                    return Err(Error::Environment(format!(
                        "{} is not empty; choose a new or empty directory",
                        absolute.display()
                    )));
                }
                let canonical = platform::canonicalize(&absolute)
                    .map_err(|error| Error::io(absolute.display(), error))?;
                (canonical, false)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let name = absolute.file_name().ok_or_else(|| {
                    Error::Environment(format!(
                        "{} does not name a new directory",
                        absolute.display()
                    ))
                })?;
                let parent = absolute.parent().ok_or_else(|| {
                    Error::Environment(format!(
                        "{} has no parent directory to create it in",
                        absolute.display()
                    ))
                })?;
                let parent_metadata = match fs::metadata(parent) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        return Err(Error::Environment(format!(
                            "cannot create {}: its parent directory {} does not exist. If the parent lives on an external drive, connect the drive first, then retry",
                            absolute.display(),
                            parent.display()
                        )));
                    }
                    Err(error) => return Err(Error::io(parent.display(), error)),
                };
                if !parent_metadata.is_dir() {
                    return Err(Error::Environment(format!(
                        "cannot create {}: {} is not a directory",
                        absolute.display(),
                        parent.display()
                    )));
                }
                let canonical_parent = platform::canonicalize(parent)
                    .map_err(|error| Error::io(parent.display(), error))?;
                (canonical_parent.join(name), true)
            }
            Err(error) => {
                // A non-directory component in the path also means the parent
                // cannot host the new directory; give the same explanation.
                if let Some(parent) = absolute.parent() {
                    if fs::metadata(parent).is_ok_and(|metadata| !metadata.is_dir()) {
                        return Err(Error::Environment(format!(
                            "cannot create {}: {} is not a directory",
                            absolute.display(),
                            parent.display()
                        )));
                    }
                }
                return Err(Error::io(absolute.display(), error));
            }
        };

        // The settings file stores UTF-8, so check that the path round-trips
        // before creating a single entry.
        config::store_root(&target)?;

        let replaced = match &existing {
            Some(config) if config.root != target => {
                if !replace {
                    return Err(Error::Environment(format!(
                        "another root is active at {}; pass --replace to switch the active root (the old root is left untouched)",
                        config.root.display()
                    )));
                }
                true
            }
            _ => false,
        };

        let created_target = if missing {
            fs::create_dir(&target).map_err(|error| Error::io(target.display(), error))?;
            true
        } else {
            false
        };

        let mut created_dirs: Vec<PathBuf> = Vec::new();
        let mut manifest_written = false;
        let created = (|| -> Result<()> {
            for name in SECTIONS {
                let directory = target.join(name);
                match fs::create_dir(&directory) {
                    Ok(()) => created_dirs.push(directory),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        if !directory.is_dir() {
                            return Err(Error::Environment(format!(
                                "{} exists and is not a directory; the root layout cannot be created",
                                directory.display()
                            )));
                        }
                    }
                    Err(error) => return Err(Error::io(directory.display(), error)),
                }
            }
            let manifest = RootFile {
                format: ROOT_FORMAT,
                root_id: Uuid::now_v7().to_string(),
                created_at: Timestamp::now().to_string(),
            };
            let text = toml::to_string_pretty(&manifest).map_err(|error| {
                Error::Environment(format!("cannot serialize root manifest: {error}"))
            })?;
            let manifest_path = target.join(ROOT_FILE);
            fs::write(&manifest_path, text)
                .map_err(|error| Error::io(manifest_path.display(), error))?;
            manifest_written = true;
            Ok(())
        })();
        if let Err(error) = created {
            rollback(&target, &created_dirs, manifest_written, created_target);
            return Err(error);
        }

        let root = match Root::open_at(&target, None) {
            Ok(root) => root,
            Err(error) => {
                rollback(&target, &created_dirs, manifest_written, created_target);
                return Err(error);
            }
        };
        let config = Config {
            root: root.path.clone(),
            root_id: root.root_id,
        };
        if let Err(error) = config.save() {
            rollback(&target, &created_dirs, manifest_written, created_target);
            return Err(error);
        }
        Ok(InitOutcome { root, replaced })
    }

    /// Path, id, per-section usage, free space and filesystem capabilities.
    pub fn status(&self) -> Result<RootStatus> {
        let mut sections = Vec::new();
        for name in SECTIONS {
            let path = self.path.join(name);
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    sections.push(SectionUsage::default_for(name));
                    continue;
                }
                Err(error) => return Err(Error::io(path.display(), error)),
            };
            if platform::is_link_like(&metadata) {
                sections.push(SectionUsage {
                    name,
                    linked: true,
                    ..SectionUsage::default_for(name)
                });
                continue;
            }
            if !metadata.is_dir() {
                return Err(Error::Environment(format!(
                    "{} is not a directory; the root layout is damaged",
                    path.display()
                )));
            }
            let usage = measure_directory(&path)?;
            sections.push(SectionUsage {
                name,
                linked: false,
                files: usage.files,
                directories: usage.directories,
                links: usage.links,
                bytes: usage.bytes,
            });
        }
        Ok(RootStatus {
            root: self.path.display().to_string(),
            root_id: self.root_id.to_string(),
            created_at: self.created_at.to_string(),
            available_bytes: available_space(&self.path).ok(),
            sections,
            filesystem: FilesystemReport::probe(&self.path),
        })
    }
}

/// Removes only what this `init` call created: the manifest it wrote and the
/// section directories that are still empty. It never uses a recursive delete,
/// so anything a concurrent writer put there is left alone.
fn rollback(target: &Path, created_dirs: &[PathBuf], manifest_written: bool, created_target: bool) {
    if manifest_written {
        let _ = fs::remove_file(target.join(ROOT_FILE));
    }
    for directory in created_dirs.iter().rev() {
        let _ = fs::remove_dir(directory);
    }
    if created_target {
        let _ = fs::remove_dir(target);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SectionUsage {
    pub name: &'static str,
    /// The section itself is a symbolic link or junction and was not followed.
    pub linked: bool,
    pub files: u64,
    pub directories: u64,
    pub links: u64,
    pub bytes: u64,
}

impl SectionUsage {
    fn default_for(name: &'static str) -> Self {
        Self {
            name,
            linked: false,
            files: 0,
            directories: 0,
            links: 0,
            bytes: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RootStatus {
    pub root: String,
    pub root_id: String,
    pub created_at: String,
    /// Free bytes for unprivileged users, or null when the filesystem cannot
    /// report it.
    pub available_bytes: Option<u64>,
    pub sections: Vec<SectionUsage>,
    pub filesystem: FilesystemReport,
}

/// Recursive totals that never follow links.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub files: u64,
    pub directories: u64,
    pub links: u64,
    pub bytes: u64,
}

/// Measures the contents of a directory.
pub fn measure_directory(directory: &Path) -> Result<Usage> {
    let mut usage = Usage::default();
    let entries = fs::read_dir(directory).map_err(|error| Error::io(directory.display(), error))?;
    for entry in entries {
        let entry = entry.map_err(|error| Error::io(directory.display(), error))?;
        add_entry(&entry.path(), &mut usage)?;
    }
    Ok(usage)
}

/// Measures one entry, which may be a regular file, a directory or a link.
pub fn measure_entry(path: &Path) -> Result<Usage> {
    let mut usage = Usage::default();
    add_entry(path, &mut usage)?;
    Ok(usage)
}

fn add_entry(path: &Path, usage: &mut Usage) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| Error::io(path.display(), error))?;
    if platform::is_link_like(&metadata) {
        usage.links += 1;
        return Ok(());
    }
    if metadata.is_dir() {
        usage.directories += 1;
        let entries = fs::read_dir(path).map_err(|error| Error::io(path.display(), error))?;
        for entry in entries {
            let entry = entry.map_err(|error| Error::io(path.display(), error))?;
            add_entry(&entry.path(), usage)?;
        }
        return Ok(());
    }
    if metadata.is_file() {
        usage.files += 1;
        usage.bytes += metadata.len();
    }
    Ok(())
}

/// Result of one filesystem feature probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Supported,
    Unsupported,
    /// The filesystem may support it, but this process is not allowed to.
    PermissionDenied,
    /// The platform has no such concept, e.g. executable bits on Windows.
    NotApplicable,
    Unknown,
}

impl Capability {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Unsupported => "not supported",
            Self::PermissionDenied => "not permitted for this user",
            Self::NotApplicable => "not applicable on this platform",
            Self::Unknown => "unknown",
        }
    }
}

/// What the root filesystem can do, measured with short-lived entries inside
/// the root and always cleaned up again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesystemReport {
    pub symlink: Capability,
    pub hardlink: Capability,
    pub exec_permission: Capability,
    pub case_sensitive: Option<bool>,
    /// False when engines or runtimes cannot run from this filesystem.
    pub engines_usable: bool,
    pub runtimes_usable: bool,
    #[serde(default)]
    pub note: Option<String>,
}

impl FilesystemReport {
    pub fn probe(root: &Path) -> Self {
        let mut report = Self {
            symlink: Capability::Unknown,
            hardlink: Capability::Unknown,
            exec_permission: if cfg!(windows) {
                Capability::NotApplicable
            } else {
                Capability::Unknown
            },
            case_sensitive: None,
            engines_usable: false,
            runtimes_usable: false,
            note: None,
        };
        let probe = match create_probe_dir(root) {
            Ok(probe) => probe,
            Err(error) => {
                report.note = Some(format!(
                    "cannot probe filesystem capabilities in {}: {error}",
                    root.display()
                ));
                return report;
            }
        };
        let target = probe.join("target");
        if let Err(error) = fs::write(&target, b"reinforce-kit filesystem probe\n") {
            report.note = Some(format!("cannot write inside {}: {error}", root.display()));
            let _ = fs::remove_dir_all(&probe);
            return report;
        }

        report.symlink = probe_symlink(&probe, &target);
        report.hardlink = probe_hardlink(&probe, &target);
        report.exec_permission = probe_executable(&target);
        report.case_sensitive = probe_case_sensitive(&probe);
        let _ = fs::remove_dir_all(&probe);

        let (usable, note) = placement(report.symlink, report.exec_permission);
        report.engines_usable = usable;
        report.runtimes_usable = usable;
        report.note = note;
        report
    }
}

/// Creates a uniquely named directory for the probes.
fn create_probe_dir(root: &Path) -> io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    for attempt in 0..16 {
        let name = format!(
            ".reinforce-kit-probe-{}-{nanos}-{attempt}",
            std::process::id()
        );
        let directory = root.join(name);
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "cannot allocate a unique probe directory",
    ))
}

fn probe_symlink(directory: &Path, target: &Path) -> Capability {
    let link = directory.join("symlink");
    match platform::symlink_file(target, &link) {
        Ok(()) => {
            let content = fs::read(&link);
            let _ = fs::remove_file(&link);
            match content {
                Ok(bytes) if bytes == b"reinforce-kit filesystem probe\n" => Capability::Supported,
                _ => Capability::Unsupported,
            }
        }
        Err(error) => classify(&error),
    }
}

fn probe_hardlink(directory: &Path, target: &Path) -> Capability {
    let hardlink = directory.join("hardlink");
    match fs::hard_link(target, &hardlink) {
        Ok(()) => {
            let content = fs::read(&hardlink);
            let _ = fs::remove_file(&hardlink);
            match content {
                Ok(bytes) if bytes == b"reinforce-kit filesystem probe\n" => Capability::Supported,
                _ => Capability::Unsupported,
            }
        }
        Err(error) => classify(&error),
    }
}

#[cfg(unix)]
fn probe_executable(path: &Path) -> Capability {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = match fs::metadata(path) {
        Ok(metadata) => metadata.permissions(),
        Err(error) => return classify(&error),
    };
    permissions.set_mode(0o755);
    if let Err(error) = fs::set_permissions(path, permissions) {
        return classify(&error);
    }
    match fs::metadata(path) {
        Ok(metadata) if metadata.permissions().mode() & 0o111 != 0 => Capability::Supported,
        Ok(_) => Capability::Unsupported,
        Err(error) => classify(&error),
    }
}

#[cfg(not(unix))]
fn probe_executable(_path: &Path) -> Capability {
    Capability::NotApplicable
}

fn probe_case_sensitive(directory: &Path) -> Option<bool> {
    let mixed = directory.join("case-probe-AbCdEf");
    let lower = directory.join("case-probe-abcdef");
    fs::write(&mixed, b"case").ok()?;
    let case_sensitive = fs::symlink_metadata(&lower).is_err();
    let _ = fs::remove_file(&mixed);
    Some(case_sensitive)
}

fn classify(error: &io::Error) -> Capability {
    match error.kind() {
        io::ErrorKind::PermissionDenied => return Capability::PermissionDenied,
        io::ErrorKind::Unsupported => return Capability::Unsupported,
        _ => {}
    }
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        return match code {
            1 | 13 => Capability::PermissionDenied,
            // EXDEV, EMLINK, ENOTSUP (Linux) and ENOTSUP/EOPNOTSUPP (macOS).
            18 | 31 | 45 | 95 | 102 => Capability::Unsupported,
            _ => Capability::Unknown,
        };
    }
    #[cfg(windows)]
    if let Some(code) = error.raw_os_error() {
        return match code {
            5 | 1314 => Capability::PermissionDenied,
            // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_NOT_A_REPARSE_POINT.
            1 | 50 | 4390 => Capability::Unsupported,
            _ => Capability::Unknown,
        };
    }
    Capability::Unknown
}

#[cfg(unix)]
fn placement(symlink: Capability, exec_permission: Capability) -> (bool, Option<String>) {
    let mut problems = Vec::new();
    if symlink != Capability::Supported {
        problems.push(format!("symbolic links are {}", symlink.describe()));
    }
    if exec_permission != Capability::Supported {
        problems.push(format!(
            "executable permission bits are {}",
            exec_permission.describe()
        ));
    }
    if problems.is_empty() {
        (true, None)
    } else {
        (
            false,
            Some(format!(
                "engines/ and runtimes/ cannot live on this filesystem: {}. models/, workspaces/ and cache/ still work.",
                problems.join("; ")
            )),
        )
    }
}

#[cfg(windows)]
fn placement(symlink: Capability, _exec_permission: Capability) -> (bool, Option<String>) {
    // uv on Windows installs without symbolic links, so a missing symlink
    // privilege is normal and never blocks engines. Only a filesystem we could
    // not probe at all is treated as unusable, and that is handled by the
    // caller.
    let note = match symlink {
        Capability::PermissionDenied => Some(
            "creating symbolic links needs Developer Mode or elevation on Windows; engines do not require symbolic links on Windows"
                .to_owned(),
        ),
        Capability::Unsupported => Some(
            "this filesystem does not support symbolic links; engines do not require them on Windows"
                .to_owned(),
        ),
        _ => None,
    };
    (true, note)
}

#[cfg(not(any(unix, windows)))]
fn placement(_symlink: Capability, _exec_permission: Capability) -> (bool, Option<String>) {
    (true, None)
}

#[cfg(all(test, unix))]
mod placement_tests {
    use super::*;

    #[test]
    fn unix_engines_need_symlinks_and_executable_bits() {
        assert_eq!(
            placement(Capability::Supported, Capability::Supported),
            (true, None)
        );
        for symlink in [
            Capability::Unsupported,
            Capability::PermissionDenied,
            Capability::Unknown,
        ] {
            let (usable, note) = placement(symlink, Capability::Supported);
            assert!(!usable, "{symlink:?} must block engines");
            let note = note.expect("a restriction is explained");
            assert!(note.contains("engines/ and runtimes/"), "{note}");
            assert!(note.contains("models/, workspaces/ and cache/"), "{note}");
        }
        for exec in [
            Capability::Unsupported,
            Capability::PermissionDenied,
            Capability::Unknown,
        ] {
            let (usable, note) = placement(Capability::Supported, exec);
            assert!(!usable, "{exec:?} must block engines");
            assert!(
                note.expect("a restriction is explained")
                    .contains("executable permission bits"),
                "the executable-bit reason is named"
            );
        }
    }
}

#[cfg(all(test, windows))]
mod placement_tests {
    use super::*;

    #[test]
    fn windows_engines_never_depend_on_symlinks() {
        for symlink in [
            Capability::Supported,
            Capability::Unsupported,
            Capability::PermissionDenied,
            Capability::Unknown,
        ] {
            let (usable, _) = placement(symlink, Capability::NotApplicable);
            assert!(usable, "{symlink:?} must not block engines on Windows");
        }
        let (usable, note) = placement(Capability::PermissionDenied, Capability::NotApplicable);
        assert!(usable);
        assert!(
            note.expect("the normal Windows state is explained")
                .contains("Developer Mode"),
            "a missing symlink privilege is reported separately"
        );
        let (usable, note) = placement(Capability::Unsupported, Capability::NotApplicable);
        assert!(usable);
        assert!(
            note.expect("the filesystem limitation is explained")
                .contains("does not support symbolic links")
        );
    }
}
