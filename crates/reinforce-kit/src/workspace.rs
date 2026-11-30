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
///
/// The same directory can reach a diagnostic in more than one spelling. On
/// Windows, `fs::canonicalize` adds a verbatim `\\?\` prefix that `dunce`
/// strips, callers mix `\` with `/`, and a drive letter keeps the case it was
/// given. Comparing raw encodings turns any of those into a prefix mismatch, so
/// an in-workspace file was reported as an absolute path built from path
/// components (`D:/\/work/sources/a.pdf`). Both sides are normalized by
/// [`display_parts`] first, and a path that really is outside the root still
/// prints as a clean absolute path.
pub fn display_path(root: &Path, path: &Path) -> String {
    let root = display_parts(root);
    let path = display_parts(path);
    if path.len() >= root.len() && path[..root.len()] == root[..] {
        return path[root.len()..].join("/");
    }
    path.join("/")
}

/// True when `canonical` lives under `root`, using the same normalization as
/// [`display_path`] so a containment check and its diagnostic never disagree.
pub(crate) fn is_inside(root: &Path, canonical: &Path) -> bool {
    let root = display_parts(root);
    let path = display_parts(canonical);
    path.len() >= root.len() && path[..root.len()] == root[..]
}

/// Splits a path into the parts diagnostics display and prefix checks compare.
///
/// A leading empty part marks an absolute or UNC root and keeps rendering
/// (`/a/b`, `//host/share`) and prefix comparison working on plain strings.
/// Verbatim prefixes (`\\?\`, `\\?\UNC\`), `\` separators, repeated
/// separators, `.` and `..` are folded away, and a drive letter is upper-cased
/// because Windows ignores its case.
///
/// The split works on the text form on purpose: a Windows spelling has to
/// normalize the same way when a test builds it on a host where `Path` does not
/// treat `\` or `\\?\` as syntax at all.
fn display_parts(path: &Path) -> Vec<String> {
    let mut text = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = text.strip_prefix("//?/UNC/") {
        text = format!("//{rest}");
    } else if let Some(rest) = text.strip_prefix("//?/") {
        text = rest.to_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut rest = text.as_str();
    if let Some(tail) = rest.strip_prefix("//") {
        parts.push(String::new());
        parts.push(String::new());
        rest = tail;
    } else if let Some(tail) = rest.strip_prefix('/') {
        parts.push(String::new());
        rest = tail;
    }
    // `..` may climb back to the root but never above it.
    let depth = parts.len();
    for segment in rest.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if parts.len() > depth {
                    parts.pop();
                }
            }
            segment => parts.push(segment.to_owned()),
        }
    }
    match parts.first_mut() {
        Some(drive) if is_drive(drive) => drive.make_ascii_uppercase(),
        _ => {}
    }
    parts
}

/// Matches a Windows drive root such as `D:`.
fn is_drive(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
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
    let canonical = crate::platform::canonicalize(&joined)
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
            let canonical = match crate::platform::canonicalize(&path) {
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
        let canonical = match crate::platform::canonicalize(&path) {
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

    #[test]
    fn display_path_is_relative_with_forward_slashes() {
        assert_eq!(
            display_path(
                Path::new("/work/ws"),
                Path::new("/work/ws/sources/paper.pdf")
            ),
            "sources/paper.pdf"
        );
        assert_eq!(
            display_path(Path::new("/work/ws"), Path::new("/work/ws")),
            ""
        );
    }

    #[test]
    fn display_path_ignores_a_windows_verbatim_prefix_on_either_side() {
        // `fs::canonicalize` returns the verbatim form while `dunce` strips it,
        // so the two spellings of one directory must compare equal.
        assert_eq!(
            display_path(
                Path::new(r"\\?\D:\work\ws"),
                Path::new(r"D:\work\ws\sources\paper.pdf")
            ),
            "sources/paper.pdf"
        );
        assert_eq!(
            display_path(
                Path::new(r"D:\work\ws"),
                Path::new(r"\\?\D:\work\ws\sources\paper.pdf")
            ),
            "sources/paper.pdf"
        );
        assert_eq!(
            display_path(
                Path::new(r"\\?\UNC\server\share\ws"),
                Path::new(r"\\server\share\ws\sources\paper.pdf")
            ),
            "sources/paper.pdf"
        );
    }

    #[test]
    fn display_path_ignores_drive_letter_case() {
        assert_eq!(
            display_path(
                Path::new(r"d:/work/ws"),
                Path::new(r"D:\work\ws\content\cards\a.toml")
            ),
            "content/cards/a.toml"
        );
        // The drive letter is the one part Windows spells inconsistently;
        // every other part still compares exactly, as a Unix host requires.
        assert_eq!(
            display_path(Path::new("/work/ws"), Path::new("/Work/ws/sources/a.pdf")),
            "/Work/ws/sources/a.pdf"
        );
    }

    #[test]
    fn display_path_tolerates_mixed_and_repeated_separators() {
        assert_eq!(
            display_path(
                Path::new(r"D:\work\ws"),
                Path::new("D:/work/ws/sources//paper.pdf")
            ),
            "sources/paper.pdf"
        );
        assert_eq!(
            display_path(
                Path::new("D:/work/ws"),
                Path::new(r"D:\work\ws\assets\img.png")
            ),
            "assets/img.png"
        );
    }

    #[test]
    fn display_path_falls_back_to_a_clean_absolute_path() {
        // A path outside the workspace still has to read as one path, never as
        // `D:/\/work/...` produced by joining path components blindly.
        assert_eq!(
            display_path(Path::new(r"D:\work\ws"), Path::new(r"D:\work\other\x.pdf")),
            "D:/work/other/x.pdf"
        );
        assert_eq!(
            display_path(Path::new("/work/ws"), Path::new("/work/other/x.pdf")),
            "/work/other/x.pdf"
        );
        assert_eq!(
            display_path(Path::new(r"D:\work\ws"), Path::new(r"\\?\D:\temp\x.pdf")),
            "D:/temp/x.pdf"
        );
        assert_eq!(
            display_path(Path::new("/work/ws"), Path::new("elsewhere/x.pdf")),
            "elsewhere/x.pdf"
        );
    }

    #[test]
    fn display_path_resolves_dot_components_before_comparing() {
        assert_eq!(
            display_path(
                Path::new(r"D:\work\ws"),
                Path::new(r"D:\work\ws\.\sources\..\sources\paper.pdf")
            ),
            "sources/paper.pdf"
        );
        assert_eq!(
            display_path(Path::new("/work/ws"), Path::new("/work/ws/../other/x.pdf")),
            "/work/other/x.pdf"
        );
    }

    #[test]
    fn containment_uses_the_same_normalization_as_display() {
        let root = Path::new(r"\\?\D:\work\ws");
        assert!(is_inside(root, Path::new(r"d:/work/ws/sources/a.pdf")));
        assert!(is_inside(root, Path::new(r"\\?\D:\work\ws")));
        assert!(!is_inside(root, Path::new(r"D:\work\ws-other\a.pdf")));
        assert!(!is_inside(root, Path::new(r"D:\work\a.pdf")));
        assert!(is_inside(Path::new("/work/ws"), Path::new("/work/ws/a")));
        assert!(!is_inside(Path::new("/work/ws"), Path::new("/work/wsx/a")));
    }
}
