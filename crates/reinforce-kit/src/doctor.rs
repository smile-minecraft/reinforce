//! Machine facts, engine candidates and the deterministic decision function.
//!
//! Detection reads the operating system, the CPU and memory size, an NVIDIA GPU
//! if `nvidia-smi` answers within the deadline, and the state of the configured
//! root. It never installs anything and never opens a network connection.
//!
//! Everything the decision needs is a plain, deserializable [`Facts`] value, so
//! `doctor --facts <file>` reproduces the same candidate list on a different
//! machine and the tests can lock that output down. A value that cannot be
//! detected stays `null` and can only lower an engine's tier; it is never
//! guessed.

use std::path::Path;
#[cfg(any(target_os = "linux", windows))]
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

use crate::config::Config;
use crate::engine;
use crate::error::{Error, Result};
use crate::platform;
use crate::root::{FilesystemReport, Root};
use crate::sandbox::{Isolation, Sandbox};

/// Candidate order is fixed and part of the output contract.
pub const ENGINES: [&str; 6] = [
    "text-layer",
    "mineru",
    "docling",
    "marker",
    "paddleocr-vl",
    "glm-ocr",
];

/// Conservative planning thresholds for the MinerU recommendation. They are not
/// vendor-published minimums: they cover the installation measured for the
/// design note (about 1.3 GB of environment plus 2 GB of models) with working
/// space. The other engines carry their own measured thresholds below.
pub const MINERU_MEMORY_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const MINERU_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Thresholds for Docling 2.154.0, measured on an Apple M4 with 32 GiB of memory:
/// a 1.2 GB environment, 397 MB of pinned models and a 2.0 GB peak resident set
/// while OCR runs. The numbers below leave room for the uv cache, the chunk cache
/// and a slower machine.
pub const DOCLING_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const DOCLING_DISK_BYTES: u64 = 6 * 1024 * 1024 * 1024;

/// Thresholds for Marker 2.2.1, measured the same way: a 383 MB environment,
/// 123 MB of pinned models and a 0.95 GB peak resident set.
pub const MARKER_MEMORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MARKER_DISK_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Thresholds for `paddleocr-vl` and `glm-ocr`, measured the same way at the
/// default 200 dpi with float32 weights: a 780 MB environment on macOS arm64
/// (about 3.5 GB on Linux, where the PyPI torch wheel carries the CUDA runtime),
/// 1.9 GB or 2.6 GB of pinned weights and a peak resident set of about 8 GB while
/// one A4 page is read. These two numbers are shared because the runtime and the
/// model size are: only the pinned weight files differ.
pub const VLM_MEMORY_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const VLM_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;

pub const GIB: u64 = 1024 * 1024 * 1024;

/// Deadline for the optional `nvidia-smi` probe.
#[cfg(any(target_os = "linux", windows))]
const GPU_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gpu {
    pub vendor: Option<String>,
    pub name: Option<String>,
    pub metal: Option<bool>,
}

/// What doctor knows about the active root. `problem` is set when a root is
/// configured but cannot be opened, so a disconnected drive is reported instead
/// of hidden.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootFacts {
    pub path: String,
    #[serde(default)]
    pub root_id: Option<String>,
    #[serde(default)]
    pub available_bytes: Option<u64>,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub filesystem: Option<FilesystemReport>,
}

/// What the machine can guarantee for an offline run. `measured` is false when
/// the platform has no sandbox at all, so a caller never mistakes a default for
/// a verified result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IsolationFacts {
    pub level: Isolation,
    pub kind: String,
    pub measured: bool,
    pub reason: String,
}

/// The complete input of the engine decision. This is also the `--facts` file
/// format; unknown fields are rejected so a typo cannot silently change a
/// decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Facts {
    pub os: String,
    #[serde(default)]
    pub os_version: Option<String>,
    pub arch: String,
    #[serde(default)]
    pub cpu: Option<String>,
    #[serde(default)]
    pub cpu_cores: Option<u32>,
    #[serde(default)]
    pub memory_bytes: Option<u64>,
    #[serde(default)]
    pub gpu: Gpu,
    #[serde(default)]
    pub root: Option<RootFacts>,
    #[serde(default)]
    pub isolation: Option<IsolationFacts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Recommended,
    Possible,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub engine: String,
    /// True when this build can install and run the engine. A tier describes the
    /// machine; `implemented` describes the build.
    pub implemented: bool,
    pub tier: Tier,
    pub reasons: Vec<String>,
}

/// Pure decision function: same facts in, same candidates out. It never touches
/// the machine. A tier only says whether this machine could run the engine;
/// `implemented` says whether this build has it at all.
pub fn decide(facts: &Facts) -> Vec<Candidate> {
    let mineru = mineru_candidate(facts);
    let mut candidates = vec![text_layer_candidate(), mineru];
    candidates.push(python_engine_candidate(
        facts,
        &PythonEnginePolicy {
            engine: "docling",
            memory: DOCLING_MEMORY_BYTES,
            disk: DOCLING_DISK_BYTES,
            strengths: &[
                "reads a PDF text layer, detects layout regions and rebuilds tables",
                "OCRs scanned pages with a pinned RapidOCR PP-OCRv6 Chinese model",
            ],
            install_hint: "reinforce-kit engine install docling --yes",
            intel_mac_reason: "Docling builds an environment with torch 2.15.0, which publishes no macOS x86_64 wheel",
            install_size: "a 1.2 GB environment plus 397 MB of models",
        },
    ));
    candidates.push(python_engine_candidate(
        facts,
        &PythonEnginePolicy {
            engine: "marker",
            memory: MARKER_MEMORY_BYTES,
            disk: MARKER_DISK_BYTES,
            strengths: &[
                "runs the Indra ONNX layout and OCR models in process, with the CJK recogniser pinned",
                "is the smallest pinned OCR engine: a 383 MB environment plus 123 MB of models",
            ],
            install_hint: "reinforce-kit engine install marker --yes",
            intel_mac_reason: "Marker needs the onnxruntime and cryptography wheels, which publish no macOS x86_64 build",
            install_size: "a 383 MB environment plus 123 MB of models",
        },
    ));
    candidates.push(python_engine_candidate(
        facts,
        &PythonEnginePolicy {
            engine: "paddleocr-vl",
            memory: VLM_MEMORY_BYTES,
            disk: VLM_DISK_BYTES,
            strengths: &[
                "reads whole pages with PaddleOCR-VL 0.9B, a compact multilingual vision-language model",
                "runs the pinned transformers runtime offline: no Hub call and no hosted pipeline",
            ],
            install_hint: "reinforce-kit engine install paddleocr-vl --yes",
            intel_mac_reason: "PaddleOCR-VL builds an environment with torch 2.15.0, which publishes no macOS x86_64 wheel",
            install_size: "a 780 MB environment plus 1.9 GB of weights",
        },
    ));
    candidates.push(python_engine_candidate(
        facts,
        &PythonEnginePolicy {
            engine: "glm-ocr",
            memory: VLM_MEMORY_BYTES,
            disk: VLM_DISK_BYTES,
            strengths: &[
                "reads whole pages with GLM-OCR 0.9B, whose output keeps tables and formulas as text",
                "refuses the hosted GLM-OCR API: no key, no base URL and no remote option is ever accepted",
            ],
            install_hint: "reinforce-kit engine install glm-ocr --yes",
            intel_mac_reason: "GLM-OCR builds an environment with torch 2.15.0, which publishes no macOS x86_64 wheel",
            install_size: "a 780 MB environment plus 2.6 GB of weights",
        },
    ));
    candidates
}

/// What one pinned Python engine needs, and why it is worth running.
struct PythonEnginePolicy {
    engine: &'static str,
    memory: u64,
    disk: u64,
    strengths: &'static [&'static str],
    install_hint: &'static str,
    intel_mac_reason: &'static str,
    install_size: &'static str,
}

/// The decision for a pinned Python engine that this build implements. Only
/// measurable facts move the tier: an unknown value lowers it and says so.
fn python_engine_candidate(facts: &Facts, policy: &PythonEnginePolicy) -> Candidate {
    let engine = policy.engine.to_owned();
    if facts.arch != "x86_64" && facts.arch != "aarch64" {
        return Candidate {
            engine,
            implemented: true,
            tier: Tier::Unavailable,
            reasons: vec![format!(
                "{} needs a 64-bit x86 or ARM platform; this is `{}`",
                policy.engine, facts.arch
            )],
        };
    }
    // The install gate refuses any target the pinned locks do not resolve.
    // Ask it directly so the doctor cannot recommend an engine the installer
    // would reject, as it did for Windows ARM64.
    if !engine::supports_desktop_target(&facts.os, &facts.arch) {
        return Candidate {
            engine,
            implemented: true,
            tier: Tier::Unavailable,
            reasons: vec![format!(
                "no pinned {} build exists for {} {}; supported platforms: {}",
                policy.engine,
                facts.os,
                facts.arch,
                engine::supported_desktop_targets()
            )],
        };
    }
    if facts.os == "macos" && facts.arch == "x86_64" {
        return Candidate {
            engine,
            implemented: true,
            tier: Tier::Unavailable,
            reasons: vec![policy.intel_mac_reason.to_owned()],
        };
    }
    let mut reasons = Vec::new();
    let mut blocked = false;
    match &facts.root {
        None => reasons.push(
            "no root directory is configured, so free space and filesystem capabilities are unknown"
                .to_owned(),
        ),
        Some(root) => {
            if let Some(problem) = &root.problem {
                reasons.push(format!("the configured root is not usable: {problem}"));
            }
            match &root.filesystem {
                None => reasons.push(
                    "filesystem capabilities of the root are unknown; it may not be able to host engines"
                        .to_owned(),
                ),
                Some(filesystem) if !filesystem.engines_usable => {
                    blocked = true;
                    reasons.push(filesystem.note.clone().unwrap_or_else(|| {
                        "engines and runtimes cannot live on the root filesystem".to_owned()
                    }));
                }
                Some(_) => {}
            }
        }
    }
    if !blocked {
        match facts.memory_bytes {
            Some(bytes) if bytes >= policy.memory => {}
            Some(bytes) => reasons.push(format!(
                "about {} GiB of RAM is the measured requirement; this machine has {} GiB",
                policy.memory / GIB,
                bytes / GIB
            )),
            None => reasons.push(format!(
                "memory size could not be detected; the {} GiB requirement is unconfirmed",
                policy.memory / GIB
            )),
        }
        match facts.root.as_ref().and_then(|root| root.available_bytes) {
            Some(bytes) if bytes >= policy.disk => {}
            Some(bytes) => reasons.push(format!(
                "about {} GiB of free space is the measured requirement ({}); the root has {} GiB",
                policy.disk / GIB,
                policy.install_size,
                bytes / GIB
            )),
            None if facts.root.is_some() => {
                reasons.push("free space of the root could not be read".to_owned());
            }
            None => {}
        }
    }
    if blocked {
        return Candidate {
            engine,
            implemented: true,
            tier: Tier::Unavailable,
            reasons,
        };
    }
    if reasons.is_empty() {
        let mut all: Vec<String> = policy
            .strengths
            .iter()
            .map(|strength| (*strength).to_owned())
            .collect();
        all.push(format!("install it with `{}`", policy.install_hint));
        all.push(format!(
            "memory and free disk space meet the measured {} GiB RAM and {} GiB disk thresholds",
            policy.memory / GIB,
            policy.disk / GIB
        ));
        return Candidate {
            engine,
            implemented: true,
            tier: Tier::Recommended,
            reasons: all,
        };
    }
    Candidate {
        engine,
        implemented: true,
        tier: Tier::Possible,
        reasons,
    }
}

fn text_layer_candidate() -> Candidate {
    Candidate {
        engine: "text-layer".to_owned(),
        implemented: true,
        tier: Tier::Possible,
        reasons: vec![
            "built in: reads the text layer a PDF already contains".to_owned(),
            "pages without a text layer are reported as needing OCR".to_owned(),
        ],
    }
}

fn mineru_candidate(facts: &Facts) -> Candidate {
    if facts.arch != "x86_64" && facts.arch != "aarch64" {
        return Candidate {
            engine: "mineru".to_owned(),
            implemented: false,
            tier: Tier::Unavailable,
            reasons: vec![format!(
                "MinerU needs a 64-bit x86 or ARM platform; this is `{}`",
                facts.arch
            )],
        };
    }
    let mut reasons = Vec::new();
    let mut blocked = false;
    match &facts.root {
        None => reasons.push(
            "no root directory is configured, so free space and filesystem capabilities are unknown"
                .to_owned(),
        ),
        Some(root) => {
            if let Some(problem) = &root.problem {
                reasons.push(format!("the configured root is not usable: {problem}"));
            }
            match &root.filesystem {
                None => reasons.push(
                    "filesystem capabilities of the root are unknown; it may not be able to host engines"
                        .to_owned(),
                ),
                Some(filesystem) if !filesystem.engines_usable => {
                    blocked = true;
                    reasons.push(filesystem.note.clone().unwrap_or_else(|| {
                        "engines and runtimes cannot live on the root filesystem".to_owned()
                    }));
                }
                Some(_) => {}
            }
        }
    }
    if !blocked {
        match facts.memory_bytes {
            Some(bytes) if bytes >= MINERU_MEMORY_BYTES => {}
            Some(bytes) => reasons.push(format!(
                "about {} GiB of RAM is the conservative requirement; this machine has {} GiB",
                MINERU_MEMORY_BYTES / GIB,
                bytes / GIB
            )),
            None => reasons.push(format!(
                "memory size could not be detected; the {} GiB requirement is unconfirmed",
                MINERU_MEMORY_BYTES / GIB
            )),
        }
        match facts.root.as_ref().and_then(|root| root.available_bytes) {
            Some(bytes) if bytes >= MINERU_DISK_BYTES => {}
            Some(bytes) => reasons.push(format!(
                "about {} GiB of free space is the conservative requirement; the root has {} GiB",
                MINERU_DISK_BYTES / GIB,
                bytes / GIB
            )),
            None if facts.root.is_some() => {
                reasons.push("free space of the root could not be read".to_owned());
            }
            None => {}
        }
    }
    if blocked {
        return Candidate {
            engine: "mineru".to_owned(),
            implemented: true,
            tier: Tier::Unavailable,
            reasons,
        };
    }
    if reasons.is_empty() {
        Candidate {
            engine: "mineru".to_owned(),
            implemented: true,
            tier: Tier::Recommended,
            reasons: vec![
                "MinerU is implemented and is the default engine for scanned and complex PDFs"
                    .to_owned(),
                "install it with `reinforce-kit engine install mineru --yes`".to_owned(),
                format!(
                    "memory and free disk space meet the conservative {} GiB RAM and {} GiB disk thresholds",
                    MINERU_MEMORY_BYTES / GIB,
                    MINERU_DISK_BYTES / GIB
                ),
            ],
        }
    } else {
        Candidate {
            engine: "mineru".to_owned(),
            implemented: true,
            tier: Tier::Possible,
            reasons,
        }
    }
}

/// Collects the facts from this machine and the configured root.
pub fn detect() -> Result<Facts> {
    let root = detect_root()?;
    let system = System::new_with_specifics(
        RefreshKind::new()
            .with_memory(MemoryRefreshKind::new().with_ram())
            .with_cpu(CpuRefreshKind::everything()),
    );
    let cpu = system
        .cpus()
        .first()
        .map(|cpu| cpu.brand().trim().to_owned())
        .filter(|brand| !brand.is_empty());
    let cpu_cores = system
        .physical_core_count()
        .and_then(|count| u32::try_from(count).ok())
        .filter(|count| *count > 0);
    let memory_bytes = Some(system.total_memory()).filter(|bytes| *bytes > 0);
    Ok(Facts {
        os: platform::os().to_owned(),
        os_version: System::long_os_version()
            .map(|version| version.trim().to_owned())
            .filter(|version| !version.is_empty()),
        arch: platform::arch().to_owned(),
        cpu,
        cpu_cores,
        memory_bytes,
        gpu: detect_gpu(),
        root,
        isolation: detect_isolation(),
    })
}

/// Measures the sandbox on the configured root. No root means no place to run
/// the probe, so the level stays unknown.
fn detect_isolation() -> Option<IsolationFacts> {
    let config = Config::load().ok()??;
    let root = Root::open_at(&config.root, Some(config.root_id)).ok()?;
    let sandbox = Sandbox::detect(&root);
    Some(IsolationFacts {
        level: sandbox.isolation(),
        kind: sandbox.kind().as_str().to_owned(),
        measured: sandbox.measured(),
        reason: sandbox.reason().to_owned(),
    })
}

fn detect_root() -> Result<Option<RootFacts>> {
    let config = match Config::load()? {
        Some(config) => config,
        None => return Ok(None),
    };
    match Root::open_at(&config.root, Some(config.root_id)) {
        Ok(root) => Ok(Some(RootFacts {
            path: root.path.display().to_string(),
            root_id: Some(root.root_id.to_string()),
            available_bytes: fs4::available_space(&root.path).ok(),
            problem: None,
            filesystem: Some(FilesystemReport::probe(&root.path)),
        })),
        Err(error) => Ok(Some(RootFacts {
            path: config.root.display().to_string(),
            root_id: Some(config.root_id.to_string()),
            available_bytes: None,
            problem: Some(error.to_string()),
            filesystem: None,
        })),
    }
}

fn detect_gpu() -> Gpu {
    #[cfg(target_os = "macos")]
    {
        // Every Apple Silicon Mac supports Metal; the exact GPU name is not
        // exposed without another system call, so it stays null.
        if std::env::consts::ARCH == "aarch64" {
            return Gpu {
                vendor: Some("apple".to_owned()),
                name: None,
                metal: Some(true),
            };
        }
        Gpu::default()
    }
    #[cfg(any(target_os = "linux", windows))]
    {
        let detected = platform::run_probe(
            "nvidia-smi",
            &["--query-gpu=name", "--format=csv,noheader"],
            GPU_PROBE_TIMEOUT,
        );
        if let Some(name) = detected
            .as_deref()
            .and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
        {
            return Gpu {
                vendor: Some("nvidia".to_owned()),
                name: Some(name.to_owned()),
                metal: None,
            };
        }
        Gpu::default()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        Gpu::default()
    }
}

/// Reads `doctor --facts <file>`.
pub fn read_facts(path: &Path) -> Result<Facts> {
    let text = std::fs::read_to_string(path).map_err(|error| Error::io(path.display(), error))?;
    serde_json::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a valid facts file: {error}",
            path.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root::Capability;

    fn usable_filesystem() -> FilesystemReport {
        FilesystemReport {
            symlink: Capability::Supported,
            hardlink: Capability::Supported,
            exec_permission: Capability::Supported,
            case_sensitive: Some(true),
            engines_usable: true,
            runtimes_usable: true,
            note: None,
        }
    }

    fn root_facts(available: u64, filesystem: Option<FilesystemReport>) -> RootFacts {
        RootFacts {
            path: "/library".to_owned(),
            root_id: None,
            available_bytes: Some(available),
            problem: None,
            filesystem,
        }
    }

    fn facts(os: &str, arch: &str, memory: Option<u64>, available: Option<u64>) -> Facts {
        Facts {
            os: os.to_owned(),
            os_version: None,
            arch: arch.to_owned(),
            cpu: None,
            cpu_cores: None,
            memory_bytes: memory,
            gpu: Gpu::default(),
            root: available.map(|bytes| root_facts(bytes, Some(usable_filesystem()))),
            isolation: None,
        }
    }

    fn by_engine<'a>(candidates: &'a [Candidate], engine: &str) -> &'a Candidate {
        candidates
            .iter()
            .find(|candidate| candidate.engine == engine)
            .expect("candidate is listed")
    }

    #[test]
    fn candidate_order_is_fixed_and_every_engine_is_implemented() {
        let candidates = decide(&facts("linux", "x86_64", None, None));
        let engines: Vec<&str> = candidates
            .iter()
            .map(|candidate| candidate.engine.as_str())
            .collect();
        assert_eq!(engines, ENGINES);
        assert!(
            candidates
                .iter()
                .all(|candidate| !candidate.reasons.is_empty())
        );
        // Every candidate has a parse command, so `implemented` is true even on
        // a machine whose facts cannot be read: the flag describes the build.
        for engine in ENGINES {
            assert!(by_engine(&candidates, engine).implemented, "{engine}");
        }
        for engine in ["docling", "marker", "paddleocr-vl", "glm-ocr"] {
            assert_eq!(
                by_engine(&candidates, engine).tier,
                Tier::Possible,
                "{engine} on unknown facts"
            );
        }
        assert!(
            by_engine(&candidates, "paddleocr-vl")
                .reasons
                .iter()
                .any(|reason| reason.contains("unknown") || reason.contains("unconfirmed")),
            "{:?}",
            by_engine(&candidates, "paddleocr-vl").reasons
        );
    }

    #[test]
    fn enough_memory_and_space_recommends_every_pinned_engine() {
        let candidates = decide(&facts("linux", "x86_64", Some(32 * GIB), Some(100 * GIB)));
        assert_eq!(by_engine(&candidates, "mineru").tier, Tier::Recommended);
        assert_eq!(by_engine(&candidates, "text-layer").tier, Tier::Possible);
        assert_eq!(by_engine(&candidates, "docling").tier, Tier::Recommended);
        assert_eq!(by_engine(&candidates, "marker").tier, Tier::Recommended);
        let docling = by_engine(&candidates, "docling");
        assert!(
            docling
                .reasons
                .iter()
                .any(|reason| reason.contains("engine install docling --yes")),
            "{:?}",
            docling.reasons
        );
        assert!(
            docling
                .reasons
                .iter()
                .any(|reason| reason.contains("RapidOCR")),
            "{:?}",
            docling.reasons
        );
    }

    #[test]
    fn missing_values_lower_the_tier_instead_of_guessing() {
        let candidates = decide(&facts("linux", "x86_64", None, None));
        let mineru = by_engine(&candidates, "mineru");
        assert_eq!(mineru.tier, Tier::Possible);
        assert!(
            mineru
                .reasons
                .iter()
                .any(|reason| reason.contains("memory size could not be detected"))
        );
        assert!(
            mineru
                .reasons
                .iter()
                .any(|reason| reason.contains("no root directory is configured"))
        );
        assert_eq!(by_engine(&candidates, "text-layer").tier, Tier::Possible);
        for engine in ["docling", "marker"] {
            let candidate = by_engine(&candidates, engine);
            assert_eq!(candidate.tier, Tier::Possible, "{engine}");
            assert!(
                candidate
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("memory size could not be detected")),
                "{engine}: {:?}",
                candidate.reasons
            );
        }
    }

    #[test]
    fn small_machine_keeps_mineru_possible_with_reasons() {
        let candidates = decide(&facts("windows", "x86_64", Some(8 * GIB), Some(4 * GIB)));
        let mineru = by_engine(&candidates, "mineru");
        assert_eq!(mineru.tier, Tier::Possible);
        assert!(mineru.reasons.iter().any(|reason| reason.contains("RAM")));
        assert!(
            mineru
                .reasons
                .iter()
                .any(|reason| reason.contains("free space"))
        );
        // Docling's measured requirement is 6 GiB of disk, so 4 GiB leaves it
        // possible with the reason spelled out; Marker's 4 GiB just fits.
        let docling = by_engine(&candidates, "docling");
        assert_eq!(docling.tier, Tier::Possible);
        assert!(
            docling
                .reasons
                .iter()
                .any(|reason| reason.contains("free space") && reason.contains("6 GiB")),
            "{:?}",
            docling.reasons
        );
        assert_eq!(by_engine(&candidates, "marker").tier, Tier::Recommended);
    }

    #[test]
    fn non_64_bit_platform_is_unavailable() {
        let candidates = decide(&facts("linux", "x86", Some(64 * GIB), Some(64 * GIB)));
        assert_eq!(by_engine(&candidates, "mineru").tier, Tier::Unavailable);
        assert_eq!(by_engine(&candidates, "text-layer").tier, Tier::Possible);
        for engine in ["docling", "marker"] {
            let candidate = by_engine(&candidates, engine);
            assert_eq!(candidate.tier, Tier::Unavailable, "{engine}");
            assert!(
                candidate
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("64-bit x86 or ARM")),
                "{engine}: {:?}",
                candidate.reasons
            );
        }
    }

    #[test]
    fn windows_arm64_is_unavailable_to_the_pinned_engines() {
        let candidates = decide(&facts("windows", "aarch64", Some(64 * GIB), Some(64 * GIB)));
        for engine in ["docling", "marker"] {
            let candidate = by_engine(&candidates, engine);
            assert_eq!(candidate.tier, Tier::Unavailable, "{engine}");
            assert!(
                candidate.reasons.iter().any(|reason| {
                    reason.contains("windows aarch64") && reason.contains("Windows (x86_64)")
                }),
                "{engine}: {:?}",
                candidate.reasons
            );
            assert!(
                crate::engine::wheel_gate(engine, "windows", "aarch64", &[]).is_err(),
                "{engine}: the installer must refuse the same target"
            );
        }
    }

    #[test]
    fn intel_macos_is_unavailable_for_the_engines_that_need_wheels_it_lacks() {
        let candidates = decide(&facts("macos", "x86_64", Some(32 * GIB), Some(100 * GIB)));
        let docling = by_engine(&candidates, "docling");
        assert_eq!(docling.tier, Tier::Unavailable);
        assert!(
            docling
                .reasons
                .iter()
                .any(|reason| reason.contains("torch 2.15.0")),
            "{:?}",
            docling.reasons
        );
        let marker = by_engine(&candidates, "marker");
        assert_eq!(marker.tier, Tier::Unavailable);
        assert!(
            marker
                .reasons
                .iter()
                .any(|reason| reason.contains("onnxruntime")),
            "{:?}",
            marker.reasons
        );
        // The Apple Silicon case stays available; this is about Intel Macs only.
        let apple = decide(&facts("macos", "aarch64", Some(32 * GIB), Some(100 * GIB)));
        assert_eq!(by_engine(&apple, "docling").tier, Tier::Recommended);
        assert_eq!(by_engine(&apple, "marker").tier, Tier::Recommended);
    }

    #[test]
    fn a_filesystem_that_cannot_host_engines_makes_mineru_unavailable() {
        let mut filesystem = usable_filesystem();
        filesystem.symlink = Capability::Unsupported;
        filesystem.engines_usable = false;
        filesystem.runtimes_usable = false;
        filesystem.note = Some(
            "engines/ and runtimes/ cannot live on this filesystem: symbolic links are not supported"
                .to_owned(),
        );
        let mut input = facts("linux", "x86_64", Some(64 * GIB), Some(100 * GIB));
        input.root = Some(root_facts(100 * GIB, Some(filesystem)));
        let candidates = decide(&input);
        let mineru = by_engine(&candidates, "mineru");
        assert_eq!(mineru.tier, Tier::Unavailable);
        assert!(
            mineru
                .reasons
                .iter()
                .any(|reason| reason.contains("cannot live on this filesystem")),
            "{:?}",
            mineru.reasons
        );
        assert_eq!(by_engine(&candidates, "docling").tier, Tier::Unavailable);
    }

    #[test]
    fn a_root_problem_keeps_mineru_possible_with_a_reason() {
        let mut input = facts("linux", "x86_64", Some(64 * GIB), None);
        input.root = Some(RootFacts {
            path: "/absent".to_owned(),
            root_id: None,
            available_bytes: None,
            problem: Some("root directory /absent is not available".to_owned()),
            filesystem: None,
        });
        let candidates = decide(&input);
        let mineru = by_engine(&candidates, "mineru").clone();
        assert_eq!(mineru.tier, Tier::Possible);
        assert!(
            mineru
                .reasons
                .iter()
                .any(|reason| reason.contains("not usable"))
        );
        for engine in ["docling", "marker"] {
            let candidate = by_engine(&candidates, engine);
            assert_eq!(candidate.tier, Tier::Possible, "{engine}");
            assert!(
                candidate
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("not usable")),
                "{engine}: {:?}",
                candidate.reasons
            );
        }
    }

    #[test]
    fn an_unknown_filesystem_keeps_mineru_possible_with_a_reason() {
        let mut input = facts("linux", "x86_64", Some(64 * GIB), None);
        input.root = Some(root_facts(100 * GIB, None));
        let candidates = decide(&input);
        let mineru = by_engine(&candidates, "mineru").clone();
        assert_eq!(mineru.tier, Tier::Possible);
        assert!(
            mineru
                .reasons
                .iter()
                .any(|reason| reason.contains("filesystem capabilities"))
        );
        for engine in ["docling", "marker"] {
            assert!(
                by_engine(&candidates, engine)
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("filesystem capabilities")),
                "{engine}"
            );
        }
    }
}
