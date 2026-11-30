//! Workspace root, entity kinds, path safety and filesystem scanning.

use std::fs;
use std::path::{Component, Path, PathBuf};

use reinforce_core::OperationKind;

use crate::report::Diagnostic;

pub const CONTENTS_DIR: &str = "content";
pub const ASSETS_DIR: &str = "assets";
pub const SOURCES_DIR: &str = "sources";
pub const PARSED_DIR: &str = "parsed";
pub const KIT_DIR: &str = ".kit";

/// The eight content kinds in their fixed bundle order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Resource,
    Anchor,
    KnowledgeCard,
    Note,
    ExamSet,
    QuestionGroup,
    QuestionCard,
    Edge,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Resource,
        Kind::Anchor,
        Kind::KnowledgeCard,
        Kind::Note,
        Kind::ExamSet,
        Kind::QuestionGroup,
        Kind::QuestionCard,
        Kind::Edge,
    ];

    /// Reference token used by `$<kind>/<key>` and by the stable-id input.
    pub fn token(self) -> &'static str {
        match self {
            Self::Resource => "resource",
            Self::Anchor => "anchor",
            Self::KnowledgeCard => "card",
            Self::Note => "note",
            Self::ExamSet => "exam_set",
            Self::QuestionGroup => "group",
            Self::QuestionCard => "question",
            Self::Edge => "edge",
        }
    }

    pub fn dir(self) -> &'static str {
        match self {
            Self::Resource => "resources",
            Self::Anchor => "anchors",
            Self::KnowledgeCard => "cards",
            Self::Note => "notes",
            Self::ExamSet => "exam_sets",
            Self::QuestionGroup => "groups",
            Self::QuestionCard => "questions",
            Self::Edge => "edges",
        }
    }

    pub fn operation(self) -> OperationKind {
        match self {
            Self::Resource => OperationKind::Resource,
            Self::Anchor => OperationKind::Anchor,
            Self::KnowledgeCard => OperationKind::KnowledgeCard,
            Self::Note => OperationKind::Note,
            Self::ExamSet => OperationKind::ExamSet,
            Self::QuestionGroup => OperationKind::QuestionGroup,
            Self::QuestionCard => OperationKind::QuestionCard,
            Self::Edge => OperationKind::Edge,
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.token() == token)
    }
}

/// Directories `init` creates; `.kit/` is disposable sync state.
pub fn workspace_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from(SOURCES_DIR),
        PathBuf::from(PARSED_DIR),
        PathBuf::from(ASSETS_DIR),
        PathBuf::from(KIT_DIR),
        PathBuf::from(CONTENTS_DIR),
    ];
    for kind in Kind::ALL {
        dirs.push(Path::new(CONTENTS_DIR).join(kind.dir()));
    }
    dirs
}

/// Entity keys double as file stems, so they must stay portable: Unicode
/// letters and digits plus `-`, `_` and `.`, and never a path separator,
/// `..`, a leading dot, a trailing dot or a reserved Windows device name.
pub fn validate_key(key: &str) -> std::result::Result<(), String> {
    if key.is_empty() {
        return Err("key is empty".to_owned());
    }
    if key == "." || key == ".." {
        return Err(format!("key `{key}` is a relative path"));
    }
    if key.starts_with('.') {
        return Err(format!("key `{key}` must not start with a dot"));
    }
    if key.ends_with('.') {
        return Err(format!("key `{key}` must not end with a dot"));
    }
    if key.contains('/') || key.contains('\\') {
        return Err(format!("key `{key}` must not contain a path separator"));
    }
    for character in key.chars() {
        if !(character.is_alphanumeric() || matches!(character, '-' | '_' | '.')) {
            return Err(format!(
                "key `{key}` contains `{character}`; use letters, digits, `-`, `_` or `.`"
            ));
        }
    }
    if is_windows_reserved(key) {
        return Err(format!(
            "key `{key}` is a reserved file name on Windows; choose another key"
        ));
    }
    Ok(())
}

/// Normalizes a key to NFC and validates it. File names and references both go
/// through this so NFD input (macOS gives decompositions such as `e` + U+0301)
/// is accepted and looked up under the same key as NFC input.
pub fn canonical_key(key: &str) -> std::result::Result<String, String> {
    let key = crate::id::normalize_key(key);
    validate_key(&key)?;
    Ok(key)
}

/// Windows reserves device names regardless of extension, so `con.txt` is as
/// unusable as `con`.
pub(crate) fn is_windows_reserved(key: &str) -> bool {
    let stem = key.split('.').next().unwrap_or(key).to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || matches!(
            stem.as_str(),
            "com1" | "com2" | "com3" | "com4" | "com5" | "com6" | "com7" | "com8" | "com9"
        )
        || matches!(
            stem.as_str(),
            "lpt1" | "lpt2" | "lpt3" | "lpt4" | "lpt5" | "lpt6" | "lpt7" | "lpt8" | "lpt9"
        )
}

/// Workspace-relative display path with forward slashes so diagnostics are
/// identical on every platform.
pub fn display_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn is_inside(root: &Path, canonical: &Path) -> bool {
    canonical.starts_with(root)
}

/// Resolves a manifest-declared relative file, following symlinks, and rejects
/// anything that escapes the workspace or is not a regular file.
pub fn resolve_workspace_file(root: &Path, relative: &str) -> std::result::Result<PathBuf, String> {
    if relative.trim().is_empty() {
        return Err("file path is empty".to_owned());
    }
    let path = Path::new(relative);
    // `is_absolute` is false for `/etc/passwd` on Windows; such a rooted path
    // must still be rejected as not relative to the workspace.
    if path.is_absolute() || path.has_root() {
        return Err(format!(
            "file `{relative}` must be relative to the workspace"
        ));
    }
    if relative.contains('\\') {
        return Err(format!(
            "file `{relative}` must use `/` as its path separator"
        ));
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(format!(
                "file `{relative}` must not contain `.` or `..` path components"
            ));
        }
    }
    let joined = root.join(path);
    let canonical = fs::canonicalize(&joined)
        .map_err(|error| format!("cannot read file `{relative}`: {error}"))?;
    if !is_inside(root, &canonical) {
        return Err(format!(
            "file `{relative}` resolves outside the workspace (symlinks must stay inside)"
        ));
    }
    let metadata = fs::metadata(&canonical)
        .map_err(|error| format!("cannot read file `{relative}`: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("file `{relative}` is not a regular file"));
    }
    Ok(canonical)
}

#[derive(Debug, Clone)]
pub struct EntityFile {
    pub kind: Kind,
    pub key: String,
    pub path: PathBuf,
    pub display: String,
}

/// Scans `content/<kind>/` for `*.toml` entity files.
///
/// Keys are unique per kind; a file whose name would collide (for example two
/// symlinked names that resolve to the same file) is reported with both paths.
pub fn scan_entities(root: &Path, errors: &mut Vec<Diagnostic>) -> Vec<EntityFile> {
    let mut files = Vec::new();
    for kind in Kind::ALL {
        let directory = root.join(CONTENTS_DIR).join(kind.dir());
        let Ok(metadata) = fs::metadata(&directory) else {
            // Missing directories are an empty kind; `init` creates them.
            continue;
        };
        if !metadata.is_dir() {
            errors.push(Diagnostic::error(
                Some(display_path(root, &directory)),
                "",
                "expected a directory of entity files",
            ));
            continue;
        }
        let mut names: Vec<(String, fs::DirEntry)> = Vec::new();
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                errors.push(Diagnostic::error(
                    Some(display_path(root, &directory)),
                    "",
                    format!("cannot read directory: {error}"),
                ));
                continue;
            }
        };
        for entry in entries {
            match entry {
                Ok(entry) => names.push((entry.file_name().to_string_lossy().into_owned(), entry)),
                Err(error) => errors.push(Diagnostic::error(
                    Some(display_path(root, &directory)),
                    "",
                    format!("cannot read directory entry: {error}"),
                )),
            }
        }
        names.sort_by(|left, right| left.0.cmp(&right.0));

        let mut seen: std::collections::BTreeMap<String, (String, String)> =
            std::collections::BTreeMap::new();
        for (name, entry) in names {
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let display = display_path(root, &path);
            let file_type = entry.file_type();
            let canonical = match fs::canonicalize(&path) {
                Ok(canonical) => canonical,
                Err(error) => {
                    errors.push(Diagnostic::error(
                        Some(display),
                        "",
                        format!("cannot access entity file: {error}"),
                    ));
                    continue;
                }
            };
            if !is_inside(root, &canonical) {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    "entity file resolves outside the workspace (symlinks must stay inside)",
                ));
                continue;
            }
            let metadata = match fs::metadata(&canonical) {
                Ok(metadata) => metadata,
                Err(error) => {
                    errors.push(Diagnostic::error(
                        Some(display),
                        "",
                        format!("cannot read entity file: {error}"),
                    ));
                    continue;
                }
            };
            if metadata.is_dir() {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    format!(
                        "entity files must live directly in {CONTENTS_DIR}/{}/; subdirectories are not supported",
                        kind.dir()
                    ),
                ));
                continue;
            }
            if !metadata.is_file() {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    "entity file is not a regular file",
                ));
                continue;
            }
            if file_type.map(|value| value.is_dir()).unwrap_or(false) {
                continue;
            }
            if path.extension().and_then(|value| value.to_str()) != Some("toml") {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    "entity files must use the `.toml` extension",
                ));
                continue;
            }
            let key = match path.file_stem().and_then(|value| value.to_str()) {
                Some(key) => key.to_owned(),
                None => {
                    errors.push(Diagnostic::error(
                        Some(display),
                        "",
                        "entity file name is not valid UTF-8",
                    ));
                    continue;
                }
            };
            let key = match canonical_key(&key) {
                Ok(key) => key,
                Err(message) => {
                    errors.push(Diagnostic::error(Some(display), "", message));
                    continue;
                }
            };
            let identity = crate::id::key_identity(&key);
            if let Some((previous_key, previous_display)) = seen.get(&identity) {
                errors.push(Diagnostic::error(
                    Some(display.clone()),
                    "",
                    format!(
                        "duplicate key `{key}`; it matches `{previous_key}` in {previous_display} after NFC normalization and case folding"
                    ),
                ));
                continue;
            }
            seen.insert(identity, (key.clone(), display.clone()));
            files.push(EntityFile {
                kind,
                key,
                path,
                display,
            });
        }
    }
    files
}

#[derive(Debug, Clone)]
pub struct AssetFile {
    pub path: PathBuf,
    pub display: String,
}

/// Recursively lists regular files under `assets/`, skipping hidden entries.
/// Symlinked files are followed only when they stay inside the workspace;
/// symlinked directories are rejected to keep the walk finite.
pub fn scan_assets(root: &Path, errors: &mut Vec<Diagnostic>) -> Vec<AssetFile> {
    let mut files = Vec::new();
    let directory = root.join(ASSETS_DIR);
    let Ok(metadata) = fs::metadata(&directory) else {
        return files;
    };
    if !metadata.is_dir() {
        errors.push(Diagnostic::error(
            Some(display_path(root, &directory)),
            "",
            "expected a directory of assets",
        ));
        return files;
    }
    walk_assets(root, &directory, &mut files, errors);
    files
}

fn walk_assets(
    root: &Path,
    directory: &Path,
    files: &mut Vec<AssetFile>,
    errors: &mut Vec<Diagnostic>,
) {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(Diagnostic::error(
                Some(display_path(root, directory)),
                "",
                format!("cannot read directory: {error}"),
            ));
            return;
        }
    };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(std::result::Result::ok).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let display = display_path(root, &path);
        let file_type = entry.file_type();
        let is_symlink = file_type
            .as_ref()
            .map(fs::FileType::is_symlink)
            .unwrap_or(false);
        if file_type
            .as_ref()
            .map(fs::FileType::is_dir)
            .unwrap_or(false)
        {
            walk_assets(root, &path, files, errors);
            continue;
        }
        let canonical = match fs::canonicalize(&path) {
            Ok(canonical) => canonical,
            Err(error) => {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    format!("cannot access asset: {error}"),
                ));
                continue;
            }
        };
        if !is_inside(root, &canonical) {
            errors.push(Diagnostic::error(
                Some(display),
                "",
                "asset resolves outside the workspace (symlinks must stay inside)",
            ));
            continue;
        }
        let metadata = match fs::metadata(&canonical) {
            Ok(metadata) => metadata,
            Err(error) => {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    format!("cannot read asset: {error}"),
                ));
                continue;
            }
        };
        if metadata.is_dir() {
            if is_symlink {
                errors.push(Diagnostic::error(
                    Some(display),
                    "",
                    "symlinked directories are not supported in assets/",
                ));
            } else {
                walk_assets(root, &path, files, errors);
            }
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        files.push(AssetFile {
            path: canonical,
            display,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_reserved_names_are_rejected_case_insensitively() {
        for key in [
            "con",
            "CON",
            "prn",
            "aux",
            "nul",
            "com1",
            "COM9",
            "lpt1",
            "LPT9",
            "con.txt",
            "NUL.backup",
        ] {
            assert!(validate_key(key).is_err(), "{key} must be rejected");
        }
        for key in ["console", "null", "com10", "lpt", "con-1"] {
            assert!(validate_key(key).is_ok(), "{key} must be accepted");
        }
    }

    #[test]
    fn keys_stay_portable() {
        assert!(validate_key("細胞膜").is_ok());
        assert!(validate_key("café").is_ok());
        assert!(validate_key("a..b").is_ok());
        assert!(validate_key("..a").is_err());
        assert!(validate_key("a/b").is_err());
        assert!(validate_key("a b").is_err());
    }

    #[test]
    fn canonical_key_accepts_nfd_and_returns_nfc() {
        let nfd = "cafe\u{301}-か\u{3099}";
        let nfc = "café-が";
        assert_eq!(canonical_key(nfd), Ok(nfc.to_owned()));
        assert_eq!(canonical_key(nfc), Ok(nfc.to_owned()));
        // The raw decomposed key is still rejected by the character check.
        assert!(validate_key(nfd).is_err());
    }
}
