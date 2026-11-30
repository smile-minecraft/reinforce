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
use crate::error::{Error, Result};
use crate::platform;
use crate::root::{FilesystemReport, Root};

/// Candidate order is fixed and part of the output contract.
pub const ENGINES: [&str; 6] = [
    "text-layer",
    "mineru",
    "docling",
    "marker",
    "paddleocr-vl",
    "glm-ocr",
];

/// Conservative planning thresholds, not vendor minimums. They are deliberately
/// roomy: MinerU's own guidance and the measured installation (about 1.3 GB of
/// environment plus 2 GB of models) still leave working space for parsing.
pub const MINERU_MEMORY_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const MINERU_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;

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
    pub tier: Tier,
    pub reasons: Vec<String>,
}

/// Pure decision function: same facts in, same candidates out. It never touches
/// the machine.
pub fn decide(facts: &Facts) -> Vec<Candidate> {
    let mineru = mineru_candidate(facts);
    let mut candidates = vec![text_layer_candidate(&mineru), mineru];
    for engine in &ENGINES[2..] {
        candidates.push(Candidate {
            engine: (*engine).to_owned(),
            tier: Tier::Unavailable,
            reasons: vec!["not implemented in this build of reinforce-kit yet".to_owned()],
        });
    }
    candidates
}

fn text_layer_candidate(mineru: &Candidate) -> Candidate {
    if mineru.tier == Tier::Recommended {
        Candidate {
            engine: "text-layer".to_owned(),
            tier: Tier::Possible,
            reasons: vec![
                "built into reinforce-kit; reads PDFs that already carry a text layer".to_owned(),
            ],
        }
    } else {
        Candidate {
            engine: "text-layer".to_owned(),
            tier: Tier::Recommended,
            reasons: vec![
                "built into reinforce-kit and always available; the fallback while MinerU is not the default on this machine"
                    .to_owned(),
            ],
        }
    }
}

fn mineru_candidate(facts: &Facts) -> Candidate {
    if facts.arch != "x86_64" && facts.arch != "aarch64" {
        return Candidate {
            engine: "mineru".to_owned(),
            tier: Tier::Unavailable,
            reasons: vec![format!(
                "MinerU needs a 64-bit x86 or ARM platform; this is `{}`",
                facts.arch
            )],
        };
    }
    let mut reasons = Vec::new();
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
    let available = facts.root.as_ref().and_then(|root| root.available_bytes);
    match available {
        Some(bytes) if bytes >= MINERU_DISK_BYTES => {}
        Some(bytes) => reasons.push(format!(
            "about {} GiB of free space is the conservative requirement; the root has {} GiB",
            MINERU_DISK_BYTES / GIB,
            bytes / GIB
        )),
        None if facts.root.is_none() => {
            reasons.push("no root directory is configured, so free space is unknown".to_owned());
        }
        None => reasons.push("free space of the root could not be read".to_owned()),
    }
    if reasons.is_empty() {
        Candidate {
            engine: "mineru".to_owned(),
            tier: Tier::Recommended,
            reasons: vec![
                "default engine for scanned and complex PDFs".to_owned(),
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

    fn facts(os: &str, arch: &str, memory: Option<u64>, available: Option<u64>) -> Facts {
        Facts {
            os: os.to_owned(),
            os_version: None,
            arch: arch.to_owned(),
            cpu: None,
            cpu_cores: None,
            memory_bytes: memory,
            gpu: Gpu::default(),
            root: available.map(|bytes| RootFacts {
                path: "/library".to_owned(),
                root_id: None,
                available_bytes: Some(bytes),
                problem: None,
                filesystem: None,
            }),
        }
    }

    fn by_engine<'a>(candidates: &'a [Candidate], engine: &str) -> &'a Candidate {
        candidates
            .iter()
            .find(|candidate| candidate.engine == engine)
            .expect("candidate is listed")
    }

    #[test]
    fn candidate_order_is_fixed() {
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
    }

    #[test]
    fn enough_memory_and_space_recommends_mineru() {
        let candidates = decide(&facts("linux", "x86_64", Some(32 * GIB), Some(100 * GIB)));
        assert_eq!(by_engine(&candidates, "mineru").tier, Tier::Recommended);
        assert_eq!(by_engine(&candidates, "text-layer").tier, Tier::Possible);
        assert_eq!(by_engine(&candidates, "docling").tier, Tier::Unavailable);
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
        assert_eq!(by_engine(&candidates, "text-layer").tier, Tier::Recommended);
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
    }

    #[test]
    fn non_64_bit_platform_is_unavailable() {
        let candidates = decide(&facts("linux", "x86", Some(64 * GIB), Some(64 * GIB)));
        assert_eq!(by_engine(&candidates, "mineru").tier, Tier::Unavailable);
        assert_eq!(by_engine(&candidates, "text-layer").tier, Tier::Recommended);
    }
}
