//! Doctor: deterministic decisions from recorded facts, and detection that
//! reports no identity or environment data.

mod support;

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use support::*;

const GIB: u64 = 1024 * 1024 * 1024;

fn write_facts(directory: &Path, facts: &Value) -> std::path::PathBuf {
    let file = directory.join("facts.json");
    fs::write(
        &file,
        serde_json::to_string_pretty(facts).expect("facts are JSON"),
    )
    .expect("write facts");
    file
}

fn doctor_from_facts(directory: &Path, facts: &Value) -> Value {
    let config = directory.join("config.toml");
    let file = write_facts(directory, facts);
    let output = run_kit(
        &config,
        directory,
        &[
            "doctor",
            "--facts",
            file.to_str().expect("facts path"),
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "doctor: {output:?}");
    stdout_json(&output)
}

/// A root whose filesystem was probed. `engines_usable` decides whether the
/// root can host engines at all.
fn root_facts(path: &str, available: u64, engines_usable: bool) -> Value {
    let mut filesystem = json!({
        "symlink": "supported",
        "hardlink": "supported",
        "exec_permission": "supported",
        "case_sensitive": true,
        "engines_usable": engines_usable,
        "runtimes_usable": engines_usable,
        "note": null
    });
    if !engines_usable {
        filesystem["note"] = json!(
            "engines/ and runtimes/ cannot live on this filesystem: symbolic links are not supported. models/, workspaces/ and cache/ still work."
        );
    }
    json!({
        "path": path,
        "root_id": "019b76da-a800-7236-9870-03d5e6dcb9e2",
        "available_bytes": available,
        "problem": null,
        "filesystem": filesystem
    })
}

fn candidate<'a>(json: &'a Value, engine: &str) -> &'a Value {
    json["candidates"]
        .as_array()
        .expect("candidates")
        .iter()
        .find(|candidate| candidate["engine"] == engine)
        .unwrap_or_else(|| panic!("candidate {engine} missing from {json}"))
}

fn reasons(json: &Value, engine: &str) -> String {
    candidate(json, engine)["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .map(|reason| reason.as_str().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_candidate_order(json: &Value) {
    let candidates = json["candidates"].as_array().expect("candidates");
    let engines: Vec<&str> = candidates
        .iter()
        .map(|candidate| candidate["engine"].as_str().expect("engine"))
        .collect();
    assert_eq!(
        engines,
        [
            "text-layer",
            "mineru",
            "docling",
            "marker",
            "paddleocr-vl",
            "glm-ocr"
        ],
        "candidate order is fixed"
    );
    for engine in [
        "text-layer",
        "mineru",
        "docling",
        "marker",
        "paddleocr-vl",
        "glm-ocr",
    ] {
        assert_eq!(
            candidate(json, engine)["implemented"],
            true,
            "{engine} is implemented in this build: {json}"
        );
    }
    assert!(
        candidates
            .iter()
            .all(|candidate| !candidate["reasons"].as_array().expect("reasons").is_empty()),
        "every candidate explains its tier: {json}"
    );
}

#[test]
fn apple_silicon_with_enough_memory_recommends_mineru() {
    let directory = tempdir("doctor-apple");
    let facts = json!({
        "os": "macos",
        "os_version": "15.6",
        "arch": "aarch64",
        "cpu": "Apple M4 Pro",
        "cpu_cores": 14,
        "memory_bytes": 64u64 * GIB,
        "gpu": { "vendor": "apple", "name": null, "metal": true },
        "root": root_facts("/Volumes/Study", 500 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &facts);
    assert_candidate_order(&json);
    assert_eq!(candidate(&json, "mineru")["tier"], "recommended");
    assert_eq!(candidate(&json, "text-layer")["tier"], "possible");
    assert_eq!(json["facts"]["os"], "macos");
    assert_eq!(json["facts"]["gpu"]["vendor"], "apple");
    assert_eq!(json["facts"]["gpu"]["metal"], true);
    assert_eq!(json["facts"]["memory_bytes"], 64u64 * GIB);
}

#[test]
fn a_small_machine_without_a_gpu_keeps_mineru_possible() {
    let directory = tempdir("doctor-small");
    let facts = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 8u64 * GIB,
        "root": root_facts("/mnt/study", 4 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &facts);
    assert_candidate_order(&json);
    assert_eq!(candidate(&json, "mineru")["tier"], "possible");
    let text = reasons(&json, "mineru");
    assert!(text.contains("RAM"), "memory reason missing: {text}");
    assert!(text.contains("free space"), "disk reason missing: {text}");
    // Docling's measured requirement is 6 GiB of disk, so 4 GiB keeps it
    // possible with the reason spelled out; Marker's measured 4 GiB fits.
    assert_eq!(candidate(&json, "docling")["tier"], "possible");
    assert!(reasons(&json, "docling").contains("free space"), "{json}");
    assert_eq!(candidate(&json, "marker")["tier"], "recommended");
    // The vision-language engines need 16 GiB of RAM, which this machine does
    // not have, so they stay possible and name the gap.
    for engine in ["paddleocr-vl", "glm-ocr"] {
        assert_eq!(candidate(&json, engine)["tier"], "possible", "{json}");
        let text = reasons(&json, engine);
        assert!(text.contains("16 GiB of RAM"), "{engine}: {text}");
        assert!(text.contains("free space"), "{engine}: {text}");
    }
    assert_eq!(json["facts"]["gpu"]["vendor"], Value::Null);
}

#[test]
fn an_nvidia_gpu_with_enough_resources_recommends_mineru() {
    let directory = tempdir("doctor-nvidia");
    let facts = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 32u64 * GIB,
        "gpu": {
            "vendor": "nvidia",
            "name": "NVIDIA GeForce RTX 4090",
            "metal": null
        },
        "root": root_facts("/mnt/study", 1000 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &facts);
    assert_eq!(candidate(&json, "mineru")["tier"], "recommended");
    assert_eq!(json["facts"]["gpu"]["vendor"], "nvidia");
    assert_eq!(json["facts"]["gpu"]["name"], "NVIDIA GeForce RTX 4090");
    assert_eq!(json["facts"]["gpu"]["metal"], Value::Null);
}

#[test]
fn unknown_values_never_become_recommendations() {
    let directory = tempdir("doctor-null");
    let facts = json!({
        "os": "linux",
        "os_version": null,
        "arch": "x86_64",
        "cpu": null,
        "cpu_cores": null,
        "memory_bytes": null,
        "gpu": { "vendor": null, "name": null, "metal": null },
        "root": null
    });
    let json = doctor_from_facts(directory.path(), &facts);
    assert_candidate_order(&json);
    assert_eq!(candidate(&json, "mineru")["tier"], "possible");
    assert_eq!(candidate(&json, "text-layer")["tier"], "possible");
    let text = reasons(&json, "mineru");
    assert!(text.contains("memory size could not be detected"), "{text}");
    assert!(text.contains("no root directory is configured"), "{text}");
    assert_eq!(json["facts"]["memory_bytes"], Value::Null);
    assert_eq!(json["facts"]["root"], Value::Null);
}

#[test]
fn a_filesystem_that_cannot_host_engines_makes_mineru_unavailable() {
    let directory = tempdir("doctor-filesystem");
    let facts = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 64u64 * GIB,
        "root": root_facts("/mnt/exfat", 500 * GIB, false)
    });
    let json = doctor_from_facts(directory.path(), &facts);
    let mineru = candidate(&json, "mineru");
    assert_eq!(
        mineru["tier"], "unavailable",
        "a filesystem that cannot host engines blocks MinerU: {json}"
    );
    let text = reasons(&json, "mineru");
    assert!(text.contains("cannot live on this filesystem"), "{text}");
    // Every engine needs engines/ on this root, so the unimplemented engines
    // are unavailable too, for the same reason.
    for engine in ["docling", "marker", "paddleocr-vl", "glm-ocr"] {
        assert_eq!(
            candidate(&json, engine)["tier"],
            "unavailable",
            "{engine} needs engines/ on this root"
        );
        assert!(reasons(&json, engine).contains("cannot live on this filesystem"));
    }
}

#[test]
fn an_unusable_or_unknown_root_keeps_mineru_possible_with_reasons() {
    let directory = tempdir("doctor-root-state");
    let facts = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 64u64 * GIB,
        "root": {
            "path": "/absent",
            "available_bytes": null,
            "problem": "root directory /absent is not available: No such file or directory",
            "filesystem": null
        }
    });
    let json = doctor_from_facts(directory.path(), &facts);
    let mineru = candidate(&json, "mineru");
    assert_eq!(mineru["tier"], "possible");
    let text = reasons(&json, "mineru");
    assert!(text.contains("not usable"), "{text}");
    assert!(text.contains("filesystem capabilities"), "{text}");

    // A root with readable facts but no filesystem report is still possible.
    let directory = tempdir("doctor-filesystem-unknown");
    let facts = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 64u64 * GIB,
        "root": { "path": "/mnt/study", "available_bytes": 500u64 * GIB }
    });
    let json = doctor_from_facts(directory.path(), &facts);
    assert_eq!(candidate(&json, "mineru")["tier"], "possible");
    assert!(
        reasons(&json, "mineru").contains("filesystem capabilities"),
        "{json}"
    );
}

#[test]
fn human_output_marks_every_engine_as_implemented() {
    let directory = tempdir("doctor-human");
    let config = directory.path().join("config.toml");
    let facts = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 64u64 * GIB,
        "root": root_facts("/mnt/study", 500 * GIB, true)
    });
    let file = write_facts(directory.path(), &facts);
    let output = run_kit(
        &config,
        directory.path(),
        &["doctor", "--facts", file.to_str().expect("facts path")],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8");
    assert!(stderr.contains("candidates:"), "{stderr}");
    let candidate_lines: Vec<&str> = stderr
        .lines()
        .filter(|line| {
            line.starts_with("  text-layer")
                || line.starts_with("  mineru")
                || line.starts_with("  docling")
                || line.starts_with("  marker")
                || line.starts_with("  paddleocr-vl")
                || line.starts_with("  glm-ocr")
        })
        .collect();
    assert_eq!(candidate_lines.len(), 6, "{stderr}");
    for line in &candidate_lines {
        assert!(
            !line.contains("(not implemented yet)"),
            "every engine has a parse command now: {line}"
        );
    }
    // The two vision-language engines are recommended on this machine, so the
    // human output has to say so instead of listing them as plans.
    let paddle = candidate_lines
        .iter()
        .find(|line| line.starts_with("  paddleocr-vl"))
        .expect("paddleocr-vl line");
    assert!(paddle.contains("recommended"), "{paddle}");
    let glm = candidate_lines
        .iter()
        .find(|line| line.starts_with("  glm-ocr"))
        .expect("glm-ocr line");
    assert!(glm.contains("recommended"), "{glm}");
}

#[test]
fn the_same_facts_produce_byte_identical_output() {
    let directory = tempdir("doctor-determinism");
    let facts = json!({
        "os": "windows",
        "os_version": "11",
        "arch": "x86_64",
        "cpu": "AMD Ryzen 9",
        "cpu_cores": 16,
        "memory_bytes": 64u64 * GIB,
        "gpu": { "vendor": null, "name": null, "metal": null },
        "root": root_facts("D:\\library", 900 * GIB, true)
    });
    let file = write_facts(directory.path(), &facts);
    let config = directory.path().join("config.toml");
    let args = [
        "doctor",
        "--facts",
        file.to_str().expect("facts path"),
        "--json",
    ];
    let first = run_kit(&config, directory.path(), &args);
    let second = run_kit(&config, directory.path(), &args);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "doctor must be a pure function of the facts"
    );
}

#[test]
fn fixed_facts_lock_the_docling_and_marker_tiers_and_reasons() {
    let directory = tempdir("doctor-new-engines");
    // The machine the design note measured: both engines fit and say why.
    let apple = json!({
        "os": "macos",
        "os_version": "26.1",
        "arch": "aarch64",
        "cpu": "Apple M4",
        "cpu_cores": 10,
        "memory_bytes": 32u64 * GIB,
        "gpu": { "vendor": "apple", "name": null, "metal": true },
        "root": root_facts("/Volumes/Study", 186 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &apple);
    assert_eq!(candidate(&json, "docling")["tier"], "recommended", "{json}");
    assert_eq!(
        candidate(&json, "docling")["reasons"],
        json!([
            "reads a PDF text layer, detects layout regions and rebuilds tables",
            "OCRs scanned pages with a pinned RapidOCR PP-OCRv6 Chinese model",
            "install it with `reinforce-kit engine install docling --yes`",
            "memory and free disk space meet the measured 8 GiB RAM and 6 GiB disk thresholds"
        ]),
        "{json}"
    );
    assert_eq!(candidate(&json, "marker")["tier"], "recommended", "{json}");
    assert_eq!(
        candidate(&json, "marker")["reasons"],
        json!([
            "runs the Indra ONNX layout and OCR models in process, with the CJK recogniser pinned",
            "is the smallest pinned OCR engine: a 383 MB environment plus 123 MB of models",
            "install it with `reinforce-kit engine install marker --yes`",
            "memory and free disk space meet the measured 4 GiB RAM and 4 GiB disk thresholds"
        ]),
        "{json}"
    );

    // A 2 GiB machine with 3 GiB free keeps both possible and names every gap.
    let small = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 2u64 * GIB,
        "root": root_facts("/mnt/study", 3 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &small);
    assert_eq!(candidate(&json, "docling")["tier"], "possible", "{json}");
    assert_eq!(
        candidate(&json, "docling")["reasons"],
        json!([
            "about 8 GiB of RAM is the measured requirement; this machine has 2 GiB",
            "about 6 GiB of free space is the measured requirement (a 1.2 GB environment plus 397 MB of models); the root has 3 GiB"
        ]),
        "{json}"
    );
    assert_eq!(candidate(&json, "marker")["tier"], "possible", "{json}");
    assert_eq!(
        candidate(&json, "marker")["reasons"],
        json!([
            "about 4 GiB of RAM is the measured requirement; this machine has 2 GiB",
            "about 4 GiB of free space is the measured requirement (a 383 MB environment plus 123 MB of models); the root has 3 GiB"
        ]),
        "{json}"
    );

    // Intel macOS cannot build either environment: the wheel that is missing is
    // named instead of failing in the middle of an install.
    let intel = json!({
        "os": "macos",
        "arch": "x86_64",
        "memory_bytes": 32u64 * GIB,
        "root": root_facts("/Volumes/Study", 186 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &intel);
    assert_eq!(candidate(&json, "docling")["tier"], "unavailable", "{json}");
    assert!(reasons(&json, "docling").contains("torch 2.15.0"), "{json}");
    assert_eq!(candidate(&json, "marker")["tier"], "unavailable", "{json}");
    assert!(reasons(&json, "marker").contains("onnxruntime"), "{json}");
    // The other two engines are unaffected by the Intel Mac limit.
    assert_eq!(candidate(&json, "mineru")["tier"], "recommended", "{json}");
    assert_eq!(candidate(&json, "text-layer")["tier"], "possible", "{json}");
}

#[test]
fn fixed_facts_lock_the_paddleocr_vl_and_glm_ocr_tiers_and_reasons() {
    let directory = tempdir("doctor-vlm-engines");
    // The machine the models were measured on: both vision-language engines fit
    // and say why.
    let apple = json!({
        "os": "macos",
        "os_version": "26.1",
        "arch": "aarch64",
        "cpu": "Apple M4",
        "cpu_cores": 10,
        "memory_bytes": 32u64 * GIB,
        "gpu": { "vendor": "apple", "name": null, "metal": true },
        "root": root_facts("/Volumes/Study", 186 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &apple);
    assert_eq!(
        candidate(&json, "paddleocr-vl")["tier"],
        "recommended",
        "{json}"
    );
    assert_eq!(
        candidate(&json, "paddleocr-vl")["reasons"],
        json!([
            "reads whole pages with PaddleOCR-VL 0.9B, a compact multilingual vision-language model",
            "runs the pinned transformers runtime offline: no Hub call and no hosted pipeline",
            "install it with `reinforce-kit engine install paddleocr-vl --yes`",
            "memory and free disk space meet the measured 16 GiB RAM and 8 GiB disk thresholds"
        ]),
        "{json}"
    );
    assert_eq!(candidate(&json, "glm-ocr")["tier"], "recommended", "{json}");
    assert_eq!(
        candidate(&json, "glm-ocr")["reasons"],
        json!([
            "reads whole pages with GLM-OCR 0.9B, whose output keeps tables and formulas as text",
            "refuses the hosted GLM-OCR API: no key, no base URL and no remote option is ever accepted",
            "install it with `reinforce-kit engine install glm-ocr --yes`",
            "memory and free disk space meet the measured 16 GiB RAM and 8 GiB disk thresholds"
        ]),
        "{json}"
    );

    // An 8 GiB laptop is below the measured requirement of both, and 5 GiB free
    // is below the disk threshold; each gap is named instead of guessed.
    let small = json!({
        "os": "linux",
        "arch": "x86_64",
        "memory_bytes": 8u64 * GIB,
        "root": root_facts("/mnt/study", 5 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &small);
    for (engine, weights) in [("paddleocr-vl", "1.9 GB"), ("glm-ocr", "2.6 GB")] {
        assert_eq!(
            candidate(&json, engine)["tier"],
            "possible",
            "{engine}: {json}"
        );
        assert_eq!(
            candidate(&json, engine)["reasons"],
            json!([
                "about 16 GiB of RAM is the measured requirement; this machine has 8 GiB",
                format!(
                    "about 8 GiB of free space is the measured requirement (a 780 MB environment plus {weights} of weights); the root has 5 GiB"
                )
            ]),
            "{engine}: {json}"
        );
    }

    // Intel macOS cannot build the runtime: the missing wheel is named instead
    // of failing in the middle of an install.
    let intel = json!({
        "os": "macos",
        "arch": "x86_64",
        "memory_bytes": 32u64 * GIB,
        "root": root_facts("/Volumes/Study", 186 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &intel);
    for engine in ["paddleocr-vl", "glm-ocr"] {
        assert_eq!(candidate(&json, engine)["tier"], "unavailable", "{json}");
        let text = reasons(&json, engine);
        assert!(text.contains("torch 2.15.0"), "{engine}: {text}");
        assert!(text.contains("macOS x86_64"), "{engine}: {text}");
    }

    // Windows ARM64 is outside the pinned wheel targets, so the doctor says so
    // instead of recommending an engine the installer would refuse.
    let arm_windows = json!({
        "os": "windows",
        "arch": "aarch64",
        "memory_bytes": 32u64 * GIB,
        "root": root_facts("D:\\library", 186 * GIB, true)
    });
    let json = doctor_from_facts(directory.path(), &arm_windows);
    for engine in ["paddleocr-vl", "glm-ocr"] {
        assert_eq!(candidate(&json, engine)["tier"], "unavailable", "{json}");
        assert!(
            reasons(&json, engine).contains("no pinned"),
            "{engine}: {json}"
        );
    }
}

#[test]
fn malformed_facts_files_are_rejected() {
    let directory = tempdir("doctor-bad-facts");
    let config = directory.path().join("config.toml");
    let missing = directory.path().join("absent.json");
    let output = run_kit(
        &config,
        directory.path(),
        &[
            "doctor",
            "--facts",
            missing.to_str().expect("path"),
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");

    let unknown = write_facts(
        directory.path(),
        &json!({ "os": "linux", "arch": "x86_64", "made_up_field": 1 }),
    );
    let output = run_kit(
        &config,
        directory.path(),
        &[
            "doctor",
            "--facts",
            unknown.to_str().expect("path"),
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("unknown field"),
        "{json}"
    );
}

#[test]
fn detection_does_not_print_identity_or_environment() {
    let directory = tempdir("doctor-identity");
    let config = directory.path().join("missing-config.toml");
    let output = run_kit(&config, directory.path(), &["doctor", "--json"]);
    assert_eq!(output.status.code(), Some(0), "doctor: {output:?}");
    let text = String::from_utf8(output.stdout.clone()).expect("JSON is UTF-8");
    let json: Value = serde_json::from_str(&text).expect("one JSON object");
    assert!(json["facts"]["os"].as_str().expect("os").len() >= 2);
    assert!(json["facts"]["arch"].as_str().expect("arch").len() >= 2);
    assert_eq!(json["facts"]["root"], Value::Null);
    assert_eq!(json["candidates"].as_array().expect("candidates").len(), 6);

    for name in ["HOME", "USER", "USERNAME", "HOSTNAME", "COMPUTERNAME"] {
        if let Ok(value) = std::env::var(name) {
            if value.len() >= 3 {
                assert!(
                    !text.contains(&value),
                    "{name} leaked into the doctor output"
                );
            }
        }
    }
    if let Ok(output) = std::process::Command::new("hostname").output() {
        if let Ok(name) = String::from_utf8(output.stdout) {
            let name = name.trim();
            if name.len() >= 3 {
                assert!(
                    !text.contains(name),
                    "the host name leaked into the doctor output"
                );
            }
        }
    }
    assert!(
        !text.contains(directory.path().to_str().expect("path")) && !text.contains("config.toml"),
        "doctor must not print the settings path: {text}"
    );
}

#[test]
fn detection_reports_the_active_root_and_free_space() {
    let directory = tempdir("doctor-root");
    let config = directory.path().join("config.toml");
    let root = directory.path().join("root dir 根目錄");
    init_root(&config, directory.path(), &root);

    let output = run_kit(&config, directory.path(), &["doctor", "--json"]);
    assert_eq!(output.status.code(), Some(0), "doctor: {output:?}");
    let json = stdout_json(&output);
    assert_candidate_order(&json);
    let facts_root = &json["facts"]["root"];
    assert_eq!(
        facts_root["path"],
        reinforce_kit::platform::canonicalize(&root)
            .expect("canonical root")
            .display()
            .to_string()
    );
    assert!(facts_root["available_bytes"].as_u64().expect("free space") > 0);
    assert_eq!(facts_root["problem"], Value::Null);
    assert_eq!(facts_root["root_id"].as_str().expect("root id").len(), 36);
    assert!(
        facts_root["filesystem"]["engines_usable"].is_boolean(),
        "the decision input carries the measured filesystem: {json}"
    );
    assert!(json["facts"]["memory_bytes"].as_u64().expect("memory") > 0);
    assert!(!json["facts"]["cpu"].as_str().expect("cpu").is_empty());
    assert!(json["facts"]["cpu_cores"].as_u64().expect("cores") >= 1);

    // Detection probes the filesystem and still leaves the layout untouched.
    assert_eq!(
        fs::read_dir(&root).expect("root").count(),
        9,
        "eight sections plus the manifest"
    );

    // Feeding the recorded facts back reproduces the same candidates.
    let facts_file = directory.path().join("recorded-facts.json");
    fs::write(
        &facts_file,
        serde_json::to_string(&json["facts"]).expect("encode facts"),
    )
    .expect("write facts");
    let replay = run_kit(
        &config,
        directory.path(),
        &[
            "doctor",
            "--facts",
            facts_file.to_str().expect("facts path"),
            "--json",
        ],
    );
    assert_eq!(replay.status.code(), Some(0), "replay: {replay:?}");
    let replay = stdout_json(&replay);
    assert_eq!(replay["facts"], json["facts"]);
    assert_eq!(replay["candidates"], json["candidates"]);
}
