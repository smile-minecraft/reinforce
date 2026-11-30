//! Pinned tool downloads: manifest, install, verify and list.
//!
//! The manifest is compiled in. A tool is one exact version per platform with
//! the URL, size and SHA-256 of its release archive, plus its licence and
//! source page. Nothing at runtime can add an entry or point one somewhere
//! else; a platform without an entry is refused instead of falling back.
//!
//! Installing downloads the archive into `tmp/`, verifies the hash, unpacks it
//! into another temporary directory, hashes every resulting file into
//! `install.toml`, and only then renames the directory to
//! `runtimes/<name>/<version>/`. A failure at any step leaves no executable
//! behind, and re-running converges because a verified installation is skipped
//! and a damaged one is replaced.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::archive::{self, ArchiveFormat};
use crate::error::{Error, Result};
use crate::fetch::{self, Download, HttpPolicy};
use crate::gc;
use crate::lock::RootLock;
use crate::root::Root;
use crate::runner;

pub const RECORD_FILE: &str = "install.toml";
pub const RECORD_FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PlatformSource {
    pub target: &'static str,
    pub archive: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Tool {
    pub name: &'static str,
    pub version: &'static str,
    pub summary: &'static str,
    pub homepage: &'static str,
    pub releases: &'static str,
    pub license: &'static str,
    pub license_url: &'static str,
    pub sources: &'static [PlatformSource],
}

const UV_SOURCES: [PlatformSource; 5] = [
    PlatformSource {
        target: "aarch64-apple-darwin",
        archive: "uv-aarch64-apple-darwin.tar.gz",
        url: "https://github.com/astral-sh/uv/releases/download/0.13.10/uv-aarch64-apple-darwin.tar.gz",
        sha256: "e419bf07533bdbf48795fc793601c834dd79db57a8c49ce8e25cfe3a8639958d",
        size: 14700626,
    },
    PlatformSource {
        target: "x86_64-apple-darwin",
        archive: "uv-x86_64-apple-darwin.tar.gz",
        url: "https://github.com/astral-sh/uv/releases/download/0.13.10/uv-x86_64-apple-darwin.tar.gz",
        sha256: "153e03197588204c04fc4c81cc4bafbfa4280222a385e4ee36a87aeec0ae63b4",
        size: 17489953,
    },
    PlatformSource {
        target: "x86_64-unknown-linux-gnu",
        archive: "uv-x86_64-unknown-linux-gnu.tar.gz",
        url: "https://github.com/astral-sh/uv/releases/download/0.13.10/uv-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "bf65ac1a0af10f92c522d91ac096c7c0a39657647b155577e7836c2cbbb4526c",
        size: 17113138,
    },
    PlatformSource {
        target: "aarch64-unknown-linux-gnu",
        archive: "uv-aarch64-unknown-linux-gnu.tar.gz",
        url: "https://github.com/astral-sh/uv/releases/download/0.13.10/uv-aarch64-unknown-linux-gnu.tar.gz",
        sha256: "14590f644805a6234ffe071154340669e38137f38e60aa9629690119704107d2",
        size: 16275135,
    },
    PlatformSource {
        target: "x86_64-pc-windows-msvc",
        archive: "uv-x86_64-pc-windows-msvc.zip",
        url: "https://github.com/astral-sh/uv/releases/download/0.13.10/uv-x86_64-pc-windows-msvc.zip",
        sha256: "297b3881fe1adfb922becc2c1613202abb41dc83ea5ff43d472aa087ca1f8683",
        size: 15641577,
    },
];

const TECTONIC_SOURCES: [PlatformSource; 5] = [
    PlatformSource {
        target: "aarch64-apple-darwin",
        archive: "tectonic-0.17.0-aarch64-apple-darwin.tar.gz",
        url: "https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%400.17.0/tectonic-0.17.0-aarch64-apple-darwin.tar.gz",
        sha256: "a3f1cac7c5678f01661a92212f58480ae3b0634115d880dbc59e2953ded45667",
        size: 21704674,
    },
    PlatformSource {
        target: "x86_64-apple-darwin",
        archive: "tectonic-0.17.0-x86_64-apple-darwin.tar.gz",
        url: "https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%400.17.0/tectonic-0.17.0-x86_64-apple-darwin.tar.gz",
        sha256: "7c90ef5b6ddb1eb1937e4337add5237b79338e4b9676459fa91187d24d6cdf80",
        size: 21790177,
    },
    PlatformSource {
        target: "x86_64-unknown-linux-gnu",
        archive: "tectonic-0.17.0-x86_64-unknown-linux-gnu.tar.gz",
        url: "https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%400.17.0/tectonic-0.17.0-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "1a715688baf591e650c8aeb160ae934e181685eecbb38b317de30b269ac5d606",
        size: 22749118,
    },
    // Tectonic publishes no glibc build for Arm Linux. Its Musl build is a
    // fully static executable, so it runs unchanged on the glibc systems this
    // target names; that trades a slightly larger download for a portable one.
    PlatformSource {
        target: "aarch64-unknown-linux-gnu",
        archive: "tectonic-0.17.0-aarch64-unknown-linux-musl.tar.gz",
        url: "https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%400.17.0/tectonic-0.17.0-aarch64-unknown-linux-musl.tar.gz",
        sha256: "b10954a95404f3ab2328d2fa59a5ebab8e657f893fab096f98be8db7c0c979b8",
        size: 9926834,
    },
    PlatformSource {
        target: "x86_64-pc-windows-msvc",
        archive: "tectonic-0.17.0-x86_64-pc-windows-msvc.zip",
        url: "https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%400.17.0/tectonic-0.17.0-x86_64-pc-windows-msvc.zip",
        sha256: "f61ce51f0b0ade1015b7de7ef368541c5424e9756ecbd0d7af97d6d48030845f",
        size: 21060223,
    },
];

/// The compiled-in manifest, in display order. `uv` stays first: the Python
/// environment record names its pinned version.
pub const TOOLS: [Tool; 2] = [
    Tool {
        name: "uv",
        version: "0.13.10",
        summary: "Python package and environment manager used to build engines",
        homepage: "https://github.com/astral-sh/uv",
        releases: "https://github.com/astral-sh/uv/releases/tag/0.13.10",
        license: "MIT OR Apache-2.0",
        license_url: "https://github.com/astral-sh/uv#license",
        sources: &UV_SOURCES,
    },
    Tool {
        name: "tectonic",
        version: "0.17.0",
        summary: "TeX engine that renders TikZ figures to PDF without a system TeX installation",
        homepage: "https://tectonic-typesetting.github.io/",
        releases: "https://github.com/tectonic-typesetting/tectonic/releases/tag/tectonic%400.17.0",
        license: "MIT",
        license_url: "https://github.com/tectonic-typesetting/tectonic/blob/master/LICENSE",
        sources: &TECTONIC_SOURCES,
    },
];

/// Binaries expected in an unpacked archive, per tool.
fn binaries(tool: &Tool) -> &'static [&'static str] {
    match tool.name {
        "uv" => &["uv", "uv.exe"],
        "tectonic" => &["tectonic", "tectonic.exe"],
        _ => &[],
    }
}

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

/// The pinned build for this machine, or an explicit refusal.
pub fn platform_source(tool: &Tool) -> Result<&'static PlatformSource> {
    let target = current_target().ok_or_else(|| {
        Error::Environment(format!(
            "no pinned build of {} exists for {} ({}); supported platforms: {}. Nothing was downloaded",
            tool.name,
            std::env::consts::OS,
            std::env::consts::ARCH,
            tool.sources
                .iter()
                .map(|source| source.target)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    tool.sources
        .iter()
        .find(|source| source.target == target)
        .ok_or_else(|| {
            Error::Environment(format!(
                "no pinned build of {} exists for {target} ({} {}); supported platforms: {}. Nothing was downloaded",
                tool.name,
                std::env::consts::OS,
                std::env::consts::ARCH,
                tool.sources
                    .iter()
                    .map(|source| source.target)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
}

/// The release target this executable would run on, in Rust target-triple
/// spelling.
pub fn current_target() -> Option<&'static str> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    match (os, arch) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        // The GNU builds run on every mainstream distribution; musl is only
        // needed for Alpine, which is refused rather than guessed.
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        ("windows", "x86_64") => Some("x86_64-pc-windows-msvc"),
        _ => None,
    }
}

/// Whether the download may proceed. The CLI turns `--yes` or an interactive
/// confirmation into `Granted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Granted,
    Refused,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallOutcome {
    pub tool: String,
    pub version: String,
    pub target: String,
    pub installed: bool,
    pub already_installed: bool,
    pub replaced_damaged: bool,
    pub source_url: String,
    pub license: String,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedFile {
    /// Relative to the installation directory, with forward slashes.
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRecord {
    pub format: u32,
    pub tool: String,
    pub version: String,
    pub target: String,
    pub source_url: String,
    pub archive_sha256: String,
    pub archive_bytes: u64,
    pub license: String,
    pub installed_at: String,
    pub files: Vec<RecordedFile>,
}

impl InstallRecord {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

/// Installs `tool` into the root. The caller has already obtained consent.
pub fn install(
    root: &Root,
    tool: &Tool,
    consent: Consent,
    policy: &HttpPolicy,
) -> Result<InstallOutcome> {
    let source = platform_source(tool)?;
    install_from(root, tool, source, consent, policy)
}

/// Installs with an explicit source. The CLI only ever passes the manifest
/// entry; this is exposed so tests can point a download at a loopback server.
#[doc(hidden)]
pub fn install_from(
    root: &Root,
    tool: &Tool,
    source: &PlatformSource,
    consent: Consent,
    policy: &HttpPolicy,
) -> Result<InstallOutcome> {
    if consent != Consent::Granted {
        return Err(Error::Usage(format!(
            "downloading {} {} was not confirmed; nothing was downloaded or installed",
            tool.name, tool.version
        )));
    }
    runner::prepare_directories(root)?;
    let _lock = RootLock::exclusive(root)?;
    let install_dir = root
        .path
        .join("runtimes")
        .join(tool.name)
        .join(tool.version);

    let mut replaced_damaged = false;
    if install_dir.exists() {
        match verify_dir(&install_dir, tool) {
            Ok(report) if report.problems.is_empty() => {
                return Ok(InstallOutcome {
                    tool: tool.name.to_owned(),
                    version: tool.version.to_owned(),
                    target: source.target.to_owned(),
                    installed: true,
                    already_installed: true,
                    replaced_damaged: false,
                    source_url: source.url.to_owned(),
                    license: tool.license.to_owned(),
                    files: report.files,
                    bytes: report.bytes,
                });
            }
            Ok(_) => {
                gc::remove_tree(root, &install_dir)?;
                replaced_damaged = true;
            }
            Err(_) => {
                gc::remove_tree(root, &install_dir)?;
                replaced_damaged = true;
            }
        }
    }

    let temporary = TemporaryDirectory::create(root, tool.name)?;
    let archive_path = temporary.path.join(source.archive);
    fetch::fetch(
        &Download {
            url: source.url.to_owned(),
            sha256: source.sha256.to_owned(),
            size: source.size,
        },
        &archive_path,
        policy,
    )?;
    let format = ArchiveFormat::for_file(source.archive).ok_or_else(|| {
        Error::Environment(format!(
            "the manifest names an unknown archive: {}",
            source.archive
        ))
    })?;
    let unpacked = temporary.path.join("unpacked");
    archive::extract(&archive_path, format, &unpacked)?;

    let binary = find_binary(&unpacked, binaries(tool))?;
    let installation = binary
        .parent()
        .ok_or_else(|| Error::Environment("the unpacked binary has no directory".to_owned()))?
        .to_path_buf();
    let files = record_files(&installation, tool)?;
    let record = InstallRecord {
        format: RECORD_FORMAT,
        tool: tool.name.to_owned(),
        version: tool.version.to_owned(),
        target: source.target.to_owned(),
        source_url: source.url.to_owned(),
        archive_sha256: source.sha256.to_owned(),
        archive_bytes: source.size,
        license: tool.license.to_owned(),
        installed_at: reinforce_core::Timestamp::now().to_string(),
        files: files.clone(),
    };
    let text = toml::to_string_pretty(&record).map_err(|error| {
        Error::Environment(format!("cannot serialize the install record: {error}"))
    })?;
    fs::write(installation.join(RECORD_FILE), text)
        .map_err(|error| Error::io(installation.join(RECORD_FILE).display(), error))?;

    let parent = install_dir
        .parent()
        .expect("an installation directory always has a parent");
    fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
    if install_dir.exists() {
        gc::remove_tree(root, &install_dir)?;
    }
    fs::rename(&installation, &install_dir).map_err(|error| {
        Error::Environment(format!(
            "cannot move the verified installation into {}: {error}",
            install_dir.display()
        ))
    })?;

    Ok(InstallOutcome {
        tool: tool.name.to_owned(),
        version: tool.version.to_owned(),
        target: source.target.to_owned(),
        installed: true,
        already_installed: false,
        replaced_damaged,
        source_url: source.url.to_owned(),
        license: tool.license.to_owned(),
        files: record.files.len(),
        bytes: record.bytes(),
    })
}

/// The directory the manifest pins for `tool`; no other version is ever used.
pub fn pinned_directory(root: &Root, tool: &Tool) -> PathBuf {
    root.path
        .join("runtimes")
        .join(tool.name)
        .join(tool.version)
}

/// Verifies an installed tool by re-hashing every recorded file.
pub fn verify(root: &Root, tool: &Tool) -> Result<VerifyReport> {
    verify_dir(&pinned_directory(root, tool), tool)
}

/// `verify`, plus the requirements an executable must meet: the record must
/// name this platform's pinned archive. A file set that hashes correctly but
/// came from another target (or another archive) is not the pinned tool.
pub fn verify_pinned(root: &Root, tool: &Tool) -> Result<VerifyReport> {
    let mut report = verify(root, tool)?;
    if !report.ok() {
        return Ok(report);
    }
    let Some(record) = read_installed_record(root, tool)? else {
        report
            .problems
            .push("the installation has no readable record".to_owned());
        return Ok(report);
    };
    let source = platform_source(tool)?;
    if record.target != source.target {
        report.problems.push(format!(
            "the installation was built for {} but this platform uses {}",
            record.target, source.target
        ));
    }
    if record.archive_sha256 != source.sha256 {
        report.problems.push(format!(
            "the installation records archive {} instead of the pinned {}",
            record.archive_sha256, source.sha256
        ));
    }
    if record.archive_bytes != source.size {
        report.problems.push(format!(
            "the installation records {} archive bytes instead of the pinned {}",
            record.archive_bytes, source.size
        ));
    }
    Ok(report)
}

fn verify_dir(directory: &Path, tool: &Tool) -> Result<VerifyReport> {
    let record_path = directory.join(RECORD_FILE);
    let text = match fs::read_to_string(&record_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(VerifyReport {
                tool: tool.name.to_owned(),
                version: tool.version.to_owned(),
                installed: directory.is_dir(),
                files: 0,
                bytes: 0,
                problems: vec![format!(
                    "{} has no {RECORD_FILE}; the installation is incomplete",
                    directory.display()
                )],
            });
        }
        Err(error) => return Err(Error::io(record_path.display(), error)),
    };
    let record: InstallRecord = toml::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a valid install record: {error}",
            record_path.display()
        ))
    })?;
    if record.format != RECORD_FORMAT {
        return Err(Error::Environment(format!(
            "{}: unsupported install record format {}",
            record_path.display(),
            record.format
        )));
    }
    let mut problems = Vec::new();
    if record.tool != tool.name || record.version != tool.version {
        problems.push(format!(
            "the record describes {} {} instead of {} {}",
            record.tool, record.version, tool.name, tool.version
        ));
    }
    for file in &record.files {
        let path = directory.join(&file.path);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => problems.push(format!(
                "{} is a symbolic link; installed files must be regular files",
                file.path
            )),
            Ok(metadata) if !metadata.is_file() => {
                problems.push(format!("{} is not a regular file", file.path));
            }
            Ok(metadata) => {
                if metadata.len() != file.size {
                    problems.push(format!(
                        "{} was modified: it is {} bytes, expected {}",
                        file.path,
                        metadata.len(),
                        file.size
                    ));
                    continue;
                }
                let actual = sha256_path(&path)?;
                if actual != file.sha256 {
                    problems.push(format!(
                        "{} was modified: expected SHA-256 {}, got {}",
                        file.path, file.sha256, actual
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                problems.push(format!("{} is missing", file.path));
            }
            Err(error) => return Err(Error::io(path.display(), error)),
        }
    }
    let recorded: std::collections::BTreeSet<&str> =
        record.files.iter().map(|file| file.path.as_str()).collect();
    for relative in walk_relative(directory)? {
        if relative == RECORD_FILE {
            continue;
        }
        if !recorded.contains(relative.as_str()) {
            problems.push(format!(
                "{} is not part of the recorded installation",
                relative
            ));
        }
    }
    Ok(VerifyReport {
        tool: tool.name.to_owned(),
        version: tool.version.to_owned(),
        installed: true,
        files: record.files.len(),
        bytes: record.bytes(),
        problems,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct VerifyReport {
    pub tool: String,
    pub version: String,
    pub installed: bool,
    pub files: usize,
    pub bytes: u64,
    pub problems: Vec<String>,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.installed && self.problems.is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolState {
    pub tool: String,
    pub version: String,
    pub installed: bool,
    pub verified: bool,
    pub target: Option<String>,
    pub source_url: Option<String>,
    pub license: String,
    pub problems: Vec<String>,
}

/// One entry per manifest tool, with every installed version of it.
pub fn list(root: &Root) -> Vec<ToolState> {
    let mut states = Vec::new();
    for tool in &TOOLS {
        let directory = root.path.join("runtimes").join(tool.name);
        let mut versions: Vec<String> = fs::read_dir(&directory)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.path().is_dir())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        versions.sort();
        if versions.is_empty() {
            states.push(ToolState {
                tool: tool.name.to_owned(),
                version: tool.version.to_owned(),
                installed: false,
                verified: false,
                target: platform_source(tool)
                    .ok()
                    .map(|source| source.target.to_owned()),
                source_url: None,
                license: tool.license.to_owned(),
                problems: Vec::new(),
            });
            continue;
        }
        for version in versions {
            let installed = root.path.join("runtimes").join(tool.name).join(&version);
            let report = verify_version_dir(&installed, tool, &version);
            let record = read_record(&installed);
            states.push(ToolState {
                tool: tool.name.to_owned(),
                version,
                installed: true,
                verified: report,
                target: record.as_ref().map(|record| record.target.clone()),
                source_url: record.map(|record| record.source_url),
                license: tool.license.to_owned(),
                problems: Vec::new(),
            });
        }
    }
    states
}

fn verify_version_dir(directory: &Path, tool: &Tool, version: &str) -> bool {
    if version != tool.version {
        return false;
    }
    verify_dir(directory, tool)
        .map(|report| report.ok())
        .unwrap_or(false)
}

fn read_record(directory: &Path) -> Option<InstallRecord> {
    let text = fs::read_to_string(directory.join(RECORD_FILE)).ok()?;
    toml::from_str(&text).ok()
}

fn record_files(directory: &Path, tool: &Tool) -> Result<Vec<RecordedFile>> {
    let mut files = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    for relative in walk_relative(directory)? {
        if relative == RECORD_FILE {
            continue;
        }
        let path = directory.join(&relative);
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| Error::io(path.display(), error))?;
        if metadata.file_type().is_symlink() {
            return Err(Error::Environment(format!(
                "{}: the unpacked {} archive contains a symbolic link; refusing to install it",
                path.display(),
                tool.name
            )));
        }
        if !metadata.is_file() {
            return Err(Error::Environment(format!(
                "{}: the unpacked archive contains something other than regular files",
                path.display()
            )));
        }
        let mut hasher = Sha256::new();
        let mut file = fs::File::open(&path).map_err(|error| Error::io(path.display(), error))?;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| Error::io(path.display(), error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest = hasher.finalize();
        let mut sha256 = String::with_capacity(digest.len() * 2);
        for byte in digest {
            sha256.push_str(&format!("{byte:02x}"));
        }
        files.push(RecordedFile {
            path: relative,
            sha256,
            size: metadata.len(),
        });
    }
    if files.is_empty() {
        return Err(Error::Environment(format!(
            "{}: the archive contained no files",
            directory.display()
        )));
    }
    Ok(files)
}

fn sha256_path(path: &Path) -> Result<String> {
    let bytes = fs::read(path).map_err(|error| Error::io(path.display(), error))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    Ok(text)
}

/// Every regular file and directory below `directory`, as forward-slash
/// relative paths. Links are returned as their own path and never followed.
fn walk_relative(directory: &Path) -> Result<Vec<String>> {
    fn walk(base: &Path, current: &Path, out: &mut Vec<String>, depth: usize) -> Result<()> {
        if depth > 32 {
            return Err(Error::Environment(format!(
                "{} is nested deeper than the installer allows",
                current.display()
            )));
        }
        let mut entries: Vec<fs::DirEntry> = fs::read_dir(current)
            .map_err(|error| Error::io(current.display(), error))?
            .map(|entry| entry.map_err(|error| Error::io(current.display(), error)))
            .collect::<Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .expect("an entry below the base")
                .to_string_lossy()
                .replace('\\', "/");
            let metadata =
                fs::symlink_metadata(&path).map_err(|error| Error::io(path.display(), error))?;
            out.push(relative);
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                walk(base, &path, out, depth + 1)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(directory, directory, &mut out, 0)?;
    Ok(out)
}

fn find_binary(directory: &Path, names: &[&str]) -> Result<PathBuf> {
    let mut found = Vec::new();
    for relative in walk_relative(directory)? {
        let path = directory.join(&relative);
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if names.contains(&name) && path.is_file() {
            found.push(path);
        }
    }
    match found.len() {
        1 => Ok(found.pop().expect("one binary")),
        0 => Err(Error::Environment(format!(
            "the archive does not contain any of the expected binaries ({})",
            names.join(", ")
        ))),
        _ => Err(Error::Environment(format!(
            "the archive contains more than one expected binary: {}",
            found
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// A temporary directory inside the root that is removed on every exit path.
struct TemporaryDirectory {
    path: PathBuf,
}

impl TemporaryDirectory {
    fn create(root: &Root, label: &str) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let path = root
            .path
            .join("tmp")
            .join(format!("install-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).map_err(|error| Error::io(path.display(), error))?;
        Ok(Self { path })
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// The installation record of one installed version, if readable.
pub fn read_installed_record(root: &Root, tool: &Tool) -> Result<Option<InstallRecord>> {
    let directory = root
        .path
        .join("runtimes")
        .join(tool.name)
        .join(tool.version);
    Ok(read_record(&directory))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_entry_is_pinned_and_unique() {
        for tool in &TOOLS {
            let mut targets = std::collections::BTreeSet::new();
            for source in tool.sources {
                assert!(
                    source.url.starts_with("https://github.com/"),
                    "{}",
                    source.url
                );
                assert_eq!(source.sha256.len(), 64, "{}", source.url);
                assert!(source.sha256.chars().all(|c| c.is_ascii_hexdigit()));
                assert!(source.size > 0);
                assert!(targets.insert(source.target), "duplicate {}", source.target);
            }
            assert!(targets.contains("aarch64-apple-darwin"));
            assert!(targets.contains("x86_64-apple-darwin"));
            assert!(targets.contains("x86_64-unknown-linux-gnu"));
            assert!(targets.contains("aarch64-unknown-linux-gnu"));
            assert!(targets.contains("x86_64-pc-windows-msvc"));
        }
    }
}
