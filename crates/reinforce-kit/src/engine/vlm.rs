//! Vision-language engines: `paddleocr-vl` and `glm-ocr`.
//!
//! Both engines read a page image with a pinned 0.9B vision-language model and
//! write one report per chunk. They share the runtime — transformers 5.24.1 on
//! torch 2.15.0, built from a single fully hashed lock — and differ only in the
//! model files they are pinned to, the prompt and the transformers class that
//! loads them. The shared frame lives here; `paddleocr_vl.rs` and `glm_ocr.rs`
//! hold the per-engine constants and the [`crate::engine::Engine`] impl.
//!
//! Pages are rasterised with `pypdfium2` at a pinned DPI and handed to the
//! model one at a time; the model's text for a page becomes the blocks of that
//! page, split on the paragraph boundaries the model itself reports. Neither
//! engine has a layout model in the pinned set (PaddleOCR-VL's PP-DocLayoutV2
//! and GLM-OCR's PP-DocLayoutV3 are Paddle inference programs, which would mean
//! a second runtime), so blocks carry no coordinates: `bbox` is `null` and the
//! page keeps the size the PDF reports. That is a real limitation of these two
//! engines, not a value the converter guessed.
//!
//! Parsing is always offline and always local. Installing is the only step that
//! may use the network. Every child runs through [`crate::runner`] with
//! `offline: true`, `HF_HUB_OFFLINE=1` and `TRANSFORMERS_OFFLINE=1`, the model
//! directory given as a path, and a cleared environment, so a missing model is
//! an error instead of a download. The hosted services these models are
//! published with are never reachable: [`CLOUD_ENV`] names every variable that
//! would point a client at one, [`check_cloud_environment`] refuses a child
//! spec that carries one, [`engine::reject_remote`] refuses a URL or a remote
//! option in argv, and the driver re-checks its own environment before it loads
//! a weight.
//!
//! No repository code is executed: the pinned files are weights, tokenizers and
//! processor configuration only, and the transformers version in the
//! environment provides the model classes. There is no `trust_remote_code`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::document::{self, Block, Chunk, ImageFile, Page, Warning};
use crate::engine::{
    self, Descriptor, DownloadStep, InstallPlan, InstallStep, MODEL_RECORD_FORMAT, ModelFile,
    ModelRecord, PageRange, ParseJob, Probe, convert,
};
use crate::error::{Error, Result};
use crate::root::Root;
use crate::runner::{self, RunOutcome, RunSpec};

/// The runtime both engines install. One lock, two environments: the wheels do
/// not differ, only the model files do.
pub const LOCK: &str = include_str!("vlm.lock");

/// The driver compiled into this crate and written into the run directory.
pub const DRIVER: &str = include_str!("vlm_driver.py");

/// Python that both environments are built with. `uv` downloads exactly this
/// managed interpreter into `runtimes/python`.
pub const PYTHON: &str = "3.12.9";

/// The transformers release both engines run. Named in the install summary and
/// part of the descriptor, so a report says which runtime read the page.
pub const TRANSFORMERS: &str = "5.24.1";

/// One page of a 0.9B model on CPU takes minutes; a 40-page chunk of a slow
/// machine still fits.
const PARSE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// The report holds text and page sizes only, so the limit is generous but
/// bounded.
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

/// DPI a page is rasterised at before the model sees it.
pub const DEFAULT_DPI: u32 = 200;
pub const MIN_DPI: u32 = 96;
pub const MAX_DPI: u32 = 400;

/// Tokens one page may generate.
pub const DEFAULT_MAX_TOKENS: u32 = 2048;
pub const MIN_MAX_TOKENS: u32 = 128;
pub const MAX_MAX_TOKENS: u32 = 8192;

/// The report format the driver writes and this module reads.
pub const REPORT_FORMAT: u32 = 1;
const REPORT_FILE: &str = "report.json";
const DRIVER_FILE: &str = "vlm_driver.py";

/// Every variable that would point one of these stacks at a hosted service.
///
/// The runner clears the environment before a child starts, so these cannot
/// reach a parse through inheritance; the list exists so the guarantee is a
/// checked property of the spec instead of an assumption about the runner, and
/// so the driver refuses as well if one ever appears.
pub static CLOUD_ENV: [&str; 11] = [
    "GLM_API_KEY",
    "GLM_BASE_URL",
    "GLM_OCR_API_KEY",
    "GLM_OCR_BASE_URL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "PADDLEOCR_ACCESS_TOKEN",
    "PADDLEOCR_SERVER_URL",
    "ZAI_API_KEY",
    "ZHIPUAI_API_KEY",
    "ZHIPUAI_BASE_URL",
];

/// One file of a pinned model set.
#[derive(Debug, Clone, Copy)]
pub struct PinnedModel {
    /// Path inside the repository, which is also where the file is installed.
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// The sum of a pinned set, for the descriptor and the install summary.
pub const fn model_bytes(models: &[PinnedModel]) -> u64 {
    let mut total = 0u64;
    let mut index = 0usize;
    while index < models.len() {
        total += models[index].size;
        index += 1;
    }
    total
}

/// Everything that differs between the two engines.
pub struct Spec {
    pub descriptor: Descriptor,
    /// Root-relative directory the model files are installed into.
    pub model_dir: &'static str,
    /// The family the driver selects, which fixes the transformers class.
    pub family: &'static str,
    /// What the model is asked for each page. Never a URL, never a service.
    pub prompt: &'static str,
    pub repo: &'static str,
    /// Commit the files are pinned to; the URLs name it, not a branch.
    pub commit: &'static str,
    /// One revision string for the model record.
    pub revision: &'static str,
    pub source: &'static str,
    pub model_license: &'static str,
    pub model_license_url: &'static str,
    pub models: &'static [PinnedModel],
    /// [`model_bytes`] of `models`, computed at compile time.
    pub model_bytes: u64,
    pub wheel_gaps: &'static [engine::MissingWheel],
    /// How the hosted variant of this engine is named in diagnostics.
    pub cloud_service: &'static str,
}

impl Spec {
    pub fn model_url(&self, path: &str) -> String {
        format!(
            "https://huggingface.co/{repo}/resolve/{commit}/{path}",
            repo = self.repo,
            commit = self.commit
        )
    }

    /// Every file an installation records, relative to the model directory.
    pub fn pinned_files(&self) -> Vec<ModelFile> {
        self.models
            .iter()
            .map(|model| ModelFile {
                path: model.path.to_owned(),
                sha256: model.sha256.to_owned(),
                size: model.size,
            })
            .collect()
    }

    pub fn models_dir(&self, root: &Root) -> PathBuf {
        root.path.join(self.model_dir)
    }

    /// The interpreter of the engine environment; the driver is not a console
    /// script, so no wrapper is installed.
    pub fn program(&self, root: &Root) -> PathBuf {
        engine::environment_dir(root, self.descriptor.name).join(crate::python::interpreter_path())
    }
}

/// One engine's shared behaviour. The two engine modules wrap this and expose
/// it through [`Engine`].
pub struct Vlm {
    spec: &'static Spec,
}

impl Vlm {
    pub const fn new(spec: &'static Spec) -> Self {
        Self { spec }
    }

    pub fn spec(&self) -> &'static Spec {
        self.spec
    }

    pub fn probe(&self, root: &Root) -> Probe {
        environment_probe(self.spec, root, false)
    }

    pub fn verify(&self, root: &Root) -> Probe {
        environment_probe(self.spec, root, true)
    }

    pub fn health(&self, root: &Root) -> Vec<String> {
        if !self.probe(root).ready {
            return Vec::new();
        }
        import_check(self.spec, root).err().into_iter().collect()
    }

    pub fn inputs_sha256(&self, root: &Root) -> Result<String> {
        let record = engine::read_model_record(&self.spec.models_dir(root))?.ok_or_else(|| {
            Error::Environment(format!(
                "the {} models are not recorded as installed; run `reinforce-kit engine install {} --yes`",
                self.spec.descriptor.name, self.spec.descriptor.name
            ))
        })?;
        Ok(record.inputs_sha256)
    }

    pub fn default_parameters(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("dpi".to_owned(), DEFAULT_DPI.to_string()),
            ("max_tokens".to_owned(), DEFAULT_MAX_TOKENS.to_string()),
        ])
    }

    pub fn install_plan(&self, _root: &Root) -> Result<InstallPlan> {
        let spec = self.spec;
        engine::require_wheel_target(spec.descriptor.name, spec.wheel_gaps)?;
        let packages = crate::python::count_lock(LOCK.as_bytes())?;
        let mut steps = vec![
            InstallStep::Tool { name: "uv" },
            InstallStep::Environment {
                name: spec.descriptor.name.to_owned(),
                python: PYTHON,
                lock: format!(
                    "transformers {TRANSFORMERS} runtime lock ({packages} hashed requirement(s))"
                ),
                packages,
            },
        ];
        for file in spec.models {
            steps.push(InstallStep::Download(DownloadStep {
                label: format!("model {path}", path = file.path),
                url: spec.model_url(file.path),
                sha256: file.sha256.to_owned(),
                size: file.size,
                destination: format!("{dir}/{path}", dir = spec.model_dir, path = file.path),
                license: spec.model_license.to_owned(),
            }));
        }
        Ok(InstallPlan {
            engine: spec.descriptor.name.to_owned(),
            version: spec.descriptor.version.to_owned(),
            steps,
            download_bytes: spec.model_bytes,
            notes: vec![
                format!(
                    "the runtime is Python {PYTHON} with transformers {TRANSFORMERS}, torch 2.15.0 and torchvision 0.29.1 from one hashed lock ({packages} package(s)); on Linux the PyPI torch wheel is the CUDA build and pulls the nvidia-* runtime with it",
                ),
                format!(
                    "models are the {repo} files at commit {commit} ({count} file(s), {mb:.0} MB) and nothing else: {license}",
                    repo = spec.repo,
                    commit = spec.commit,
                    count = spec.models.len(),
                    mb = spec.model_bytes as f64 / (1024.0 * 1024.0),
                    license = spec.model_license
                ),
                "no layout model is pinned: the engine reads whole pages, so blocks carry no coordinates; the two-stage layout pipeline these models are published with is Paddle inference code and is not installed".to_owned(),
                format!(
                    "parsing is always offline and local: the model directory is passed as a path, HF_HUB_OFFLINE=1 and TRANSFORMERS_OFFLINE=1 stop the Hub client, and {} is never enabled",
                    spec.cloud_service
                ),
            ],
        })
    }

    pub fn after_install(&self, root: &Root, plan: &InstallPlan) -> Result<()> {
        let spec = self.spec;
        if plan.downloads().count() != spec.models.len() {
            return Err(Error::Environment(format!(
                "the {} install plan contains {} download(s) but the pinned set has {}",
                spec.descriptor.name,
                plan.downloads().count(),
                spec.models.len()
            )));
        }
        let directory = spec.models_dir(root);
        fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
        let files = spec.pinned_files();
        let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
        let record = ModelRecord {
            format: MODEL_RECORD_FORMAT,
            engine: spec.descriptor.name.to_owned(),
            version: spec.descriptor.version.to_owned(),
            revision: spec.revision.to_owned(),
            source: spec.source.to_owned(),
            license: spec.model_license.to_owned(),
            lock_sha256: lock_sha256.clone(),
            inputs_sha256: engine::model_inputs_sha256(&files, &lock_sha256),
            installed_at: reinforce_core::Timestamp::now().to_string(),
            files,
        };
        engine::write_model_record(&directory, &record)
    }

    pub fn parse(&self, job: &ParseJob<'_>, range: PageRange) -> Result<Chunk> {
        let spec = self.spec;
        let verification = self.probe(job.root);
        if !verification.ready {
            return Err(Error::Environment(format!(
                "{} is not ready and parsing never downloads: {}. Run `reinforce-kit engine install {} --yes` while online",
                spec.descriptor.name,
                verification.problems.join("; "),
                spec.descriptor.name
            )));
        }
        let parameters = parse_parameters(spec, job.parameters)?;
        let staging_root = job.root.path.join("tmp");
        fs::create_dir_all(&staging_root)
            .map_err(|error| Error::io(staging_root.display(), error))?;
        let staging = document::Staging::create(&staging_root, spec.descriptor.name)?;
        let driver = staging.path.join(DRIVER_FILE);
        fs::write(&driver, DRIVER).map_err(|error| Error::io(driver.display(), error))?;
        let report = staging.path.join(REPORT_FILE);
        let models = spec.models_dir(job.root);
        let arguments = parse_arguments(
            spec,
            &models,
            job.source,
            &driver,
            &report,
            range,
            &parameters,
        )?;
        engine::reject_remote(&arguments)?;
        let mut run = RunSpec::new(
            spec.program(job.root),
            arguments,
            format!("{}-{}", spec.descriptor.name, range.label()),
            PARSE_TIMEOUT,
            true,
        );
        run.write_paths = vec![staging.path.clone()];
        let cache = staging.path.join("hf-home");
        run = run
            .with_env("HF_HOME", cache.display().to_string())
            .with_env("HF_HUB_OFFLINE", "1")
            .with_env("TRANSFORMERS_OFFLINE", "1")
            .with_env("HF_HUB_DISABLE_TELEMETRY", "1")
            .with_env("DO_NOT_TRACK", "1")
            .with_env("PYTHONDONTWRITEBYTECODE", "1");
        check_cloud_environment(spec, &run.extra_env)?;
        let outcome = runner::run(job.root, job.sandbox, &run)?;
        if !outcome.success {
            return Err(run_error(spec, &outcome, range, None));
        }
        if !report.is_file() {
            return Err(run_error(spec, &outcome, range, Some(&report)));
        }
        let (pages, images, warnings) = convert_report(&report, range, spec, &parameters)?;
        Ok(Chunk {
            pages,
            images,
            isolation: outcome.isolation,
            warnings,
        })
    }
}

/// Imports what a parse needs, so a verified environment is known to work
/// before a page is handed to it. Runs offline through the same runner.
fn import_check(spec: &Spec, root: &Root) -> std::result::Result<(), String> {
    let sandbox = crate::sandbox::Sandbox::detect(root);
    let run = RunSpec::new(
        spec.program(root),
        vec![
            "-c".to_owned(),
            "import transformers, torch, torchvision, pypdfium2, PIL; print('ok')".to_owned(),
        ],
        format!("{}-import", spec.descriptor.name),
        Duration::from_secs(600),
        true,
    );
    let outcome = runner::run(root, &sandbox, &run).map_err(|error| error.to_string())?;
    if outcome.success {
        return Ok(());
    }
    let detail = outcome
        .stderr_tail
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("no diagnostic");
    Err(format!(
        "the environment cannot import the {} runtime: {detail}",
        spec.descriptor.name
    ))
}

fn environment_probe(spec: &Spec, root: &Root, full: bool) -> Probe {
    let mut probe = Probe {
        installed: false,
        ready: false,
        problems: Vec::new(),
        notes: Vec::new(),
    };
    if let Err(error) = engine::require_wheel_target(spec.descriptor.name, spec.wheel_gaps) {
        return Probe::missing(error.to_string());
    }
    let environment = engine::environment_dir(root, spec.descriptor.name);
    if !environment.join(crate::python::MANIFEST_FILE).is_file() {
        return Probe::missing(format!(
            "engines/{} is not installed; run `reinforce-kit engine install {} --yes`",
            spec.descriptor.name, spec.descriptor.name
        ));
    }
    probe.installed = true;
    let interpreter = spec.program(root);
    if !interpreter.is_file() {
        probe.problems.push(format!(
            "{} is missing; the environment is damaged and must be rebuilt",
            interpreter.display()
        ));
    }
    match fs::read(environment.join(crate::python::LOCK_COPY)) {
        Ok(copy) => {
            let recorded = engine::hex(&Sha256::digest(&copy));
            let expected = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            if recorded != expected {
                probe.problems.push(format!(
                    "the environment was built from a different lock (sha256 {recorded}, expected {expected}); reinstall {}",
                    spec.descriptor.name
                ));
            }
        }
        Err(_) => probe.problems.push(format!(
            "{} is missing; the environment was built without its lock copy",
            environment.join(crate::python::LOCK_COPY).display()
        )),
    }
    probe.problems.extend(crate::python::verify_environment(
        root,
        spec.descriptor.name,
        LOCK.as_bytes(),
    ));
    let directory = spec.models_dir(root);
    match engine::read_model_record(&directory) {
        Ok(None) => probe.problems.push(format!(
            "the {} models are not installed",
            spec.descriptor.name
        )),
        Ok(Some(record)) => {
            let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            let expected_inputs = engine::model_inputs_sha256(&record.files, &lock_sha256);
            let mut recorded = record.files.clone();
            recorded.sort_by(|left, right| left.path.cmp(&right.path));
            let mut pinned = spec.pinned_files();
            pinned.sort_by(|left, right| left.path.cmp(&right.path));
            if recorded != pinned {
                probe.problems.push(format!(
                    "the model record does not match the pinned file list; reinstall {}",
                    spec.descriptor.name
                ));
            } else if record.engine != spec.descriptor.name
                || record.version != spec.descriptor.version
                || record.revision != spec.revision
            {
                probe.problems.push(format!(
                    "the model record describes {} {} at revision {} instead of {} {} at {}",
                    record.engine,
                    record.version,
                    record.revision,
                    spec.descriptor.name,
                    spec.descriptor.version,
                    spec.revision
                ));
            } else if record.inputs_sha256 != expected_inputs {
                probe.problems.push(format!(
                    "the model record does not match its own file list; reinstall {}",
                    spec.descriptor.name
                ));
            } else if record.lock_sha256 != lock_sha256 {
                probe.problems.push(format!(
                    "the model record was written for a different environment lock; reinstall {}",
                    spec.descriptor.name
                ));
            } else if full {
                let verified = engine::verify_models(&directory, &record);
                probe.problems.extend(verified.problems);
            } else {
                for file in &record.files {
                    let path = directory.join(&file.path);
                    match fs::metadata(&path) {
                        Ok(metadata) if metadata.is_file() && metadata.len() == file.size => {}
                        Ok(metadata) if metadata.is_file() => probe.problems.push(format!(
                            "{} is {} bytes, expected {}",
                            file.path,
                            metadata.len(),
                            file.size
                        )),
                        _ => probe.problems.push(format!("{} is missing", file.path)),
                    }
                }
                if probe.problems.is_empty() {
                    probe.notes.push(
                        "model files are checked by size here; `engine verify` and every parse re-hash them"
                            .to_owned(),
                    );
                    probe.notes.push(format!(
                        "parse pipeline: {} {} on transformers {TRANSFORMERS}, whole pages, no layout model",
                        spec.descriptor.name, spec.descriptor.version
                    ));
                }
            }
        }
        Err(error) => probe.problems.push(error.to_string()),
    }
    probe.ready = probe.problems.is_empty();
    if !probe.ready {
        probe.notes.push(format!(
            "nothing is downloaded while parsing; repair with `reinforce-kit engine install {} --yes`",
            spec.descriptor.name
        ));
    }
    probe
}

/// The parameters this build accepts, validated and normalised. Everything else
/// is a usage error: an unknown flag must never reach the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseParameters {
    pub dpi: u32,
    pub max_tokens: u32,
}

pub fn parse_parameters(spec: &Spec, input: &BTreeMap<String, String>) -> Result<ParseParameters> {
    let mut parameters = ParseParameters {
        dpi: DEFAULT_DPI,
        max_tokens: DEFAULT_MAX_TOKENS,
    };
    for (key, value) in input {
        if let Some(name) = cloud_parameter(key, value) {
            return Err(Error::Usage(format!(
                "parameter `{name}` would use {service}; {} parses locally only and rejects remote options",
                spec.descriptor.name,
                service = spec.cloud_service
            )));
        }
        match key.as_str() {
            "dpi" => {
                parameters.dpi = number(key, value, MIN_DPI, MAX_DPI)?;
            }
            "max_tokens" => {
                parameters.max_tokens = number(key, value, MIN_MAX_TOKENS, MAX_MAX_TOKENS)?;
            }
            other => {
                return Err(Error::Usage(format!(
                    "unknown {} parameter `{other}`; this build accepts only dpi and max_tokens",
                    spec.descriptor.name
                )));
            }
        }
    }
    Ok(parameters)
}

/// `Some(name)` when a parameter names a remote service instead of a value.
///
/// A cloud option must be refused by name: reporting it as an unknown parameter
/// would suggest that a different spelling works.
fn cloud_parameter(key: &str, value: &str) -> Option<String> {
    let lowered = key.to_ascii_lowercase();
    let remote_key = matches!(
        lowered.as_str(),
        "remote"
            | "remote_url"
            | "remote-url"
            | "api_key"
            | "api-key"
            | "apikey"
            | "base_url"
            | "base-url"
            | "endpoint"
            | "server"
            | "server_url"
            | "server-url"
            | "token"
            | "access_token"
    ) || lowered.contains("remote")
        || lowered.contains("api_key")
        || lowered.contains("base_url")
        || lowered.contains("server");
    let remote_value = value.contains("://")
        || value.to_ascii_lowercase().starts_with("http:")
        || value.to_ascii_lowercase().starts_with("https:");
    (remote_key || remote_value).then(|| key.to_owned())
}

fn number(key: &str, value: &str, minimum: u32, maximum: u32) -> Result<u32> {
    let parsed = value.parse::<u32>().map_err(|_| {
        Error::Usage(format!(
            "parameter `{key}` is `{value}`, which is not a whole number"
        ))
    })?;
    if !(minimum..=maximum).contains(&parsed) {
        return Err(Error::Usage(format!(
            "parameter `{key}` is {parsed}, outside {minimum}..={maximum}"
        )));
    }
    Ok(parsed)
}

/// Refuses a child spec that carries a variable [`CLOUD_ENV`] names.
pub fn check_cloud_environment(spec: &Spec, environment: &[(String, String)]) -> Result<()> {
    let present: Vec<&str> = environment
        .iter()
        .filter(|(name, _)| CLOUD_ENV.contains(&name.as_str()))
        .map(|(name, _)| name.as_str())
        .collect();
    if present.is_empty() {
        return Ok(());
    }
    Err(Error::Environment(format!(
        "{} is configured with {}, which would point {service} at a hosted service; remove it and parse again",
        spec.descriptor.name,
        present.join(", "),
        service = spec.cloud_service
    )))
}

/// Builds the driver argv from the whitelist.
pub fn parse_arguments(
    spec: &Spec,
    models: &Path,
    source: &Path,
    driver: &Path,
    report: &Path,
    range: PageRange,
    parameters: &ParseParameters,
) -> Result<Vec<String>> {
    if !source.is_absolute() {
        return Err(Error::Environment(format!(
            "{} is not an absolute path; the driver is started from a run directory",
            source.display()
        )));
    }
    if !driver.is_absolute() || !report.is_absolute() || !models.is_absolute() {
        return Err(Error::Environment(
            "the driver, the report and the model directory must be passed as absolute paths"
                .to_owned(),
        ));
    }
    let arguments = vec![
        driver.display().to_string(),
        "--family".to_owned(),
        spec.family.to_owned(),
        "--models".to_owned(),
        models.display().to_string(),
        "--source".to_owned(),
        source.display().to_string(),
        "--output".to_owned(),
        report.display().to_string(),
        "--pages".to_owned(),
        range.label(),
        "--dpi".to_owned(),
        parameters.dpi.to_string(),
        "--max-tokens".to_owned(),
        parameters.max_tokens.to_string(),
        "--prompt".to_owned(),
        spec.prompt.to_owned(),
    ];
    engine::reject_remote(&arguments)?;
    // `--models` above is resolved by the caller; keep the whitelist honest by
    // refusing anything that is not one of the flags this build builds.
    for argument in &arguments {
        if argument.starts_with('-')
            && !matches!(
                argument.as_str(),
                "--family"
                    | "--models"
                    | "--source"
                    | "--output"
                    | "--pages"
                    | "--dpi"
                    | "--max-tokens"
                    | "--prompt"
            )
        {
            return Err(Error::Environment(format!(
                "`{argument}` is not part of the driver command line"
            )));
        }
    }
    Ok(arguments)
}

fn stderr_excerpt(text: &str, lines: usize) -> String {
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = tail.len().saturating_sub(lines);
    tail[start..].join("\n")
}

fn run_error(spec: &Spec, outcome: &RunOutcome, range: PageRange, report: Option<&Path>) -> Error {
    let excerpt = stderr_excerpt(&outcome.stderr_tail, 12);
    let detail = if excerpt.is_empty() {
        "no diagnostic".to_owned()
    } else {
        excerpt
    };
    let why = if outcome.timed_out {
        "timed out; the whole process tree was stopped"
    } else if outcome.cancelled {
        "was interrupted; the whole process tree was stopped"
    } else if outcome.output_limit_exceeded {
        "wrote more than the output limit and was stopped"
    } else if outcome.success {
        "exited successfully but produced no report"
    } else {
        "failed"
    };
    let missing = report
        .map(|path| format!("; expected {}", path.display()))
        .unwrap_or_default();
    let log = outcome
        .log
        .as_ref()
        .map(|path| format!("; full log: {}", path.display()))
        .unwrap_or_default();
    Error::Environment(format!(
        "{} {why} on pages {} (exit {}){missing}{log}:\n{detail}",
        spec.descriptor.name,
        range.label(),
        outcome
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "none".to_owned())
    ))
}

/// The report the driver writes: one entry per page of the requested range.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    format: u32,
    family: String,
    dpi: u32,
    #[serde(rename = "max_tokens")]
    max_tokens: u32,
    pages: Vec<ReportPage>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportPage {
    page: u32,
    width: f64,
    height: f64,
    text: String,
}

/// Converts the driver's report into pages, images and warnings.
///
/// The report must cover exactly the requested range and name the family and
/// parameters the engine asked for: a report written for another engine or
/// another resolution would be cached under the wrong key.
pub fn convert_report(
    report: &Path,
    range: PageRange,
    spec: &Spec,
    parameters: &ParseParameters,
) -> Result<(Vec<Page>, Vec<ImageFile>, Vec<Warning>)> {
    let value = convert::read_json(report, MAX_REPORT_BYTES, spec.descriptor.name)?;
    let report: Report = serde_json::from_value(value).map_err(|error| {
        Error::Environment(format!(
            "{} wrote a report this build cannot read: {error}",
            spec.descriptor.name
        ))
    })?;
    if report.format != REPORT_FORMAT {
        return Err(Error::Environment(format!(
            "{} wrote report format {}; this build reads {REPORT_FORMAT}",
            spec.descriptor.name, report.format
        )));
    }
    if report.family != spec.family {
        return Err(Error::Environment(format!(
            "{} wrote a report for family `{}` instead of `{}`",
            spec.descriptor.name, report.family, spec.family
        )));
    }
    if report.dpi != parameters.dpi || report.max_tokens != parameters.max_tokens {
        return Err(Error::Environment(format!(
            "{} wrote a report for dpi {} and {} token(s) instead of dpi {} and {}",
            spec.descriptor.name,
            report.dpi,
            report.max_tokens,
            parameters.dpi,
            parameters.max_tokens
        )));
    }
    if report.pages.len() != range.count() as usize {
        return Err(Error::Environment(format!(
            "{} reported {} page(s) for range {}, which covers {}",
            spec.descriptor.name,
            report.pages.len(),
            range.label(),
            range.count()
        )));
    }
    let mut pages = Vec::with_capacity(report.pages.len());
    let mut warnings = Vec::new();
    for (position, page) in report.pages.iter().enumerate() {
        let expected = range.first + position as u32;
        if page.page != expected {
            return Err(Error::Environment(format!(
                "{} returned page {} where page {expected} was expected; the report is out of order",
                spec.descriptor.name, page.page
            )));
        }
        if !page.width.is_finite()
            || !page.height.is_finite()
            || page.width <= 0.0
            || page.height <= 0.0
        {
            return Err(Error::Environment(format!(
                "{} reported an unusable page box {}x{} for page {}",
                spec.descriptor.name, page.width, page.height, page.page
            )));
        }
        let blocks: Vec<Block> = text_blocks(&page.text)
            .into_iter()
            .map(|(kind, text)| Block {
                kind,
                text: Some(text),
                // No layout model is pinned: the model reports text, not boxes.
                bbox: None,
                images: Vec::new(),
                confidence: None,
            })
            .collect();
        if blocks.is_empty() {
            // OCR already ran; an empty page is what the model read, not a gap.
            warnings.push(Warning::new(
                Some(page.page),
                None,
                "text",
                None,
                format!(
                    "{} returned no text for page {}",
                    spec.descriptor.name, page.page
                ),
            ));
        }
        pages.push(Page {
            page: page.page,
            width: Some(page.width),
            height: Some(page.height),
            needs_ocr: false,
            blocks,
        });
    }
    Ok((pages, Vec::new(), warnings))
}

/// Splits the text a model produced for one page into blocks.
///
/// The models report a whole page as one text: paragraphs separated by a blank
/// line, tables as HTML or as a piped grid, formulas delimited by `$$`.
/// Paragraph boundaries become blocks, and a block is a `table` or a `formula`
/// when the model wrote one. The text itself is kept as reported — converting
/// it further would be this crate's guess, not the model's output.
pub fn text_blocks(text: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut table: Option<Vec<String>> = None;
    for raw in text.lines() {
        let line = raw.trim_end();
        let lowered = line.trim_start().to_ascii_lowercase();
        if let Some(mut collected) = table.take() {
            collected.push(line.to_owned());
            if lowered.contains("</table>") {
                push_block(&mut blocks, &mut collected);
            } else {
                table = Some(collected);
            }
            continue;
        }
        if lowered.starts_with("<table") {
            push_block(&mut blocks, &mut lines);
            let mut collected = vec![line.to_owned()];
            if lowered.contains("</table>") {
                push_block(&mut blocks, &mut collected);
            } else {
                table = Some(collected);
            }
            continue;
        }
        if line.trim().is_empty() {
            push_block(&mut blocks, &mut lines);
            continue;
        }
        lines.push(line.to_owned());
    }
    if let Some(mut collected) = table {
        push_block(&mut blocks, &mut collected);
    }
    push_block(&mut blocks, &mut lines);
    blocks
}

fn push_block(blocks: &mut Vec<(String, String)>, lines: &mut Vec<String>) {
    let text = lines.join("\n").trim().to_owned();
    lines.clear();
    if text.is_empty() {
        return;
    }
    let kind = block_kind(&text).to_owned();
    blocks.push((kind, text));
}

fn block_kind(text: &str) -> &'static str {
    let lowered = text.trim_start().to_ascii_lowercase();
    if lowered.starts_with("<table") || is_piped_table(text) {
        "table"
    } else if lowered.starts_with("$$")
        || lowered.starts_with("\\[")
        || lowered.starts_with("<formula")
    {
        "formula"
    } else {
        "text"
    }
}

/// A piped table: at least two rows, every row opening with `|`, and a
/// separator row of dashes and colons.
fn is_piped_table(text: &str) -> bool {
    let rows: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if rows.len() < 2 || !rows.iter().all(|row| row.starts_with('|')) {
        return false;
    }
    rows.iter().skip(1).any(|row| {
        row.chars()
            .all(|character| matches!(character, '|' | '-' | ':' | ' '))
            && row.contains('-')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_lock_pins_the_runtime_and_documents_its_generation() {
        let packages = crate::python::count_lock(LOCK.as_bytes()).expect("hashes");
        assert!(packages > 50, "{packages}");
        assert!(LOCK.contains("transformers==5.24.1"));
        assert!(LOCK.contains("torch==2.15.0"));
        assert!(LOCK.contains("torchvision==0.29.1"));
        assert!(LOCK.contains("pypdfium2==5.15.2"));
        assert!(LOCK.contains("uv pip compile --universal"));
        assert!(LOCK.contains("--exclude-newer 2026-11-30T00:00:00Z"));
        assert!(LOCK.contains("--require-hashes --no-build"));
        assert!(!LOCK.contains("trust_remote_code"));
    }

    #[test]
    fn the_driver_refuses_a_cloud_environment_before_it_loads_weights() {
        assert!(DRIVER.contains("CLOUD_VARIABLES"));
        assert!(DRIVER.contains("refuse_cloud_environment"));
        // The file is the source of the list in Rust, so the two cannot drift.
        for name in CLOUD_ENV {
            assert!(
                DRIVER.contains(&format!("\"{name}\"")),
                "the driver does not name {name}"
            );
        }
        assert!(DRIVER.contains("local_files_only=True"));
        // The comment in the driver may name it; the call may not pass it.
        assert!(!DRIVER.contains("trust_remote_code=True"));
        assert!(!DRIVER.contains("trust_remote_code = True"));
    }

    #[test]
    fn text_blocks_split_paragraphs_tables_and_formulas() {
        let blocks = text_blocks(
            "第一段文字\n仍然屬於第一段\n\n第二段\n\n| 藥物 | 症狀 |\n| --- | --- |\n| 氯化鈣 | 壞死 |\n\n$$\nx^2\n$$\n\n<table><tr><td>a</td></tr></table>",
        );
        let kinds: Vec<&str> = blocks.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["text", "text", "table", "formula", "table"],
            "{blocks:?}"
        );
        assert_eq!(blocks[0].1, "第一段文字\n仍然屬於第一段");
        assert_eq!(blocks[1].1, "第二段");
        assert!(blocks[2].1.starts_with("| 藥物"));
        assert_eq!(blocks[3].1, "$$\nx^2\n$$");
        assert_eq!(blocks[4].1, "<table><tr><td>a</td></tr></table>");
        assert!(text_blocks("   \n\n  ").is_empty());
    }

    #[test]
    fn a_paragraph_that_opens_a_table_flushes_the_text_before_it() {
        let blocks =
            text_blocks("題幹在表格之前\n<table>\n<tr><td>a</td></tr>\n</table>\n表格之後");
        let kinds: Vec<&str> = blocks.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, vec!["text", "table", "text"], "{blocks:?}");
        assert_eq!(blocks[1].1, "<table>\n<tr><td>a</td></tr>\n</table>");
    }

    #[test]
    fn cloud_options_are_refused_by_name() {
        let spec: &'static Spec = &super::super::glm_ocr::SPEC;
        for bad in [
            ("api_key", "abc"),
            ("remote", "yes"),
            ("base_url", "https://api.z.ai"),
            ("server_url", "127.0.0.1:8000"),
            ("endpoint", "https://example.test"),
        ] {
            let input = BTreeMap::from([(bad.0.to_owned(), bad.1.to_owned())]);
            let error = parse_parameters(spec, &input).expect_err("a cloud option is refused");
            let message = error.to_string();
            assert!(
                message.contains("parses locally only"),
                "{bad:?}: {message}"
            );
        }
        // A value that looks like an endpoint is refused even under a harmless
        // name, and the message names the hosted service.
        let input = BTreeMap::from([("prompt".to_owned(), "https://api.z.ai/x".to_owned())]);
        assert!(parse_parameters(spec, &input).is_err());
    }

    #[test]
    fn parameters_are_validated_and_normalised() {
        let spec: &'static Spec = &super::super::paddleocr_vl::SPEC;
        let defaults = parse_parameters(spec, &BTreeMap::new()).expect("defaults");
        assert_eq!(defaults.dpi, DEFAULT_DPI);
        assert_eq!(defaults.max_tokens, DEFAULT_MAX_TOKENS);
        let tuned = parse_parameters(
            spec,
            &BTreeMap::from([
                ("dpi".to_owned(), "150".to_owned()),
                ("max_tokens".to_owned(), "512".to_owned()),
            ]),
        )
        .expect("tuned");
        assert_eq!(tuned.dpi, 150);
        assert_eq!(tuned.max_tokens, 512);
        for bad in [
            ("dpi", "0"),
            ("dpi", "100000"),
            ("dpi", "fast"),
            ("max_tokens", "0"),
            ("max_tokens", "100000"),
            ("ocr_mode", "auto"),
        ] {
            let input = BTreeMap::from([(bad.0.to_owned(), bad.1.to_owned())]);
            assert!(parse_parameters(spec, &input).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_child_spec_may_not_carry_a_cloud_variable() {
        let spec: &'static Spec = &super::super::glm_ocr::SPEC;
        assert!(check_cloud_environment(spec, &[]).is_ok());
        assert!(
            check_cloud_environment(spec, &[("HF_HUB_OFFLINE".to_owned(), "1".to_owned())]).is_ok()
        );
        let error =
            check_cloud_environment(spec, &[("ZAI_API_KEY".to_owned(), "secret".to_owned())])
                .expect_err("a cloud variable is refused");
        let message = error.to_string();
        assert!(message.contains("ZAI_API_KEY"), "{message}");
        assert!(message.contains("hosted service"), "{message}");
    }

    #[test]
    fn the_arguments_are_a_whitelist_with_no_url() {
        let spec: &'static Spec = &super::super::glm_ocr::SPEC;
        let parameters = parse_parameters(spec, &BTreeMap::new()).expect("defaults");
        // Absolute on every platform: the engine starts the driver from a run
        // directory, so a relative path is refused before it is used.
        let staging = std::env::temp_dir().join("kit-vlm-staging");
        let driver = staging.join("vlm_driver.py");
        let report = staging.join("report.json");
        let models = std::env::temp_dir().join("kit-vlm-models");
        let source = std::env::temp_dir()
            .join("kit-vlm-sources")
            .join("exam.pdf");
        let arguments = parse_arguments(
            spec,
            &models,
            &source,
            &driver,
            &report,
            PageRange::new(2, 3).expect("range"),
            &parameters,
        )
        .expect("arguments");
        assert_eq!(arguments[0], driver.display().to_string());
        let joined = arguments.join(" ");
        assert!(
            joined.contains(&format!("--models {}", models.display())),
            "{joined}"
        );
        assert!(
            joined.contains(&format!("--source {}", source.display())),
            "{joined}"
        );
        assert!(joined.contains("--family glm-ocr"), "{joined}");
        assert!(joined.contains("--pages 2-3"), "{joined}");
        assert!(joined.contains("--dpi 200"), "{joined}");
        assert!(joined.contains("--prompt Text Recognition:"), "{joined}");
        assert!(!joined.contains("://"), "{joined}");
        assert!(engine::reject_remote(&arguments).is_ok());
        // A relative source cannot be resolved from the run directory.
        assert!(
            parse_arguments(
                spec,
                &models,
                Path::new("sources/exam.pdf"),
                &driver,
                &report,
                PageRange::new(1, 1).expect("range"),
                &parameters
            )
            .is_err()
        );
        // Neither can a relative driver or model directory.
        let range = PageRange::new(1, 1).expect("range");
        assert!(
            parse_arguments(
                spec,
                &models,
                &source,
                Path::new("vlm_driver.py"),
                &report,
                range,
                &parameters
            )
            .is_err()
        );
        assert!(
            parse_arguments(
                spec,
                Path::new("models"),
                &source,
                &driver,
                &report,
                range,
                &parameters
            )
            .is_err()
        );
    }
}
