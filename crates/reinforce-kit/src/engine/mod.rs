//! Parsing engines: descriptors, probes, install plans and the parse interface.
//!
//! An engine turns a PDF inside a workspace's `sources/` directory into pages of
//! the intermediate format. Six engines are built in:
//!
//! * `text-layer` reads an existing PDF text layer with a pure Rust parser and
//!   marks every page without one as needing OCR.
//! * `mineru` runs the pinned MinerU 4.0.10 environment in `engines/mineru`
//!   completely offline against models in `models/mineru`.
//! * `docling` runs the pinned Docling 2.154.0 environment in `engines/docling`
//!   against the layout, TableFormer and RapidOCR artifacts in
//!   `models/docling/artifacts`.
//! * `marker` runs the pinned Marker 2.2.1 environment in `engines/marker`
//!   against the Indra ONNX models in `models/marker`.
//! * `paddleocr-vl` reads whole pages with PaddleOCR-VL 0.9B from the pinned
//!   transformers environment in `engines/paddleocr-vl` and the weights in
//!   `models/paddleocr-vl`.
//! * `glm-ocr` reads whole pages with GLM-OCR 0.9B from the pinned transformers
//!   environment in `engines/glm-ocr` and the weights in `models/glm-ocr`. Its
//!   hosted API is refused rather than merely unused.
//!
//! Every engine runs through [`crate::runner`] and [`crate::sandbox`]: argv
//! only, no shell, a deadline, bounded output, a killed process tree, a cleared
//! environment and — when the platform provides one — a sandbox that denies
//! network access and writes outside the run directory. Installing is the only
//! step that may use the network, and it downloads only from the URLs and hashes
//! compiled into this crate.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::document::Chunk;
use crate::error::{Error, Result};
use crate::fetch::{self, Download, HttpPolicy};
use crate::gc;
use crate::lock::RootLock;
use crate::python;
use crate::root::Root;
use crate::sandbox::Sandbox;
use crate::tool::{self, Consent};

pub mod convert;
pub mod docling;
pub mod glm_ocr;
pub mod marker;
pub mod mineru;
pub mod paddleocr_vl;
pub mod text_layer;
pub mod vlm;

/// Fixed candidate order, shared with `doctor`.
pub const NAMES: [&str; 6] = [
    "text-layer",
    "mineru",
    "docling",
    "marker",
    "paddleocr-vl",
    "glm-ocr",
];

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Descriptor {
    pub name: &'static str,
    pub version: &'static str,
    pub summary: &'static str,
    pub homepage: &'static str,
    /// Licence of the engine itself.
    pub license: &'static str,
    pub license_url: &'static str,
    /// True when the engine needs no download and no models.
    pub builtin: bool,
    /// Licence of the model files, when the engine downloads any.
    pub model_license: Option<&'static str>,
    pub model_license_url: Option<&'static str>,
    /// Root-relative directory the engine owns, next to `engines/<name>`.
    pub model_dir: Option<&'static str>,
    /// Sum of the compiled-in model file sizes, for the install summary.
    pub model_bytes: u64,
}

/// What a probe found. `installed` only says the engine's files exist;
/// `ready` says they passed verification and can parse right now.
#[derive(Debug, Clone, Serialize)]
pub struct Probe {
    pub installed: bool,
    pub ready: bool,
    pub problems: Vec<String>,
    pub notes: Vec<String>,
}

impl Probe {
    pub fn missing(problem: impl Into<String>) -> Self {
        Self {
            installed: false,
            ready: false,
            problems: vec![problem.into()],
            notes: Vec::new(),
        }
    }
}

/// One page range an engine parses in a single run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRange {
    pub first: u32,
    pub last: u32,
}

impl PageRange {
    pub fn new(first: u32, last: u32) -> Result<Self> {
        if first == 0 || last < first {
            return Err(Error::Usage(format!(
                "page range {first}-{last} is not a positive, ordered range"
            )));
        }
        Ok(Self { first, last })
    }

    pub fn count(self) -> u32 {
        self.last - self.first + 1
    }

    /// The syntax `mineru-kit parse --pages` accepts.
    pub fn label(self) -> String {
        if self.first == self.last {
            self.first.to_string()
        } else {
            format!("{}-{}", self.first, self.last)
        }
    }
}

/// Splits `total` pages into ranges of at most `chunk` pages.
pub fn ranges(total: u32, chunk: u32) -> Result<Vec<PageRange>> {
    if total == 0 {
        return Err(Error::Environment(
            "the source PDF reports zero pages".to_owned(),
        ));
    }
    if chunk == 0 {
        return Err(Error::Usage("--chunk-pages must be at least 1".to_owned()));
    }
    let mut ranges = Vec::new();
    let mut first = 1;
    while first <= total {
        let last = total.min(first + chunk - 1);
        ranges.push(PageRange { first, last });
        first = last + 1;
    }
    Ok(ranges)
}

/// A download the installer performs, always pinned by SHA-256 and size.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadStep {
    pub label: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Root-relative destination path with forward slashes.
    pub destination: String,
    pub license: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InstallStep {
    Tool {
        name: &'static str,
    },
    Environment {
        name: String,
        python: &'static str,
        /// Root-relative path of the recorded lock, for display.
        lock: String,
        packages: usize,
    },
    Download(DownloadStep),
}

impl InstallStep {
    pub fn label(&self) -> String {
        match self {
            Self::Tool { name } => format!("pinned tool {name}"),
            Self::Environment { name, python, .. } => {
                format!("Python {python} environment engines/{name}")
            }
            Self::Download(download) => download.label.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallPlan {
    pub engine: String,
    pub version: String,
    pub steps: Vec<InstallStep>,
    /// Bytes the plan downloads; environments without a pinned size are not
    /// counted, which is stated in `notes`.
    pub download_bytes: u64,
    pub notes: Vec<String>,
}

impl InstallPlan {
    pub fn downloads(&self) -> impl Iterator<Item = &DownloadStep> {
        self.steps.iter().filter_map(|step| match step {
            InstallStep::Download(download) => Some(download),
            _ => None,
        })
    }
}

/// What one executed step did.
#[derive(Debug, Clone, Serialize)]
pub struct StepOutcome {
    pub label: String,
    pub detail: String,
    pub downloaded_bytes: u64,
}

/// One parse request handed to an engine.
pub struct ParseJob<'a> {
    pub root: &'a Root,
    pub source: &'a Path,
    pub parameters: &'a BTreeMap<String, String>,
    pub sandbox: &'a Sandbox,
    /// Digest of everything outside the source that shaped the output: engine
    /// version, lock, model files and converter rules. Part of the cache key.
    pub inputs_sha256: &'a str,
}

pub trait Engine {
    fn descriptor(&self) -> &'static Descriptor;
    /// Checks that the engine is present and verified. Never downloads.
    fn probe(&self, root: &Root) -> Probe;
    /// A full verification: `probe` plus every hash a parse relies on. This is
    /// what the parse pre-check uses.
    fn verify(&self, root: &Root) -> Probe {
        self.probe(root)
    }
    /// Extra checks that the engine can actually start: imports, loaders and
    /// other health checks that cost real time. `engine verify` and the install
    /// flow include them; a parse does not need to repeat them for every run.
    fn health(&self, root: &Root) -> Vec<String> {
        let _ = root;
        Vec::new()
    }
    /// Digest of everything outside the source that shapes the output: engine
    /// version, lock, model files and converter rules. Part of the cache key.
    fn inputs_sha256(&self, root: &Root) -> Result<String>;
    /// Parameters that shape the output even when the caller gives none. They
    /// are recorded in the document and are part of the cache key.
    fn default_parameters(&self) -> BTreeMap<String, String>;
    /// Everything an install would download or build. Never mutates anything.
    fn install_plan(&self, root: &Root) -> Result<InstallPlan>;
    /// Writes the record the probe reads after the plan was executed.
    fn after_install(&self, root: &Root, plan: &InstallPlan) -> Result<()>;
    /// Parses one page range. The caller has already run [`Engine::verify`].
    fn parse(&self, job: &ParseJob<'_>, range: PageRange) -> Result<Chunk>;
}

/// The engine for `name`, or `None` when this build does not have it.
pub fn find(name: &str) -> Option<Box<dyn Engine>> {
    match name {
        "text-layer" => Some(Box::new(text_layer::TextLayer)),
        "mineru" => Some(Box::new(mineru::Mineru)),
        "docling" => Some(Box::new(docling::Docling)),
        "marker" => Some(Box::new(marker::Marker)),
        "paddleocr-vl" => Some(Box::new(paddleocr_vl::PaddleOcrVl)),
        "glm-ocr" => Some(Box::new(glm_ocr::GlmOcr)),
        _ => None,
    }
}

/// The descriptor for `name`.
pub fn descriptor(name: &str) -> Option<&'static Descriptor> {
    match name {
        "text-layer" => Some(&text_layer::DESCRIPTOR),
        "mineru" => Some(&mineru::DESCRIPTOR),
        "docling" => Some(&docling::DESCRIPTOR),
        "marker" => Some(&marker::DESCRIPTOR),
        "paddleocr-vl" => Some(&paddleocr_vl::DESCRIPTOR),
        "glm-ocr" => Some(&glm_ocr::DESCRIPTOR),
        _ => None,
    }
}

/// Executes an install plan. Every step is idempotent: a verified tool,
/// environment or file is left untouched, so an interrupted install resumes
/// where it stopped.
pub fn execute(
    root: &Root,
    plan: &InstallPlan,
    policy: &HttpPolicy,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<StepOutcome>> {
    crate::runner::prepare_directories(root)?;
    let mut outcomes = Vec::new();
    for step in &plan.steps {
        let outcome = match step {
            InstallStep::Tool { name } => {
                let tool = tool::find(name).ok_or_else(|| {
                    Error::Environment(format!("the install plan names unknown tool `{name}`"))
                })?;
                let report = tool::install(root, tool, Consent::Granted, policy)?;
                StepOutcome {
                    label: step.label(),
                    detail: if report.already_installed {
                        format!(
                            "{name} {} was already installed and verified",
                            report.version
                        )
                    } else {
                        format!(
                            "{name} {} installed from {}",
                            report.version, report.source_url
                        )
                    },
                    downloaded_bytes: if report.already_installed {
                        0
                    } else {
                        report.bytes
                    },
                }
            }
            InstallStep::Environment {
                name,
                python: version,
                ..
            } => {
                progress(&format!("building engines/{name} with Python {version}"));
                let lock = lock_bytes(name)?;
                let report = python::install_bytes(root, name, &lock, version, Consent::Granted)?;
                StepOutcome {
                    label: step.label(),
                    detail: format!(
                        "{} package(s), lock sha256 {}",
                        report.packages, report.lock_sha256
                    ),
                    downloaded_bytes: 0,
                }
            }
            InstallStep::Download(download) => {
                progress(&format!("downloading {}", download.label));
                download_step(root, download, policy)?
            }
        };
        outcomes.push(outcome);
    }
    let engine = find(&plan.engine)
        .ok_or_else(|| Error::Environment(format!("unknown engine `{}`", plan.engine)))?;
    engine.after_install(root, plan)?;
    Ok(outcomes)
}

/// The embedded lock of an environment step.
fn lock_bytes(name: &str) -> Result<Vec<u8>> {
    match name {
        "mineru" => Ok(mineru::LOCK.as_bytes().to_vec()),
        "docling" => Ok(docling::LOCK.as_bytes().to_vec()),
        "marker" => Ok(marker::LOCK.as_bytes().to_vec()),
        "paddleocr-vl" | "glm-ocr" => Ok(vlm::LOCK.as_bytes().to_vec()),
        other => Err(Error::Environment(format!(
            "the install plan names an environment `{other}` with no embedded lock"
        ))),
    }
}

fn download_step(root: &Root, download: &DownloadStep, policy: &HttpPolicy) -> Result<StepOutcome> {
    let destination = root_join(root, &download.destination)?;
    let _lock = RootLock::exclusive(root)?;
    if verified_file(&destination, download.size, &download.sha256)? {
        return Ok(StepOutcome {
            label: download.label.clone(),
            detail: "already present and verified".to_owned(),
            downloaded_bytes: 0,
        });
    }
    let temporary = destination.with_file_name(format!(
        "{}.{}-{}.part",
        destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "download".to_owned()),
        std::process::id(),
        crate::document::unique_nanos()
    ));
    let result = fetch::fetch_file(
        &Download {
            url: download.url.clone(),
            sha256: download.sha256.clone(),
            size: download.size,
        },
        &temporary,
        policy,
    );
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    let actual = sha256_file(&temporary)?;
    if actual != download.sha256 {
        let _ = fs::remove_file(&temporary);
        return Err(Error::Environment(format!(
            "{} downloaded {} bytes but its SHA-256 is {actual}, not the pinned {}; the file was discarded",
            download.url, download.size, download.sha256
        )));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
    }
    fs::rename(&temporary, &destination).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        Error::io(destination.display(), error)
    })?;
    Ok(StepOutcome {
        label: download.label.clone(),
        detail: format!("downloaded {} bytes", download.size),
        downloaded_bytes: download.size,
    })
}

/// True when the file exists and matches its pinned size and hash. A file that
/// exists but does not match is removed, so a corrupt download is never reused.
fn verified_file(path: &Path, size: u64, sha256: &str) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "{} is not a regular file; refusing to reuse it",
            path.display()
        )));
    }
    if metadata.len() == size && sha256_file(path)? == sha256 {
        return Ok(true);
    }
    fs::remove_file(path).map_err(|error| Error::io(path.display(), error))?;
    Ok(false)
}

pub fn sha256_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|error| Error::io(path.display(), error))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| Error::io(path.display(), error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Joins a root-relative, forward-slash path, refusing anything that could
/// escape the root.
pub fn root_join(root: &Root, relative: &str) -> Result<PathBuf> {
    if relative.contains('\\') {
        return Err(Error::Environment(format!(
            "`{relative}` must use `/` as its path separator"
        )));
    }
    let path = Path::new(relative);
    if path.is_absolute() || path.has_root() {
        return Err(Error::Environment(format!(
            "`{relative}` must be relative to the root"
        )));
    }
    for component in path.components() {
        if !matches!(component, std::path::Component::Normal(_)) {
            return Err(Error::Environment(format!(
                "`{relative}` must not contain `.` or `..`"
            )));
        }
    }
    Ok(root.path.join(path))
}

/// The recorded model files of an engine, used for verification and as part of
/// the cache key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRecord {
    pub format: u32,
    pub engine: String,
    pub version: String,
    /// Upstream revision the files were downloaded at.
    pub revision: String,
    pub source: String,
    pub license: String,
    pub lock_sha256: String,
    /// Digest of the file list plus the lock, recorded at install time.
    pub inputs_sha256: String,
    pub installed_at: String,
    pub files: Vec<ModelFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    /// Relative to the model directory root, with forward slashes.
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

pub const MODEL_RECORD_FILE: &str = "models.toml";
pub const MODEL_RECORD_FORMAT: u32 = 1;

/// Digest of a model set: every path, hash and size in sorted order, plus the
/// environment lock. Two installs with the same files and lock share a cache.
pub fn model_inputs_sha256(files: &[ModelFile], lock_sha256: &str) -> String {
    let mut sorted: Vec<&ModelFile> = files.iter().collect();
    sorted.sort_by(|left, right| left.path.cmp(&right.path));
    let mut hasher = Sha256::new();
    hasher.update(b"reinforce-kit models 1\0");
    hasher.update(lock_sha256.as_bytes());
    for file in sorted {
        hasher.update(b"\0");
        hasher.update(file.path.as_bytes());
        hasher.update(b"\0");
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\0");
        hasher.update(file.size.to_le_bytes());
    }
    hex(&hasher.finalize())
}

/// Reads a model record; `Ok(None)` when the engine has not recorded one.
pub fn read_model_record(directory: &Path) -> Result<Option<ModelRecord>> {
    let path = directory.join(MODEL_RECORD_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    let record: ModelRecord = toml::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a valid model record: {error}",
            path.display()
        ))
    })?;
    if record.format != MODEL_RECORD_FORMAT {
        return Err(Error::Environment(format!(
            "{}: unsupported model record format {}; this build supports {MODEL_RECORD_FORMAT}",
            path.display(),
            record.format
        )));
    }
    Ok(Some(record))
}

pub fn write_model_record(directory: &Path, record: &ModelRecord) -> Result<()> {
    let text = toml::to_string_pretty(record).map_err(|error| {
        Error::Environment(format!("cannot serialize the model record: {error}"))
    })?;
    let path = directory.join(MODEL_RECORD_FILE);
    crate::config::write_atomic(&path, text.as_bytes())
}

/// A full verification of a model record: every file must exist, be a regular
/// file, and match its recorded size and SHA-256.
pub fn verify_models(directory: &Path, record: &ModelRecord) -> Probe {
    let mut probe = Probe {
        installed: true,
        ready: true,
        problems: Vec::new(),
        notes: Vec::new(),
    };
    for file in &record.files {
        let path = directory.join(&file.path);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => probe.problems.push(format!(
                "{} is a symbolic link; model files must be regular files",
                file.path
            )),
            Ok(metadata) if !metadata.is_file() => {
                probe
                    .problems
                    .push(format!("{} is not a regular file", file.path));
            }
            Ok(metadata) if metadata.len() != file.size => probe.problems.push(format!(
                "{} is {} bytes, expected {}",
                file.path,
                metadata.len(),
                file.size
            )),
            Ok(_) => match sha256_file(&path) {
                Ok(actual) if actual == file.sha256 => {}
                Ok(actual) => probe.problems.push(format!(
                    "{} has SHA-256 {actual}, expected {}",
                    file.path, file.sha256
                )),
                Err(error) => probe.problems.push(error.to_string()),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                probe.problems.push(format!("{} is missing", file.path));
            }
            Err(error) => probe
                .problems
                .push(Error::io(path.display(), error).to_string()),
        }
    }
    if let Some(problem) = probe.problems.first() {
        probe.ready = false;
        probe.notes.push(format!(
            "{} model file(s) failed verification; start with `{}`. Nothing is downloaded while parsing",
            probe.problems.len(),
            problem
        ));
    }
    probe
}

/// One engine's state for `engine list`.
#[derive(Debug, Clone, Serialize)]
pub struct EngineState {
    #[serde(flatten)]
    pub descriptor: Descriptor,
    pub installed: bool,
    pub ready: bool,
    pub problems: Vec<String>,
    pub notes: Vec<String>,
}

pub fn list(root: &Root) -> Vec<EngineState> {
    NAMES
        .iter()
        .filter_map(|name| find(name))
        .map(|engine| {
            let probe = engine.probe(root);
            EngineState {
                descriptor: *engine.descriptor(),
                installed: probe.installed,
                ready: probe.ready,
                problems: probe.problems,
                notes: probe.notes,
            }
        })
        .collect()
}

/// Removes an engine's environment and its model directory. Built-in engines
/// have nothing to remove. The caller has obtained consent.
pub fn remove(root: &Root, name: &str) -> Result<Vec<PathBuf>> {
    let descriptor = descriptor(name).ok_or_else(|| {
        Error::Usage(format!(
            "unknown engine `{name}`; engines: {}",
            NAMES.join(", ")
        ))
    })?;
    if descriptor.builtin {
        return Err(Error::Usage(format!(
            "`{name}` is built into reinforce-kit; there is nothing to remove"
        )));
    }
    let _lock = RootLock::exclusive(root)?;
    let mut removed = Vec::new();
    let environment = root.path.join("engines").join(name);
    if environment.exists() {
        gc::remove_tree(root, &environment)?;
        removed.push(environment);
    }
    if let Some(directory) = descriptor.model_dir {
        let models = root.path.join(directory);
        if models.exists() {
            gc::remove_tree(root, &models)?;
            removed.push(models);
        }
    }
    Ok(removed)
}

/// Where an engine's Python environment lives.
pub fn environment_dir(root: &Root, name: &str) -> PathBuf {
    root.path.join("engines").join(name)
}

/// Every target the pinned locks resolve for, written the way `std::env::consts`
/// spells it. Anywhere else is refused before an install starts.
const DESKTOP_TARGETS: &[(&str, &str)] = &[
    ("macos", "aarch64"),
    ("macos", "x86_64"),
    ("linux", "x86_64"),
    ("linux", "aarch64"),
    ("windows", "x86_64"),
];

/// One target a pinned lock cannot resolve for, and the wheel it lacks there.
///
/// An engine that declares a gap refuses that target in both its install plan
/// and its probe, so the doctor's verdict for that machine and the installer's
/// behaviour come from the same rule.
#[derive(Debug, Clone, Copy)]
pub struct MissingWheel {
    /// `(os, arch)` as `std::env::consts` spells them.
    pub target: (&'static str, &'static str),
    /// Why no environment can be built there, in the user's terms.
    pub reason: &'static str,
}

/// `torch` 2.15.0 (Docling 2.154.0) and 2.14.1 (MinerU 4.0.10) publish no macOS
/// x86_64 wheel, so an Intel Mac cannot build those environments at all.
pub const TORCH_WHEEL_GAP: MissingWheel = MissingWheel {
    target: ("macos", "x86_64"),
    reason: "torch publishes no macOS x86_64 wheel, and the environment cannot be built without it",
};

/// The platform gate every non-built-in engine must pass: `gaps` names the
/// targets the engine's pinned wheels leave uncovered, and an empty list admits
/// every target in [`DESKTOP_TARGETS`]. Anything outside that list is refused
/// instead of attempting a build that cannot succeed.
pub fn require_wheel_target(engine: &str, gaps: &[MissingWheel]) -> Result<()> {
    wheel_gate(engine, std::env::consts::OS, std::env::consts::ARCH, gaps)
}

/// Whether the pinned locks resolve for this `(os, arch)` target at all. The
/// doctor asks the same question before recommending an engine it could never
/// install.
pub fn supports_desktop_target(os: &str, arch: &str) -> bool {
    DESKTOP_TARGETS.contains(&(os, arch))
}

/// The supported targets as prose, for diagnostics that do not install.
pub fn supported_desktop_targets() -> String {
    supported_targets(&[])
}

/// The platform gate for the engines whose environment needs `torch`.
pub fn require_torch_target(engine: &str) -> Result<()> {
    require_wheel_target(engine, &[TORCH_WHEEL_GAP])
}

/// [`require_wheel_target`] with the target passed in, so the rule can be
/// checked from a host that is not the target it describes.
pub(crate) fn wheel_gate(engine: &str, os: &str, arch: &str, gaps: &[MissingWheel]) -> Result<()> {
    if let Some(gap) = gaps.iter().find(|gap| gap.target == (os, arch)) {
        return Err(Error::Environment(format!(
            "no pinned {engine} build exists for {os} {arch}: {reason}. Supported platforms: {supported}. Nothing was installed",
            reason = gap.reason,
            supported = supported_targets(gaps)
        )));
    }
    if supports_desktop_target(os, arch) {
        return Ok(());
    }
    Err(Error::Environment(format!(
        "no pinned {engine} build exists for {os} {arch}; supported platforms: {supported}. Nothing was installed",
        supported = supported_targets(gaps)
    )))
}

/// The supported targets as prose, leaving out the gaps: `macOS (arm64), Linux
/// (x86_64, aarch64) and Windows (x86_64)`.
fn supported_targets(gaps: &[MissingWheel]) -> String {
    let mut grouped: Vec<(&str, Vec<&str>)> = Vec::new();
    for &(os, arch) in DESKTOP_TARGETS {
        if gaps.iter().any(|gap| gap.target == (os, arch)) {
            continue;
        }
        // Only the macOS prose says "arm64"; Linux keeps the target's own name.
        let arch = if os == "macos" && arch == "aarch64" {
            "arm64"
        } else {
            arch
        };
        match grouped.iter_mut().find(|group| group.0 == os) {
            Some(group) => group.1.push(arch),
            None => grouped.push((os, vec![arch])),
        }
    }
    let names: Vec<String> = grouped
        .into_iter()
        .map(|(os, arches)| {
            let os = match os {
                "macos" => "macOS",
                "linux" => "Linux",
                "windows" => "Windows",
                other => other,
            };
            format!("{os} ({})", arches.join(", "))
        })
        .collect();
    match names.split_last() {
        None => "no target".to_owned(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// The canonical digest of a parameter map, used in cache keys and recorded in
/// the document.
pub fn parameters_digest(parameters: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"reinforce-kit parameters 1\0");
    for (key, value) in parameters {
        hasher.update(key.as_bytes());
        hasher.update(b"\0");
        hasher.update(value.as_bytes());
        hasher.update(b"\0");
    }
    hex(&hasher.finalize())
}

/// Refuses an engine command line that would use a remote service. The caller
/// builds argv from a whitelist, so this is a second, independent guard.
pub fn reject_remote(arguments: &[String]) -> Result<()> {
    for argument in arguments {
        let lowered = argument.to_ascii_lowercase();
        if matches!(
            lowered.as_str(),
            "--remote" | "--remote-url" | "--api-key" | "--remote=true"
        ) || lowered.starts_with("--remote-url=")
            || lowered.starts_with("--api-key=")
        {
            return Err(Error::Usage(format!(
                "`{argument}` would use a remote parsing service; reinforce-kit parses locally and rejects remote options"
            )));
        }
        if argument.contains("://") || lowered.starts_with("http:") || lowered.starts_with("https:")
        {
            return Err(Error::Usage(format!(
                "`{argument}` looks like a URL; parsing runs locally and rejects remote endpoints"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges_cover_every_page_exactly_once() {
        let chunks = ranges(85, 40).expect("ranges");
        assert_eq!(
            chunks,
            vec![
                PageRange { first: 1, last: 40 },
                PageRange {
                    first: 41,
                    last: 80
                },
                PageRange {
                    first: 81,
                    last: 85
                }
            ]
        );
        assert_eq!(ranges(40, 40).expect("one range").len(), 1);
        assert_eq!(ranges(1, 40).expect("one page")[0].label(), "1");
        assert!(ranges(0, 40).is_err());
        assert!(ranges(10, 0).is_err());
        assert_eq!(PageRange::new(2, 5).expect("range").label(), "2-5");
        assert!(PageRange::new(0, 1).is_err());
        assert!(PageRange::new(5, 2).is_err());
    }

    #[test]
    fn a_wheel_gap_refuses_only_the_target_it_names() {
        // Intel Macs have no torch wheel, which is why Docling and MinerU refuse
        // that target; Marker's gap names its own wheels instead.
        let error = wheel_gate("docling", "macos", "x86_64", &[TORCH_WHEEL_GAP])
            .expect_err("torch publishes no macOS x86_64 wheel");
        let message = error.to_string();
        assert!(
            message.contains("no pinned docling build exists for macos x86_64: torch publishes no macOS x86_64 wheel"),
            "{message}"
        );
        assert!(
            message.contains(
                "Supported platforms: macOS (arm64), Linux (x86_64, aarch64) and Windows (x86_64)"
            ),
            "{message}"
        );
        assert!(message.contains("Nothing was installed"), "{message}");

        // The gap is a single target: every other desktop target still passes.
        for &(os, arch) in DESKTOP_TARGETS {
            let expected = (os, arch) != ("macos", "x86_64");
            assert_eq!(
                wheel_gate("docling", os, arch, &[TORCH_WHEEL_GAP]).is_ok(),
                expected,
                "{os} {arch}"
            );
        }

        // A target outside the list is refused for every engine, and the message
        // still names what is supported instead of only what is not.
        let error = wheel_gate("marker", "freebsd", "x86_64", &[]).expect_err("unsupported");
        let message = error.to_string();
        assert!(
            message.contains("no pinned marker build exists for freebsd x86_64;"),
            "{message}"
        );
        assert!(
            message.contains("Windows (x86_64)"),
            "an engine without gaps still lists macOS x86_64: {message}"
        );

        // Windows ARM64 is not among the pinned targets either, even though
        // Windows x86_64 and Linux aarch64 are both supported.
        let error = wheel_gate("marker", "windows", "aarch64", &[])
            .expect_err("no pinned build for Windows ARM64");
        assert!(!supports_desktop_target("windows", "aarch64"));
        assert!(supports_desktop_target("windows", "x86_64"));
        assert_eq!(
            error.to_string(),
            format!(
                "no pinned marker build exists for windows aarch64; supported platforms: {}. Nothing was installed",
                supported_desktop_targets()
            )
        );
    }

    #[test]
    fn remote_options_and_urls_are_refused() {
        for bad in [
            vec!["parse".to_owned(), "--remote".to_owned()],
            vec![
                "parse".to_owned(),
                "--remote-url".to_owned(),
                "https://x".to_owned(),
            ],
            vec!["parse".to_owned(), "--api-key=secret".to_owned()],
            vec!["parse".to_owned(), "http://example.com".to_owned()],
        ] {
            assert!(reject_remote(&bad).is_err(), "{bad:?}");
        }
        assert!(
            reject_remote(&[
                "parse".to_owned(),
                "exam.pdf".to_owned(),
                "--format".to_owned(),
                "zip".to_owned()
            ])
            .is_ok()
        );
    }

    #[test]
    fn the_desktop_targets_are_listed_once() {
        // The message derives its supported list from the gate's own table, so a
        // target can never be admitted and omitted from the prose at once.
        assert_eq!(
            supported_targets(&[]),
            "macOS (arm64, x86_64), Linux (x86_64, aarch64) and Windows (x86_64)"
        );
        assert_eq!(
            supported_targets(&[TORCH_WHEEL_GAP]),
            "macOS (arm64), Linux (x86_64, aarch64) and Windows (x86_64)"
        );
    }

    #[test]
    fn root_relative_paths_cannot_escape() {
        let root = Root {
            path: PathBuf::from("/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        };
        assert_eq!(
            root_join(&root, "models/mineru/a").expect("joined"),
            PathBuf::from("/root/models/mineru/a")
        );
        for bad in ["../escape", "/absolute", ".", "models\\a"] {
            assert!(root_join(&root, bad).is_err(), "{bad}");
        }
        // `.` components carry no meaning and are normalised away.
        assert_eq!(
            root_join(&root, "models/./a").expect("normalised"),
            PathBuf::from("/root/models/a")
        );
    }

    #[test]
    fn model_verification_catches_missing_and_tampered_files() {
        let directory = tempfile::tempdir().expect("temp dir");
        let file = directory.path().join("weights.bin");
        fs::write(&file, b"abc").expect("write model file");
        let record = ModelRecord {
            format: MODEL_RECORD_FORMAT,
            engine: "mineru".to_owned(),
            version: "4.0.10".to_owned(),
            revision: "revision".to_owned(),
            source: "https://huggingface.co/example".to_owned(),
            license: "Apache-2.0".to_owned(),
            lock_sha256: "lock".to_owned(),
            inputs_sha256: "inputs".to_owned(),
            installed_at: "2026-11-30T00:00:00Z".to_owned(),
            files: vec![ModelFile {
                path: "weights.bin".to_owned(),
                sha256: hex(&Sha256::digest(b"abc")),
                size: 3,
            }],
        };
        let probe = verify_models(directory.path(), &record);
        assert!(probe.ready, "{:?}", probe.problems);

        fs::write(&file, b"abd").expect("tamper");
        let probe = verify_models(directory.path(), &record);
        assert!(!probe.ready);
        assert!(
            probe
                .problems
                .iter()
                .any(|problem| problem.contains("SHA-256")),
            "{:?}",
            probe.problems
        );

        fs::remove_file(&file).expect("remove");
        let probe = verify_models(directory.path(), &record);
        assert!(!probe.ready);
        assert!(
            probe
                .problems
                .iter()
                .any(|problem| problem.contains("missing")),
            "{:?}",
            probe.problems
        );
    }

    #[test]
    fn the_model_digest_ignores_file_order() {
        let files = vec![
            ModelFile {
                path: "b".to_owned(),
                sha256: "11".to_owned(),
                size: 2,
            },
            ModelFile {
                path: "a".to_owned(),
                sha256: "22".to_owned(),
                size: 1,
            },
        ];
        let mut reversed = files.clone();
        reversed.reverse();
        assert_eq!(
            model_inputs_sha256(&files, "lock"),
            model_inputs_sha256(&reversed, "lock")
        );
        assert_ne!(
            model_inputs_sha256(&files, "lock"),
            model_inputs_sha256(&files, "other")
        );
    }

    #[test]
    fn engine_names_match_doctor() {
        assert_eq!(crate::doctor::ENGINES, NAMES);
        for name in NAMES {
            assert!(descriptor(name).is_some(), "{name}");
            assert!(find(name).is_some(), "{name}");
        }
        assert_eq!(
            find("docling").expect("docling").descriptor().version,
            "2.154.0"
        );
        assert_eq!(
            find("marker").expect("marker").descriptor().version,
            "2.2.1"
        );
        assert_eq!(
            find("paddleocr-vl")
                .expect("paddleocr-vl")
                .descriptor()
                .version,
            "0.9B"
        );
        assert_eq!(
            find("glm-ocr").expect("glm-ocr").descriptor().version,
            "0.9B"
        );
        // Both vision-language engines share one runtime lock, so an install of
        // either can only ever build the pinned transformers stack.
        assert_eq!(
            lock_bytes("paddleocr-vl").expect("paddleocr-vl lock"),
            lock_bytes("glm-ocr").expect("glm-ocr lock")
        );
        assert!(find("nothing").is_none());
    }

    #[test]
    fn parameters_digest_is_stable_and_order_independent() {
        let mut first = BTreeMap::new();
        first.insert("tier".to_owned(), "basic".to_owned());
        first.insert("ocr_mode".to_owned(), "auto".to_owned());
        let mut second = BTreeMap::new();
        second.insert("ocr_mode".to_owned(), "auto".to_owned());
        second.insert("tier".to_owned(), "basic".to_owned());
        assert_eq!(parameters_digest(&first), parameters_digest(&second));
        second.insert("ocr_mode".to_owned(), "ocr".to_owned());
        assert_ne!(parameters_digest(&first), parameters_digest(&second));
    }
}
