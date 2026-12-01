//! The `glm-ocr` engine: GLM-OCR 0.9B in a pinned, offline-only environment.
//!
//! GLM-OCR is Z.ai's 0.9B document OCR model: a CogViT vision encoder with a
//! GLM-0.5B decoder. This engine reads whole pages with it through transformers,
//! sharing the runtime and the driver of [`crate::engine::vlm`].
//!
//! The model is published under the MIT licence. The two-stage pipeline it is
//! usually served with adds PP-DocLayoutV3 (Apache-2.0) for layout analysis;
//! that stage is Paddle inference code and is not pinned here, so this engine
//! has no coordinates to report and pins no layout model.
//!
//! **Cloud mode is refused, not merely unused.** Z.ai publishes a hosted
//! GLM-OCR API and a Python SDK that talks to it. This engine never imports the
//! SDK, never passes `--remote`/`--api-key`/a base URL, refuses a parameter or an
//! argument that names one ([`vlm::parse_parameters`], [`engine::reject_remote`]),
//! refuses a child spec that carries a variable from [`CLOUD_ENV`], and the
//! driver stops before loading a weight when its own environment names one. The
//! runner clears the environment for every child, so none of them can arrive by
//! inheritance either.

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
pub const MODEL_REPO: &str = "zai-org/GLM-OCR";
pub const MODEL_COMMIT: &str = "2e85a62840ccac27daa451df36c736c4636b8628";
pub const MODEL_SOURCE: &str = "https://huggingface.co/zai-org/GLM-OCR";
pub const MODEL_LICENSE: &str = "MIT";
pub const MODEL_LICENSE_URL: &str = "https://huggingface.co/zai-org/GLM-OCR";
pub const MODEL_REVISION: &str = "GLM-OCR@2e85a62840ccac27daa451df36c736c4636b8628";

/// The family the driver selects; it fixes the transformers class.
pub const FAMILY: &str = "glm-ocr";
/// The prompt the model card documents for document parsing.
pub const PROMPT: &str = "Text Recognition:";

/// Every variable that would point GLM-OCR at Z.ai's hosted API. Shown to the
/// user and checked against the child spec before the model is started.
pub const CLOUD_ENV: [&str; 7] = [
    "GLM_API_KEY",
    "GLM_BASE_URL",
    "GLM_OCR_API_KEY",
    "GLM_OCR_BASE_URL",
    "ZAI_API_KEY",
    "ZHIPUAI_API_KEY",
    "ZHIPUAI_BASE_URL",
];

/// Every file of the pinned revision this build reads: the weights, the
/// configuration, the tokenizer and the chat template a whole-page OCR needs.
/// The repository ships no licence file; the model card declares MIT.
pub const MODELS: [PinnedModel; 8] = [
    PinnedModel {
        path: "chat_template.jinja",
        size: 4_606,
        sha256: "062e7ee4cc8defa88a5938b5d456dc60366ffd80647f918946ee747bf09ddc7c",
    },
    PinnedModel {
        path: "config.json",
        size: 1_737,
        sha256: "ad537817b2becde827cbb23569a1dd83a352ee64cc34ce751a4ef000ecce4b5f",
    },
    PinnedModel {
        path: "generation_config.json",
        size: 165,
        sha256: "4e2a3412f65b2a21d315d928986c55723d3e60dfb92c3982a5b9fd56835b0aa5",
    },
    PinnedModel {
        path: "model.safetensors",
        size: 2_650_579_464,
        sha256: "a16eb0de98d199293371c560f95f83130d2a2c9612449df16839f08ff9498815",
    },
    PinnedModel {
        path: "preprocessor_config.json",
        size: 367,
        sha256: "02cc50c36240882ae35e8cd4077a25a379664108185d728d261cb785aefeccff",
    },
    PinnedModel {
        path: "processor_config.json",
        size: 1_334,
        sha256: "a56fbd559186fefd6c22a3acc6a393a18a9fe52c264692a122a143d24042112b",
    },
    PinnedModel {
        path: "tokenizer.json",
        size: 6_838_609,
        sha256: "aa0fd058c73a5718bb191f6672dc16d122ee0147b20c123d1726514298f9968a",
    },
    PinnedModel {
        path: "tokenizer_config.json",
        size: 1_138,
        sha256: "95abd49942be9cdc6e2653528aed7b4c1cb9e180828421d3488ab38da3057016",
    },
];

pub const MODEL_BYTES: u64 = vlm::model_bytes(&MODELS);

/// Intel Macs have no torch or torchvision wheel, so no environment of this
/// runtime resolves there; the install plan and the probe refuse that target
/// through this list, and `doctor` reports it.
pub const WHEEL_GAPS: &[crate::engine::MissingWheel] = &[crate::engine::TORCH_WHEEL_GAP];

pub const DESCRIPTOR: Descriptor = Descriptor {
    name: "glm-ocr",
    version: "0.9B",
    summary: "GLM-OCR 0.9B reads whole pages with a pinned vision-language model, offline",
    homepage: "https://github.com/zai-org/GLM-OCR",
    license: "MIT",
    license_url: MODEL_LICENSE_URL,
    builtin: false,
    model_license: Some(MODEL_LICENSE),
    model_license_url: Some(MODEL_LICENSE_URL),
    model_dir: Some("models/glm-ocr"),
    model_bytes: MODEL_BYTES,
};

pub static SPEC: Spec = Spec {
    descriptor: DESCRIPTOR,
    model_dir: "models/glm-ocr",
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
    cloud_service: "Z.ai's hosted GLM-OCR API",
};

static ENGINE: Vlm = Vlm::new(&SPEC);

/// The engine the registry builds.
pub struct GlmOcr;

impl Engine for GlmOcr {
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

/// True when `name` is one of the variables that would enable the cloud API.
pub fn is_cloud_variable(name: &str) -> bool {
    CLOUD_ENV.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> Root {
        Root {
            path: std::path::PathBuf::from("/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        }
    }

    #[test]
    fn the_engine_declares_its_upstream_and_licence() {
        assert_eq!(DESCRIPTOR.name, "glm-ocr");
        assert_eq!(DESCRIPTOR.version, "0.9B");
        const { assert!(!DESCRIPTOR.builtin) };
        assert_eq!(DESCRIPTOR.model_dir, Some("models/glm-ocr"));
        assert_eq!(DESCRIPTOR.model_bytes, MODEL_BYTES);
        assert_eq!(DESCRIPTOR.license, "MIT");
        assert_eq!(DESCRIPTOR.model_license, Some("MIT"));
        assert_eq!(SPEC.family, "glm-ocr");
        assert_eq!(SPEC.prompt, "Text Recognition:");
        assert_eq!(SPEC.commit, MODEL_COMMIT);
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

    #[test]
    fn the_plan_pins_every_model_and_the_runtime() {
        let plan = GlmOcr.install_plan(&root()).expect("plan");
        assert_eq!(plan.engine, "glm-ocr");
        assert_eq!(plan.downloads().count(), MODELS.len());
        assert_eq!(plan.download_bytes, MODEL_BYTES);
        for download in plan.downloads() {
            assert!(
                download
                    .url
                    .starts_with("https://huggingface.co/zai-org/GLM-OCR/resolve/"),
                "{}",
                download.url
            );
            assert!(download.url.contains(MODEL_COMMIT), "{}", download.url);
            assert!(!download.url.contains("/main/"), "{}", download.url);
            assert!(
                download.destination.starts_with("models/glm-ocr/"),
                "{}",
                download.destination
            );
            assert_eq!(download.license, "MIT");
        }
        let notes = plan.notes.join("\n");
        assert!(notes.contains("hosted GLM-OCR API"), "{notes}");
        assert!(notes.contains("never enabled"), "{notes}");
        assert_eq!(pinned_files().len(), MODELS.len());
    }

    #[test]
    fn the_cloud_variables_of_the_hosted_api_are_all_refused() {
        // Z.ai's own names first, then the shared list the driver enforces: a
        // variable in one of them may never reach a child.
        for name in [
            "ZAI_API_KEY",
            "ZHIPUAI_API_KEY",
            "GLM_API_KEY",
            "GLM_OCR_BASE_URL",
        ] {
            assert!(is_cloud_variable(name), "{name}");
            assert!(vlm::CLOUD_ENV.contains(&name), "{name}");
        }
        for name in CLOUD_ENV {
            assert!(
                vlm::CLOUD_ENV.contains(&name),
                "{name} is not in the shared list"
            );
        }
        assert!(!is_cloud_variable("HF_HUB_OFFLINE"));
        assert!(!is_cloud_variable("PATH"));
    }

    #[test]
    fn a_report_for_another_family_or_another_resolution_is_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let report = directory.path().join("report.json");
        let parameters = vlm::parse_parameters(&SPEC, &BTreeMap::new()).expect("defaults");
        let range = PageRange::new(1, 1).expect("range");
        let write = |text: &str| {
            std::fs::write(&report, text).expect("write report");
        };
        let page = r#"{"page": 1, "width": 595.2, "height": 841.44, "text": "第 1 頁題幹"}"#;
        write(&format!(
            r#"{{"format": 1, "family": "glm-ocr", "dpi": 200, "max_tokens": 2048, "pages": [{page}]}}"#
        ));
        let (pages, images, warnings) =
            vlm::convert_report(&report, range, &SPEC, &parameters).expect("converted");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].width, Some(595.2));
        assert_eq!(pages[0].blocks[0].kind, "text");
        assert_eq!(pages[0].blocks[0].text.as_deref(), Some("第 1 頁題幹"));
        assert!(
            pages[0].blocks[0].bbox.is_none(),
            "no layout model is pinned"
        );
        assert!(images.is_empty());
        assert!(warnings.is_empty());

        // Another family, another DPI, another page and another format are all
        // refused: each would be cached under the wrong key.
        write(&format!(
            r#"{{"format": 1, "family": "paddleocr-vl", "dpi": 200, "max_tokens": 2048, "pages": [{page}]}}"#
        ));
        assert!(vlm::convert_report(&report, range, &SPEC, &parameters).is_err());
        write(&format!(
            r#"{{"format": 1, "family": "glm-ocr", "dpi": 150, "max_tokens": 2048, "pages": [{page}]}}"#
        ));
        assert!(vlm::convert_report(&report, range, &SPEC, &parameters).is_err());
        write(&format!(
            r#"{{"format": 2, "family": "glm-ocr", "dpi": 200, "max_tokens": 2048, "pages": [{page}]}}"#
        ));
        assert!(vlm::convert_report(&report, range, &SPEC, &parameters).is_err());
        write(r#"{"format": 1, "family": "glm-ocr", "dpi": 200, "max_tokens": 2048, "pages": []}"#);
        assert!(vlm::convert_report(&report, range, &SPEC, &parameters).is_err());
        write(&format!(
            r#"{{"format": 1, "family": "glm-ocr", "dpi": 200, "max_tokens": 2048, "pages": [{page}, {page}]}}"#
        ));
        assert!(vlm::convert_report(&report, range, &SPEC, &parameters).is_err());
    }

    #[test]
    fn an_empty_page_is_a_result_with_a_warning() {
        let directory = tempfile::tempdir().expect("temp dir");
        let report = directory.path().join("report.json");
        std::fs::write(
            &report,
            r#"{"format": 1, "family": "glm-ocr", "dpi": 200, "max_tokens": 2048, "pages": [{"page": 1, "width": 595.2, "height": 841.44, "text": "   "}]}"#,
        )
        .expect("report");
        let parameters = vlm::parse_parameters(&SPEC, &BTreeMap::new()).expect("defaults");
        let (pages, _, warnings) = vlm::convert_report(
            &report,
            PageRange::new(1, 1).expect("range"),
            &SPEC,
            &parameters,
        )
        .expect("converted");
        assert!(pages[0].blocks.is_empty());
        // OCR already ran, so an empty page is what the model read rather than a
        // gap another engine has to fill; the warning still says so.
        assert!(!pages[0].needs_ocr);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].reason.contains("returned no text"),
            "{warnings:?}"
        );
    }
}
