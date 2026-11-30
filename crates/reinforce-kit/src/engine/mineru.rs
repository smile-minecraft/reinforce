//! The `mineru` engine: MinerU 4.0.10 in a pinned, offline-only environment.
//!
//! The environment is built at `engines/mineru` from a fully hashed lock that is
//! compiled into this crate; the model files live at `models/mineru/models` at a
//! pinned upstream revision, with every file's size and SHA-256 compiled in.
//! Installing is the only step that downloads anything, and it is the only step
//! that may use the network. Parsing always runs through [`crate::runner`] with
//! `offline: true`: models are read-only (only MinerU's own lock directory is
//! writable), output goes to a staging directory, and the result is converted
//! and moved into `parsed/` by this process.
//!
//! Only `mineru-kit parse` is invoked, with arguments built from a whitelist.
//! Remote parsing (`--remote`, `--remote-url`, `--api-key`) and any URL are
//! rejected before the child starts.
//!
//! The lock was generated with the pinned uv and is reproducible with:
//!
//! ```text
//! printf 'mineru[torch]==4.0.10\n' > requirements.in
//! uv pip compile --universal --python-version 3.12 --generate-hashes \
//!     --no-header --no-annotate --no-emit-package jieba \
//!     -o mineru.lock requirements.in
//! ```
//!
//! `jieba` is omitted on purpose: PyPI publishes only a source archive, building
//! is disabled for every package (`--no-build`), and MinerU imports `jieba` only
//! in the optional doclib full-text index path, where the import is guarded.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::document::{self, Block, Chunk, ImageFile, Page, Warning};
use crate::engine::{
    self, Descriptor, DownloadStep, Engine, InstallPlan, InstallStep, MODEL_RECORD_FORMAT,
    ModelFile, ModelRecord, PageRange, ParseJob, Probe,
};
use crate::error::{Error, Result};
use crate::root::Root;
use crate::runner::{self, RunOutcome, RunSpec};

pub const LOCK: &str = include_str!("mineru.lock");

/// Python that the environment is built with. `uv` downloads exactly this
/// managed interpreter into `runtimes/python`.
pub const PYTHON: &str = "3.12.9";

/// Upstream model repository and the commit the files are pinned to.
pub const MODEL_REPO: &str = "opendatalab/MinerU-4_models_torch";
pub const MODEL_REVISION: &str = "5b0dc6a7012ecc77ab8db30fe9b899d61fbdc86e";
pub const MODEL_SOURCE: &str = "https://huggingface.co/opendatalab/MinerU-4_models_torch";
pub const MODEL_LICENSE: &str = "Apache-2.0";
pub const MODEL_LICENSE_URL: &str = "https://huggingface.co/opendatalab/MinerU-4_models_torch";

/// MinerU's directory name inside the model repository.
pub const MODEL_ROOT: &str = "MinerU-4_models_torch";

/// Parsing tier. `basic` runs the small layout/OCR models in-process; the VLM
/// tiers are not verified for offline use in this build, so they are not
/// offered.
pub const TIER: &str = "basic";

/// One parse may run this long before the whole process tree is stopped.
const PARSE_TIMEOUT: Duration = Duration::from_secs(60 * 30);
/// The middle JSON written by MinerU for one chunk is refused above this size.
const MAX_REPORT_BYTES: u64 = 256 * 1024 * 1024;
/// One extracted image is refused above this size.
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// All images of one chunk together are refused above this size.
const MAX_CHUNK_IMAGE_BYTES: u64 = 512 * 1024 * 1024;
/// MinerU's archive is refused above this size before it is opened.
const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct PinnedModel {
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Every file MinerU 4.0.10 needs for its torch small-model tier, pinned at
/// [`MODEL_REVISION`]. The hashes were taken from the repository at that commit;
/// a download is verified against them and refused otherwise.
pub const MODELS: [PinnedModel; 12] = [
    PinnedModel {
        path: "Layout/PP-DocLayoutV2/config.json",
        size: 3787,
        sha256: "18a696b54c64c4fa582afcd3a41407c4b65a99dc7ab187ad2fed8af8e4128ad8",
    },
    PinnedModel {
        path: "Layout/PP-DocLayoutV2/inference.yml",
        size: 1482,
        sha256: "93100e0fb2cd76b9d246a853deea85e191d8333b2cfca7be76e82e4c4ebfa819",
    },
    PinnedModel {
        path: "Layout/PP-DocLayoutV2/model.safetensors",
        size: 214_798_436,
        sha256: "e60f3725aeedc88fd319416ef166bda79171a41516a301c27cab9132dc2739d2",
    },
    PinnedModel {
        path: "Layout/PP-DocLayoutV2/preprocessor_config.json",
        size: 575,
        sha256: "56281a70c931a291dcaf653605fb4df713fd823f65e939aecd6005c26346a103",
    },
    PinnedModel {
        path: "MFR/pp_formulanet_plus_m/PP-FormulaNet_plus-M.pth",
        size: 617_465_525,
        sha256: "bd9d40fd9c7759805e93cb54f14f5e91448a80b14aadc2bfb25c4c948b2974e8",
    },
    PinnedModel {
        path: "MFR/pp_formulanet_plus_m/PP-FormulaNet_plus-M_inference.yml",
        size: 2_243_888,
        sha256: "e57ba132b657d08d52d6c19bee94f1eefe12190fddc23e9b1f6a54b8f31e051f",
    },
    PinnedModel {
        path: "OCR/paddleocr/ch_PP-OCRv6_small_rec_infer.safetensors",
        size: 21_204_736,
        sha256: "f65a332afe5aa663f0b9d5706f4ae8457b5b4058a842d5c1eb22df505c27d642",
    },
    PinnedModel {
        path: "OCR/paddleocr/ch_PP-OCRv6_tiny_det_infer.safetensors",
        size: 1_786_412,
        sha256: "cae3c88d2a9902fd0293e6b17990428f54bfa7ec98f800a4368e95423a754d16",
    },
    PinnedModel {
        path: "OCR/paddleocr/seal_PP-OCRv4_det_infer.pth",
        size: 14_506_268,
        sha256: "a7777ca66448ab90948ce5a3257e4c959d6eacf0489fbadd5133dbe8f89662ae",
    },
    PinnedModel {
        path: "Table/PP-LCNet_x1_0_table_cls.onnx",
        size: 6_776_877,
        sha256: "c84bf1d79c1c74d534b5b12adb14dd12151c42f7ae3e4be4f1042b830f80b949",
    },
    PinnedModel {
        path: "Table/slanet-plus.onnx",
        size: 7_758_650,
        sha256: "f74953de6868a1da7117407ef3a51ff877a97bad72e9368a857c8c274e1f5d69",
    },
    PinnedModel {
        path: "Table/unet.onnx",
        size: 8_335_007,
        sha256: "0ea48d3a17e35ef5c2e498a5e799566073234d39b1079ca21d9f4fafe73c6d20",
    },
];

/// MinerU only treats a model *directory* as ready when it carries this marker
/// file (its own downloader writes one). The pinned files are written without
/// it, so an install writes it too and the record verifies it.
pub const MODEL_COMPLETE_MARKER: &str = ".mineru_complete";

/// Directories of the pinned set that MinerU checks for the marker.
const MODEL_DIRECTORIES: [&str; 2] = ["Layout/PP-DocLayoutV2", "OCR/paddleocr"];

/// Every file an installation records: the pinned files plus the completion
/// markers MinerU expects in its model directories.
pub fn pinned_files() -> Vec<ModelFile> {
    let mut files: Vec<ModelFile> = MODELS
        .iter()
        .map(|model| ModelFile {
            path: format!("{MODEL_ROOT}/{}", model.path),
            sha256: model.sha256.to_owned(),
            size: model.size,
        })
        .collect();
    for directory in MODEL_DIRECTORIES {
        files.push(ModelFile {
            path: format!("{MODEL_ROOT}/{directory}/{MODEL_COMPLETE_MARKER}"),
            sha256: empty_sha256(),
            size: 0,
        });
    }
    files
}

fn empty_sha256() -> String {
    engine::hex(&Sha256::digest(b""))
}

const MODEL_BYTES: u64 = model_bytes();

const fn model_bytes() -> u64 {
    let mut total = 0u64;
    let mut index = 0usize;
    while index < MODELS.len() {
        total += MODELS[index].size;
        index += 1;
    }
    total
}

pub const DESCRIPTOR: Descriptor = Descriptor {
    name: "mineru",
    version: "4.0.10",
    summary: "MinerU 4.0.10 for scanned and complex PDFs; runs fully offline",
    homepage: "https://mineru.net/",
    license: "MinerU Open Source License (Apache-2.0 with additional terms; LicenseRef-MinerU-Open-Source-License)",
    license_url: "https://github.com/opendatalab/MinerU/blob/master/LICENSE.md",
    builtin: false,
    model_license: Some(MODEL_LICENSE),
    model_license_url: Some(MODEL_LICENSE_URL),
    model_dir: Some("models/mineru"),
    model_bytes: MODEL_BYTES,
};

pub struct Mineru;

impl Engine for Mineru {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    fn probe(&self, root: &Root) -> Probe {
        environment_probe(root, false)
    }

    fn verify(&self, root: &Root) -> Probe {
        environment_probe(root, true)
    }

    fn health(&self, root: &Root) -> Vec<String> {
        if !self.probe(root).ready {
            return Vec::new();
        }
        import_check(root).err().into_iter().collect()
    }

    fn inputs_sha256(&self, root: &Root) -> Result<String> {
        let record = engine::read_model_record(&models_dir(root))?.ok_or_else(|| {
            Error::Environment(
                "the MinerU models are not recorded as installed; run `reinforce-kit engine install mineru --yes`"
                    .to_owned(),
            )
        })?;
        Ok(record.inputs_sha256)
    }

    fn default_parameters(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("ocr_mode".to_owned(), "auto".to_owned()),
            ("tier".to_owned(), TIER.to_owned()),
        ])
    }

    fn install_plan(&self, _root: &Root) -> Result<InstallPlan> {
        engine::require_desktop_target(DESCRIPTOR.name)?;
        let packages = crate::python::count_lock(LOCK.as_bytes())?;
        let mut steps = vec![
            InstallStep::Tool { name: "uv" },
            InstallStep::Environment {
                name: DESCRIPTOR.name.to_owned(),
                python: PYTHON,
                lock: format!(
                    "MinerU {} lock ({} hashed requirement(s))",
                    DESCRIPTOR.version, packages
                ),
                packages,
            },
        ];
        for file in MODELS {
            steps.push(InstallStep::Download(DownloadStep {
                label: format!("model {MODEL_ROOT}/{}", file.path),
                url: model_url(file.path),
                sha256: file.sha256.to_owned(),
                size: file.size,
                destination: format!("models/mineru/models/{MODEL_ROOT}/{}", file.path),
                license: MODEL_LICENSE.to_owned(),
            }));
        }
        Ok(InstallPlan {
            engine: DESCRIPTOR.name.to_owned(),
            version: DESCRIPTOR.version.to_owned(),
            steps,
            download_bytes: MODEL_BYTES,
            notes: vec![
                format!(
                    "MinerU {} needs Python {PYTHON} and {packages} hashed package(s) (about 1.3 GB of wheels); the interpreter and the wheels are downloaded once through the pinned uv",
                    DESCRIPTOR.version
                ),
                "the lock omits jieba 0.42.1: PyPI publishes only a source archive, every package is installed wheel-only (--no-build), and MinerU imports jieba only in the optional doclib full-text index path".to_owned(),
                format!(
                    "models are {MODEL_LICENSE} and pinned at revision {MODEL_REVISION} ({} file(s), {:.0} MB)",
                    MODELS.len(),
                    MODEL_BYTES as f64 / (1024.0 * 1024.0)
                ),
                "parsing is always offline: the models are read-only for the engine and nothing is downloaded at parse time".to_owned(),
            ],
        })
    }

    fn after_install(&self, root: &Root, plan: &InstallPlan) -> Result<()> {
        let requested: BTreeMap<&str, &DownloadStep> = plan
            .downloads()
            .map(|download| (download.url.as_str(), download))
            .collect();
        if requested.len() != MODELS.len() {
            return Err(Error::Environment(
                "the MinerU install plan does not contain every pinned model".to_owned(),
            ));
        }
        let directory = models_dir(root);
        fs::create_dir_all(directory.join(".locks"))
            .map_err(|error| Error::io(directory.join(".locks").display(), error))?;
        for name in MODEL_DIRECTORIES {
            let marker = directory
                .join(MODEL_ROOT)
                .join(name)
                .join(MODEL_COMPLETE_MARKER);
            fs::write(&marker, b"").map_err(|error| Error::io(marker.display(), error))?;
        }
        let files = pinned_files();
        let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
        let record = ModelRecord {
            format: MODEL_RECORD_FORMAT,
            engine: DESCRIPTOR.name.to_owned(),
            version: DESCRIPTOR.version.to_owned(),
            revision: MODEL_REVISION.to_owned(),
            source: MODEL_SOURCE.to_owned(),
            license: MODEL_LICENSE.to_owned(),
            lock_sha256: lock_sha256.clone(),
            inputs_sha256: engine::model_inputs_sha256(&files, &lock_sha256),
            installed_at: reinforce_core::Timestamp::now().to_string(),
            files,
        };
        engine::write_model_record(&directory, &record)
    }

    fn parse(&self, job: &ParseJob<'_>, range: PageRange) -> Result<Chunk> {
        let verification = self.probe(job.root);
        if !verification.ready {
            return Err(Error::Environment(format!(
                "MinerU is not ready and parsing never downloads: {}. Run `reinforce-kit engine install mineru --yes` while online",
                verification.problems.join("; ")
            )));
        }
        let parameters = parse_parameters(job.parameters)?;
        let staging_root = job.root.path.join("tmp");
        fs::create_dir_all(&staging_root)
            .map_err(|error| Error::io(staging_root.display(), error))?;
        let staging = document::Staging::create(&staging_root, "mineru")?;
        let archive = staging.path.join("middle.zip");
        let arguments = parse_arguments(job.source, &archive, range, &parameters)?;
        engine::reject_remote(&arguments)?;
        let mut spec = RunSpec::new(
            kit_program(job.root),
            arguments,
            format!("mineru-{}", range.label()),
            PARSE_TIMEOUT,
            true,
        );
        spec.write_paths = vec![staging.path.clone(), models_dir(job.root).join(".locks")];
        let outcome = runner::run(job.root, job.sandbox, &spec)?;
        require_success(&outcome, range)?;
        let (pages, images, warnings) = convert_archive(&archive, range)?;
        Ok(Chunk {
            pages,
            images,
            isolation: outcome.isolation,
            warnings,
        })
    }
}

fn model_url(path: &str) -> String {
    format!("https://huggingface.co/{MODEL_REPO}/resolve/{MODEL_REVISION}/{path}")
}

/// The model directory MinerU uses as `MINERU_HOME/models`.
pub fn models_dir(root: &Root) -> PathBuf {
    root.path.join("models").join("mineru").join("models")
}

/// The console script the environment installs.
pub fn kit_program(root: &Root) -> PathBuf {
    let environment = engine::environment_dir(root, DESCRIPTOR.name);
    if cfg!(windows) {
        environment.join("Scripts").join("mineru-kit.exe")
    } else {
        environment.join("bin").join("mineru-kit")
    }
}

fn environment_probe(root: &Root, full: bool) -> Probe {
    let mut probe = Probe {
        installed: false,
        ready: false,
        problems: Vec::new(),
        notes: Vec::new(),
    };
    if let Err(error) = engine::require_desktop_target(DESCRIPTOR.name) {
        return Probe::missing(error.to_string());
    }
    let environment = engine::environment_dir(root, DESCRIPTOR.name);
    if !environment.join(crate::python::MANIFEST_FILE).is_file() {
        return Probe::missing(
            "engines/mineru is not installed; run `reinforce-kit engine install mineru --yes`",
        );
    }
    probe.installed = true;
    if !environment
        .join(crate::python::interpreter_path())
        .is_file()
    {
        probe.problems.push(format!(
            "{} is missing; the environment is damaged and must be rebuilt",
            environment
                .join(crate::python::interpreter_path())
                .display()
        ));
    }
    if !kit_program(root).is_file() {
        probe.problems.push(format!(
            "{} is missing; the environment does not provide mineru-kit",
            kit_program(root).display()
        ));
    }
    match fs::read(environment.join(crate::python::LOCK_COPY)) {
        Ok(copy) => {
            let recorded = engine::hex(&Sha256::digest(&copy));
            let expected = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            if recorded != expected {
                probe.problems.push(format!(
                    "the environment was built from a different lock (sha256 {recorded}, expected {expected}); reinstall MinerU"
                ));
            }
        }
        Err(_) => probe.problems.push(format!(
            "{} is missing; the environment was built without its lock copy",
            environment.join(crate::python::LOCK_COPY).display()
        )),
    }
    // The recorded distribution list must still match site-packages and the
    // lock: a wheel replaced by hand inside the environment is damage.
    probe.problems.extend(crate::python::verify_environment(
        root,
        DESCRIPTOR.name,
        LOCK.as_bytes(),
    ));
    let directory = models_dir(root);
    match engine::read_model_record(&directory) {
        Ok(None) => probe
            .problems
            .push("the MinerU models are not installed".to_owned()),
        Ok(Some(record)) => {
            let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            let expected_inputs = engine::model_inputs_sha256(&record.files, &lock_sha256);
            let mut recorded = record.files.clone();
            recorded.sort_by(|left, right| left.path.cmp(&right.path));
            let mut pinned = pinned_files();
            pinned.sort_by(|left, right| left.path.cmp(&right.path));
            if recorded != pinned {
                probe.problems.push(
                    "the model record does not match the pinned file list; reinstall MinerU"
                        .to_owned(),
                );
            } else if record.engine != DESCRIPTOR.name
                || record.version != DESCRIPTOR.version
                || record.revision != MODEL_REVISION
            {
                probe.problems.push(format!(
                    "the model record describes {} {} at revision {} instead of {} {} at {MODEL_REVISION}",
                    record.engine, record.version, record.revision, DESCRIPTOR.name, DESCRIPTOR.version
                ));
            } else if record.inputs_sha256 != expected_inputs {
                probe.problems.push(
                    "the model record does not match its own file list; reinstall MinerU"
                        .to_owned(),
                );
            } else if record.lock_sha256 != lock_sha256 {
                probe.problems.push(
                    "the model record was written for a different environment lock; reinstall MinerU"
                        .to_owned(),
                );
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
                    probe.notes.push(
                        "parse tier: basic (in-process layout and OCR models); the VLM tiers are not offered"
                            .to_owned(),
                    );
                }
            }
        }
        Err(error) => probe.problems.push(error.to_string()),
    }
    probe.ready = probe.problems.is_empty();
    if !probe.ready {
        probe.notes.push(
            "nothing is downloaded while parsing; repair with `reinforce-kit engine install mineru --yes`"
                .to_owned(),
        );
    }
    probe
}

/// Imports the package and the module that guards its `jieba` import, so a
/// verified environment is known to work without the excluded package. Runs
/// offline through the same runner as a parse.
fn import_check(root: &Root) -> std::result::Result<(), String> {
    let sandbox = crate::sandbox::Sandbox::detect(root);
    let spec = RunSpec::new(
        engine::environment_dir(root, DESCRIPTOR.name).join(crate::python::interpreter_path()),
        vec![
            "-c".to_owned(),
            "import mineru, docvortex; import mineru.doclib.core.fts; print('ok')".to_owned(),
        ],
        "mineru-import".to_owned(),
        Duration::from_secs(300),
        true,
    );
    let outcome = runner::run(root, &sandbox, &spec).map_err(|error| error.to_string())?;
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
    Err(format!("the environment cannot import MinerU: {detail}"))
}

/// The parameters this build accepts, validated and normalised. Everything else
/// is a usage error: an unknown flag must never reach the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseParameters {
    pub tier: String,
    pub ocr_mode: String,
}

pub fn parse_parameters(input: &BTreeMap<String, String>) -> Result<ParseParameters> {
    let mut parameters = ParseParameters {
        tier: TIER.to_owned(),
        ocr_mode: "auto".to_owned(),
    };
    for (key, value) in input {
        match key.as_str() {
            "ocr_mode" => {
                if !matches!(value.as_str(), "auto" | "txt" | "ocr") {
                    return Err(Error::Usage(format!(
                        "--ocr-mode `{value}` is not one of auto, txt or ocr"
                    )));
                }
                parameters.ocr_mode = value.clone();
            }
            "tier" => {
                if value != TIER {
                    return Err(Error::Usage(format!(
                        "--tier `{value}` is not supported; this build runs MinerU `{TIER}` offline (the VLM tiers are not verified)"
                    )));
                }
                parameters.tier = value.clone();
            }
            other => {
                return Err(Error::Usage(format!(
                    "unknown MinerU parameter `{other}`; this build accepts only ocr_mode and tier"
                )));
            }
        }
        if value.contains("://") {
            return Err(Error::Usage(format!(
                "parameter `{key}` carries a URL; MinerU parses locally only"
            )));
        }
    }
    Ok(parameters)
}

/// Builds `mineru-kit parse` argv from the whitelist.
pub fn parse_arguments(
    source: &Path,
    archive: &Path,
    range: PageRange,
    parameters: &ParseParameters,
) -> Result<Vec<String>> {
    if !source.is_absolute() {
        return Err(Error::Environment(format!(
            "{} is not an absolute path; MinerU is started from a run directory",
            source.display()
        )));
    }
    let arguments = vec![
        "parse".to_owned(),
        source.display().to_string(),
        "--output".to_owned(),
        archive.display().to_string(),
        "--format".to_owned(),
        "zip".to_owned(),
        "--tier".to_owned(),
        parameters.tier.clone(),
        "--ocr-mode".to_owned(),
        parameters.ocr_mode.clone(),
        "--pages".to_owned(),
        range.label(),
    ];
    engine::reject_remote(&arguments)?;
    Ok(arguments)
}

/// The last few non-empty lines of a child's error stream. MinerU prints a rich
/// traceback whose last line is often a fragment ("object is not an instance of
/// 'tuple'"), so the surrounding lines are kept too.
fn stderr_excerpt(text: &str, lines: usize) -> String {
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = tail.len().saturating_sub(lines);
    tail[start..].join("\n")
}

fn require_success(outcome: &RunOutcome, range: PageRange) -> Result<()> {
    if outcome.success {
        return Ok(());
    }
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
    } else {
        "failed"
    };
    let log = outcome
        .log
        .as_ref()
        .map(|path| format!("; full log: {}", path.display()))
        .unwrap_or_default();
    Err(Error::Environment(format!(
        "MinerU {why} on pages {} (exit {}){log}:\n{detail}",
        range.label(),
        outcome
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "none".to_owned())
    )))
}

/// A block as MinerU reported it, before images are materialised.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DraftBlock {
    kind: String,
    text: Option<String>,
    bbox: Option<[f64; 4]>,
    /// Engine-relative image references, in the order they appear (including
    /// `src` attributes inside HTML content).
    images: Vec<String>,
    confidence: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DraftPage {
    number: u32,
    width: Option<f64>,
    height: Option<f64>,
    blocks: Vec<DraftBlock>,
}

/// Converts MinerU's `docvortex.middle` 2.0 document into draft pages. Nothing
/// is filled in: a field MinerU did not report stays `None`, and a box that
/// cannot be normalised is dropped with a warning.
pub(crate) fn convert_middle_json(
    value: &Value,
    range: PageRange,
) -> Result<(Vec<DraftPage>, Vec<Warning>)> {
    let pages = value
        .get("pages")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Environment("MinerU returned no `pages` array".to_owned()))?;
    let sizes = page_sizes(value);
    let mut converted = Vec::new();
    let mut warnings = Vec::new();
    let mut expected = range.first;
    for page in pages {
        let index = page
            .get("page_idx")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                Error::Environment("a MinerU page has no numeric `page_idx`".to_owned())
            })?;
        let number = u32::try_from(index)
            .ok()
            .and_then(|index| index.checked_add(1))
            .ok_or_else(|| {
                Error::Environment(format!("MinerU page index {index} is out of range"))
            })?;
        if number != expected {
            return Err(Error::Environment(format!(
                "MinerU returned page {number} where {expected} was requested (range {})",
                range.label()
            )));
        }
        let size = sizes.get(&number).copied().flatten();
        let blocks = page
            .get("blocks")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .enumerate()
                    .map(|(position, block)| {
                        convert_block(block, number, position, size, &mut warnings)
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        converted.push(DraftPage {
            number,
            width: size.map(|(width, _)| width),
            height: size.map(|(_, height)| height),
            blocks,
        });
        expected += 1;
    }
    if expected != range.last + 1 {
        return Err(Error::Environment(format!(
            "MinerU returned {} page(s) for range {}",
            converted.len(),
            range.label()
        )));
    }
    Ok((converted, warnings))
}

fn convert_block(
    block: &Value,
    page: u32,
    position: usize,
    size: Option<(f64, f64)>,
    warnings: &mut Vec<Warning>,
) -> Result<DraftBlock> {
    let kind = block
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Environment(format!("page {page}: a MinerU block has no `type`")))?
        .to_owned();
    let bbox = match block.get("bbox") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let raw = value
                .as_array()
                .filter(|values| values.len() == 4)
                .and_then(|values| {
                    let mut numbers = [0.0f64; 4];
                    for (index, value) in values.iter().enumerate() {
                        numbers[index] = value.as_f64()?;
                    }
                    Some(numbers)
                })
                .ok_or_else(|| {
                    Error::Environment(format!(
                        "page {page}: MinerU block `{kind}` has an invalid bbox {value}"
                    ))
                })?;
            let (bbox, warning) = document::normalize_bbox(
                raw,
                size,
                &format!("page {page} block {position} `{kind}`"),
            );
            if let Some(reason) = warning {
                warnings.push(Warning::new(
                    Some(page),
                    Some(position),
                    "bbox",
                    Some(format!("{raw:?}")),
                    reason,
                ));
            }
            bbox
        }
    };
    let text = content_text(block);
    let mut images = Vec::new();
    if let Some(path) = image_path_of(block) {
        images.push(path.to_owned());
    }
    if let Some(text) = &text {
        for value in html_srcs(text) {
            if !images.contains(&value) {
                images.push(value);
            }
        }
    }
    Ok(DraftBlock {
        kind,
        text,
        bbox,
        images,
        confidence: None,
    })
}

/// Page sizes from the layout extension, keyed by 1-based page number.
fn page_sizes(value: &Value) -> BTreeMap<u32, Option<(f64, f64)>> {
    let mut sizes = BTreeMap::new();
    let pages = value
        .get("extensions")
        .and_then(|extensions| extensions.get("docvortex_layout"))
        .and_then(|layout| layout.get("pages"))
        .and_then(Value::as_array);
    for page in pages.into_iter().flatten() {
        let Some(index) = page.get("page_idx").and_then(Value::as_u64) else {
            continue;
        };
        let Ok(number) = u32::try_from(index) else {
            continue;
        };
        let width = page.get("width_pt").and_then(Value::as_f64);
        let height = page.get("height_pt").and_then(Value::as_f64);
        let size = match (width, height) {
            (Some(width), Some(height))
                if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 =>
            {
                Some((width, height))
            }
            _ => None,
        };
        sizes.insert(number + 1, size);
    }
    sizes
}

/// Text of a block: inline spans are concatenated, nested blocks are joined with
/// a newline so a caption and its body stay readable.
fn content_text(value: &Value) -> Option<String> {
    match value.get("content") {
        Some(Value::String(text)) => non_empty(text),
        Some(Value::Array(items)) => {
            let mut inline = String::new();
            let mut parts: Vec<String> = Vec::new();
            for item in items {
                match item.get("content") {
                    Some(Value::String(text)) => inline.push_str(text),
                    Some(Value::Array(_)) => {
                        if !inline.trim().is_empty() {
                            parts.push(std::mem::take(&mut inline));
                        } else {
                            inline.clear();
                        }
                        if let Some(nested) = content_text(item) {
                            parts.push(nested);
                        }
                    }
                    _ => {}
                }
            }
            if !inline.trim().is_empty() {
                parts.push(inline);
            }
            non_empty(&parts.join("\n"))
        }
        _ => None,
    }
}

fn non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn image_path_of(value: &Value) -> Option<&str> {
    if let Some(path) = value.get("image_path").and_then(Value::as_str) {
        return Some(path);
    }
    value
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .find_map(image_path_of)
}

/// Byte spans of the value inside every `src="..."` or `src='...'` attribute.
fn html_src_spans(text: &str) -> Vec<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index + 4 < bytes.len() {
        if bytes[index..index + 3].eq_ignore_ascii_case(b"src") {
            let mut cursor = index + 3;
            while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'=' {
                cursor += 1;
                while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
                    cursor += 1;
                }
                if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                    let quote = bytes[cursor];
                    let start = cursor + 1;
                    let mut end = start;
                    while end < bytes.len() && bytes[end] != quote {
                        end += 1;
                    }
                    if end < bytes.len() {
                        if let Ok(value) = std::str::from_utf8(&bytes[start..end]) {
                            spans.push((start, end, value.to_owned()));
                        }
                        index = end + 1;
                        continue;
                    }
                }
            }
        }
        index += 1;
    }
    spans
}

fn html_srcs(text: &str) -> Vec<String> {
    html_src_spans(text)
        .into_iter()
        .map(|(_, _, value)| value)
        .filter(|value| !value.is_empty())
        .collect()
}

/// Replaces accepted image references in HTML with their document paths and
/// blanks the rest, so no link points outside the document.
fn rewrite_html_images(
    text: &str,
    mapping: &BTreeMap<String, String>,
    rejected: &mut Vec<String>,
) -> String {
    let spans = html_src_spans(text);
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, value) in spans {
        out.push_str(&text[cursor..start]);
        match mapping.get(&value) {
            Some(path) => out.push_str(path),
            None => {
                if !rejected.contains(&value) {
                    rejected.push(value);
                }
            }
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// True for a reference that is a relative file path the archive could contain.
fn safe_engine_image(path: &str) -> bool {
    if path.is_empty()
        || path.contains('\\')
        || path.contains("://")
        || path.starts_with('/')
        || path.starts_with("data:")
        || path.starts_with("file:")
    {
        return false;
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() || candidate.has_root() {
        return false;
    }
    !path.split('/').any(|part| part == ".." || part == ".")
        && document::validate_image_name(
            candidate
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(""),
        )
        .is_ok()
}

/// Reads `middle_json.json` and every referenced image out of the archive
/// MinerU wrote, and builds the pages of one chunk. Images stay in memory; the
/// caller writes them into the cache and the document.
pub fn convert_archive(
    archive: &Path,
    range: PageRange,
) -> Result<(Vec<Page>, Vec<ImageFile>, Vec<Warning>)> {
    let file = fs::File::open(archive).map_err(|error| Error::io(archive.display(), error))?;
    let metadata =
        fs::symlink_metadata(archive).map_err(|error| Error::io(archive.display(), error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "MinerU's archive at {} is not a regular file",
            archive.display()
        )));
    }
    if metadata.len() > MAX_ARCHIVE_BYTES {
        return Err(Error::Environment(format!(
            "MinerU's archive at {} is {} bytes, above the {MAX_ARCHIVE_BYTES}-byte limit",
            archive.display(),
            metadata.len()
        )));
    }
    let mut zip = zip::ZipArchive::new(file).map_err(|error| {
        Error::Environment(format!(
            "MinerU did not write a readable archive to {}: {error}",
            archive.display()
        ))
    })?;
    let middle = read_zip_entry(&mut zip, "middle_json.json", MAX_REPORT_BYTES)?;
    let value: Value = serde_json::from_slice(&middle).map_err(|error| {
        Error::Environment(format!("MinerU wrote an invalid middle JSON: {error}"))
    })?;
    let (drafts, mut warnings) = convert_middle_json(&value, range)?;

    // Materialise every referenced image once, with a generated name.
    let mut mapping: BTreeMap<String, String> = BTreeMap::new();
    let mut images = Vec::new();
    let mut total_bytes = 0u64;
    for page in &drafts {
        let mut index = 0usize;
        for (position, block) in page.blocks.iter().enumerate() {
            for reference in &block.images {
                if mapping.contains_key(reference) {
                    continue;
                }
                if !safe_engine_image(reference) {
                    warnings.push(Warning::new(
                        Some(page.number),
                        Some(position),
                        "image",
                        Some(reference.clone()),
                        "reference is remote, absolute or escapes the archive; removed",
                    ));
                    continue;
                }
                let extension = Path::new(reference)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .ok_or_else(|| {
                        Error::Environment(format!(
                            "page {}: MinerU image `{reference}` has no extension",
                            page.number
                        ))
                    })?;
                let name = document::image_file_name(page.number, index, extension)?;
                index += 1;
                let bytes = read_zip_entry(&mut zip, reference, MAX_IMAGE_BYTES)?;
                total_bytes = total_bytes.saturating_add(bytes.len() as u64);
                if total_bytes > MAX_CHUNK_IMAGE_BYTES {
                    return Err(Error::Environment(format!(
                        "MinerU's images for pages {} exceed the {MAX_CHUNK_IMAGE_BYTES}-byte chunk limit",
                        range.label()
                    )));
                }
                mapping.insert(
                    reference.clone(),
                    format!("{}/{}", document::IMAGE_DIR, name),
                );
                images.push(ImageFile { name, bytes });
            }
        }
    }

    let mut pages = Vec::with_capacity(drafts.len());
    for page in drafts {
        let mut blocks = Vec::with_capacity(page.blocks.len());
        for (position, draft) in page.blocks.into_iter().enumerate() {
            let mut rejected = Vec::new();
            let text = draft
                .text
                .map(|text| rewrite_html_images(&text, &mapping, &mut rejected));
            for value in rejected {
                warnings.push(Warning::new(
                    Some(page.number),
                    Some(position),
                    "image",
                    Some(value),
                    "reference is remote, absolute or escapes the archive; removed",
                ));
            }
            let mut referenced = Vec::new();
            for reference in &draft.images {
                if let Some(path) = mapping.get(reference) {
                    if !referenced.contains(path) {
                        referenced.push(path.clone());
                    }
                }
            }
            blocks.push(Block {
                kind: draft.kind,
                text,
                bbox: draft.bbox,
                images: referenced,
                confidence: draft.confidence,
            });
        }
        pages.push(Page {
            page: page.number,
            width: page.width,
            height: page.height,
            needs_ocr: false,
            blocks,
        });
    }
    // The same reference can be rejected once while materialising and once
    // while rewriting the text; record it once.
    let mut seen = BTreeSet::new();
    warnings.retain(|warning| {
        seen.insert((
            warning.page,
            warning.block,
            warning.field.clone(),
            warning.value.clone(),
        ))
    });
    Ok((pages, images, warnings))
}

fn read_zip_entry<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>> {
    if name.contains('\\') || name.starts_with('/') || name.contains("..") {
        return Err(Error::Environment(format!(
            "MinerU archive entry `{name}` is not a safe relative path"
        )));
    }
    let mut entry = zip.by_name(name).map_err(|error| {
        Error::Environment(format!(
            "MinerU's archive does not contain `{name}`: {error}"
        ))
    })?;
    if entry.size() > limit {
        return Err(Error::Environment(format!(
            "MinerU's `{name}` is {} bytes, above the {limit}-byte limit",
            entry.size()
        )));
    }
    // The declared size is untrusted: read at most one byte past the limit and
    // fail if the stream is longer.
    let mut bytes = Vec::with_capacity(entry.size().min(limit) as usize);
    entry
        .by_ref()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Environment(format!("cannot read MinerU's `{name}`: {error}")))?;
    if bytes.len() as u64 > limit {
        return Err(Error::Environment(format!(
            "MinerU's `{name}` exceeds the {limit}-byte limit"
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        serde_json::json!({
            "metadata": {
                "file_suffix": "pdf",
                "producer": {"name": "mineru", "version": "4.0.10"}
            },
            "extensions": {
                "docvortex_layout": {
                    "version": 1,
                    "pages": [
                        {"page_idx": 0, "width_pt": 595.2, "height_pt": 841.9},
                        {"page_idx": 1, "width_pt": 595.2, "height_pt": 841.9}
                    ]
                }
            },
            "pages": [
                {
                    "page_idx": 0,
                    "blocks": [
                        {
                            "type": "paragraph_title",
                            "index": 0,
                            "bbox": [0.07, 0.044, 0.563, 0.077],
                            "content": [{"type": "text", "content": "臨床護理模擬試題 第1頁"}],
                            "level": 2
                        },
                        {
                            "type": "text",
                            "index": 1,
                            "bbox": [0.068, 0.112, 0.626, 0.364],
                            "content": [
                                {"type": "text", "content": "靜脈注射藥物外滲時，" },
                                {"type": "text", "content": "最優先的處置為何？" }
                            ]
                        },
                        {
                            "type": "image",
                            "index": 2,
                            "bbox": [0.092, 0.411, 0.566, 0.643],
                            "content": [
                                {
                                    "type": "image_caption",
                                    "index": 0,
                                    "bbox": [0.059, 0.043, 0.456, 0.073],
                                    "content": [{"type": "text", "content": "圖一"}]
                                },
                                {
                                    "type": "image_body",
                                    "index": 1,
                                    "bbox": [0.092, 0.411, 0.566, 0.643],
                                    "image_path": "images/page_0_image_1.jpg",
                                    "content": ""
                                }
                            ]
                        }
                    ]
                },
                {
                    "page_idx": 1,
                    "blocks": []
                }
            ],
            "is_full_document": true,
            "schema": "docvortex.middle",
            "schema_version": "2.0"
        })
    }

    fn archive(directory: &Path, middle: &Value, images: &[(&str, &[u8])]) -> PathBuf {
        let path = directory.join("middle.zip");
        let file = fs::File::create(&path).expect("create archive");
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("middle_json.json", zip::write::SimpleFileOptions::default())
            .expect("start");
        std::io::Write::write_all(
            &mut writer,
            serde_json::to_string(middle).unwrap().as_bytes(),
        )
        .expect("write");
        for (name, bytes) in images {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("start");
            std::io::Write::write_all(&mut writer, bytes).expect("write");
        }
        writer.finish().expect("finish");
        path
    }

    #[test]
    fn the_embedded_lock_is_complete_and_documents_its_exception() {
        let packages =
            crate::python::count_lock(LOCK.as_bytes()).expect("every requirement has a hash");
        assert!(packages > 100, "{packages}");
        assert!(
            !LOCK
                .lines()
                .any(|line| line.trim_start().starts_with("jieba")),
            "jieba must stay out of the lock"
        );
        assert!(LOCK.contains("--no-emit-package jieba"));
        assert!(LOCK.contains("uv pip compile --universal"));
        assert!(LOCK.contains("--exclude-newer 2026-10-06T00:00:00Z"));
        assert!(LOCK.contains("--require-hashes --no-build"));
        assert!(LOCK.contains("doclib/core/fts.py"));
        assert!(
            LOCK.contains("docvortex==0.5."),
            "the lock must stay on the docvortex line that MinerU 4.0.10 supports"
        );
    }

    #[test]
    fn the_plan_pins_every_model_and_the_environment() {
        let root = Root {
            path: PathBuf::from("/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        };
        let plan = Mineru.install_plan(&root).expect("plan");
        assert!(plan.download_bytes > 800 * 1024 * 1024);
        assert_eq!(plan.downloads().count(), MODELS.len());
        for download in plan.downloads() {
            assert!(
                download.url.starts_with("https://huggingface.co/"),
                "{}",
                download.url
            );
            assert_eq!(download.sha256.len(), 64);
            assert!(download.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(download.size > 0);
            assert!(
                download
                    .destination
                    .starts_with("models/mineru/models/MinerU-4_models_torch/")
            );
        }
        let total: u64 = MODELS.iter().map(|model| model.size).sum();
        assert_eq!(total, MODEL_BYTES);
        assert!(
            plan.steps
                .iter()
                .any(|step| matches!(step, InstallStep::Tool { name: "uv" }))
        );
        assert!(
            plan.steps
                .iter()
                .any(|step| matches!(step, InstallStep::Environment { .. }))
        );
    }

    #[test]
    fn middle_json_is_converted_without_inventing_fields() {
        let range = PageRange::new(1, 2).expect("range");
        let (pages, warnings) = convert_middle_json(&sample(), range).expect("converted");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(pages.len(), 2);
        let page = &pages[0];
        assert_eq!(page.number, 1);
        assert_eq!(page.width, Some(595.2));
        assert_eq!(page.blocks.len(), 3);
        assert_eq!(page.blocks[0].kind, "paragraph_title");
        assert_eq!(
            page.blocks[0].text.as_deref(),
            Some("臨床護理模擬試題 第1頁")
        );
        assert_eq!(
            page.blocks[1].text.as_deref(),
            Some("靜脈注射藥物外滲時，最優先的處置為何？")
        );
        assert_eq!(page.blocks[2].kind, "image");
        assert_eq!(page.blocks[2].text.as_deref(), Some("圖一"));
        assert_eq!(
            page.blocks[2].images,
            vec!["images/page_0_image_1.jpg".to_owned()]
        );
        assert!(page.blocks.iter().all(|block| block.confidence.is_none()));
        assert!(pages[1].blocks.is_empty());
    }

    #[test]
    fn pages_outside_the_requested_range_are_refused() {
        assert!(convert_middle_json(&sample(), PageRange::new(1, 1).expect("range")).is_err());
        assert!(convert_middle_json(&sample(), PageRange::new(2, 2).expect("range")).is_err());
    }

    #[test]
    fn bbox_rounding_errors_are_clamped_and_broken_boxes_dropped_with_warnings() {
        let mut value = sample();
        value["pages"][0]["blocks"] = serde_json::json!([
            {
                "type": "text",
                "index": 0,
                "bbox": [-0.002, 0.1, 1.003, 0.4],
                "content": [{"type": "text", "content": "clamped"}]
            },
            {
                "type": "text",
                "index": 1,
                "bbox": [59.52, 84.19, 297.6, 336.76],
                "content": [{"type": "text", "content": "page units"}]
            },
            {
                "type": "text",
                "index": 2,
                "bbox": [0.5, 0.5, 0.5, 0.6],
                "content": [{"type": "text", "content": "degenerate"}]
            }
        ]);
        let (pages, warnings) =
            convert_middle_json(&value, PageRange::new(1, 2).expect("range")).expect("converted");
        let blocks = &pages[0].blocks;
        assert_eq!(blocks[0].bbox, Some([0.0, 0.1, 1.0, 0.4]));
        assert!((blocks[1].bbox.expect("converted")[0] - 0.1).abs() < 1e-9);
        assert_eq!(blocks[2].bbox, None);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|warning| warning.field == "bbox"
            && warning.value.as_deref() == Some("[-0.002, 0.1, 1.003, 0.4]")));
        assert!(warnings.iter().any(|warning| warning.block == Some(2)));
    }

    #[test]
    fn html_images_are_materialised_rewritten_and_bounded() {
        let mut value = sample();
        value["pages"][0]["blocks"] = serde_json::json!([{
            "type": "table",
            "index": 0,
            "bbox": [0.1, 0.1, 0.9, 0.9],
            "content": "<table><tr><td><img src=\"images/page_0_table_image_2_1.jpg\"/></td>                        <td><img src=\"images/page_0_table_image_2_2.jpg\"/></td>                        <td><img src=\"https://example.com/x.png\"/></td>                        <td><img src=\"../escape.png\"/></td></tr></table>"
        }]);
        let directory = tempfile::tempdir().expect("temp dir");
        let path = archive(
            directory.path(),
            &value,
            &[
                ("images/page_0_table_image_2_1.jpg", b"one"),
                ("images/page_0_table_image_2_2.jpg", b"two"),
            ],
        );
        let (pages, images, warnings) =
            convert_archive(&path, PageRange::new(1, 2).expect("range")).expect("converted");
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].name, "page-0001-00.jpg");
        assert_eq!(images[1].name, "page-0001-01.jpg");
        assert_eq!(images[0].bytes, b"one");
        let text = pages[0].blocks[0].text.as_deref().expect("text");
        assert!(text.contains("images/page-0001-00.jpg"), "{text}");
        assert!(text.contains("images/page-0001-01.jpg"), "{text}");
        assert!(!text.contains("page_0_table_image"), "{text}");
        assert!(!text.contains("example.com"), "remote src removed: {text}");
        assert!(
            !text.contains("escape.png"),
            "traversal src removed: {text}"
        );
        assert_eq!(
            pages[0].blocks[0].images,
            vec![
                "images/page-0001-00.jpg".to_owned(),
                "images/page-0001-01.jpg".to_owned()
            ]
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.iter().all(|warning| warning.field == "image"));
    }

    #[test]
    fn an_entry_longer_than_the_limit_is_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = archive(directory.path(), &sample(), &[("big.bin", b"0123456789")]);
        let file = fs::File::open(&path).expect("open");
        let mut zip = zip::ZipArchive::new(file).expect("zip");
        assert!(read_zip_entry(&mut zip, "big.bin", 10).is_ok());
        assert!(read_zip_entry(&mut zip, "big.bin", 9).is_err());
    }

    #[test]
    fn only_local_parse_arguments_are_built() {
        let base = std::env::temp_dir().join("reinforce-kit-parse-test");
        let source = base.join("sources").join("exam.pdf");
        let zip = base.join("run").join("middle.zip");
        let range = PageRange::new(3, 7).expect("range");
        let parameters =
            parse_parameters(&BTreeMap::from([("ocr_mode".to_owned(), "ocr".to_owned())]))
                .expect("parameters");
        let arguments = parse_arguments(&source, &zip, range, &parameters).expect("arguments");
        let joined = arguments.join(" ");
        assert!(
            joined.starts_with(&format!("parse {}", source.display())),
            "{joined}"
        );
        assert!(
            joined.contains(&format!("--output {}", zip.display())),
            "{joined}"
        );
        assert!(joined.contains("--format zip"));
        assert!(joined.contains("--tier basic"));
        assert!(joined.contains("--ocr-mode ocr"));
        assert!(joined.contains("--pages 3-7"));
        assert!(!joined.contains("--remote"));
        assert!(engine::reject_remote(&arguments).is_ok());
        assert!(parse_arguments(Path::new("relative.pdf"), &zip, range, &parameters).is_err());
    }

    #[test]
    fn unknown_parameters_and_urls_are_refused() {
        for bad in [
            BTreeMap::from([("tier".to_owned(), "standard".to_owned())]),
            BTreeMap::from([("remote".to_owned(), "true".to_owned())]),
            BTreeMap::from([("ocr_mode".to_owned(), "https://example.com".to_owned())]),
            BTreeMap::from([("ocr_mode".to_owned(), "guessing".to_owned())]),
        ] {
            assert!(parse_parameters(&bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse_parameters(&BTreeMap::new())
                .expect("defaults")
                .ocr_mode,
            "auto"
        );
    }

    #[test]
    fn a_missing_middle_json_is_an_error() {
        let directory = tempfile::tempdir().expect("temp dir");
        let archive = directory.path().join("empty.zip");
        let file = fs::File::create(&archive).expect("create archive");
        zip::ZipWriter::new(file).finish().expect("finish");
        let error = convert_archive(&archive, PageRange::new(1, 1).expect("range"))
            .expect_err("missing middle json");
        assert!(error.to_string().contains("middle_json.json"), "{error}");
    }

    #[test]
    fn stderr_excerpts_keep_the_last_lines() {
        let text = "line one\nline two\n\nlast line\n";
        assert_eq!(stderr_excerpt(text, 2), "line two\nlast line");
        assert_eq!(stderr_excerpt(text, 10), "line one\nline two\nlast line");
        assert_eq!(stderr_excerpt("", 3), "");
    }

    #[test]
    fn the_archive_is_read_and_images_are_materialised() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = archive(
            directory.path(),
            &sample(),
            &[("images/page_0_image_1.jpg", b"jpeg bytes")],
        );
        let (pages, images, _warnings) =
            convert_archive(&path, PageRange::new(1, 2).expect("range")).expect("converted");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].name, "page-0001-00.jpg");
        assert_eq!(images[0].bytes, b"jpeg bytes");
        assert_eq!(
            pages[0].blocks[2].images,
            vec!["images/page-0001-00.jpg".to_owned()]
        );
        assert_eq!(pages[0].width, Some(595.2));
    }
}
