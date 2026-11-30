//! Python engine environments built by the controlled `uv`.
//!
//! An environment lives in `engines/<name>/` and is created exclusively through
//! the pinned `uv` from `runtimes/`, never through the user's python or pip.
//! The lock file must carry hashes and is synced with `--require-hashes`; a
//! copy of the lock and the resolved python and uv versions are stored next to
//! the environment so a later rebuild (after moving the root) uses exactly the
//! same inputs.
//!
//! Builds happen in a staging directory inside `engines/`, so a failure never
//! leaves a half-installed environment behind.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::gc;
use crate::lock::RootLock;
use crate::root::Root;
use crate::runner::{self, RunSpec};
use crate::sandbox::Sandbox;
use crate::tool::{self, Consent};
use crate::workspace;

pub const MANIFEST_FILE: &str = "environment.toml";
pub const LOCK_COPY: &str = "requirements.lock";
pub const MANIFEST_FORMAT: u32 = 1;

/// A whole environment install may download many wheels.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(60 * 30);
/// A rebuild only reads the local cache.
const REBUILD_TIMEOUT: Duration = Duration::from_secs(60 * 10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentManifest {
    pub format: u32,
    pub name: String,
    pub python: String,
    pub uv_version: String,
    pub lock_sha256: String,
    pub packages: usize,
    /// Every distribution name and version that the install produced from the
    /// lock. Verification compares this snapshot with the environment and with
    /// the lock.
    #[serde(default)]
    pub installed: Vec<InstalledPackage>,
    pub created_at: String,
}

/// One installed distribution as `site-packages/*.dist-info/METADATA` reports it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPackage {
    /// Normalised per PEP 503: lowercase, runs of `-`, `_` and `.` become `-`.
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallOutcome {
    pub name: String,
    pub python: String,
    pub uv_version: String,
    pub packages: usize,
    pub lock_sha256: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvironmentState {
    pub name: String,
    pub installed: bool,
    pub python: String,
    pub uv_version: String,
    pub packages: usize,
    pub lock_sha256: String,
    pub python_present: bool,
    pub created_at: String,
    pub problem: Option<String>,
}

/// Installs `name` from a hashed lock file.
pub fn install(
    root: &Root,
    name: &str,
    lock_path: &Path,
    python: &str,
    consent: Consent,
) -> Result<InstallOutcome> {
    let lock = fs::read(lock_path).map_err(|error| Error::io(lock_path.display(), error))?;
    install_bytes_with_name(
        root,
        name,
        &lock,
        python,
        consent,
        &lock_path.display().to_string(),
    )
}

/// Installs `name` from an embedded hashed lock. Used by engines, whose locks
/// are compiled into the crate so the bytes cannot be swapped at install time.
pub fn install_bytes(
    root: &Root,
    name: &str,
    lock: &[u8],
    python: &str,
    consent: Consent,
) -> Result<InstallOutcome> {
    install_bytes_with_name(root, name, lock, python, consent, "the embedded lock")
}

fn install_bytes_with_name(
    root: &Root,
    name: &str,
    lock: &[u8],
    python: &str,
    consent: Consent,
    lock_name: &str,
) -> Result<InstallOutcome> {
    let name = workspace::canonical_key(name)
        .map_err(|reason| Error::Usage(format!("environment name: {reason}")))?;
    if consent != Consent::Granted {
        return Err(Error::Usage(format!(
            "building the environment `{name}` was not confirmed; nothing was installed"
        )));
    }
    let python = validate_python(python)?;
    let lock_path = Path::new(lock_name);
    let packages = check_lock(lock, lock_path)?;
    let lock_sha256 = hex_sha256(lock);

    runner::prepare_directories(root)?;
    let guard = RootLock::exclusive(root)?;
    let uv = installed_uv(root)?;
    let build = build(
        root,
        BuildRequest {
            name: &name,
            python: &python,
            lock,
            packages,
            lock_sha256: lock_sha256.clone(),
            uv,
            offline: false,
        },
        &guard,
    )?;
    Ok(InstallOutcome {
        name,
        python,
        uv_version: tool::TOOLS[0].version.to_owned(),
        packages,
        lock_sha256,
        path: build.display().to_string(),
    })
}

/// Number of hashed requirements in a lock, for install summaries.
pub fn count_lock(lock: &[u8]) -> Result<usize> {
    check_lock(lock, Path::new("the embedded lock"))
}

/// The interpreter of an environment, relative to its directory.
pub fn interpreter_path() -> PathBuf {
    python_path()
}

/// Every environment below `engines/`.
pub fn list(root: &Root) -> Vec<EnvironmentState> {
    let engines = root.path.join("engines");
    let mut names: Vec<String> = fs::read_dir(&engines)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let directory = engines.join(&name);
            match read_manifest(&directory) {
                Ok(manifest) => {
                    let python_present = directory.join(python_path()).is_file();
                    EnvironmentState {
                        name,
                        installed: true,
                        python: manifest.python,
                        uv_version: manifest.uv_version,
                        packages: manifest.packages,
                        lock_sha256: manifest.lock_sha256,
                        python_present,
                        created_at: manifest.created_at,
                        problem: None,
                    }
                }
                Err(error) => EnvironmentState {
                    name,
                    installed: true,
                    python: String::new(),
                    uv_version: String::new(),
                    packages: 0,
                    lock_sha256: String::new(),
                    python_present: false,
                    created_at: String::new(),
                    problem: Some(error.to_string()),
                },
            }
        })
        .collect()
}

fn python_path() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("Scripts").join("python.exe")
    } else {
        PathBuf::from("bin").join("python")
    }
}

/// Removes one environment. Only `engines/<name>` is touched, with the same
/// link-safe deletion `gc` uses.
pub fn remove(root: &Root, name: &str) -> Result<PathBuf> {
    let name = workspace::canonical_key(name)
        .map_err(|reason| Error::Usage(format!("environment name: {reason}")))?;
    let _lock = RootLock::exclusive(root)?;
    let directory = root.path.join("engines").join(&name);
    if !directory.exists() {
        return Err(Error::Environment(format!(
            "no environment named `{name}` exists in {}",
            root.path.join("engines").display()
        )));
    }
    gc::remove_tree(root, &directory)?;
    Ok(directory)
}

/// Rebuilds every environment from its recorded lock, offline. Used by
/// `root relocate` after the root moved, because venv entry points embed
/// absolute paths.
pub fn rebuild_all(root: &Root, lock: &RootLock) -> Vec<RebuildResult> {
    let engines = root.path.join("engines");
    let mut names: Vec<String> = fs::read_dir(&engines)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                .filter(|entry| entry.path().join(MANIFEST_FILE).is_file())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .map(|name| match rebuild(root, &name, lock) {
            Ok(()) => RebuildResult {
                name,
                rebuilt: true,
                problem: None,
            },
            Err(error) => RebuildResult {
                name,
                rebuilt: false,
                problem: Some(error.to_string()),
            },
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct RebuildResult {
    pub name: String,
    pub rebuilt: bool,
    pub problem: Option<String>,
}

fn rebuild(root: &Root, name: &str, root_lock: &RootLock) -> Result<()> {
    let directory = root.path.join("engines").join(name);
    let manifest = read_manifest(&directory)?;
    let lock = fs::read(directory.join(LOCK_COPY))
        .map_err(|error| Error::io(directory.join(LOCK_COPY).display(), error))?;
    let lock_sha256 = hex_sha256(&lock);
    if lock_sha256 != manifest.lock_sha256 {
        return Err(Error::Environment(format!(
            "{}: the lock copy no longer matches the recorded SHA-256; the environment must be rebuilt by hand",
            directory.join(LOCK_COPY).display()
        )));
    }
    let uv = installed_uv(root)?;
    build(
        root,
        BuildRequest {
            name,
            python: &manifest.python,
            lock: &lock,
            packages: manifest.packages,
            lock_sha256: manifest.lock_sha256.clone(),
            uv,
            offline: true,
        },
        root_lock,
    )?;
    Ok(())
}

/// One build request: everything a staged environment needs.
struct BuildRequest<'a> {
    name: &'a str,
    python: &'a str,
    lock: &'a [u8],
    packages: usize,
    lock_sha256: String,
    uv: PathBuf,
    offline: bool,
}

fn build(root: &Root, request: BuildRequest<'_>, root_lock: &RootLock) -> Result<PathBuf> {
    let BuildRequest {
        name,
        python,
        lock,
        packages,
        lock_sha256,
        uv,
        offline,
    } = request;
    let engines = root.path.join("engines");
    fs::create_dir_all(&engines).map_err(|error| Error::io(engines.display(), error))?;
    let staging = unique_staging(&engines, name)?;
    let _guard = StagingGuard {
        path: staging.clone(),
    };
    // The lock copy is written after `uv venv`, which refuses a non-empty
    // target directory.
    let lock_path = staging.join(LOCK_COPY);

    // Installing downloads wheels from PyPI, so it is the one command that
    // runs without the offline sandbox; the environment is still cleared and
    // redirected. A rebuild stays offline and uses the sandbox when one works.
    let sandbox = if offline {
        Sandbox::detect(root)
    } else {
        Sandbox::redirected("installing an environment needs network access to download packages")
    };

    // The uv cache is the only source for an offline rebuild, so installs and
    // rebuilds share the root's cache. A sandboxed rebuild may write only its
    // staging directory and that cache.
    let cache = root.path.join("cache").join("uv");
    let mut venv_spec = RunSpec::new(
        uv.clone(),
        vec![
            "venv".to_owned(),
            // The environment is built in a staging directory and renamed into
            // place, and `uv` writes console scripts with an absolute shebang
            // by default. Relocatable scripts keep working after the rename.
            "--relocatable".to_owned(),
            "--python".to_owned(),
            python.to_owned(),
            staging.display().to_string(),
        ],
        format!("env-{name}-venv"),
        if offline {
            REBUILD_TIMEOUT
        } else {
            INSTALL_TIMEOUT
        },
        offline,
    );
    venv_spec.uv_cache = Some(cache.clone());
    if offline {
        venv_spec.write_paths = vec![staging.clone(), cache.clone()];
    }
    let venv = runner::run_with(root, &sandbox, &venv_spec, root_lock)?;
    require_success(&venv, "uv venv")?;

    fs::write(&lock_path, lock).map_err(|error| Error::io(lock_path.display(), error))?;
    let interpreter = staging.join(python_path());
    if !interpreter.is_file() {
        return Err(Error::Environment(format!(
            "uv did not create {}; the python {python} runtime is not available in {}",
            interpreter.display(),
            root.path.join("runtimes").join("python").display()
        )));
    }
    let mut sync_spec = RunSpec::new(
        uv,
        vec![
            "pip".to_owned(),
            "sync".to_owned(),
            "--require-hashes".to_owned(),
            "--no-build".to_owned(),
            "--python".to_owned(),
            interpreter.display().to_string(),
            lock_path.display().to_string(),
        ],
        format!("env-{name}-sync"),
        if offline {
            REBUILD_TIMEOUT
        } else {
            INSTALL_TIMEOUT
        },
        offline,
    );
    sync_spec.uv_cache = Some(cache);
    if offline {
        sync_spec.write_paths = vec![staging.clone(), sync_spec.uv_cache.clone().expect("cache")];
    }
    let sync = runner::run_with(root, &sandbox, &sync_spec, root_lock)?;
    require_success(&sync, "uv pip sync")?;

    let installed = scan_distributions(&site_packages(&staging)?)?;
    let manifest = EnvironmentManifest {
        format: MANIFEST_FORMAT,
        name: name.to_owned(),
        python: python.to_owned(),
        uv_version: tool::TOOLS[0].version.to_owned(),
        lock_sha256,
        packages,
        installed,
        created_at: reinforce_core::Timestamp::now().to_string(),
    };
    let text = toml::to_string_pretty(&manifest).map_err(|error| {
        Error::Environment(format!(
            "cannot serialize the environment manifest: {error}"
        ))
    })?;
    let manifest_path = staging.join(MANIFEST_FILE);
    fs::write(&manifest_path, text).map_err(|error| Error::io(manifest_path.display(), error))?;

    let destination = engines.join(name);
    if destination.exists() {
        gc::remove_tree(root, &destination)?;
    }
    fs::rename(&staging, &destination).map_err(|error| {
        Error::Environment(format!(
            "cannot move the finished environment into {}: {error}",
            destination.display()
        ))
    })?;
    std::mem::forget(_guard);
    Ok(destination)
}

fn require_success(outcome: &runner::RunOutcome, what: &str) -> Result<()> {
    if outcome.success {
        return Ok(());
    }
    let detail = outcome
        .stderr_tail
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no diagnostic")
        .trim()
        .to_owned();
    Err(Error::Environment(format!(
        "{what} failed with exit code {}: {detail}",
        outcome
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "none (terminated)".to_owned())
    )))
}

/// The pinned uv, after its file hashes and its record were confirmed. Called
/// while the root lock is held, before anything is executed.
fn installed_uv(root: &Root) -> Result<PathBuf> {
    let uv_tool = tool::find("uv").expect("uv is in the manifest");
    let report = tool::verify_pinned(root, uv_tool)?;
    if !report.ok() {
        return Err(Error::Environment(format!(
            "uv {} failed verification and was not executed: {}",
            uv_tool.version,
            report.problems.join("; ")
        )));
    }
    runner::pinned_binary(root, uv_tool)
}

fn read_manifest(directory: &Path) -> Result<EnvironmentManifest> {
    let path = directory.join(MANIFEST_FILE);
    let text = fs::read_to_string(&path).map_err(|error| Error::io(path.display(), error))?;
    let manifest: EnvironmentManifest = toml::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a valid manifest: {error}",
            path.display()
        ))
    })?;
    if manifest.format != MANIFEST_FORMAT {
        return Err(Error::Environment(format!(
            "{}: unsupported environment format {}",
            path.display(),
            manifest.format
        )));
    }
    Ok(manifest)
}

fn unique_staging(engines: &Path, name: &str) -> Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let path = engines.join(format!(".staging-{name}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&path).map_err(|error| Error::io(path.display(), error))?;
    Ok(path)
}

struct StagingGuard {
    path: PathBuf,
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn validate_python(value: &str) -> Result<String> {
    let parts: Vec<&str> = value.split('.').collect();
    let valid = parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    if !valid {
        return Err(Error::Usage(format!(
            "`--python {value}` is not a full version; give X.Y.Z so the rebuild is reproducible"
        )));
    }
    Ok(value.to_owned())
}

/// True when every requirement line carries a SHA-256 hash. Continuation lines
/// belong to the requirement above them.
fn check_lock(lock: &[u8], path: &Path) -> Result<usize> {
    let text = std::str::from_utf8(lock).map_err(|_| {
        Error::Usage(format!(
            "{} is not UTF-8; a hashed requirements file is text",
            path.display()
        ))
    })?;
    let mut requirements = 0usize;
    let mut logical = String::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        let continued = line.ends_with('\\');
        let part = line.strip_suffix('\\').unwrap_or(line).trim();
        if !part.is_empty() {
            if !logical.is_empty() {
                logical.push(' ');
            }
            logical.push_str(part);
        }
        if continued {
            continue;
        }
        if logical.trim().is_empty() {
            continue;
        }
        let entry = std::mem::take(&mut logical);
        let entry = entry.trim();
        if entry.starts_with('#') {
            continue;
        }
        if entry.starts_with('-') {
            check_option(entry, path)?;
            continue;
        }
        requirements += 1;
        if !has_hash(entry) {
            return Err(Error::Usage(format!(
                "{}: the requirement `{entry}` has no SHA-256 hash; use a fully hashed lock",
                path.display()
            )));
        }
        check_requirement(entry, path)?;
    }
    if !logical.trim().is_empty() {
        return Err(Error::Usage(format!(
            "{} ends with a dangling continuation line",
            path.display()
        )));
    }
    if requirements == 0 {
        return Err(Error::Usage(format!(
            "{} contains no requirements",
            path.display()
        )));
    }
    Ok(requirements)
}

fn has_hash(entry: &str) -> bool {
    entry.contains("--hash=sha256:") || entry.contains("--hash sha256:")
}

/// Only index locations may appear as options, they must be HTTPS and they must
/// not carry credentials.
fn check_option(entry: &str, path: &Path) -> Result<()> {
    let (name, value) = entry
        .split_once('=')
        .or_else(|| {
            let mut parts = entry.splitn(2, ' ');
            match (parts.next(), parts.next()) {
                (Some(name), Some(value)) => Some((name, value.trim())),
                _ => None,
            }
        })
        .ok_or_else(|| {
            Error::Usage(format!(
                "{}: unsupported option `{entry}`; only --index-url and --extra-index-url are allowed",
                path.display()
            ))
        })?;
    if name != "--index-url" && name != "--extra-index-url" {
        return Err(Error::Usage(format!(
            "{}: unsupported option `{name}`; only --index-url and --extra-index-url are allowed",
            path.display()
        )));
    }
    let url = url::Url::parse(value).map_err(|error| {
        Error::Usage(format!(
            "{}: `{name}` is not a URL: {error}",
            path.display()
        ))
    })?;
    if url.scheme() != "https" {
        return Err(Error::Usage(format!(
            "{}: `{name}` must use HTTPS",
            path.display()
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Usage(format!(
            "{}: `{name}` must not contain credentials",
            path.display()
        )));
    }
    Ok(())
}

/// Refuses local paths, editable installs, VCS and direct URL requirements: a
/// hashed lock only names distributions from an index.
fn check_requirement(entry: &str, path: &Path) -> Result<()> {
    let lowered = entry.to_ascii_lowercase();
    let trimmed = entry.trim_start();
    let local_prefix = trimmed.starts_with('.')
        || trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.starts_with('\\');
    let direct_url = lowered.contains("://")
        || lowered.contains("@ http")
        || lowered.contains("@ git+")
        || lowered.contains("@ file:")
        || trimmed.contains('=')
            && [
                "git+",
                "hg+",
                "svn+",
                "bzr+",
                "file:",
                "--editable",
                "-e ",
                "-r ",
                "-c ",
            ]
            .iter()
            .any(|prefix| lowered.starts_with(prefix));
    if local_prefix || direct_url || lowered.starts_with("file:") {
        return Err(Error::Usage(format!(
            "{}: `{entry}` is not an index requirement; local paths, editable installs, VCS and direct URLs are not allowed",
            path.display()
        )));
    }
    Ok(())
}
/// The `site-packages` directory of a freshly built environment.
fn site_packages(environment: &Path) -> Result<PathBuf> {
    if cfg!(windows) {
        let directory = environment.join("Lib").join("site-packages");
        if directory.is_dir() {
            return Ok(directory);
        }
    }
    let lib = environment.join("lib");
    let entries = fs::read_dir(&lib).map_err(|error| Error::io(lib.display(), error))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("python") {
            let directory = entry.path().join("site-packages");
            if directory.is_dir() {
                return Ok(directory);
            }
        }
    }
    Err(Error::Environment(format!(
        "{} has no site-packages directory; the environment is incomplete",
        environment.display()
    )))
}

/// Normalises a distribution name the way the package index does.
pub fn normalize_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut last_dash = false;
    for character in name.chars() {
        if matches!(character, '-' | '_' | '.') {
            if !last_dash {
                normalized.push('-');
                last_dash = true;
            }
        } else {
            normalized.extend(character.to_lowercase());
            last_dash = false;
        }
    }
    normalized.trim_matches('-').to_owned()
}

/// Reads every `*.dist-info/METADATA` below `site_packages`.
fn scan_distributions(site_packages: &Path) -> Result<Vec<InstalledPackage>> {
    let mut packages = Vec::new();
    let entries =
        fs::read_dir(site_packages).map_err(|error| Error::io(site_packages.display(), error))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".dist-info") || !entry.path().is_dir() {
            continue;
        }
        let metadata = entry.path().join("METADATA");
        let Ok(text) = fs::read_to_string(&metadata) else {
            continue;
        };
        let mut package_name = None;
        let mut version = None;
        for line in text.lines() {
            if line.trim().is_empty() {
                break;
            }
            if let Some(value) = line.strip_prefix("Name: ") {
                package_name = Some(normalize_name(value.trim()));
            } else if let Some(value) = line.strip_prefix("Version: ") {
                version = Some(value.trim().to_owned());
            }
        }
        match (package_name, version) {
            (Some(name), Some(version)) if !name.is_empty() => {
                packages.push(InstalledPackage { name, version });
            }
            _ => {
                return Err(Error::Environment(format!(
                    "{} has no Name or Version header",
                    metadata.display()
                )));
            }
        }
    }
    packages.sort();
    packages.dedup();
    Ok(packages)
}

/// True when the lock names exactly `name==version`.
fn lock_names(lock: &[u8], package: &InstalledPackage) -> bool {
    let Ok(text) = std::str::from_utf8(lock) else {
        return false;
    };
    let mut logical = String::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        let continued = line.ends_with('\\');
        let part = line.strip_suffix('\\').unwrap_or(line).trim();
        if !part.is_empty() {
            if !logical.is_empty() {
                logical.push(' ');
            }
            logical.push_str(part);
        }
        if continued {
            continue;
        }
        let entry = std::mem::take(&mut logical);
        let entry = entry.trim();
        if entry.is_empty() || entry.starts_with('#') || entry.starts_with('-') {
            continue;
        }
        let Some((name, rest)) = entry.split_once("==") else {
            continue;
        };
        let version = rest
            .split([' ', ';'])
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('\\');
        if normalize_name(name) == package.name && version == package.version {
            return true;
        }
    }
    false
}

/// Compares an installed environment with its recorded package list and with
/// the lock that built it. Missing, extra and version-changed distributions are
/// all reported. Pure Rust: it only reads `*.dist-info/METADATA` and the lock.
pub fn verify_environment(root: &Root, name: &str, lock: &[u8]) -> Vec<String> {
    let environment = root.path.join("engines").join(name);
    let manifest = match read_manifest(&environment) {
        Ok(manifest) => manifest,
        Err(error) => return vec![error.to_string()],
    };
    let mut problems = Vec::new();
    if manifest.installed.is_empty() {
        problems.push(
            "the environment records no installed packages; reinstall it from its lock".to_owned(),
        );
        return problems;
    }
    let site = match site_packages(&environment) {
        Ok(site) => site,
        Err(error) => return vec![error.to_string()],
    };
    let actual = match scan_distributions(&site) {
        Ok(actual) => actual,
        Err(error) => return vec![error.to_string()],
    };
    let recorded: std::collections::BTreeSet<&InstalledPackage> =
        manifest.installed.iter().collect();
    for package in &manifest.installed {
        match actual
            .iter()
            .find(|candidate| candidate.name == package.name)
        {
            None => problems.push(format!(
                "{} {} is recorded but missing from site-packages",
                package.name, package.version
            )),
            Some(found) if found.version != package.version => problems.push(format!(
                "{} is version {} in site-packages but the lock installs {}",
                package.name, found.version, package.version
            )),
            Some(_) => {}
        }
        if !lock_names(lock, package) {
            problems.push(format!(
                "{} {} is not named by the lock",
                package.name, package.version
            ));
        }
    }
    for package in actual.iter().filter(|package| !recorded.contains(package)) {
        problems.push(format!(
            "{} {} is in site-packages but was not installed from the lock",
            package.name, package.version
        ));
    }
    problems
}

fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_without_hashes_is_refused() {
        let path = Path::new("requirements.txt");
        let mut credentialed = String::from("--index-url https://user:");
        credentialed.push_str("pw");
        credentialed.push_str("@pypi.org/simple\npkg==1.0 --hash=sha256:aa\n");
        assert!(check_lock(credentialed.as_bytes(), path).is_err());
        assert!(check_lock(b"requests==2.32.0\n", path).is_err());
        assert!(check_lock(b"requests==2.32.0 --hash=sha256:abc\n", path).is_ok());
    }

    #[test]
    fn lock_options_and_direct_references_are_refused() {
        let path = Path::new("requirements.txt");
        assert!(
            check_lock(
                b"--index-url https://pypi.org/simple\npkg==1.0 --hash=sha256:aa\n",
                path
            )
            .is_ok()
        );
        for bad in [
            &b"--index-url http://pypi.org/simple\npkg==1.0 --hash=sha256:aa\n"[..],
            &b"-r other.txt\n"[..],
            &b"--find-links https://example.com\npkg==1.0 --hash=sha256:aa\n"[..],
            &b"pkg @ https://example.com/pkg.whl --hash=sha256:aa\n"[..],
            &b"git+https://example.com/repo#egg=pkg\n"[..],
            &b"./local.whl --hash=sha256:aa\n"[..],
        ] {
            assert!(
                check_lock(bad, path).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn distribution_names_are_normalised() {
        assert_eq!(normalize_name("DocVortex"), "docvortex");
        assert_eq!(normalize_name("typing_extensions"), "typing-extensions");
        assert_eq!(normalize_name("zope.interface"), "zope-interface");
        assert_eq!(normalize_name("a__b..c"), "a-b-c");
    }

    #[test]
    fn installed_packages_are_read_and_compared_with_the_lock() {
        let directory = tempfile::tempdir().expect("temp dir");
        let site = directory.path().join("site-packages");
        for (name, version) in [("DocVortex-0.5.9", "0.5.9"), ("other-1.0.0", "1.0.0")] {
            let dist = site.join(format!("{name}.dist-info"));
            fs::create_dir_all(&dist).expect("dist-info");
            fs::write(
                dist.join("METADATA"),
                format!(
                    "Metadata-Version: 2.1\nName: {}\nVersion: {version}\n\nbody\n",
                    name.split('-').next().expect("name")
                ),
            )
            .expect("metadata");
        }
        let packages = scan_distributions(&site).expect("scan");
        assert_eq!(
            packages,
            vec![
                InstalledPackage {
                    name: "docvortex".to_owned(),
                    version: "0.5.9".to_owned()
                },
                InstalledPackage {
                    name: "other".to_owned(),
                    version: "1.0.0".to_owned()
                },
            ]
        );
        let lock = b"docvortex==0.5.9 \\\n    --hash=sha256:aa\nother==1.0.0 ; python_version >= \"3.9\" --hash=sha256:bb\n";
        assert!(lock_names(lock, &packages[0]));
        assert!(lock_names(lock, &packages[1]));
        assert!(!lock_names(
            lock,
            &InstalledPackage {
                name: "other".to_owned(),
                version: "1.0.1".to_owned()
            }
        ));
    }

    #[test]
    fn a_changed_installed_version_is_reported_by_verification() {
        let directory = tempfile::tempdir().expect("temp dir");
        let config = directory.path().join("config.toml");
        let root_path = directory.path().join("root");
        let root = crate::root::Root {
            path: root_path.clone(),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        };
        let environment = root.path.join("engines").join("demo");
        let site = environment
            .join("lib")
            .join("python3.12")
            .join("site-packages");
        fs::create_dir_all(&site).expect("site-packages");
        for (name, version) in [("docvortex", "0.5.9"), ("other", "1.0.0")] {
            let dist = site.join(format!("{name}-{version}.dist-info"));
            fs::create_dir_all(&dist).expect("dist-info");
            fs::write(
                dist.join("METADATA"),
                format!("Name: {name}\nVersion: {version}\n\n"),
            )
            .expect("metadata");
        }
        let lock = b"docvortex==0.5.9 --hash=sha256:aa\nother==1.0.0 --hash=sha256:bb\n";
        let manifest = EnvironmentManifest {
            format: MANIFEST_FORMAT,
            name: "demo".to_owned(),
            python: "3.12.9".to_owned(),
            uv_version: tool::TOOLS[0].version.to_owned(),
            lock_sha256: hex_sha256(lock),
            packages: 2,
            installed: scan_distributions(&site).expect("scan"),
            created_at: "2026-11-30T00:00:00Z".to_owned(),
        };
        fs::write(
            environment.join(MANIFEST_FILE),
            toml::to_string(&manifest).expect("manifest"),
        )
        .expect("write manifest");
        let _ = config;
        assert!(verify_environment(&root, "demo", lock).is_empty());

        // Replace the docvortex metadata with another version, as a manual
        // `pip install` inside the environment would.
        let dist = site.join("docvortex-0.5.9.dist-info");
        fs::remove_dir_all(&dist).expect("remove");
        let changed = site.join("docvortex-0.7.0.dist-info");
        fs::create_dir_all(&changed).expect("dist-info");
        fs::write(
            changed.join("METADATA"),
            "Name: docvortex\nVersion: 0.7.0\n\n",
        )
        .expect("metadata");
        let problems = verify_environment(&root, "demo", lock);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("0.7.0") && problem.contains("0.5.9")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("not installed from the lock")),
            "{problems:?}"
        );
    }

    #[test]
    fn python_versions_must_be_complete() {
        assert!(validate_python("3.12.9").is_ok());
        assert!(validate_python("3.12").is_err());
        assert!(validate_python("latest").is_err());
    }
}
