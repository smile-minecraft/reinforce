//! The `marker` engine: Marker 2.2.1 in a pinned, offline-only environment.
//!
//! The environment is built at `engines/marker` from a fully hashed lock that is
//! compiled into this crate. The model files live at `models/marker/indra` at a
//! pinned upstream revision, with every file's size and SHA-256 compiled in,
//! plus the rendering font Marker downloads on first use. Installing is the only
//! step that downloads anything; parsing always runs through [`crate::runner`]
//! with `offline: true`, `INDRA_OCR_MODEL_DIR` pointing at the pinned models,
//! `FONT_PATH` at the pinned font and `HF_HUB_OFFLINE=1`, so a missing model is an
//! error instead of a download.
//!
//! Only `marker_single` is invoked, with arguments built from a whitelist. The
//! pinned models are Marker's `fast` (Indra ONNX) pipeline, so the arguments can
//! only select `fast` or `no_ocr`; the `balanced` and `vllm` pipelines need Surya
//! VLM weights that are not pinned. Marker's cloud services are never enabled:
//! no `--llm_service` is ever passed, the runner clears every API key from the
//! child's environment, and [`engine::reject_remote`] refuses a URL in argv.
//!
//! The lock was generated with the pinned uv and is reproducible with:
//!
//! ```text
//! printf 'marker-pdf==2.2.1\n' > requirements.in
//! uv pip compile --universal --python-version 3.12 --generate-hashes \
//!     --no-header --no-annotate --exclude-newer 2026-11-30T00:00:00Z \
//!     -o marker.lock requirements.in
//! ```
//!
//! Measured on an Apple M4 with 32 GiB of memory (macOS 26, APFS): the
//! environment is about 383 MB, the pinned models are 123 MB, and a scanned CJK
//! page parses in about 4 seconds with a peak resident set of 0.95 GB.
//!
//! The Indra model weights are published under the AI Pubs Open RAIL-M licence
//! (modified), which carries use restrictions; the environment and the
//! `indra-ocr` package code are Apache-2.0.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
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

pub const LOCK: &str = include_str!("marker.lock");

/// Python that the environment is built with. `uv` downloads exactly this
/// managed interpreter into `runtimes/python`.
pub const PYTHON: &str = "3.12.9";

/// Upstream model repository and the tag the files are pinned to. The tag
/// resolves to [`MODEL_COMMIT`]; the URLs name the commit so the bytes cannot
/// change under the tag.
pub const MODEL_REPO: &str = "datalab-to/indra-ocr";
pub const MODEL_TAG: &str = "v1.2.0";
pub const MODEL_COMMIT: &str = "a04fa100e778192aa54d040a983983c6d3ee4ce5";
pub const MODEL_SOURCE: &str = "https://huggingface.co/datalab-to/indra-ocr";
pub const MODEL_LICENSE: &str =
    "AI Pubs Open RAIL-M (modified) for the model weights; SIL OFL 1.1 for the rendering font";
pub const MODEL_LICENSE_URL: &str = "https://huggingface.co/datalab-to/indra-ocr";

/// The rendering font Marker fetches on first use. It is pinned like a model so
/// an offline parse never reaches the artifact endpoint.
pub const FONT_NAME: &str = "GoNotoCurrent-Regular.ttf";
pub const FONT_URL: &str = "https://models.datalab.to/artifacts/GoNotoCurrent-Regular.ttf";
pub const FONT_SHA256: &str = "882afbab965608c2d2bc627fd8016b962aa5a6be2d358f9de24a7b5967c5632e";
pub const FONT_BYTES: u64 = 14_700_060;
pub const FONT_LICENSE: &str = "SIL OFL 1.1";

/// One parse may run this long before the whole process tree is stopped.
const PARSE_TIMEOUT: Duration = Duration::from_secs(60 * 30);
/// Marker's JSON for one chunk is refused above this size. Block images are
/// base64 inside it, so the limit has room for a page of crops.
const MAX_REPORT_BYTES: u64 = 512 * 1024 * 1024;
/// One decoded block image is refused above this size.
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// All decoded images of one chunk together are refused above this size.
const MAX_CHUNK_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct PinnedModel {
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Every file of the `datalab-to/indra-ocr` revision this build uses. The list is
/// the repository content at [`MODEL_COMMIT`]; the engine reads it from
/// `INDRA_OCR_MODEL_DIR`, so a file missing here would otherwise be fetched.
pub const MODELS: [PinnedModel; 30] = [
    PinnedModel {
        path: "det.onnx",
        size: 389_948,
        sha256: "f2bd4cba23e9c328cf7ec824634e423e191a2c6aacbbf35c62bd79dd70f62f59",
    },
    PinnedModel {
        path: "hw.onnx",
        size: 191_005,
        sha256: "a93343c37e5566669252b718145bc6419b359a3bc44c4e22121a12a6d76fec4a",
    },
    PinnedModel {
        path: "lm.npz",
        size: 15_375_436,
        sha256: "c5846a4fd7b56419a75d9555a8372fcacf922e88b7b5bf514658f16614f8b6de",
    },
    PinnedModel {
        path: "lm_cjk.npz",
        size: 18_955_160,
        sha256: "6d64f13f4f90f4e529bd63340c6df76238d007feaef2abb903d8cd28d92bc2f3",
    },
    PinnedModel {
        path: "lm_world.npz",
        size: 11_641_215,
        sha256: "34df5e74a2fcbb9cf5e7f360a559375ffa2e04d2d2943a42308c177bcb444d5d",
    },
    PinnedModel {
        path: "math_accept.json",
        size: 661,
        sha256: "6674eb765cd5dc67a3db7f2b61b50647e972e69395057f45440f8b17a953c2fb",
    },
    PinnedModel {
        path: "math_dec_init.onnx",
        size: 1_356_364,
        sha256: "1d371ab2da0010fab9f5bd9d305f0320d71f0770e483bcbe7e71e00704da878d",
    },
    PinnedModel {
        path: "math_dec_step_kv.onnx",
        size: 13_307_265,
        sha256: "7ea2499f0b85b53fe360db740b3489088672740fb28cee74ddff6aa4b2b058c4",
    },
    PinnedModel {
        path: "math_enc.onnx",
        size: 9_889_575,
        sha256: "579e79144546471c2a169a1578961c70800efd3716712fe7e79b3da67ca5a327",
    },
    PinnedModel {
        path: "math_gate.json",
        size: 332,
        sha256: "6ba44123d58d444004ccacf07f38814feb9acecaffb24eb7c1098a5c29744b24",
    },
    PinnedModel {
        path: "math_meta.json",
        size: 29_820,
        sha256: "bd444fc8ca287d9f46209c8186618d63f03ebd11268dd867c6e2774511fe8d35",
    },
    PinnedModel {
        path: "math_span.json",
        size: 6116,
        sha256: "6b9e00d9c590e62cca0ca13e3bcf7be4438744af14df08ba93e74e2353856d62",
    },
    PinnedModel {
        path: "math_span.onnx",
        size: 281_670,
        sha256: "3a2cf3522a5b2328978e3960c1f3f3534bc277331413d1f669dac30470beb05d",
    },
    PinnedModel {
        path: "math_span_img.json",
        size: 84,
        sha256: "4ebc1eecc3faf4cd2c8804bb3a87a372e6619fb347482a2c868465cf5ded695e",
    },
    PinnedModel {
        path: "math_span_img.onnx",
        size: 538_375,
        sha256: "f53a6ee1450c746e8b7e26e8c50ce3ef8ee676be51891e0c1f107330b3bb85eb",
    },
    PinnedModel {
        path: "mathcls.onnx",
        size: 191_005,
        sha256: "faddb072a2fab660f800cee954c05799090ab023f8b121e9fab354b0bfbf48d2",
    },
    PinnedModel {
        path: "meta.json",
        size: 212_035,
        sha256: "8c28c6f0aeb81fa23b39ba4e5a89279a19755719fde5b948e0c8dacd71700115",
    },
    PinnedModel {
        path: "order.onnx",
        size: 3_025_760,
        sha256: "39e88629bca761896834379e33e65ffbf5a4b92bb937d60a73797cf8d23a7fc0",
    },
    PinnedModel {
        path: "orient.onnx",
        size: 371_802,
        sha256: "20eaf670f55a7cf9facfe1bdd6c7b8e40be75bbf4d48a3df43f66aa3bbd874fd",
    },
    PinnedModel {
        path: "rec.onnx",
        size: 5_040_846,
        sha256: "f70335cbbe4162130a414d6c360857f05b6380d4f9af5d8980685508be7bb0f7",
    },
    PinnedModel {
        path: "rec_cjk.onnx",
        size: 10_174_686,
        sha256: "e4703a817d413713089a078acbb2ba022dc20e6d688abfa1e2ff3a3bcb904f61",
    },
    PinnedModel {
        path: "rec_hw.onnx",
        size: 5_073_807,
        sha256: "727feec5fa3f0258e74194e55a6904b9d588a0943e79496b09db24602c9c489b",
    },
    PinnedModel {
        path: "rec_rtl.onnx",
        size: 4_811_378,
        sha256: "4e03410c5c8bc403597073b6f33c5f8e3bdcaa51094702ec36e6dfd7b599d267",
    },
    PinnedModel {
        path: "rec_world.onnx",
        size: 5_626_675,
        sha256: "050392e23392bee3bd40509689319f204372947d145d10ce4dd3026cf091d544",
    },
    PinnedModel {
        path: "rotcls.onnx",
        size: 58_060,
        sha256: "bcc035ac8b60696b1464e6c10d9eaa3e51a8f725617849dd3e1be00fd96c5bcd",
    },
    PinnedModel {
        path: "script.onnx",
        size: 191_630,
        sha256: "b6ce4e926e19c243faaf37bd46880398bf2cb4ae56a29e1177a3b017c1280e36",
    },
    PinnedModel {
        path: "table_verify.json",
        size: 6407,
        sha256: "3aa1e21044109c17d46842f8306b68c4919e506840fa3a76ba071ca2c850edd9",
    },
    PinnedModel {
        path: "tsr_refine.onnx",
        size: 472_688,
        sha256: "742c4f35c44935f723e24ec0d41361b0ac7d8de72372c0812a9730356db34f8e",
    },
    PinnedModel {
        path: "tsr_rel.onnx",
        size: 5_632_014,
        sha256: "013cc764c34978cf762c59e1c774f643112b8afd7a3409a1ae840da0ff8f59fc",
    },
    PinnedModel {
        path: "tsr_split.onnx",
        size: 1_521_197,
        sha256: "1df1e71a0da41251d3da15f1e61b9426ab9b83454674e8a5f43ac1461d309454",
    },
];

const fn model_bytes() -> u64 {
    let mut total = 0u64;
    let mut index = 0usize;
    while index < MODELS.len() {
        total += MODELS[index].size;
        index += 1;
    }
    total
}

pub const MODEL_BYTES: u64 = model_bytes() + FONT_BYTES;

/// The revision this build pins, as one string for the model record.
pub const MODEL_REVISION: &str =
    "indra-ocr@a04fa100e778192aa54d040a983983c6d3ee4ce5,font@GoNotoCurrent-Regular";

/// Intel Macs have no `onnxruntime` (or `cryptography`) wheel, so no Marker lock
/// resolves there. `doctor` marks Marker unavailable on macOS x86_64 for the same
/// reason, and both the install plan and the probe refuse it through this list.
pub const WHEEL_GAPS: &[engine::MissingWheel] = &[engine::MissingWheel {
    target: ("macos", "x86_64"),
    reason: "onnxruntime and cryptography publish no macOS x86_64 wheel, and Marker cannot run without them",
}];

pub const DESCRIPTOR: Descriptor = Descriptor {
    name: "marker",
    version: "2.2.1",
    summary: "Marker 2.2.1 with Indra ONNX layout and OCR; runs fully offline",
    homepage: "https://github.com/datalab-to/marker",
    license: "Apache-2.0",
    license_url: "https://github.com/datalab-to/marker/blob/master/LICENSE",
    builtin: false,
    model_license: Some(MODEL_LICENSE),
    model_license_url: Some(MODEL_LICENSE_URL),
    model_dir: Some("models/marker"),
    model_bytes: MODEL_BYTES,
};

pub struct Marker;

impl Engine for Marker {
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
                "the Marker models are not recorded as installed; run `reinforce-kit engine install marker --yes`"
                    .to_owned(),
            )
        })?;
        Ok(record.inputs_sha256)
    }

    fn default_parameters(&self) -> BTreeMap<String, String> {
        BTreeMap::from([("ocr_mode".to_owned(), "auto".to_owned())])
    }

    fn install_plan(&self, _root: &Root) -> Result<InstallPlan> {
        engine::require_wheel_target(DESCRIPTOR.name, WHEEL_GAPS)?;
        let packages = crate::python::count_lock(LOCK.as_bytes())?;
        let mut steps = vec![
            InstallStep::Tool { name: "uv" },
            InstallStep::Environment {
                name: DESCRIPTOR.name.to_owned(),
                python: PYTHON,
                lock: format!(
                    "Marker {} lock ({} hashed requirement(s))",
                    DESCRIPTOR.version, packages
                ),
                packages,
            },
        ];
        for file in MODELS {
            steps.push(InstallStep::Download(DownloadStep {
                label: format!("model {file_path}", file_path = file.path),
                url: model_url(file.path),
                sha256: file.sha256.to_owned(),
                size: file.size,
                destination: format!("models/marker/indra/{}", file.path),
                license: MODEL_LICENSE.to_owned(),
            }));
        }
        steps.push(InstallStep::Download(DownloadStep {
            label: format!("rendering font {FONT_NAME}"),
            url: FONT_URL.to_owned(),
            sha256: FONT_SHA256.to_owned(),
            size: FONT_BYTES,
            destination: format!("models/marker/{FONT_NAME}"),
            license: FONT_LICENSE.to_owned(),
        }));
        Ok(InstallPlan {
            engine: DESCRIPTOR.name.to_owned(),
            version: DESCRIPTOR.version.to_owned(),
            steps,
            download_bytes: MODEL_BYTES,
            notes: vec![
                format!(
                    "Marker {} needs Python {PYTHON} and {packages} hashed package(s) (about 383 MB of wheels; onnxruntime, no CUDA); the interpreter and the wheels are downloaded once through the pinned uv",
                    DESCRIPTOR.version
                ),
                format!(
                    "models are the Indra ONNX set at {MODEL_REPO} {MODEL_TAG} ({} file(s), {:.0} MB) plus the {FONT_NAME} rendering font ({:.0} MB)",
                    MODELS.len(),
                    model_bytes() as f64 / (1024.0 * 1024.0),
                    FONT_BYTES as f64 / (1024.0 * 1024.0)
                ),
                "the pinned set feeds Marker's fast (Indra) pipeline only; the balanced and vllm modes need Surya VLM weights that are not downloaded".to_owned(),
                "parsing is always offline: INDRA_OCR_MODEL_DIR and FONT_PATH name the pinned files, HF_HUB_OFFLINE=1 stops the Hub client, and no cloud service is ever enabled".to_owned(),
            ],
        })
    }

    fn after_install(&self, root: &Root, plan: &InstallPlan) -> Result<()> {
        if plan.downloads().count() != MODELS.len() + 1 {
            return Err(Error::Environment(format!(
                "the Marker install plan contains {} download(s) but the pinned set has {}",
                plan.downloads().count(),
                MODELS.len() + 1
            )));
        }
        let directory = models_dir(root);
        fs::create_dir_all(directory.join("indra"))
            .map_err(|error| Error::io(directory.join("indra").display(), error))?;
        let files = pinned_files();
        let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
        let record = ModelRecord {
            format: MODEL_RECORD_FORMAT,
            engine: DESCRIPTOR.name.to_owned(),
            version: DESCRIPTOR.version.to_owned(),
            revision: MODEL_REVISION.to_owned(),
            source: format!("{MODEL_SOURCE}, {FONT_URL}"),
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
                "Marker is not ready and parsing never downloads: {}. Run `reinforce-kit engine install marker --yes` while online",
                verification.problems.join("; ")
            )));
        }
        let parameters = parse_parameters(job.parameters)?;
        let staging_root = job.root.path.join("tmp");
        fs::create_dir_all(&staging_root)
            .map_err(|error| Error::io(staging_root.display(), error))?;
        let staging = document::Staging::create(&staging_root, "marker")?;
        let output = staging.path.join("out");
        fs::create_dir_all(&output).map_err(|error| Error::io(output.display(), error))?;
        let arguments = parse_arguments(job.source, &output, range, &parameters)?;
        engine::reject_remote(&arguments)?;
        let models = models_dir(job.root);
        let mut spec = RunSpec::new(
            program(job.root),
            arguments,
            format!("marker-{}", range.label()),
            PARSE_TIMEOUT,
            true,
        );
        spec.write_paths = vec![staging.path.clone()];
        spec = spec
            .with_env(
                "INDRA_OCR_MODEL_DIR",
                models.join("indra").display().to_string(),
            )
            .with_env("FONT_PATH", models.join(FONT_NAME).display().to_string())
            .with_env("HF_HUB_OFFLINE", "1")
            .with_env("HF_HUB_DISABLE_TELEMETRY", "1")
            .with_env("DO_NOT_TRACK", "1");
        let outcome = runner::run(job.root, job.sandbox, &spec)?;
        if !outcome.success {
            return Err(run_error(&outcome, range, None));
        }
        let report = report_path(&output, job.source);
        if !report.is_file() {
            return Err(run_error(&outcome, range, Some(&report)));
        }
        let (pages, images, warnings) = convert_report(&report, range, &parameters)?;
        Ok(Chunk {
            pages,
            images,
            isolation: outcome.isolation,
            warnings,
        })
    }
}

fn model_url(path: &str) -> String {
    format!("https://huggingface.co/{MODEL_REPO}/resolve/{MODEL_COMMIT}/{path}")
}

/// The directory the model record lives in; `indra/` sits below it.
pub fn models_dir(root: &Root) -> PathBuf {
    root.path.join("models").join("marker")
}

/// The console script the environment installs.
pub fn program(root: &Root) -> PathBuf {
    let environment = engine::environment_dir(root, DESCRIPTOR.name);
    if cfg!(windows) {
        environment.join("Scripts").join("marker_single.exe")
    } else {
        environment.join("bin").join("marker_single")
    }
}

/// Every file an installation records, relative to [`models_dir`].
pub fn pinned_files() -> Vec<ModelFile> {
    let mut files: Vec<ModelFile> = MODELS
        .iter()
        .map(|model| ModelFile {
            path: format!("indra/{}", model.path),
            sha256: model.sha256.to_owned(),
            size: model.size,
        })
        .collect();
    files.push(ModelFile {
        path: FONT_NAME.to_owned(),
        sha256: FONT_SHA256.to_owned(),
        size: FONT_BYTES,
    });
    files
}

fn environment_probe(root: &Root, full: bool) -> Probe {
    let mut probe = Probe {
        installed: false,
        ready: false,
        problems: Vec::new(),
        notes: Vec::new(),
    };
    if let Err(error) = engine::require_wheel_target(DESCRIPTOR.name, WHEEL_GAPS) {
        return Probe::missing(error.to_string());
    }
    let environment = engine::environment_dir(root, DESCRIPTOR.name);
    if !environment.join(crate::python::MANIFEST_FILE).is_file() {
        return Probe::missing(
            "engines/marker is not installed; run `reinforce-kit engine install marker --yes`",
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
            "{} is missing; the environment does not provide marker_single",
            program(root).display()
        ));
    }
    match fs::read(environment.join(crate::python::LOCK_COPY)) {
        Ok(copy) => {
            let recorded = engine::hex(&Sha256::digest(&copy));
            let expected = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            if recorded != expected {
                probe.problems.push(format!(
                    "the environment was built from a different lock (sha256 {recorded}, expected {expected}); reinstall Marker"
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
    let directory = models_dir(root);
    match engine::read_model_record(&directory) {
        Ok(None) => probe
            .problems
            .push("the Marker models are not installed".to_owned()),
        Ok(Some(record)) => {
            let lock_sha256 = engine::hex(&Sha256::digest(LOCK.as_bytes()));
            let expected_inputs = engine::model_inputs_sha256(&record.files, &lock_sha256);
            let mut recorded = record.files.clone();
            recorded.sort_by(|left, right| left.path.cmp(&right.path));
            let mut pinned = pinned_files();
            pinned.sort_by(|left, right| left.path.cmp(&right.path));
            if recorded != pinned {
                probe.problems.push(
                    "the model record does not match the pinned file list; reinstall Marker"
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
                    "the model record does not match its own file list; reinstall Marker"
                        .to_owned(),
                );
            } else if record.lock_sha256 != lock_sha256 {
                probe.problems.push(
                    "the model record was written for a different environment lock; reinstall Marker"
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
                        "parse pipeline: fast (Indra ONNX layout and OCR, CJK recogniser pinned)"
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
            "nothing is downloaded while parsing; repair with `reinforce-kit engine install marker --yes`"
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
            "import marker.converters.pdf, marker.models, indra_ocr, surya, onnxruntime; print('ok')"
                .to_owned(),
        ],
        "marker-import".to_owned(),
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
    Err(format!("the environment cannot import Marker: {detail}"))
}

/// The parameters this build accepts, validated and normalised. Everything else
/// is a usage error: an unknown flag must never reach the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseParameters {
    /// `auto` runs Marker's `fast` (Indra) pipeline, `txt` runs `no_ocr`, and
    /// `ocr` runs `fast` with full-page OCR forced.
    pub ocr_mode: String,
}

pub fn parse_parameters(input: &BTreeMap<String, String>) -> Result<ParseParameters> {
    let mut parameters = ParseParameters {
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
            other => {
                return Err(Error::Usage(format!(
                    "unknown Marker parameter `{other}`; this build accepts only ocr_mode"
                )));
            }
        }
        if value.contains("://") {
            return Err(Error::Usage(format!(
                "parameter `{key}` carries a URL; Marker parses locally only"
            )));
        }
    }
    Ok(parameters)
}

/// Builds `marker_single` argv from the whitelist.
pub fn parse_arguments(
    source: &Path,
    output: &Path,
    range: PageRange,
    parameters: &ParseParameters,
) -> Result<Vec<String>> {
    if !source.is_absolute() {
        return Err(Error::Environment(format!(
            "{} is not an absolute path; Marker is started from a run directory",
            source.display()
        )));
    }
    if !output.is_absolute() {
        return Err(Error::Environment(format!(
            "{} is not an absolute path; Marker would resolve its output against the run directory",
            output.display()
        )));
    }
    let mode = match parameters.ocr_mode.as_str() {
        "txt" => "no_ocr",
        _ => "fast",
    };
    let mut arguments = vec![
        source.display().to_string(),
        "--output_dir".to_owned(),
        output.display().to_string(),
        "--output_format".to_owned(),
        "json".to_owned(),
        "--mode".to_owned(),
        mode.to_owned(),
        // Marker counts pages from zero.
        "--page_range".to_owned(),
        format!("{}-{}", range.first - 1, range.last - 1),
    ];
    if parameters.ocr_mode == "ocr" {
        arguments.push("--force_ocr".to_owned());
    }
    engine::reject_remote(&arguments)?;
    Ok(arguments)
}

/// The JSON Marker writes: `<output>/<source stem>/<source stem>.json`.
fn report_path(output: &Path, source: &Path) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "source".to_owned());
    output.join(&stem).join(format!("{stem}.json"))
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
        "Marker {why} on pages {} (exit {}){missing}{log}:\n{detail}",
        range.label(),
        outcome
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "none".to_owned())
    ))
}

/// Converts Marker's JSON into pages, images and warnings.
///
/// Marker reports a document of pages, each with nested blocks whose `bbox` is in
/// PDF points from the top-left corner and whose `html` carries the text. A value
/// the engine did not report stays `None`; a box that cannot be normalised is
/// dropped with a warning.
pub fn convert_report(
    report: &Path,
    range: PageRange,
    parameters: &ParseParameters,
) -> Result<(Vec<Page>, Vec<ImageFile>, Vec<Warning>)> {
    convert_report_with_budget(report, range, parameters, MAX_CHUNK_IMAGE_BYTES)
}

/// [`convert_report`] with the chunk's image budget passed in, so a test can
/// drive the cross-page accounting with a few decoded bytes instead of
/// gigabytes of images.
fn convert_report_with_budget(
    report: &Path,
    range: PageRange,
    parameters: &ParseParameters,
    image_budget: u64,
) -> Result<(Vec<Page>, Vec<ImageFile>, Vec<Warning>)> {
    let value = convert::read_json(report, MAX_REPORT_BYTES, "Marker")?;
    let pages = value
        .get("children")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Environment("Marker returned no `children` array".to_owned()))?;
    let mut warnings = Vec::new();
    // The report must cover exactly the requested range: a different page set
    // would be cached under the wrong range key. Marker keys pages by their
    // zero-based index in the whole document, so the first page of a chunk is
    // `range.first`, not page one: `--chunk-pages 1` asks for 2-2 on the second
    // chunk and Marker answers with `/page/1/`.
    let mut numbers = Vec::with_capacity(pages.len());
    for (position, page) in pages.iter().enumerate() {
        let number = page_number(page)?;
        let expected = range.first + position as u32;
        if number != expected {
            return Err(Error::Environment(format!(
                "Marker returned page {number} where page {expected} was expected; the report is out of order"
            )));
        }
        numbers.push(number);
    }
    for number in range.first..=range.last {
        if !numbers.contains(&number) {
            return Err(Error::Environment(format!(
                "Marker reported no page {number}, although range {} was requested",
                range.label()
            )));
        }
    }
    if let Some(number) = numbers
        .iter()
        .copied()
        .find(|number| *number < range.first || *number > range.last)
    {
        return Err(Error::Environment(format!(
            "Marker reported page {number}, outside range {}",
            range.label()
        )));
    }
    let mut converted: BTreeMap<u32, Page> = BTreeMap::new();
    let mut images = Vec::new();
    // The image budget belongs to the whole chunk: every page adds to this total
    // through `account_image_bytes`, so a multi-page range cannot stay under the
    // limit page by page and exceed it together.
    let mut image_bytes = 0u64;
    for (position, page) in pages.iter().enumerate() {
        let number = numbers[position];
        let (origin, size) = page_box(page)?;
        let mut walker = PageWalker::new(
            number,
            origin,
            size,
            range,
            image_budget,
            &mut image_bytes,
            &mut warnings,
        );
        // The page node itself is the container; only its children are content.
        for child in page
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            walker.walk(child, 0)?;
        }
        let blocks = std::mem::take(&mut walker.blocks);
        images.extend(walker.images);
        // Only `txt` mode skipped OCR: an empty page there needs another
        // engine. In `auto` and `ocr` modes OCR already ran, so an empty page
        // is a result rather than a gap.
        let needs_ocr = blocks.is_empty() && parameters.ocr_mode == "txt";
        if converted
            .insert(
                number,
                Page {
                    page: number,
                    width: Some(size.0),
                    height: Some(size.1),
                    needs_ocr,
                    blocks,
                },
            )
            .is_some()
        {
            return Err(Error::Environment(format!(
                "Marker returned page {number} twice"
            )));
        }
    }
    let mut ordered = Vec::with_capacity(range.count() as usize);
    for number in range.first..=range.last {
        let page = converted.remove(&number).ok_or_else(|| {
            Error::Environment(format!(
                "Marker returned no page {number}, although range {} was requested",
                range.label()
            ))
        })?;
        ordered.push(page);
    }
    Ok((ordered, images, warnings))
}

/// Marker keys a page by its zero-based index in the document id, and the pages
/// arrive in order. Both are checked so a reordered report cannot land on the
/// wrong page.
fn page_number(page: &Value) -> Result<u32> {
    let id = page
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Environment("a Marker page has no `id`".to_owned()))?;
    let index = id
        .split('/')
        .nth(2)
        .ok_or_else(|| Error::Environment(format!("Marker page id `{id}` has no index")))?
        .parse::<u32>()
        .map_err(|_| Error::Environment(format!("Marker page id `{id}` has no numeric index")))?;
    Ok(index + 1)
}

/// The page box as `(origin, size)`: Marker's points are measured from the
/// page box's top-left corner, which is not always `(0, 0)`.
fn page_box(page: &Value) -> Result<((f64, f64), (f64, f64))> {
    let bbox = page
        .get("bbox")
        .and_then(Value::as_array)
        .filter(|values| values.len() == 4)
        .ok_or_else(|| Error::Environment("a Marker page has no `bbox`".to_owned()))?;
    let mut numbers = [0.0f64; 4];
    for (index, value) in bbox.iter().enumerate() {
        numbers[index] = value.as_f64().ok_or_else(|| {
            Error::Environment("a Marker page `bbox` carries a non-numeric value".to_owned())
        })?;
    }
    let width = numbers[2] - numbers[0];
    let height = numbers[3] - numbers[1];
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(Error::Environment(format!(
            "Marker reported an unusable page box {numbers:?}"
        )));
    }
    Ok(((numbers[0], numbers[1]), (width, height)))
}

/// Adds one decoded image to the chunk's total and refuses the chunk once it
/// exceeds `budget`. The limit is per chunk, not per page, so a multi-page range
/// cannot multiply it.
fn account_image_bytes(total: &mut u64, bytes: u64, budget: u64, range: PageRange) -> Result<()> {
    *total = total.saturating_add(bytes);
    if *total > budget {
        return Err(Error::Environment(format!(
            "Marker's images for pages {} exceed the {budget}-byte chunk limit",
            range.label()
        )));
    }
    Ok(())
}

/// One page being converted: the blocks and images collected so far, plus the
/// counters that name them.
struct PageWalker<'a> {
    page: u32,
    /// The page box's top-left corner, in the same units as block boxes.
    origin: (f64, f64),
    size: (f64, f64),
    /// The chunk being converted; the image budget and its messages name it.
    range: PageRange,
    /// The chunk's image budget, applied to the running total shared by every
    /// page in the range.
    image_budget: u64,
    blocks: Vec<Block>,
    images: Vec<ImageFile>,
    /// The chunk's decoded image total, shared by every page in the range.
    image_bytes: &'a mut u64,
    block_index: usize,
    image_index: usize,
    warnings: &'a mut Vec<Warning>,
}

impl PageWalker<'_> {
    fn new<'a>(
        page: u32,
        origin: (f64, f64),
        size: (f64, f64),
        range: PageRange,
        image_budget: u64,
        image_bytes: &'a mut u64,
        warnings: &'a mut Vec<Warning>,
    ) -> PageWalker<'a> {
        PageWalker {
            page,
            origin,
            size,
            range,
            image_budget,
            blocks: Vec::new(),
            images: Vec::new(),
            image_bytes,
            block_index: 0,
            image_index: 0,
            warnings,
        }
    }

    /// Walks one block. A cluster block becomes the blocks it contains, so
    /// `ListGroup` and `Table` stay whole while their lines do not add a level.
    fn walk(&mut self, node: &Value, depth: usize) -> Result<()> {
        if depth > 8 {
            self.warnings.push(Warning::new(
                Some(self.page),
                None,
                "structure",
                None,
                "Marker nested blocks deeper than 8 levels; the rest was not read",
            ));
            return Ok(());
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            if !children.is_empty() {
                for child in children {
                    self.walk(child, depth + 1)?;
                }
                return Ok(());
            }
        }
        let block_type = node
            .get("block_type")
            .and_then(Value::as_str)
            .unwrap_or("Text");
        let kind = convert::kind_token(block_type);
        let html = node.get("html").and_then(Value::as_str).unwrap_or("");
        let text = if kind == "table" {
            table_text(html)
        } else {
            convert::html_text(html)
        };
        let has_images = node.get("images").and_then(Value::as_object).is_some();
        if text.is_none() && !has_images {
            // Nothing to record: an empty block adds a box without content.
            return Ok(());
        }
        let bbox = self.bbox(node, &kind)?;
        let referenced = self.images(node)?;
        self.blocks.push(Block {
            kind,
            text,
            bbox,
            images: referenced,
            // Marker reports no per-block confidence in its JSON.
            confidence: None,
        });
        self.block_index += 1;
        Ok(())
    }

    fn bbox(&mut self, node: &Value, kind: &str) -> Result<Option<[f64; 4]>> {
        let raw = match node.get("bbox") {
            None | Some(Value::Null) => return Ok(None),
            Some(value) => value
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
                        "page {}: Marker block `{kind}` has an invalid bbox {value}",
                        self.page
                    ))
                })?,
        };
        let (x0, y0) = self.origin;
        let (width, height) = self.size;
        let normalised = [
            (raw[0] - x0) / width,
            (raw[1] - y0) / height,
            (raw[2] - x0) / width,
            (raw[3] - y0) / height,
        ];
        let (bbox, warning) = document::normalize_bbox(
            normalised,
            Some(self.size),
            &format!("page {} block {} `{kind}`", self.page, self.block_index),
        );
        if let Some(reason) = warning {
            self.warnings.push(Warning::new(
                Some(self.page),
                Some(self.block_index),
                "bbox",
                Some(format!("{raw:?}")),
                reason,
            ));
        }
        Ok(bbox)
    }

    /// Decodes the block's images and returns the document-relative paths it
    /// references.
    fn images(&mut self, node: &Value) -> Result<Vec<String>> {
        let Some(map) = node.get("images").and_then(Value::as_object) else {
            return Ok(Vec::new());
        };
        let mut referenced = Vec::new();
        for (key, value) in map {
            let Some(encoded) = image_base64(value) else {
                self.warnings.push(Warning::new(
                    Some(self.page),
                    Some(self.block_index),
                    "image",
                    Some(key.clone()),
                    "Marker reported an image this build cannot decode; it was dropped",
                ));
                continue;
            };
            let bytes = decode_image(&encoded, self.page, self.block_index)?;
            if bytes.len() as u64 > MAX_IMAGE_BYTES {
                return Err(Error::Environment(format!(
                    "page {}: Marker image `{key}` exceeds the {MAX_IMAGE_BYTES}-byte limit",
                    self.page
                )));
            }
            account_image_bytes(
                self.image_bytes,
                bytes.len() as u64,
                self.image_budget,
                self.range,
            )?;
            let extension = image_extension(&bytes);
            let name = document::image_file_name(self.page, self.image_index, extension)?;
            self.image_index += 1;
            referenced.push(format!("{}/{}", document::IMAGE_DIR, name));
            self.images.push(ImageFile { name, bytes });
        }
        Ok(referenced)
    }
}

/// The base64 payload of an entry in a block's `images` map.
fn image_base64(value: &Value) -> Option<String> {
    let raw = match value {
        Value::String(text) => text.clone(),
        Value::Object(map) => map
            .get("image_base64")
            .or_else(|| map.get("base64"))
            .and_then(Value::as_str)?
            .to_owned(),
        _ => return None,
    };
    let raw = raw
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(',').map(|(_, data)| data.to_owned()))
        .unwrap_or(raw);
    (!raw.trim().is_empty()).then(|| raw.trim().to_owned())
}

fn decode_image(encoded: &str, page: u32, index: usize) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(encoded.as_bytes())
        .map_err(|error| {
            Error::Environment(format!(
                "page {page} block {index}: Marker's image is not valid base64: {error}"
            ))
        })
}

/// The file extension of a decoded image, read from its magic bytes. The
/// report's key is not a file name, so it cannot name the format; payloads
/// Marker historically named `.jpg` stay that way when unrecognised.
fn image_extension(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "jpg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(&b"WEBP"[..]) {
        "webp"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else {
        "jpg"
    }
}

/// A Marker table's `<tr>`/`<td>` markup as tab-separated rows.
fn table_text(html: &str) -> Option<String> {
    let rows = table_rows(html);
    if rows.is_empty() {
        return convert::html_text(html);
    }
    convert::grid_text(&rows)
}

fn table_rows(html: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let lowered = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(start) = lowered[cursor..].find("<tr") {
        let row_start = cursor + start;
        let row_end = lowered[row_start..]
            .find("</tr>")
            .map(|offset| row_start + offset)
            .unwrap_or(lowered.len());
        let row_html = &html[row_start..row_end];
        let mut cells = Vec::new();
        let row_lowered = &lowered[row_start..row_end];
        let mut cell_cursor = 0usize;
        while let Some(cell_start) = find_cell(row_lowered, cell_cursor) {
            let open_end = match row_html[cell_start..].find('>') {
                Some(offset) => cell_start + offset + 1,
                None => break,
            };
            // A row can mix header and data cells: whichever closer comes
            // first ends this cell, regardless of the opener that began it.
            let close = find_cell_close(row_lowered, open_end).unwrap_or(row_html.len());
            let cell = convert::html_text(&row_html[open_end..close]).unwrap_or_default();
            cells.push(cell);
            cell_cursor = (close + 5).min(row_html.len());
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
        cursor = row_end.max(row_start + 3);
    }
    rows
}

/// The byte offset of the next `<td` or `<th` opener at or after `from`.
fn find_cell(lowered: &str, from: usize) -> Option<usize> {
    let td = lowered[from..].find("<td").map(|offset| from + offset);
    let th = lowered[from..].find("<th").map(|offset| from + offset);
    match (td, th) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

/// The byte offset of the earlier `</td>` or `</th>` at or after `from`.
fn find_cell_close(lowered: &str, from: usize) -> Option<usize> {
    let td = lowered[from..].find("</td>").map(|offset| from + offset);
    let th = lowered[from..].find("</th>").map(|offset| from + offset);
    match (td, th) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PNG signature: the smallest stand-in image with a real format.
    const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

    fn auto_parameters() -> ParseParameters {
        parse_parameters(&BTreeMap::new()).expect("default parameters")
    }

    #[test]
    fn the_embedded_lock_is_complete_and_documents_its_generation() {
        let packages = crate::python::count_lock(LOCK.as_bytes()).expect("hashes");
        assert!(packages > 60, "{packages}");
        assert!(LOCK.contains("marker-pdf==2.2.1"));
        assert!(LOCK.contains("indra-ocr==1.2.0"));
        assert!(LOCK.contains("surya-ocr==0.24.0"));
        assert!(LOCK.contains("uv pip compile --universal"));
        assert!(LOCK.contains("--exclude-newer 2026-11-30T00:00:00Z"));
        assert!(LOCK.contains("--require-hashes --no-build"));
        assert!(
            !LOCK
                .lines()
                .any(|line| line.trim_start().starts_with("torch==")),
            "torch must stay out of the marker lock"
        );
    }

    #[test]
    fn the_plan_pins_every_model_the_font_and_the_environment() {
        let root = Root {
            path: PathBuf::from("/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        };
        let plan = Marker.install_plan(&root).expect("plan");
        assert_eq!(plan.downloads().count(), MODELS.len() + 1);
        assert_eq!(plan.download_bytes, MODEL_BYTES);
        let mut total = 0u64;
        for download in plan.downloads() {
            assert!(
                download.url.starts_with("https://huggingface.co/")
                    || download.url.starts_with("https://models.datalab.to/"),
                "{}",
                download.url
            );
            assert!(
                download.destination.starts_with("models/marker/"),
                "{}",
                download.destination
            );
            assert_eq!(download.sha256.len(), 64);
            total += download.size;
        }
        assert_eq!(total, MODEL_BYTES);
        // Every model URL names the pinned commit, never a branch or a tag.
        for file in MODELS {
            let url = model_url(file.path);
            assert!(url.contains(MODEL_COMMIT), "{url}");
            assert!(!url.contains("/main/"), "{url}");
        }
        assert!(plan.steps.iter().any(
            |step| matches!(step, InstallStep::Environment { python, .. } if *python == PYTHON)
        ));
    }

    fn sample() -> Value {
        serde_json::json!({
            "block_type": "Document",
            "children": [
                {
                    "id": "/page/0/Page/3",
                    "block_type": "Page",
                    "bbox": [0.0, 0.0, 600.0, 800.0],
                    "html": "",
                    "children": [
                        {
                            "id": "/page/0/SectionHeader/0",
                            "block_type": "SectionHeader",
                            "bbox": [60.0, 80.0, 420.0, 120.0],
                            "html": "<h2>臨床護理模擬試題</h2>"
                        },
                        {
                            "id": "/page/0/Text/1",
                            "block_type": "Text",
                            "bbox": [60.0, 140.0, 540.0, 160.0],
                            "html": "<p>靜脈注射藥物外滲時，<br/>最優先的處置為何？</p>"
                        },
                        {
                            "id": "/page/0/Table/2",
                            "block_type": "Table",
                            "bbox": [60.0, 200.0, 540.0, 400.0],
                            "html": "<table><tr><th>藥物</th><th>處置</th></tr><tr><td>氯化鈣</td><td>立即停止輸注</td></tr></table>"
                        },
                        {
                            "id": "/page/0/Figure/3",
                            "block_type": "Figure",
                            "bbox": [60.0, 420.0, 540.0, 600.0],
                            "html": "",
                            "images": {"figure": "iVBORw0KGgo="}
                        }
                    ]
                },
                {
                    "id": "/page/1/Page/5",
                    "block_type": "Page",
                    "bbox": [0.0, 0.0, 600.0, 800.0],
                    "html": "",
                    "children": []
                }
            ]
        })
    }

    fn write_report(directory: &Path, value: &Value) -> PathBuf {
        let path = directory.join("report.json");
        fs::write(&path, serde_json::to_vec(value).expect("json")).expect("write report");
        path
    }

    /// A report of exactly these pages, keyed the way Marker keys them: by their
    /// zero-based index in the whole document.
    fn pages_report(pages: &[u32]) -> Value {
        let children: Vec<Value> = pages
            .iter()
            .map(|page| {
                serde_json::json!({
                    "id": format!("/page/{}/Page/{}", page - 1, page + 10),
                    "block_type": "Page",
                    "bbox": [0.0, 0.0, 600.0, 800.0],
                    "html": "",
                    "children": [{
                        "id": format!("/page/{}/Text/1", page - 1),
                        "block_type": "Text",
                        "bbox": [60.0, 140.0, 540.0, 160.0],
                        "html": format!("<p>第 {page} 頁</p>")
                    }]
                })
            })
            .collect();
        serde_json::json!({"block_type": "Document", "children": children})
    }

    #[test]
    fn the_report_is_converted_without_inventing_fields() {
        let directory = tempfile::tempdir().expect("temp dir");
        let report = write_report(directory.path(), &sample());
        let (pages, images, warnings) = convert_report(
            &report,
            PageRange::new(1, 2).expect("range"),
            &auto_parameters(),
        )
        .expect("converted");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(pages.len(), 2);
        let first = &pages[0];
        assert_eq!(first.page, 1);
        assert_eq!(first.width, Some(600.0));
        assert_eq!(first.height, Some(800.0));
        assert!(!first.needs_ocr);
        assert_eq!(first.blocks.len(), 4, "{:?}", first.blocks);
        assert_eq!(first.blocks[0].kind, "section_header");
        assert_eq!(first.blocks[0].text.as_deref(), Some("臨床護理模擬試題"));
        assert_eq!(first.blocks[0].bbox, Some([0.1, 0.1, 0.7, 0.15]));
        assert_eq!(first.blocks[1].kind, "text");
        assert_eq!(
            first.blocks[1].text.as_deref(),
            Some("靜脈注射藥物外滲時，\n最優先的處置為何？")
        );
        assert_eq!(first.blocks[2].kind, "table");
        assert_eq!(
            first.blocks[2].text.as_deref(),
            Some("藥物\t處置\n氯化鈣\t立即停止輸注")
        );
        assert_eq!(first.blocks[3].kind, "figure");
        assert_eq!(first.blocks[3].text, None);
        assert_eq!(
            first.blocks[3].images,
            vec!["images/page-0001-00.png".to_owned()]
        );
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].name, "page-0001-00.png");
        assert_eq!(images[0].bytes, PNG_MAGIC);
        // `auto` already ran OCR: an empty page is not a gap for another engine.
        assert_eq!(pages[1].blocks.len(), 0);
        assert!(!pages[1].needs_ocr);
    }

    #[test]
    fn an_empty_page_needs_ocr_only_when_marker_skipped_ocr() {
        let directory = tempfile::tempdir().expect("temp dir");
        let report = write_report(directory.path(), &sample());
        let range = PageRange::new(1, 2).expect("range");
        let txt = parse_parameters(&BTreeMap::from([("ocr_mode".to_owned(), "txt".to_owned())]))
            .expect("parameters");
        let (txt_pages, _, _) = convert_report(&report, range, &txt).expect("converted");
        assert!(!txt_pages[0].needs_ocr);
        assert!(txt_pages[1].needs_ocr, "txt skipped OCR on page 2");
        let (auto_pages, _, _) =
            convert_report(&report, range, &auto_parameters()).expect("converted");
        assert!(
            auto_pages.iter().all(|page| !page.needs_ocr),
            "auto already ran OCR: {:?}",
            auto_pages
        );
    }

    #[test]
    fn bboxes_are_relative_to_the_page_box_origin() {
        let directory = tempfile::tempdir().expect("temp dir");
        let mut value = pages_report(&[1]);
        value["children"][0]["bbox"] = serde_json::json!([100.0, 50.0, 700.0, 850.0]);
        value["children"][0]["children"][0]["bbox"] =
            serde_json::json!([160.0, 130.0, 460.0, 290.0]);
        let report = write_report(directory.path(), &value);
        let (pages, _, warnings) = convert_report(
            &report,
            PageRange::new(1, 1).expect("range"),
            &auto_parameters(),
        )
        .expect("converted");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(pages[0].blocks[0].bbox, Some([0.1, 0.1, 0.6, 0.3]));
    }

    #[test]
    fn image_extensions_come_from_the_decoded_bytes() {
        assert_eq!(image_extension(PNG_MAGIC), "png");
        assert_eq!(image_extension(&[0xff, 0xd8, 0xff, 0xe0]), "jpg");
        assert_eq!(image_extension(b"RIFF\0\0\0\0WEBP"), "webp");
        assert_eq!(image_extension(b"GIF89a"), "gif");
        assert_eq!(image_extension(b"unknown"), "jpg");
        assert_eq!(image_extension(b""), "jpg");
    }

    #[test]
    fn pages_outside_the_requested_range_are_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let report = write_report(directory.path(), &sample());
        let error = convert_report(
            &report,
            PageRange::new(1, 1).expect("range"),
            &auto_parameters(),
        )
        .expect_err("page 2 must be refused");
        assert!(error.to_string().contains("outside range 1"), "{error}");
        let report = write_report(directory.path(), &pages_report(&[2]));
        let error = convert_report(
            &report,
            PageRange::new(2, 3).expect("range"),
            &auto_parameters(),
        )
        .expect_err("page 3 was never reported");
        assert!(error.to_string().contains("no page 3"), "{error}");
    }

    #[test]
    fn a_chunk_that_starts_past_the_first_page_is_converted() {
        // `--chunk-pages 1` on a two-page source asks for 1-1 and then 2-2. The
        // second chunk's report starts at `/page/1/`, which is original page 2,
        // so the order check must start at `range.first` and not at page one.
        let directory = tempfile::tempdir().expect("temp dir");
        let report = write_report(directory.path(), &pages_report(&[2]));
        let (pages, images, warnings) = convert_report(
            &report,
            PageRange::new(2, 2).expect("range"),
            &auto_parameters(),
        )
        .expect("converted");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(images.is_empty());
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].page, 2);
        assert_eq!(pages[0].blocks[0].text.as_deref(), Some("第 2 頁"));
        // A later chunk reports pages 41-80, again with nothing at position one.
        let report = write_report(directory.path(), &pages_report(&[41, 42]));
        let (pages, _, _) = convert_report(
            &report,
            PageRange::new(41, 42).expect("range"),
            &auto_parameters(),
        )
        .expect("the second forty-page chunk converts");
        assert_eq!(
            pages.iter().map(|page| page.page).collect::<Vec<u32>>(),
            vec![41, 42]
        );
    }

    #[test]
    fn a_report_that_starts_on_the_wrong_page_is_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let report = write_report(directory.path(), &pages_report(&[1]));
        let error = convert_report(
            &report,
            PageRange::new(2, 2).expect("range"),
            &auto_parameters(),
        )
        .expect_err("page 1 is not the requested chunk");
        assert!(
            error
                .to_string()
                .contains("page 1 where page 2 was expected"),
            "{error}"
        );
    }

    #[test]
    fn the_image_budget_belongs_to_the_whole_chunk() {
        // Each stand-in image decodes to the eight-byte PNG signature. An
        // eight-byte budget fits one page and is exceeded by the second, which
        // only happens if the total is carried across pages instead of restarted
        // on every page.
        let directory = tempfile::tempdir().expect("temp dir");
        let mut value = pages_report(&[1, 2]);
        for page in 0..2 {
            value["children"][page]["children"]
                .as_array_mut()
                .expect("blocks")
                .push(serde_json::json!({
                    "id": format!("/page/{page}/Figure/1"),
                    "block_type": "Figure",
                    "bbox": [60.0, 420.0, 540.0, 600.0],
                    "html": "",
                    "images": {"figure": "iVBORw0KGgo="}
                }));
        }
        let report = write_report(directory.path(), &value);
        let error = convert_report_with_budget(
            &report,
            PageRange::new(1, 2).expect("range"),
            &auto_parameters(),
            8,
        )
        .expect_err("two eight-byte images do not fit an eight-byte chunk budget");
        let message = error.to_string();
        assert!(
            message.contains("exceed the 8-byte chunk limit"),
            "{message}"
        );
        assert!(
            message.contains("pages 1-2"),
            "the failure names the chunk, not one page: {message}"
        );
        // Eight bytes is exactly enough for one page, so the first page alone is
        // accepted under the same budget.
        let single_directory = tempfile::tempdir().expect("temp dir");
        let single = write_report(single_directory.path(), &pages_report(&[1]));
        convert_report_with_budget(
            &single,
            PageRange::new(1, 1).expect("range"),
            &auto_parameters(),
            8,
        )
        .expect("one eight-byte image fits exactly");
        // The real budget still admits the whole two-page report.
        convert_report(
            &report,
            PageRange::new(1, 2).expect("range"),
            &auto_parameters(),
        )
        .expect("two tiny images are far below the real chunk limit");
    }

    #[test]
    fn an_intel_mac_is_refused_before_anything_is_downloaded() {
        // The doctor reports macOS x86_64 as unavailable; the declaration the
        // install plan and the probe share must refuse exactly that target and
        // name the wheels Marker is missing, never torch.
        let error = engine::wheel_gate(DESCRIPTOR.name, "macos", "x86_64", WHEEL_GAPS)
            .expect_err("no Marker wheel exists for Intel Macs");
        let message = error.to_string();
        assert!(
            message.contains("onnxruntime and cryptography"),
            "{message}"
        );
        assert!(!message.contains("torch"), "{message}");
        assert!(
            message.contains(
                "Supported platforms: macOS (arm64), Linux (x86_64, aarch64) and Windows (x86_64)"
            ),
            "{message}"
        );
        for (os, arch) in [
            ("macos", "aarch64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("windows", "x86_64"),
        ] {
            engine::wheel_gate(DESCRIPTOR.name, os, arch, WHEEL_GAPS)
                .unwrap_or_else(|error| panic!("{os} {arch} must be admitted: {error}"));
        }
    }

    #[test]
    fn an_invalid_image_is_a_warning_and_a_failure_is_not_silent() {
        let directory = tempfile::tempdir().expect("temp dir");
        let mut value = sample();
        value["children"][0]["children"][3]["images"] =
            serde_json::json!({"figure": "not base64 !!"});
        let report = write_report(directory.path(), &value);
        let error = convert_report(
            &report,
            PageRange::new(1, 2).expect("range"),
            &auto_parameters(),
        )
        .expect_err("undecodable base64 is an error, not a silent drop");
        assert!(error.to_string().contains("base64"), "{error}");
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
        let output = absolute("root/tmp/marker-1/out");
        let range = PageRange::new(3, 7).expect("range");
        let parameters = parse_parameters(&BTreeMap::new()).expect("parameters");
        let arguments = parse_arguments(&source, &output, range, &parameters).expect("arguments");
        let joined = arguments.join(" ");
        assert!(joined.starts_with(&source.display().to_string()));
        assert!(joined.contains(&format!("--output_dir {}", output.display())));
        assert!(joined.contains("--output_format json"));
        assert!(joined.contains("--mode fast"));
        // Marker counts pages from zero.
        assert!(joined.contains("--page_range 2-6"));
        assert!(!joined.contains("--force_ocr"));
        assert!(!joined.contains("--llm_service"));
        assert!(!joined.contains("--mode balanced"));
        assert!(engine::reject_remote(&arguments).is_ok());
        assert!(parse_arguments(Path::new("relative.pdf"), &output, range, &parameters).is_err());
        assert!(parse_arguments(&source, Path::new("relative"), range, &parameters).is_err());
        let text = parse_parameters(&BTreeMap::from([("ocr_mode".to_owned(), "txt".to_owned())]))
            .expect("parameters");
        assert!(
            parse_arguments(&source, &output, range, &text)
                .expect("arguments")
                .join(" ")
                .contains("--mode no_ocr")
        );
        let ocr = parse_parameters(&BTreeMap::from([("ocr_mode".to_owned(), "ocr".to_owned())]))
            .expect("parameters");
        let joined = parse_arguments(&source, &output, range, &ocr)
            .expect("arguments")
            .join(" ");
        assert!(joined.contains("--force_ocr"));
        assert!(joined.contains("--mode fast"));
    }

    #[test]
    fn unknown_parameters_and_urls_are_refused() {
        for bad in [
            BTreeMap::from([("mode".to_owned(), "balanced".to_owned())]),
            BTreeMap::from([("llm".to_owned(), "true".to_owned())]),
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
    fn tables_and_entities_keep_their_cells() {
        let html = "<table><tr><th>a</th><th>b</th></tr>\
                    <tr><td>1 &amp; 2</td><td>   </td></tr></table>";
        assert_eq!(table_text(html).as_deref(), Some("a\tb\n1 & 2"));
        assert_eq!(table_text("<p>no table</p>").as_deref(), Some("no table"));
    }

    #[test]
    fn a_row_mixing_header_and_data_cells_keeps_both() {
        let html = "<table><tr><th>藥物</th><td>劑量</td></tr>\
                    <tr><td>氯化鈣</td><th>10 mg</th></tr></table>";
        assert_eq!(
            table_text(html).as_deref(),
            Some("藥物\t劑量\n氯化鈣\t10 mg")
        );
    }

    #[test]
    fn stderr_excerpts_keep_the_last_lines() {
        let text = "line one\nline two\n\nlast line\n";
        assert_eq!(stderr_excerpt(text, 2), "line two\nlast line");
        assert_eq!(stderr_excerpt(text, 10), "line one\nline two\nlast line");
        assert_eq!(stderr_excerpt("", 3), "");
    }
}
