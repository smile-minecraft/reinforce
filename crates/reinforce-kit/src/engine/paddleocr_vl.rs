//! The `paddleocr-vl` engine: PaddleOCR-VL 0.9B in a pinned, offline-only
//! environment.
//!
//! PaddleOCR-VL is Baidu's 0.9B document parsing model: a NaViT-style vision
//! encoder followed by an ERNIE-4.5-0.3B language model. This engine reads whole
//! pages with it through transformers, so there is one runtime for it and for
//! `glm-ocr` (see [`crate::engine::vlm`]).
//!
//! The pinned set is the weight file, its configuration and its tokenizer at one
//! commit of `PaddlePaddle/PaddleOCR-VL`, published under Apache-2.0. The
//! repository's Python modules are deliberately not part of it: the runtime
//! carries the `PaddleOCRVLForConditionalGeneration` class, so no repository code
//! is executed and no `trust_remote_code` is ever passed.
//!
//! What is *not* pinned is the two-stage pipeline: PP-DocLayoutV2 (in the same
//! repository) is a Paddle inference program and would need `paddlepaddle` as a
//! second runtime. Without it the model reads a whole page and returns its text,
//! so blocks carry no coordinates. `paddlepaddle` would also narrow the platform
//! range (no macOS x86_64 and no Linux aarch64 wheel), while torch 2.15.0 only
//! lacks macOS x86_64.
//!
//! The upstream services are never used: PaddleOCR's hosted pipeline and the
//! `vl_rec_backend`/`vl_rec_server_url` server mode are not part of any argument
//! this build produces, [`engine::reject_remote`] refuses a URL or a remote
//! option before the child starts, and the driver refuses to run with a variable
//! that names a hosted endpoint.

use std::collections::BTreeMap;

use crate::document::Chunk;
use crate::engine::vlm::{self, PinnedModel, Spec, Vlm};
use crate::engine::{Descriptor, Engine, InstallPlan, PageRange, ParseJob, Probe};
use crate::error::Result;
use crate::root::Root;

pub use crate::engine::vlm::{LOCK, PYTHON, TRANSFORMERS};

/// Upstream model repository, the commit the files are pinned to, and where
/// they come from. The URLs name the commit, so the bytes cannot change under
/// a branch.
pub const MODEL_REPO: &str = "PaddlePaddle/PaddleOCR-VL";
pub const MODEL_COMMIT: &str = "dae2996584399c9fb7eabfeecf8acd2c7cae95b7";
pub const MODEL_SOURCE: &str = "https://huggingface.co/PaddlePaddle/PaddleOCR-VL";
pub const MODEL_LICENSE: &str = "Apache-2.0";
pub const MODEL_LICENSE_URL: &str =
    "https://huggingface.co/PaddlePaddle/PaddleOCR-VL/blob/main/LICENSE";
pub const MODEL_REVISION: &str = "PaddleOCR-VL@dae2996584399c9fb7eabfeecf8acd2c7cae95b7";

/// The family the driver selects; it fixes the transformers class.
pub const FAMILY: &str = "paddleocr-vl";
/// The prompt the model card documents for element and page recognition.
pub const PROMPT: &str = "OCR:";

/// Every file of the pinned revision this build reads: the weights, the
/// configuration and the tokenizer a whole-page OCR needs.
pub const MODELS: [PinnedModel; 12] = [
    PinnedModel {
        path: "LICENSE",
        size: 11_376,
        sha256: "b8c4d7deccd236af023af1c88c4d4e8f0fc2f41914e0fb23a3ec9678fb5a8456",
    },
    PinnedModel {
        path: "added_tokens.json",
        size: 25_381,
        sha256: "f59f889088e0fe21c523e7cf121bb6dca3b0bb148cb7159fbb4572c74dfc5644",
    },
    PinnedModel {
        path: "chat_template.jinja",
        size: 1_472,
        sha256: "ab4f984a185809daf6d36ebb6efa7a27c5fe7772ed7b0f0cabd3a1b30a2069cd",
    },
    PinnedModel {
        path: "config.json",
        size: 2_059,
        sha256: "ce7f4565f8b1db78532ad5d1b9ebe55c2139d49bd4cb04778b580a08a598f171",
    },
    PinnedModel {
        path: "generation_config.json",
        size: 133,
        sha256: "a6701d78ab3b4d972307cdec3b69d4c13f46e0d5140514f50ab7d84259324b94",
    },
    PinnedModel {
        path: "model.safetensors",
        size: 1_917_255_968,
        sha256: "3085f1042e184f68f8a412aa0f64f2c4b8562989598bbfba326aaa11fc685de8",
    },
    PinnedModel {
        path: "preprocessor_config.json",
        size: 641,
        sha256: "0c349d1210abce664bdba8986dc0637e94679b1fe90f13fcb18616a6466c4618",
    },
    PinnedModel {
        path: "processor_config.json",
        size: 137,
        sha256: "1568858960a9760c54431dae693a6152e601ff55cdf6d2eab97a4a99958faea0",
    },
    PinnedModel {
        path: "special_tokens_map.json",
        size: 1_152,
        sha256: "215bf3a1b155fafe3497f8790bedf280af92d29c2f0286c2f87a5c78baff8f7c",
    },
    PinnedModel {
        path: "tokenizer.json",
        size: 11_187_679,
        sha256: "f90f04fd8e5eb6dfa380f37d10c87392de8438dccb6768a2486b5a96ee76dba6",
    },
    PinnedModel {
        path: "tokenizer.model",
        size: 1_614_363,
        sha256: "34ef7db83df785924fb83d7b887b6e822a031c56e15cff40aaf9b982988180df",
    },
    PinnedModel {
        path: "tokenizer_config.json",
        size: 185_587,
        sha256: "2eb86166750a1ce6aaeb60d12ef7d88a68e5545ee986a2d266bf143ff8d26f3c",
    },
];

pub const MODEL_BYTES: u64 = vlm::model_bytes(&MODELS);

/// Intel Macs have no torch or torchvision wheel, so no environment of this
/// runtime resolves there; the install plan and the probe refuse that target
/// through this list, and `doctor` reports it.
pub const WHEEL_GAPS: &[crate::engine::MissingWheel] = &[crate::engine::TORCH_WHEEL_GAP];

pub const DESCRIPTOR: Descriptor = Descriptor {
    name: "paddleocr-vl",
    version: "0.9B",
    summary: "PaddleOCR-VL 0.9B reads whole pages with a pinned vision-language model, offline",
    homepage: "https://github.com/PaddlePaddle/PaddleOCR",
    license: "Apache-2.0",
    license_url: MODEL_LICENSE_URL,
    builtin: false,
    model_license: Some(MODEL_LICENSE),
    model_license_url: Some(MODEL_LICENSE_URL),
    model_dir: Some("models/paddleocr-vl"),
    model_bytes: MODEL_BYTES,
};

pub static SPEC: Spec = Spec {
    descriptor: DESCRIPTOR,
    model_dir: "models/paddleocr-vl",
    family: FAMILY,
    prompt: PROMPT,
    repo: MODEL_REPO,
    commit: MODEL_COMMIT,
    revision: MODEL_REVISION,
    source: MODEL_SOURCE,
    model_license: MODEL_LICENSE,
    model_license_url: MODEL_LICENSE_URL,
    models: &MODELS,
    model_bytes: MODEL_BYTES,
    wheel_gaps: WHEEL_GAPS,
    cloud_service: "PaddleOCR's hosted pipeline",
};

static ENGINE: Vlm = Vlm::new(&SPEC);

/// The engine the registry builds.
pub struct PaddleOcrVl;

impl Engine for PaddleOcrVl {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    fn probe(&self, root: &Root) -> Probe {
        ENGINE.probe(root)
    }

    fn verify(&self, root: &Root) -> Probe {
        ENGINE.verify(root)
    }

    fn health(&self, root: &Root) -> Vec<String> {
        ENGINE.health(root)
    }

    fn inputs_sha256(&self, root: &Root) -> Result<String> {
        ENGINE.inputs_sha256(root)
    }

    fn default_parameters(&self) -> BTreeMap<String, String> {
        ENGINE.default_parameters()
    }

    fn install_plan(&self, root: &Root) -> Result<InstallPlan> {
        ENGINE.install_plan(root)
    }

    fn after_install(&self, root: &Root, plan: &InstallPlan) -> Result<()> {
        ENGINE.after_install(root, plan)
    }

    fn parse(&self, job: &ParseJob<'_>, range: PageRange) -> Result<Chunk> {
        ENGINE.parse(job, range)
    }
}

/// The directory the pinned files live in.
pub fn models_dir(root: &Root) -> std::path::PathBuf {
    SPEC.models_dir(root)
}

/// The interpreter a parse is started with.
pub fn program(root: &Root) -> std::path::PathBuf {
    SPEC.program(root)
}

/// Every file an installation records, relative to [`models_dir`].
pub fn pinned_files() -> Vec<crate::engine::ModelFile> {
    SPEC.pinned_files()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_declares_its_upstream_and_licence() {
        assert_eq!(DESCRIPTOR.name, "paddleocr-vl");
        assert_eq!(DESCRIPTOR.version, "0.9B");
        const { assert!(!DESCRIPTOR.builtin) };
        assert_eq!(DESCRIPTOR.model_dir, Some("models/paddleocr-vl"));
        assert_eq!(DESCRIPTOR.model_bytes, MODEL_BYTES);
        assert_eq!(DESCRIPTOR.model_license, Some("Apache-2.0"));
        assert!(
            DESCRIPTOR
                .model_license_url
                .unwrap()
                .contains("PaddleOCR-VL")
        );
        assert_eq!(SPEC.family, "paddleocr-vl");
        assert_eq!(SPEC.prompt, "OCR:");
        assert_eq!(SPEC.commit, MODEL_COMMIT);
        assert_eq!(MODELS.len(), 12);
        // Every file carries a real hash and no two paths collide.
        let mut paths: Vec<&str> = MODELS.iter().map(|model| model.path).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), MODELS.len());
        for model in MODELS {
            assert_eq!(model.sha256.len(), 64);
            assert!(model.size > 0);
        }
        assert_eq!(
            MODEL_BYTES,
            MODELS.iter().map(|model| model.size).sum::<u64>()
        );
    }

    fn root() -> Root {
        Root {
            path: std::path::PathBuf::from("/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        }
    }

    #[test]
    fn the_plan_pins_every_model_and_the_runtime() {
        let plan = PaddleOcrVl.install_plan(&root()).expect("plan");
        assert_eq!(plan.engine, "paddleocr-vl");
        assert_eq!(plan.downloads().count(), MODELS.len());
        assert_eq!(plan.download_bytes, MODEL_BYTES);
        let mut total = 0u64;
        for download in plan.downloads() {
            assert!(
                download
                    .url
                    .starts_with("https://huggingface.co/PaddlePaddle/PaddleOCR-VL/resolve/"),
                "{}",
                download.url
            );
            assert!(download.url.contains(MODEL_COMMIT), "{}", download.url);
            assert!(!download.url.contains("/main/"), "{}", download.url);
            assert!(
                download.destination.starts_with("models/paddleocr-vl/"),
                "{}",
                download.destination
            );
            assert_eq!(download.sha256.len(), 64);
            assert_eq!(download.license, MODEL_LICENSE);
            total += download.size;
        }
        assert_eq!(total, MODEL_BYTES);
        assert!(plan.steps.iter().any(
            |step| matches!(step, crate::engine::InstallStep::Environment { python, .. } if *python == PYTHON)
        ));
        let notes = plan.notes.join("\n");
        assert!(notes.contains("transformers 5.24.1"), "{notes}");
        assert!(notes.contains("no layout model is pinned"), "{notes}");
        assert!(notes.contains("hosted pipeline"), "{notes}");
        assert!(notes.contains("OFFLINE"), "{notes}");
    }

    #[test]
    fn the_parser_reads_the_whole_page_with_no_layout_model() {
        assert_eq!(SPEC.model_dir, "models/paddleocr-vl");
        assert_eq!(
            models_dir(&root()),
            std::path::PathBuf::from("/root/models/paddleocr-vl")
        );
        assert_eq!(pinned_files().len(), MODELS.len());
        assert!(
            program(&root()).starts_with(std::path::PathBuf::from("/root/engines/paddleocr-vl")),
            "{:?}",
            program(&root())
        );
    }
}
