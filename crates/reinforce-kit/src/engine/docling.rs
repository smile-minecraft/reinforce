//! The `docling` engine: Docling 2.154.0 in a pinned, offline-only environment.
//!
//! The environment is built at `engines/docling` from a fully hashed lock that is
//! compiled into this crate. The model files live at
//! `models/docling/artifacts`, in the directory layout Docling itself expects, at
//! revisions pinned below with every file's size and SHA-256. Installing is the
//! only step that downloads anything; parsing always runs through
//! [`crate::runner`] with `offline: true`, the artifacts path pointing at the
//! pinned files and `HF_HUB_OFFLINE=1`, so a missing model is an error instead of
//! a download.
//!
//! Only `docling convert` is invoked, with arguments built from a whitelist.
//! `--enable-remote-services` is never passed (and `docling convert-remote`, the
//! cloud mode, is never reachable), and [`engine::reject_remote`] refuses any URL
//! or remote option before the child starts.
//!
//! The pinned set is the standard PDF pipeline only: the layout model, the
//! accurate TableFormer and RapidOCR's PP-OCRv6 detection/recognition models.
//! The code-formula, picture-classifier and VLM artifacts Docling can download
//! are not pinned, because the arguments this engine builds never enable code,
//! picture-classification or VLM enrichment.
//!
//! The lock was generated with the pinned uv and is reproducible with:
//!
//! ```text
//! printf 'docling==2.154.0\nonnxruntime<2\n' > requirements.in
//! uv pip compile --universal --python-version 3.12 --generate-hashes \
//!     --no-header --no-annotate --exclude-newer 2026-11-30T00:00:00Z \
//!     -o docling.lock requirements.in
//! ```
//!
//! Measured on an Apple M4 with 32 GiB of memory (macOS 26, APFS): the
//! environment is about 1.2 GB, the pinned models are 397 MB, and a scanned A4
//! page OCRs in roughly 25 seconds on CPU with a peak resident set of 2.0 GB.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::document::{self, Block, Chunk, ImageFile, Page, Warning};
use crate::engine::{
    self, Descriptor, DownloadStep, Engine, InstallPlan, InstallStep, MODEL_RECORD_FORMAT,
    ModelFile, ModelRecord, PageRange, ParseJob, Probe, convert,
};
use crate::error::{Error, Result};
use crate::root::Root;
use crate::runner::{self, RunOutcome, RunSpec};

pub const LOCK: &str = include_str!("docling.lock");

/// Python that the environment is built with. `uv` downloads exactly this
/// managed interpreter into `runtimes/python`.
pub const PYTHON: &str = "3.12.9";

/// One parse may run this long before the whole process tree is stopped. A
/// 40-page chunk of scanned pages takes about 17 minutes on the machine the
/// design note measured, so the deadline has room for a slower CPU.
const PARSE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// Docling's JSON for one chunk is refused above this size. Page images are
/// referenced, not embedded, so only the text and boxes are in here.
const MAX_REPORT_BYTES: u64 = 256 * 1024 * 1024;
/// One referenced image is refused above this size.
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// All images of one chunk together are refused above this size.
const MAX_CHUNK_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

/// One file of a pinned model set.
#[derive(Debug, Clone, Copy)]
pub struct PinnedModel {
    /// Path inside the repository.
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// One upstream repository with the files this engine uses from it.
#[derive(Debug, Clone, Copy)]
pub struct PinnedSource {
    /// Directory Docling expects below its artifacts path, e.g.
    /// `docling-project--docling-layout-heron`.
    pub directory: &'static str,
    /// `https://huggingface.co/<repo>/resolve/<commit>` or the equivalent
    /// release URL on ModelScope.
    pub base_url: &'static str,
    pub source: &'static str,
    pub revision: &'static str,
    pub license: &'static str,
    pub license_url: &'static str,
    pub files: &'static [PinnedModel],
}

/// The layout model: Docling's standard pipeline classifies page regions with
/// it. Torch weights, because the pipeline runs on torch either way.
pub const LAYOUT: PinnedSource = PinnedSource {
    directory: "docling-project--docling-layout-heron",
    base_url: "https://huggingface.co/docling-project/docling-layout-heron/resolve/8f39ad3c0b4c58e9c2d2c84a38465abf757272d8",
    source: "https://huggingface.co/docling-project/docling-layout-heron",
    revision: "8f39ad3c0b4c58e9c2d2c84a38465abf757272d8",
    license: "Apache-2.0",
    license_url: "https://huggingface.co/docling-project/docling-layout-heron",
    files: &[
        PinnedModel {
            path: "config.json",
            size: 3268,
            sha256: "fdea30805ce2f5666b147fca941dcdd27ad468e27d6ed21902207d3da056a97d",
        },
        PinnedModel {
            path: "model.safetensors",
            size: 171_658_996,
            sha256: "00333a43451945aaf89db8ca9c0a17e75d1537c17db60fdb91aa95f4c7929e0c",
        },
        PinnedModel {
            path: "preprocessor_config.json",
            size: 444,
            sha256: "cd38cd59999e7a95d68e487fbe5132df3d4e5c32a0836add57e6126ba0c4eaf1",
        },
    ],
};

/// The accurate TableFormer table-structure model. The `fast` weights are not
/// pinned: the arguments this engine builds always ask for `accurate`.
pub const TABLEFORMER: PinnedSource = PinnedSource {
    directory: "docling-project--docling-models",
    base_url: "https://huggingface.co/docling-project/docling-models/resolve/fc0f2d45e2218ea24bce5045f58a389aed16dc23",
    source: "https://huggingface.co/docling-project/docling-models",
    revision: "fc0f2d45e2218ea24bce5045f58a389aed16dc23",
    license: "CDLA-Permissive-2.0 and Apache-2.0",
    license_url: "https://huggingface.co/docling-project/docling-models",
    files: &[
        PinnedModel {
            path: "config.json",
            size: 41,
            sha256: "9c34024dc28ff47b75818f415e769809798c29bf9bde6f2ccc63a4acb62396d9",
        },
        PinnedModel {
            path: "model_artifacts/tableformer/accurate/tableformer_accurate.safetensors",
            size: 212_758_388,
            sha256: "2a7d6c924b3cd12fb99a09280ca9c33a89c5d60b93253617d2e088c1a40374d9",
        },
        PinnedModel {
            path: "model_artifacts/tableformer/accurate/tm_config.json",
            size: 7060,
            sha256: "984e122ceb8ccf84d84c9d2882f6f2302a44b4f1e577babd6289892c36f3cffd",
        },
    ],
};

/// RapidOCR's PP-OCRv6 checkpoints, at the release tag RapidOCR 3.10.0 reads
/// them from. Docling stores them in its own `RapidOcr` directory under the last
/// segment of each upstream path, so the paths below are the upstream paths and
/// [`model_path`] flattens them for the destination.
pub const RAPIDOCR: PinnedSource = PinnedSource {
    directory: "RapidOcr",
    base_url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0",
    source: "https://www.modelscope.cn/models/RapidAI/RapidOCR",
    revision: "v3.10.0",
    license: "Apache-2.0",
    license_url: "https://www.modelscope.cn/models/RapidAI/RapidOCR",
    files: &[
        PinnedModel {
            path: "onnx/PP-OCRv6/det/PP-OCRv6_det_small.onnx",
            size: 9_929_594,
            sha256: "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f",
        },
        PinnedModel {
            path: "onnx/PP-OCRv6/rec/PP-OCRv6_rec_small.onnx",
            size: 21_234_383,
            sha256: "6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884",
        },
        PinnedModel {
            path: "onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx",
            size: 585_532,
            sha256: "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c",
        },
        PinnedModel {
            path: "paddle/PP-OCRv6/rec/PP-OCRv6_rec_small/ppocrv6_dict.txt",
            size: 74_947,
            sha256: "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d",
        },
    ],
};

/// Every repository the install downloads from.
pub const MODEL_SOURCES: [PinnedSource; 3] = [LAYOUT, TABLEFORMER, RAPIDOCR];

/// The local file name of a pinned RapidOCR file. Docling names each artifact
/// after the last segment of its URL, so a nested path lands flat in
/// `RapidOcr/`.
fn rapidocr_local_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The path of a pinned file relative to the artifacts directory.
pub fn model_path(source: &PinnedSource, model: &PinnedModel) -> String {
    if source.directory == "RapidOcr" {
        format!("RapidOcr/{}", rapidocr_local_name(model.path))
    } else {
        format!("{}/{}", source.directory, model.path)
    }
}

const fn source_bytes(files: &[PinnedModel]) -> u64 {
    let mut total = 0u64;
    let mut index = 0usize;
    while index < files.len() {
        total += files[index].size;
        index += 1;
    }
    total
}

const fn all_bytes(sources: &[PinnedSource]) -> u64 {
    let mut total = 0u64;
    let mut index = 0usize;
    while index < sources.len() {
        total += source_bytes(sources[index].files);
        index += 1;
    }
    total
}

pub const MODEL_BYTES: u64 = all_bytes(&MODEL_SOURCES);

/// The revisions this build pins, as one string for the model record.
pub const MODEL_REVISION: &str = "docling-layout-heron@8f39ad3c0b4c58e9c2d2c84a38465abf757272d8,\
     docling-models@fc0f2d45e2218ea24bce5045f58a389aed16dc23,\
     RapidOCR@v3.10.0";

pub const MODEL_SOURCE: &str = "https://huggingface.co/docling-project/docling-layout-heron, \
     https://huggingface.co/docling-project/docling-models, \
     https://www.modelscope.cn/models/RapidAI/RapidOCR";

pub const MODEL_LICENSE: &str = "Apache-2.0 (docling-layout-heron, RapidOCR PP-OCRv6); CDLA-Permissive-2.0 and Apache-2.0 (docling-models)";
pub const MODEL_LICENSE_URL: &str = "https://huggingface.co/docling-project/docling-models";

pub const DESCRIPTOR: Descriptor = Descriptor {
    name: "docling",
    version: "2.154.0",
    summary: "Docling 2.154.0: PDF text layer, layout, tables and RapidOCR; runs fully offline",
    homepage: "https://github.com/docling-project/docling",
    license: "MIT",
    license_url: "https://github.com/docling-project/docling/blob/main/LICENSE",
    builtin: false,
    model_license: Some(MODEL_LICENSE),
    model_license_url: Some(MODEL_LICENSE_URL),
    model_dir: Some("models/docling"),
    model_bytes: MODEL_BYTES,
};

pub struct Docling;

impl Engine for Docling {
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
        let record = engine::read_model_record(&artifacts_dir(root))?.ok_or_else(|| {
            Error::Environment(
                "the Docling models are not recorded as installed; run `reinforce-kit engine install docling --yes`"
                    .to_owned(),
            )
        })?;
        Ok(record.inputs_sha256)
    }

    fn default_parameters(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("ocr_mode".to_owned(), "auto".to_owned()),
            ("table_mode".to_owned(), "accurate".to_owned()),
        ])
    }

    fn install_plan(&self, _root: &Root) -> Result<InstallPlan> {
        engine::require_torch_target(DESCRIPTOR.name)?;
        let packages = crate::python::count_lock(LOCK.as_bytes())?;
        let mut steps = vec![
            InstallStep::Tool { name: "uv" },
            InstallStep::Environment {
                name: DESCRIPTOR.name.to_owned(),
                python: PYTHON,
                lock: format!(
                    "Docling {} lock ({} hashed requirement(s))",
                    DESCRIPTOR.version, packages
                ),
                packages,
            },
        ];
        for source in MODEL_SOURCES {
            for file in source.files {
                steps.push(InstallStep::Download(DownloadStep {
                    label: format!("model {}", model_path(&source, file)),
                    url: format!("{}/{}", source.base_url, file.path),
                    sha256: file.sha256.to_owned(),
                    size: file.size,
                    destination: format!("models/docling/artifacts/{}", model_path(&source, file)),
                    license: source.license.to_owned(),
                }));
            }
        }
        Ok(InstallPlan {
            engine: DESCRIPTOR.name.to_owned(),
            version: DESCRIPTOR.version.to_owned(),
            steps,
            download_bytes: MODEL_BYTES,
            notes: vec![
                format!(
                    "Docling {} needs Python {PYTHON} and {packages} hashed package(s) (about 1.2 GB of wheels, torch and onnxruntime included); the interpreter and the wheels are downloaded once through the pinned uv",
                    DESCRIPTOR.version
                ),
                format!(
                    "models are pinned by content ({} file(s), {:.0} MB): layout and TableFormer from Hugging Face, PP-OCRv6 from ModelScope",
                    MODEL_SOURCES.iter().map(|source| source.files.len()).sum::<usize>(),
                    MODEL_BYTES as f64 / (1024.0 * 1024.0)
                ),
                "only the standard pipeline is pinned: code-formula, picture-classifier and VLM artifacts are never downloaded because the arguments never enable them".to_owned(),
                "parsing is always offline: HF_HUB_OFFLINE=1 and the artifacts path is read-only for the engine, so a missing model is an error instead of a download".to_owned(),
            ],
        })
    }

    fn after_install(&self, root: &Root, plan: &InstallPlan) -> Result<()> {
        let expected = pinned_file_count();
        if plan.downloads().count() != expected {
            return Err(Error::Environment(format!(
                "the Docling install plan contains {} download(s) but the pinned set has {expected}",
                plan.downloads().count()
            )));
        }
        let directory = artifacts_dir(root);
        fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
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
                "Docling is not ready and parsing never downloads: {}. Run `reinforce-kit engine install docling --yes` while online",
                verification.problems.join("; ")
            )));
        }
        let parameters = parse_parameters(job.parameters)?;
        let staging_root = job.root.path.join("tmp");
        fs::create_dir_all(&staging_root)
            .map_err(|error| Error::io(staging_root.display(), error))?;
        let staging = document::Staging::create(&staging_root, "docling")?;
        let output = staging.path.join("out");
        fs::create_dir_all(&output).map_err(|error| Error::io(output.display(), error))?;
        let arguments = parse_arguments(job.source, &output, range, &parameters)?;
        engine::reject_remote(&arguments)?;
        let artifacts = artifacts_dir(job.root);
        let mut spec = RunSpec::new(
            program(job.root),
            arguments,
            format!("docling-{}", range.label()),
            PARSE_TIMEOUT,
            true,
        );
        spec.write_paths = vec![staging.path.clone()];
        spec = spec
            .with_env("DOCLING_ARTIFACTS_PATH", artifacts.display().to_string())
            .with_env("HF_HUB_OFFLINE", "1")
            .with_env("HF_HUB_DISABLE_TELEMETRY", "1")
            .with_env("DO_NOT_TRACK", "1");
        let outcome = runner::run(job.root, job.sandbox, &spec)?;
        // Docling exits 0 even when it converted nothing, so the exit code alone
        // cannot decide success: the report has to exist and parse.
        let report = report_path(&output, job.source)?;
        if !outcome.success {
            return Err(run_error(&outcome, range, None));
        }
        if !report.is_file() {
            return Err(run_error(&outcome, range, Some(&report)));
        }
        let (pages, images, warnings) = convert_report(&report, &output, range, &parameters)?;
        Ok(Chunk {
            pages,
            images,
            isolation: outcome.isolation,
            warnings,
        })
    }
}

fn pinned_file_count() -> usize {
    MODEL_SOURCES
        .iter()
        .map(|source| source.files.len())
        .sum::<usize>()
}

/// Every file an installation records, relative to the artifacts directory.
pub fn pinned_files() -> Vec<ModelFile> {
    let mut files = Vec::with_capacity(pinned_file_count());
    for source in MODEL_SOURCES {
        for model in source.files {
            files.push(ModelFile {
                path: model_path(&source, model),
                sha256: model.sha256.to_owned(),
                size: model.size,
            });
        }
    }
    files
}

/// The directory Docling reads its artifacts from.
pub fn artifacts_dir(root: &Root) -> PathBuf {
    root.path.join("models").join("docling").join("artifacts")
}

/// The console script the environment installs.
pub fn program(root: &Root) -> PathBuf {
    let environment = engine::environment_dir(root, DESCRIPTOR.name);
    if cfg!(windows) {
        environment.join("Scripts").join("docling.exe")
    } else {
        environment.join("bin").join("docling")
    }
}

fn environment_probe(root: &Root, full: bool) -> Probe {
    let mut probe = Probe {
        installed: false,
        ready: false,
        problems: Vec::new(),
        notes: Vec::new(),
    };
    if let Err(error) = engine::require_torch_target(DESCRIPTOR.name) {
        return Probe::missing(error.to_string());
    }
    let environment = engine::environment_dir(root, DESCRIPTOR.name);
    if !environment.join(crate::python::MANIFEST_FILE).is_file() {
        return Probe::missing(
            "engines/docling is not installed; run `reinforce-kit engine install docling --yes`",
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
    if !program(root).is_file() {
        probe.problems.push(format!(
            "{} is missing; the environment does not provide the docling command",
            program(root).display()
        ));
    }
    match fs::read(environment.join(crate::python::LOCK_COPY)) {
        Ok(copy) => {
            let recorded = engine::hex(&Sha256::digest(&copy));
            let expected = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            if recorded != expected {
                probe.problems.push(format!(
                    "the environment was built from a different lock (sha256 {recorded}, expected {expected}); reinstall Docling"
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
        DESCRIPTOR.name,
        LOCK.as_bytes(),
    ));
    let directory = artifacts_dir(root);
    match engine::read_model_record(&directory) {
        Ok(None) => probe
            .problems
            .push("the Docling models are not installed".to_owned()),
        Ok(Some(record)) => {
            let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            let expected_inputs = engine::model_inputs_sha256(&record.files, &lock_sha256);
            let mut recorded = record.files.clone();
            recorded.sort_by(|left, right| left.path.cmp(&right.path));
            let mut pinned = pinned_files();
            pinned.sort_by(|left, right| left.path.cmp(&right.path));
            if recorded != pinned {
                probe.problems.push(
                    "the model record does not match the pinned file list; reinstall Docling"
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
                    "the model record does not match its own file list; reinstall Docling"
                        .to_owned(),
                );
            } else if record.lock_sha256 != lock_sha256 {
                probe.problems.push(
                    "the model record was written for a different environment lock; reinstall Docling"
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
                        "parse suite: standard PDF pipeline with layout, accurate TableFormer and RapidOCR PP-OCRv6 (Chinese default)"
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
            "nothing is downloaded while parsing; repair with `reinforce-kit engine install docling --yes`"
                .to_owned(),
        );
    }
    probe
}

/// Imports the modules a parse needs, so a verified environment is known to
/// work before a real document is handed to it. Runs offline through the same
/// runner as a parse.
fn import_check(root: &Root) -> std::result::Result<(), String> {
    let sandbox = crate::sandbox::Sandbox::detect(root);
    let spec = RunSpec::new(
        engine::environment_dir(root, DESCRIPTOR.name).join(crate::python::interpreter_path()),
        vec![
            "-c".to_owned(),
            "import docling.document_converter, docling_parse, rapidocr, onnxruntime; print('ok')"
                .to_owned(),
        ],
        "docling-import".to_owned(),
        Duration::from_secs(600),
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
    Err(format!("the environment cannot import Docling: {detail}"))
}

/// The parameters this build accepts, validated and normalised. Everything else
/// is a usage error: an unknown flag must never reach the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseParameters {
    /// `auto` keeps Docling's default (OCR on bitmap regions), `txt` turns OCR
    /// off, `ocr` forces OCR over the full page.
    pub ocr_mode: String,
    /// Only `accurate` is pinned, so any other value is refused instead of
    /// silently using weights that are not installed.
    pub table_mode: String,
}

pub const TABLE_MODE: &str = "accurate";

pub fn parse_parameters(input: &BTreeMap<String, String>) -> Result<ParseParameters> {
    let mut parameters = ParseParameters {
        ocr_mode: "auto".to_owned(),
        table_mode: TABLE_MODE.to_owned(),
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
            "table_mode" => {
                if value != TABLE_MODE {
                    return Err(Error::Usage(format!(
                        "--table-mode `{value}` is not supported; this build pins the Docling `{TABLE_MODE}` TableFormer only"
                    )));
                }
                parameters.table_mode = value.clone();
            }
            other => {
                return Err(Error::Usage(format!(
                    "unknown Docling parameter `{other}`; this build accepts only ocr_mode and table_mode"
                )));
            }
        }
        if value.contains("://") {
            return Err(Error::Usage(format!(
                "parameter `{key}` carries a URL; Docling parses locally only"
            )));
        }
    }
    Ok(parameters)
}

/// Builds `docling convert` argv from the whitelist.
pub fn parse_arguments(
    source: &Path,
    output: &Path,
    range: PageRange,
    parameters: &ParseParameters,
) -> Result<Vec<String>> {
    if !source.is_absolute() {
        return Err(Error::Environment(format!(
            "{} is not an absolute path; Docling is started from a run directory",
            source.display()
        )));
    }
    if !output.is_absolute() {
        return Err(Error::Environment(format!(
            "{} is not an absolute path; Docling would resolve its output against the run directory",
            output.display()
        )));
    }
    let mut arguments = vec![
        "convert".to_owned(),
        source.display().to_string(),
        "--to".to_owned(),
        "json".to_owned(),
        "--output".to_owned(),
        output.display().to_string(),
        "--page-range".to_owned(),
        range.label(),
        "--device".to_owned(),
        "cpu".to_owned(),
        "--num-threads".to_owned(),
        "4".to_owned(),
        "--table-structure-option".to_owned(),
        format!("mode={}", parameters.table_mode),
        // Page and picture images are written next to the report and referenced
        // from it; embedding them would put megabytes of base64 in the JSON.
        "--image-export-mode".to_owned(),
        "referenced".to_owned(),
        // A page that fails aborts the chunk instead of leaving a gap.
        "--abort-on-error".to_owned(),
        "--no-enable-remote-services".to_owned(),
        "--ocr-engine".to_owned(),
        "rapidocr".to_owned(),
    ];
    match parameters.ocr_mode.as_str() {
        "txt" => arguments.push("--no-ocr".to_owned()),
        "ocr" => {
            arguments.push("--ocr".to_owned());
            arguments.push("--ocr-mode".to_owned());
            arguments.push("full_page".to_owned());
        }
        _ => arguments.push("--ocr".to_owned()),
    }
    engine::reject_remote(&arguments)?;
    Ok(arguments)
}

/// The report Docling writes: `<output>/<source stem>.json`.
fn report_path(output: &Path, source: &Path) -> Result<PathBuf> {
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            Error::Usage(format!(
                "{} has no UTF-8 file stem; rename it before parsing",
                source.display()
            ))
        })?;
    Ok(output.join(format!("{stem}.json")))
}

/// The last lines of a child's error stream, kept for a diagnosable failure.
fn stderr_excerpt(text: &str, lines: usize) -> String {
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = tail.len().saturating_sub(lines);
    tail[start..].join("\n")
}

fn run_error(outcome: &RunOutcome, range: PageRange, report: Option<&Path>) -> Error {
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
    } else if !outcome.success {
        "failed"
    } else {
        "exited successfully but produced no report"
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
        "Docling {why} on pages {} (exit {}){missing}{log}:\n{detail}",
        range.label(),
        outcome
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "none".to_owned())
    ))
}

/// A block as Docling reported it, before images are materialised.
#[derive(Debug, Clone, PartialEq)]
struct OrderedBlock {
    page: Option<u32>,
    kind: String,
    text: Option<String>,
    bbox: Option<[f64; 4]>,
    /// Absolute path of a referenced picture image, when the block is one.
    image: Option<PathBuf>,
}

/// Converts the report into pages, images and warnings. Nothing is filled in: a
/// field Docling did not report stays `None` and a box that cannot be
/// normalised is dropped with a warning.
pub fn convert_report(
    report: &Path,
    output: &Path,
    range: PageRange,
    parameters: &ParseParameters,
) -> Result<(Vec<Page>, Vec<ImageFile>, Vec<Warning>)> {
    let value = convert::read_json(report, MAX_REPORT_BYTES, "Docling")?;
    let sizes = page_sizes(&value)?;
    // The report must cover exactly the requested range: a different page set
    // would be cached under the wrong range key.
    for number in range.first..=range.last {
        if !sizes.contains_key(&number) {
            return Err(Error::Environment(format!(
                "Docling reported no page {number}, although range {} was requested",
                range.label()
            )));
        }
    }
    if let Some(number) = sizes
        .keys()
        .copied()
        .find(|number| *number < range.first || *number > range.last)
    {
        return Err(Error::Environment(format!(
            "Docling reported page {number}, outside range {}",
            range.label()
        )));
    }
    let mut warnings = Vec::new();
    let body_children = value
        .get("body")
        .and_then(|body| body.get("children"))
        .and_then(Value::as_array)
        .map(Vec::as_slice);
    let (drafts, mut order_warnings) = Walker::new(&value, &sizes, range).ordered(body_children)?;
    warnings.append(&mut order_warnings);
    let mut images = Vec::new();
    let mut blocks_by_page: BTreeMap<u32, Vec<Block>> = BTreeMap::new();
    let mut image_index: BTreeMap<u32, usize> = BTreeMap::new();
    let mut image_bytes = 0u64;
    for draft in drafts {
        let number = draft
            .page
            .ok_or_else(|| Error::Environment("a Docling block has no page".to_owned()))?;
        let mut referenced = Vec::new();
        if let Some(image) = &draft.image {
            let index = image_index.entry(number).or_insert(0);
            let name = document::image_file_name(
                number,
                *index,
                image
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or("png"),
            )?;
            *index += 1;
            let bytes = read_image(image, output)?;
            image_bytes = image_bytes.saturating_add(bytes.len() as u64);
            if image_bytes > MAX_CHUNK_IMAGE_BYTES {
                return Err(Error::Environment(format!(
                    "Docling's pictures for pages {} exceed the {MAX_CHUNK_IMAGE_BYTES}-byte chunk limit",
                    range.label()
                )));
            }
            referenced.push(format!("{}/{}", document::IMAGE_DIR, name));
            images.push(ImageFile { name, bytes });
        }
        blocks_by_page.entry(number).or_default().push(Block {
            kind: draft.kind,
            text: draft.text,
            bbox: draft.bbox,
            images: referenced,
            confidence: None,
        });
    }
    let mut pages = Vec::with_capacity(range.count() as usize);
    for number in range.first..=range.last {
        let (width, height) = sizes.get(&number).copied().ok_or_else(|| {
            Error::Environment(format!(
                "Docling reported no page {number}, although range {} was requested",
                range.label()
            ))
        })?;
        let blocks = blocks_by_page.remove(&number).unwrap_or_default();
        // A page with no block at all is reported as needing OCR only when OCR
        // was switched off: with OCR on, Docling already did everything it can.
        let needs_ocr = blocks.is_empty() && parameters.ocr_mode == "txt";
        pages.push(Page {
            page: number,
            width: Some(width),
            height: Some(height),
            needs_ocr,
            blocks,
        });
    }
    if let Some(number) = blocks_by_page.keys().next() {
        return Err(Error::Environment(format!(
            "Docling reported content for page {number}, outside range {}",
            range.label()
        )));
    }

    Ok((pages, images, warnings))
}

/// A draft block with the page it belongs to.
/// Page sizes in points, keyed by 1-based page number.
fn page_sizes(value: &Value) -> Result<BTreeMap<u32, (f64, f64)>> {
    let pages = value
        .get("pages")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::Environment("Docling returned no `pages` object".to_owned()))?;
    let mut sizes = BTreeMap::new();
    for (key, page) in pages {
        let number: u32 = key.parse().map_err(|_| {
            Error::Environment(format!(
                "Docling reported a page keyed `{key}`, not a number"
            ))
        })?;
        let width = page
            .get("size")
            .and_then(|size| size.get("width"))
            .and_then(Value::as_f64);
        let height = page
            .get("size")
            .and_then(|size| size.get("height"))
            .and_then(Value::as_f64);
        let (width, height) = match (width, height) {
            (Some(width), Some(height))
                if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 =>
            {
                (width, height)
            }
            _ => {
                return Err(Error::Environment(format!(
                    "Docling reported no usable page size for page {number}"
                )));
            }
        };
        sizes.insert(number, (width, height));
    }
    Ok(sizes)
}

/// Walks the document in reading order and converts every item it can place on
/// the requested range.
struct Walker<'a> {
    texts: &'a [Value],
    tables: &'a [Value],
    pictures: &'a [Value],
    groups: &'a [Value],
    sizes: &'a BTreeMap<u32, (f64, f64)>,
    range: PageRange,
    drafts: Vec<OrderedBlock>,
    warnings: Vec<Warning>,
    /// `self_ref` of every item the body already walked.
    seen: BTreeSet<String>,
}

impl<'a> Walker<'a> {
    fn new(value: &'a Value, sizes: &'a BTreeMap<u32, (f64, f64)>, range: PageRange) -> Self {
        let empty: &'a [Value] = &[];
        let array = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(empty)
        };
        Self {
            texts: array("texts"),
            tables: array("tables"),
            pictures: array("pictures"),
            groups: array("groups"),
            sizes,
            range,
            drafts: Vec::new(),
            warnings: Vec::new(),
            seen: BTreeSet::new(),
        }
    }

    /// Walks the body in reading order, then appends every item the body never
    /// referenced: it is still content Docling reported, so it is kept instead of
    /// being silently dropped.
    fn ordered(
        mut self,
        body_children: Option<&[Value]>,
    ) -> Result<(Vec<OrderedBlock>, Vec<Warning>)> {
        match body_children {
            Some(children) => {
                for child in children {
                    self.visit(child, 0)?;
                }
            }
            None => self.warnings.push(Warning::new(
                None,
                None,
                "order",
                None,
                "Docling reported no body order; items are recorded in the order of their arrays",
            )),
        }
        let mut appended = 0usize;
        for text in self.texts {
            if !self.was_seen(text) {
                if let Some(draft) = convert_text(text, self.sizes, self.range, &mut self.warnings)?
                {
                    self.drafts.push(draft);
                    appended += 1;
                }
            }
        }
        for table in self.tables {
            if !self.was_seen(table) {
                if let Some(draft) =
                    convert_table(table, self.sizes, self.range, &mut self.warnings)?
                {
                    self.drafts.push(draft);
                    appended += 1;
                }
            }
        }
        for picture in self.pictures {
            if !self.was_seen(picture) {
                if let Some(draft) =
                    convert_picture(picture, self.sizes, self.range, &mut self.warnings)?
                {
                    self.drafts.push(draft);
                    appended += 1;
                }
            }
        }
        if appended > 0 {
            self.warnings.push(Warning::new(
                None,
                None,
                "order",
                None,
                format!(
                    "{appended} item(s) the body did not reference were appended in array order"
                ),
            ));
        }
        Ok((self.drafts, self.warnings))
    }

    /// True when the body already walked this item, by its `self_ref`.
    fn was_seen(&self, item: &Value) -> bool {
        item.get("self_ref")
            .and_then(Value::as_str)
            .is_some_and(|reference| self.seen.contains(reference))
    }

    fn visit(&mut self, child: &Value, depth: usize) -> Result<()> {
        if depth > 8 {
            self.warnings.push(Warning::new(
                None,
                None,
                "order",
                None,
                "Docling nested groups deeper than 8 levels; the rest was not walked",
            ));
            return Ok(());
        }
        let Some(reference) = child.get("$ref").and_then(Value::as_str) else {
            return Ok(());
        };
        let resolved = match reference.split_once('/') {
            Some((_, rest)) => rest,
            None => return Ok(()),
        };
        let (kind, index) = match resolved.split_once('/') {
            Some((kind, index)) => (kind, index),
            None => return Err(unknown_ref(reference)),
        };
        let index: usize = index.parse().map_err(|_| unknown_ref(reference))?;
        let item = match kind {
            "texts" => self.texts.get(index),
            "tables" => self.tables.get(index),
            "pictures" => self.pictures.get(index),
            "groups" => self.groups.get(index),
            _ => None,
        };
        let Some(item) = item else {
            // A dangling reference names nothing to convert; the item itself is
            // still in its own array, which `ordered` appends.
            self.warnings.push(Warning::new(
                None,
                None,
                "order",
                Some(reference.to_owned()),
                "Docling referenced an item that is not in its array; it was skipped here",
            ));
            return Ok(());
        };
        if kind == "groups" {
            if let Some(children) = item.get("children").and_then(Value::as_array) {
                for child in children {
                    self.visit(child, depth + 1)?;
                }
            }
            return Ok(());
        }
        if let Some(reference) = item.get("self_ref").and_then(Value::as_str) {
            self.seen.insert(reference.to_owned());
        }
        let draft = match kind {
            "texts" => convert_text(item, self.sizes, self.range, &mut self.warnings)?,
            "tables" => convert_table(item, self.sizes, self.range, &mut self.warnings)?,
            "pictures" => convert_picture(item, self.sizes, self.range, &mut self.warnings)?,
            _ => None,
        };
        if let Some(draft) = draft {
            self.drafts.push(draft);
        }
        Ok(())
    }
}

fn unknown_ref(reference: &str) -> Error {
    Error::Environment(format!(
        "Docling's body references `{reference}`, which this build cannot resolve"
    ))
}

fn normalise_box(
    raw: [f64; 4],
    origin: &str,
    size: (f64, f64),
    context: &str,
) -> (Option<[f64; 4]>, Option<String>) {
    let (width, height) = size;
    let mut box_in_page = raw;
    if origin.eq_ignore_ascii_case("BOTTOMLEFT") {
        // Docling's `t`/`b` are distances from the bottom edge; the document
        // format counts from the top.
        box_in_page = [raw[0], height - raw[1], raw[2], height - raw[3]];
    }
    let normalised = [
        box_in_page[0] / width,
        box_in_page[1] / height,
        box_in_page[2] / width,
        box_in_page[3] / height,
    ];
    document::normalize_bbox(normalised, Some(size), context)
}

fn convert_text(
    item: &Value,
    sizes: &BTreeMap<u32, (f64, f64)>,
    range: PageRange,
    warnings: &mut Vec<Warning>,
) -> Result<Option<OrderedBlock>> {
    let Some((page, bbox, origin)) = provenance_of(item) else {
        return Ok(None);
    };
    if page < range.first || page > range.last {
        return Ok(None);
    }
    let label = item
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Environment(format!("page {page}: a Docling text has no label")))?;
    let text = item
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let bbox = normalised_box(bbox, origin, page, sizes, warnings, label)?;
    Ok(Some(OrderedBlock {
        page: Some(page),
        kind: convert::kind_token(label),
        text,
        bbox,
        image: None,
    }))
}

fn convert_table(
    item: &Value,
    sizes: &BTreeMap<u32, (f64, f64)>,
    range: PageRange,
    warnings: &mut Vec<Warning>,
) -> Result<Option<OrderedBlock>> {
    let Some((page, bbox, origin)) = provenance_of(item) else {
        return Ok(None);
    };
    if page < range.first || page > range.last {
        return Ok(None);
    }
    let text = table_text(item);
    let bbox = normalised_box(bbox, origin, page, sizes, warnings, "table")?;
    Ok(Some(OrderedBlock {
        page: Some(page),
        kind: "table".to_owned(),
        text,
        bbox,
        image: None,
    }))
}

/// A table's cells in row/column order, as tab-separated rows.
fn table_text(item: &Value) -> Option<String> {
    let cells = item
        .get("data")
        .and_then(|data| data.get("table_cells"))
        .and_then(Value::as_array)?;
    let mut rows: BTreeMap<u64, BTreeMap<u64, String>> = BTreeMap::new();
    for cell in cells {
        let row = cell.get("start_row_offset_idx").and_then(Value::as_u64)?;
        let column = cell.get("start_col_offset_idx").and_then(Value::as_u64)?;
        let text = cell
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        rows.entry(row).or_default().insert(column, text);
    }
    let width = rows
        .values()
        .map(|columns| columns.keys().next_back().copied().unwrap_or(0) + 1)
        .max()
        .unwrap_or(0);
    let grid: Vec<Vec<String>> = rows
        .into_values()
        .map(|mut columns| {
            (0..width)
                .map(|column| columns.remove(&column).unwrap_or_default())
                .collect()
        })
        .collect();
    convert::grid_text(&grid)
}

fn convert_picture(
    item: &Value,
    sizes: &BTreeMap<u32, (f64, f64)>,
    range: PageRange,
    warnings: &mut Vec<Warning>,
) -> Result<Option<OrderedBlock>> {
    let Some((page, bbox, origin)) = provenance_of(item) else {
        return Ok(None);
    };
    if page < range.first || page > range.last {
        return Ok(None);
    }
    let image = item
        .get("image")
        .and_then(|image| image.get("uri"))
        .and_then(Value::as_str)
        .filter(|uri| !uri.is_empty())
        .map(PathBuf::from);
    let bbox = normalised_box(bbox, origin, page, sizes, warnings, "picture")?;
    Ok(Some(OrderedBlock {
        page: Some(page),
        kind: "picture".to_owned(),
        text: None,
        bbox,
        image,
    }))
}

/// Reads `prov[0]` as `(page, bbox, coord_origin)`.
fn provenance_of(item: &Value) -> Option<(u32, [f64; 4], String)> {
    let prov = item.get("prov")?.as_array()?.first()?;
    let page = u32::try_from(prov.get("page_no")?.as_u64()?).ok()?;
    let bbox = prov.get("bbox")?;
    let raw = [
        bbox.get("l")?.as_f64()?,
        bbox.get("t")?.as_f64()?,
        bbox.get("r")?.as_f64()?,
        bbox.get("b")?.as_f64()?,
    ];
    let origin = bbox
        .get("coord_origin")
        .and_then(Value::as_str)
        .unwrap_or("TOPLEFT")
        .to_ascii_uppercase();
    Some((page, raw, origin))
}

fn normalised_box(
    raw: [f64; 4],
    origin: String,
    page: u32,
    sizes: &BTreeMap<u32, (f64, f64)>,
    warnings: &mut Vec<Warning>,
    kind: &str,
) -> Result<Option<[f64; 4]>> {
    let Some(size) = sizes.get(&page).copied() else {
        return Err(Error::Environment(format!(
            "Docling reported a `{kind}` box on page {page} with no page size"
        )));
    };
    let (bbox, warning) = normalise_box(raw, &origin, size, &format!("page {page} `{kind}`"));
    if let Some(reason) = warning {
        warnings.push(Warning::new(
            Some(page),
            None,
            "bbox",
            Some(format!("{raw:?}")),
            reason,
        ));
    }
    Ok(bbox)
}

/// Reads a referenced image, refusing anything outside the output directory or
/// above the size limit.
fn read_image(path: &Path, output: &Path) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).map_err(|error| Error::io(path.display(), error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "Docling referenced {} but it is not a regular file",
            path.display()
        )));
    }
    if !crate::workspace::is_inside(output, path) {
        return Err(Error::Environment(format!(
            "Docling referenced {} outside its output directory {}",
            path.display(),
            output.display()
        )));
    }
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(Error::Environment(format!(
            "Docling's image {} is {} bytes, above the {MAX_IMAGE_BYTES}-byte limit",
            path.display(),
            metadata.len()
        )));
    }
    let bytes = fs::read(path).map_err(|error| Error::io(path.display(), error))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Error::Environment(format!(
            "Docling's image {} exceeds the {MAX_IMAGE_BYTES}-byte limit",
            path.display()
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_lock_is_complete_and_documents_its_generation() {
        let packages = crate::python::count_lock(LOCK.as_bytes()).expect("hashes");
        assert!(packages > 100, "{packages}");
        assert!(LOCK.contains("docling==2.154.0"));
        assert!(LOCK.contains("onnxruntime==1.32.0"));
        assert!(LOCK.contains("uv pip compile --universal"));
        assert!(LOCK.contains("--exclude-newer 2026-11-30T00:00:00Z"));
        assert!(LOCK.contains("--require-hashes --no-build"));
        assert!(LOCK.contains("torch 2.15.0 publishes no macOS x86_64 wheel"));
    }

    #[test]
    fn the_plan_pins_every_model_and_the_environment() {
        let root = Root {
            path: PathBuf::from("/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        };
        let plan = Docling.install_plan(&root).expect("plan");
        assert_eq!(plan.downloads().count(), pinned_file_count());
        assert_eq!(plan.download_bytes, MODEL_BYTES);
        let mut total = 0u64;
        for download in plan.downloads() {
            assert!(
                download.url.starts_with("https://huggingface.co/")
                    || download.url.starts_with("https://www.modelscope.cn/"),
                "{}",
                download.url
            );
            assert!(
                download
                    .destination
                    .starts_with("models/docling/artifacts/"),
                "{}",
                download.destination
            );
            assert_eq!(download.sha256.len(), 64);
            assert!(download.size > 0);
            total += download.size;
        }
        assert_eq!(total, MODEL_BYTES);
        assert!(
            plan.steps
                .iter()
                .any(|step| matches!(step, InstallStep::Tool { name: "uv" }))
        );
        assert!(plan.steps.iter().any(
            |step| matches!(step, InstallStep::Environment { python, .. } if *python == PYTHON)
        ));
        // The pinned set is pinned at immutable revisions, never at a branch.
        for source in MODEL_SOURCES {
            assert!(source.base_url.contains("/resolve/"), "{}", source.base_url);
            assert!(!source.base_url.contains("/main"), "{}", source.base_url);
        }
    }

    #[test]
    fn rapidocr_artifacts_are_flattened_like_docling_expects() {
        let paths: Vec<String> = pinned_files().into_iter().map(|file| file.path).collect();
        assert!(
            paths.contains(&"RapidOcr/PP-OCRv6_det_small.onnx".to_owned()),
            "{paths:?}"
        );
        assert!(
            paths.contains(&"RapidOcr/ppocrv6_dict.txt".to_owned()),
            "{paths:?}"
        );
        assert!(
            paths.contains(&"docling-project--docling-models/model_artifacts/tableformer/accurate/tableformer_accurate.safetensors".to_owned()),
            "{paths:?}"
        );
        assert!(paths.iter().all(|path| !path.contains("..")), "{paths:?}");
    }

    fn sample() -> Value {
        serde_json::json!({
            "schema_name": "DoclingDocument",
            "version": "1.10.0",
            "pages": {
                "1": {"page_no": 1, "size": {"width": 600.0, "height": 800.0}},
                "2": {"page_no": 2, "size": {"width": 600.0, "height": 800.0}}
            },
            "body": {"children": [
                {"$ref": "#/texts/0"},
                {"$ref": "#/texts/1"},
                {"$ref": "#/tables/0"},
                {"$ref": "#/pictures/0"},
                {"$ref": "#/groups/0"}
            ]},
            "texts": [
                {
                    "self_ref": "#/texts/0",
                    "label": "section_header",
                    "text": "臨床護理模擬試題",
                    "prov": [{"page_no": 1, "bbox": {"l": 60.0, "t": 720.0, "r": 420.0, "b": 680.0, "coord_origin": "BOTTOMLEFT"}}]
                },
                {
                    "self_ref": "#/texts/1",
                    "label": "text",
                    "text": "靜脈注射藥物外滲時，最優先的處置為何？",
                    "prov": [{"page_no": 2, "bbox": {"l": 60.0, "t": 80.0, "r": 540.0, "b": 110.0, "coord_origin": "TOPLEFT"}}]
                },
                {
                    "self_ref": "#/texts/2",
                    "label": "list_item",
                    "text": "立即拔除針具並抬高肢體",
                    "prov": [{"page_no": 1, "bbox": {"l": 60.0, "t": 570.0, "r": 400.0, "b": 600.0, "coord_origin": "TOPLEFT"}}]
                }
            ],
            "tables": [
                {
                    "self_ref": "#/tables/0",
                    "label": "table",
                    "prov": [{"page_no": 1, "bbox": {"l": 60.0, "t": 500.0, "r": 540.0, "b": 400.0, "coord_origin": "BOTTOMLEFT"}}],
                    "data": {"table_cells": [
                        {"start_row_offset_idx": 0, "start_col_offset_idx": 0, "text": "藥物"},
                        {"start_row_offset_idx": 0, "start_col_offset_idx": 1, "text": "處置"},
                        {"start_row_offset_idx": 1, "start_col_offset_idx": 0, "text": "氯化鈣"},
                        {"start_row_offset_idx": 1, "start_col_offset_idx": 1, "text": "立即停止輸注"}
                    ]}
                }
            ],
            "pictures": [
                {
                    "self_ref": "#/pictures/0",
                    "label": "picture",
                    "prov": [{"page_no": 2, "bbox": {"l": 60.0, "t": 600.0, "r": 540.0, "b": 400.0, "coord_origin": "BOTTOMLEFT"}}],
                    "image": {"mimetype": "image/png", "uri": "IMAGE_URI"}
                }
            ],
            "groups": [
                {"self_ref": "#/groups/0", "label": "list", "children": [{"$ref": "#/texts/2"}]}
            ]
        })
    }

    fn write_png(directory: &Path) -> PathBuf {
        let path = directory.join("page_000002_picture.png");
        fs::write(&path, b"\x89PNG\r\n\x1a\nfake").expect("write image");
        path
    }

    #[test]
    fn the_report_is_converted_in_reading_order_without_inventing_fields() {
        let directory = tempfile::tempdir().expect("temp dir");
        let image = write_png(directory.path());
        let mut value = sample();
        value["pictures"][0]["image"]["uri"] = Value::String(image.display().to_string());
        let report_path = directory.path().join("report.json");
        fs::write(&report_path, serde_json::to_vec(&value).unwrap()).expect("write report");
        let parameters = parse_parameters(&BTreeMap::new()).expect("parameters");
        let (pages, images, warnings) = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(1, 2).expect("range"),
            &parameters,
        )
        .expect("converted");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(pages.len(), 2);
        let first = &pages[0];
        assert_eq!(first.page, 1);
        assert_eq!(first.width, Some(600.0));
        assert_eq!(first.height, Some(800.0));
        assert!(!first.needs_ocr);
        assert_eq!(first.blocks.len(), 3, "{:?}", first.blocks);
        // Bottom-left `t=720, b=680` on an 800-point page is 80..120 from the top.
        assert_eq!(first.blocks[0].kind, "section_header");
        assert_eq!(first.blocks[0].text.as_deref(), Some("臨床護理模擬試題"));
        assert_eq!(first.blocks[0].bbox, Some([0.1, 0.1, 0.7, 0.15]));
        assert_eq!(first.blocks[1].kind, "table");
        assert_eq!(
            first.blocks[1].text.as_deref(),
            Some("藥物\t處置\n氯化鈣\t立即停止輸注")
        );
        // The group's list item comes last, after the table.
        assert_eq!(first.blocks[2].kind, "list_item");
        assert_eq!(
            first.blocks[2].text.as_deref(),
            Some("立即拔除針具並抬高肢體")
        );
        // Top-left `t=570, b=600` on an 800-point page is 0.7125..0.75.
        assert_eq!(first.blocks[2].bbox, Some([0.1, 0.7125, 2.0 / 3.0, 0.75]));
        let second = &pages[1];
        assert_eq!(second.blocks[0].kind, "text");
        assert_eq!(second.blocks[0].bbox, Some([0.1, 0.1, 0.9, 0.1375]));
        // Bottom-left `t=600, b=400` on an 800-point page is 0.25..0.5.
        assert_eq!(second.blocks[1].bbox, Some([0.1, 0.25, 0.9, 0.5]));
        assert_eq!(second.blocks[1].kind, "picture");
        assert_eq!(second.blocks[1].text, None);
        assert_eq!(
            second.blocks[1].images,
            vec!["images/page-0002-00.png".to_owned()]
        );
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].name, "page-0002-00.png");
        assert_eq!(images[0].bytes, b"\x89PNG\r\n\x1a\nfake");
    }

    #[test]
    fn pages_outside_the_requested_range_are_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let mut value = sample();
        value["pictures"][0]["image"]["uri"] =
            Value::String(write_png(directory.path()).display().to_string());
        let report_path = directory.path().join("report.json");
        fs::write(&report_path, serde_json::to_vec(&value).unwrap()).expect("write report");
        let parameters = parse_parameters(&BTreeMap::new()).expect("parameters");
        // Page 1 alone must fail: the report carries page 2 content.
        let error = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(1, 1).expect("range"),
            &parameters,
        )
        .expect_err("a page outside the range must be refused");
        assert!(error.to_string().contains("outside range 1"), "{error}");
        // Range 2-3 fails because page 3 was never reported.
        let error = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(2, 3).expect("range"),
            &parameters,
        )
        .expect_err("a missing page must be refused");
        assert!(error.to_string().contains("no page 3"), "{error}");
    }

    #[test]
    fn a_picture_image_outside_the_output_directory_is_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let outside = tempfile::tempdir().expect("second temp dir");
        let image = write_png(outside.path());
        let mut value = sample();
        value["pictures"][0]["image"]["uri"] = Value::String(image.display().to_string());
        let report_path = directory.path().join("report.json");
        fs::write(&report_path, serde_json::to_vec(&value).unwrap()).expect("write report");
        let parameters = parse_parameters(&BTreeMap::new()).expect("parameters");
        let error = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(1, 2).expect("range"),
            &parameters,
        )
        .expect_err("an image outside the output directory must be refused");
        assert!(
            error.to_string().contains("outside its output directory"),
            "{error}"
        );
    }

    #[test]
    fn text_mode_marks_blockless_pages_as_needing_ocr() {
        let directory = tempfile::tempdir().expect("temp dir");
        let mut value = sample();
        value["pictures"] = serde_json::json!([]);
        value["texts"] = serde_json::json!([]);
        value["tables"] = serde_json::json!([]);
        value["groups"] = serde_json::json!([]);
        value["body"] = serde_json::json!({"children": []});
        let report_path = directory.path().join("report.json");
        fs::write(&report_path, serde_json::to_vec(&value).unwrap()).expect("write report");
        let text_mode =
            parse_parameters(&BTreeMap::from([("ocr_mode".to_owned(), "txt".to_owned())]))
                .expect("parameters");
        let (pages, _, _) = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(1, 2).expect("range"),
            &text_mode,
        )
        .expect("converted");
        assert!(pages.iter().all(|page| page.needs_ocr));
        let auto = parse_parameters(&BTreeMap::new()).expect("parameters");
        let (pages, _, _) = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(1, 2).expect("range"),
            &auto,
        )
        .expect("converted");
        assert!(pages.iter().all(|page| !page.needs_ocr));
    }

    #[test]
    fn bbox_rounding_errors_are_clamped_and_broken_boxes_dropped_with_warnings() {
        let mut value = sample();
        value["texts"] = serde_json::json!([
            {
                "self_ref": "#/texts/0",
                "label": "text",
                "text": "clamped",
                "prov": [{"page_no": 1, "bbox": {"l": -1.0, "t": 798.0, "r": 600.5, "b": 790.0, "coord_origin": "BOTTOMLEFT"}}]
            },
            {
                "self_ref": "#/texts/1",
                "label": "text",
                "text": "degenerate",
                "prov": [{"page_no": 1, "bbox": {"l": 300.0, "t": 400.0, "r": 300.0, "b": 300.0, "coord_origin": "BOTTOMLEFT"}}]
            }
        ]);
        value["tables"] = serde_json::json!([]);
        value["pictures"] = serde_json::json!([]);
        value["groups"] = serde_json::json!([]);
        value["body"] =
            serde_json::json!({"children": [{"$ref": "#/texts/0"}, {"$ref": "#/texts/1"}]});
        let directory = tempfile::tempdir().expect("temp dir");
        let report_path = directory.path().join("report.json");
        fs::write(&report_path, serde_json::to_vec(&value).unwrap()).expect("write report");
        let parameters = parse_parameters(&BTreeMap::new()).expect("parameters");
        let (pages, _, warnings) = convert_report(
            &report_path,
            directory.path(),
            PageRange::new(1, 2).expect("range"),
            &parameters,
        )
        .expect("converted");
        assert_eq!(pages[0].blocks[0].bbox, Some([0.0, 0.0025, 1.0, 0.0125]));
        assert_eq!(pages[0].blocks[1].bbox, None);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.iter().all(|warning| warning.field == "bbox"));
    }

    /// An absolute path spelled the way the running platform spells one, so the
    /// argument rules are checked on Windows as well as on unix.
    fn absolute(relative: &str) -> PathBuf {
        if cfg!(windows) {
            Path::new(r"C:\").join(relative)
        } else {
            Path::new("/").join(relative)
        }
    }

    #[test]
    fn only_local_parse_arguments_are_built() {
        let source = absolute("root/workspaces/w/sources/exam.pdf");
        let output = absolute("root/tmp/docling-1/out");
        let range = PageRange::new(3, 7).expect("range");
        let parameters = parse_parameters(&BTreeMap::from([
            ("ocr_mode".to_owned(), "ocr".to_owned()),
            ("table_mode".to_owned(), "accurate".to_owned()),
        ]))
        .expect("parameters");
        let arguments = parse_arguments(&source, &output, range, &parameters).expect("arguments");
        let joined = arguments.join(" ");
        assert!(joined.starts_with(&format!("convert {}", source.display())));
        assert!(joined.contains("--to json"));
        assert!(joined.contains(&format!("--output {}", output.display())));
        assert!(joined.contains("--page-range 3-7"));
        assert!(joined.contains("--device cpu"));
        assert!(joined.contains("--table-structure-option mode=accurate"));
        assert!(joined.contains("--image-export-mode referenced"));
        assert!(joined.contains("--abort-on-error"));
        assert!(joined.contains("--no-enable-remote-services"));
        assert!(joined.contains("--ocr-engine rapidocr"));
        assert!(joined.contains("--ocr-mode full_page"));
        assert!(!joined.contains("convert-remote"));
        assert!(!joined.contains("--enable-remote-services "));
        assert!(engine::reject_remote(&arguments).is_ok());
        assert!(parse_arguments(Path::new("relative.pdf"), &output, range, &parameters).is_err());
        assert!(parse_arguments(&source, Path::new("relative"), range, &parameters).is_err());
        let txt = parse_parameters(&BTreeMap::from([("ocr_mode".to_owned(), "txt".to_owned())]))
            .expect("parameters");
        let arguments = parse_arguments(&source, &output, range, &txt).expect("arguments");
        assert!(arguments.join(" ").contains("--no-ocr"));
    }

    #[test]
    fn unknown_parameters_and_urls_are_refused() {
        for bad in [
            BTreeMap::from([("table_mode".to_owned(), "fast".to_owned())]),
            BTreeMap::from([("remote".to_owned(), "true".to_owned())]),
            BTreeMap::from([("ocr_mode".to_owned(), "https://example.com".to_owned())]),
            BTreeMap::from([("ocr_mode".to_owned(), "guessing".to_owned())]),
        ] {
            assert!(parse_parameters(&bad).is_err(), "{bad:?}");
        }
        let defaults = parse_parameters(&BTreeMap::new()).expect("defaults");
        assert_eq!(defaults.ocr_mode, "auto");
        assert_eq!(defaults.table_mode, "accurate");
    }

    #[test]
    fn stderr_excerpts_keep_the_last_lines() {
        let text = "line one\nline two\n\nlast line\n";
        assert_eq!(stderr_excerpt(text, 2), "line two\nlast line");
        assert_eq!(stderr_excerpt(text, 10), "line one\nline two\nlast line");
        assert_eq!(stderr_excerpt("", 3), "");
    }

    #[test]
    fn a_report_above_the_limit_is_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("small.json");
        fs::write(&path, br#"{"a":1}"#).expect("write");
        assert!(convert::read_json(&path, 7, "Docling").is_ok());
        assert!(convert::read_json(&path, 6, "Docling").is_err());
    }
}
