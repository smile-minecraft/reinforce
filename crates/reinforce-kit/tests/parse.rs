//! Parsing: the intermediate document, the chunked cache and the two engines.
//!
//! The text-layer engine runs the real Rust PDF reader. The MinerU engine is
//! exercised against `examples/fake-mineru.rs`, a real executable that speaks
//! `mineru-kit parse --format zip` and writes the same middle JSON archive; no
//! test downloads models or wheels.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use reinforce_kit::document::FORMAT;
use reinforce_kit::engine::docling::Docling;
use reinforce_kit::engine::glm_ocr::GlmOcr;
use reinforce_kit::engine::marker::Marker;
use reinforce_kit::engine::mineru::{self, MODEL_REVISION, MODEL_ROOT, MODELS, Mineru};
use reinforce_kit::engine::paddleocr_vl::PaddleOcrVl;
use reinforce_kit::engine::{
    self, Engine, MODEL_RECORD_FORMAT, ModelFile, ModelRecord, PageRange, ParseJob,
};
use reinforce_kit::engine::{docling, glm_ocr, marker, paddleocr_vl};
use reinforce_kit::root::Root;
use reinforce_kit::sandbox::Sandbox;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use support::{
    assert_diagnostic_paths, assert_display_path, example_binary, init_root, minimal_pdf, run_kit,
    stdout_json, tempdir,
};

const PYTHON: &str = "3.12.9";

struct Fixture {
    _directory: tempfile::TempDir,
    workspace: PathBuf,
    config: PathBuf,
    root: Root,
}

fn fixture(label: &str, source: &str, pages: &[Option<&str>]) -> Fixture {
    let directory = tempdir(label);
    let workspace = directory.path().join("workspace");
    support::init_workspace(&workspace, "physiology");
    fs::write(workspace.join("sources").join(source), minimal_pdf(pages))
        .expect("write the source PDF");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    init_root(&config, &workspace, &root_path);
    let root = Root::open_at(&root_path, None).expect("open the root");
    Fixture {
        _directory: directory,
        workspace,
        config,
        root,
    }
}

fn parse_at(fixture: &Fixture, current: &Path, arguments: &[&str]) -> Output {
    let mut all = vec!["parse"];
    all.extend_from_slice(arguments);
    run_kit(&fixture.config, current, &all)
}

fn parse(fixture: &Fixture, arguments: &[&str]) -> Output {
    parse_at(fixture, &fixture.workspace, arguments)
}

fn document(fixture: &Fixture, key: &str) -> Value {
    let path = fixture
        .workspace
        .join("parsed")
        .join(key)
        .join("document.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("cannot read {}: {error}", path.display());
    });
    serde_json::from_str(&text).expect("document JSON")
}

fn cache_root(fixture: &Fixture, engine: &str) -> PathBuf {
    fixture.root.path.join("cache").join("parse").join(engine)
}

/// One cached chunk as `(range label, payload)`.
fn cached_chunks(directory: &Path) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(directory) else {
        return found;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let path = entry.path().join("chunk.json");
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            let label = format!(
                "{}-{}",
                value["range"]["first"].as_u64().unwrap_or(0),
                value["range"]["last"].as_u64().unwrap_or(0)
            );
            found.push((label, value));
        }
    }
    found
}

/// Removes the cache directory of the chunk whose range starts at `first`.
fn remove_cached_chunk(directory: &Path, first: u64) {
    for entry in fs::read_dir(directory).expect("cache directory").flatten() {
        let path = entry.path().join("chunk.json");
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let value: Value = serde_json::from_str(&text).expect("chunk JSON");
        if value["range"]["first"].as_u64() == Some(first) {
            fs::remove_dir_all(entry.path()).expect("remove cached chunk");
            return;
        }
    }
    panic!("no cached chunk starts at page {first}");
}

#[test]
fn the_text_layer_document_records_everything_it_knows() {
    let fixture = fixture("parse-text", "paper.pdf", &[Some("Hello text layer")]);
    let output = parse(
        &fixture,
        &[
            "sources/paper.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = stdout_json(&output);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["engine"], "text-layer");
    assert_eq!(report["page_count"], 1);
    assert_eq!(report["chunks"], 1);
    assert_eq!(report["parsed_chunks"], 1);
    assert_eq!(report["cached_chunks"], 0);
    assert_eq!(report["needs_ocr_pages"], json!([]));
    assert_eq!(report["output"], "parsed/paper/document.json");
    assert_eq!(report["errors"], json!([]));
    let isolation = report["isolation"].as_str().expect("isolation");
    assert!(
        isolation == "sandboxed" || isolation == "redirected",
        "{isolation}"
    );

    let document = document(&fixture, "paper");
    assert_eq!(document["format"], FORMAT);
    assert_eq!(document["source"]["path"], "sources/paper.pdf");
    assert_eq!(
        document["source"]["sha256"].as_str().expect("sha256").len(),
        64
    );
    assert_eq!(document["engine"]["name"], "text-layer");
    assert_eq!(document["engine"]["parameters"], json!({}));
    assert_eq!(document["page_count"], 1);
    assert_eq!(document["complete"], true);
    let page = &document["pages"][0];
    assert_eq!(page["page"], 1);
    assert_eq!(page["width"], 595.0);
    assert_eq!(page["height"], 842.0);
    assert_eq!(page["needs_ocr"], false);
    let block = &page["blocks"][0];
    assert_eq!(block["kind"], "text");
    assert!(
        block["text"]
            .as_str()
            .expect("text")
            .contains("Hello text layer"),
        "{block}"
    );
    assert_eq!(block["bbox"], Value::Null);
    assert_eq!(block["images"], json!([]));
    assert_eq!(block["confidence"], Value::Null);

    // The cache is inside the root and the second run reads it.
    let second = parse(
        &fixture,
        &[
            "sources/paper.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    let report = stdout_json(&second);
    assert_eq!(report["parsed_chunks"], 0, "{report}");
    assert_eq!(report["cached_chunks"], 1, "{report}");

    // --force parses again.
    let forced = parse(
        &fixture,
        &[
            "sources/paper.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--force",
            "--json",
        ],
    );
    assert_eq!(forced.status.code(), Some(0), "{forced:?}");
    let report = stdout_json(&forced);
    assert_eq!(report["parsed_chunks"], 1, "{report}");
    assert_eq!(report["cached_chunks"], 0, "{report}");

    // Nothing is left behind in parsed/ except the document directory.
    let mut names: Vec<String> = fs::read_dir(fixture.workspace.join("parsed"))
        .expect("parsed directory")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["paper"], "staging directories must be gone");
}

#[test]
fn parse_paths_stay_relative_for_relative_and_linked_workspaces() {
    let fixture = fixture("parse-paths", "paper.pdf", &[Some("path page")]);
    let directory = fixture._directory.path();
    let sibling = directory.join("sibling");
    fs::create_dir(&sibling).expect("sibling directory");
    let linked = directory.join("linked");
    support::link_dir(&fixture.workspace, &linked);

    let spellings: Vec<(&Path, &str, &str)> = vec![
        (directory, "./workspace", "workspace/sources/paper.pdf"),
        (
            sibling.as_path(),
            "../workspace",
            "../workspace/sources/paper.pdf",
        ),
        (directory, "./linked", "linked/sources/paper.pdf"),
    ];
    for (current, workspace, source) in spellings {
        let output = parse_at(
            &fixture,
            current,
            &[
                source,
                "--workspace",
                workspace,
                "--engine",
                "text-layer",
                "--allow-redirected",
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let report = stdout_json(&output);
        assert_eq!(report["ok"], true, "{report}");
        assert_display_path(
            report["source"].as_str().expect("parse source"),
            "parse source",
        );
        assert_display_path(
            report["output"].as_str().expect("parse output"),
            "parse output",
        );
        assert_diagnostic_paths(&report, "parse");
        assert_eq!(report["source"], "sources/paper.pdf", "{report}");
        assert_eq!(report["output"], "parsed/paper/document.json", "{report}");
        let document = document(&fixture, "paper");
        assert_display_path(
            document["source"]["path"]
                .as_str()
                .expect("document source"),
            "document source",
        );
        assert_eq!(
            document["source"]["path"], "sources/paper.pdf",
            "{document}"
        );
    }
    support::unlink_dir(&linked);
}

#[test]
fn parse_error_diagnostics_stay_relative_through_a_linked_workspace() {
    let fixture = fixture("parse-path-error", "scan.pdf", &[None]);
    let directory = fixture._directory.path();
    let linked = directory.join("linked-scan");
    support::link_dir(&fixture.workspace, &linked);

    let output = parse_at(
        &fixture,
        directory,
        &[
            "linked-scan/sources/scan.pdf",
            "--workspace",
            "./linked-scan",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout_json(&output);
    assert_eq!(report["ok"], false, "{report}");
    assert_display_path(
        report["source"].as_str().expect("parse source"),
        "parse source",
    );
    assert_display_path(
        report["output"].as_str().expect("parse output"),
        "parse output",
    );
    assert_diagnostic_paths(&report, "parse");
    assert_eq!(report["errors"][0]["file"], "sources/scan.pdf", "{report}");
    assert_eq!(
        document(&fixture, "scan")["source"]["path"],
        "sources/scan.pdf"
    );
    support::unlink_dir(&linked);
}

#[test]
fn the_chunk_size_is_part_of_the_cache_key() {
    let fixture = fixture(
        "parse-chunks",
        "notes.pdf",
        &[
            Some("page one"),
            Some("page two"),
            Some("page three"),
            Some("page four"),
        ],
    );
    let first = parse(
        &fixture,
        &[
            "sources/notes.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--chunk-pages",
            "1",
            "--json",
        ],
    );
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let report = stdout_json(&first);
    assert_eq!(report["chunks"], 4, "{report}");
    assert_eq!(report["parsed_chunks"], 4, "{report}");

    let again = parse(
        &fixture,
        &[
            "sources/notes.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--chunk-pages",
            "1",
            "--json",
        ],
    );
    let report = stdout_json(&again);
    assert_eq!(report["parsed_chunks"], 0, "{report}");
    assert_eq!(report["cached_chunks"], 4, "{report}");

    // A different chunk size produces different page ranges and therefore
    // different keys: nothing from the 1-page chunks is reused.
    let other = parse(
        &fixture,
        &[
            "sources/notes.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--chunk-pages",
            "2",
            "--json",
        ],
    );
    let report = stdout_json(&other);
    assert_eq!(report["chunks"], 2, "{report}");
    assert_eq!(report["parsed_chunks"], 2, "{report}");
    assert_eq!(report["cached_chunks"], 0, "{report}");
    let notes = document(&fixture, "notes");
    assert_eq!(notes["page_count"], 4);
    assert_eq!(notes["pages"][3]["page"], 4);
    assert!(
        notes["pages"][3]["blocks"][0]["text"]
            .as_str()
            .expect("text")
            .contains("page four")
    );
}

#[test]
fn only_the_missing_chunk_is_parsed_after_an_interruption() {
    let fixture = fixture(
        "parse-resume",
        "resume.pdf",
        &[Some("first page"), Some("second page")],
    );
    let arguments = [
        "sources/resume.pdf",
        "--engine",
        "text-layer",
        "--allow-redirected",
        "--chunk-pages",
        "1",
        "--json",
    ];
    let first = parse(&fixture, &arguments);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let cache = cache_root(&fixture, "text-layer");
    assert_eq!(cached_chunks(&cache).len(), 2);
    // An interrupted run leaves completed chunks behind and nothing for the
    // chunk it did not finish.
    remove_cached_chunk(&cache, 2);
    let resumed = parse(&fixture, &arguments);
    assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
    let report = stdout_json(&resumed);
    assert_eq!(report["parsed_chunks"], 1, "{report}");
    assert_eq!(report["cached_chunks"], 1, "{report}");
    assert_eq!(document(&fixture, "resume")["page_count"], 2);
}

#[test]
fn a_corrupt_chunk_is_recomputed_and_a_healthy_one_is_kept() {
    let fixture = fixture(
        "parse-corrupt",
        "corrupt.pdf",
        &[Some("kept page"), Some("broken page")],
    );
    let arguments = [
        "sources/corrupt.pdf",
        "--engine",
        "text-layer",
        "--allow-redirected",
        "--chunk-pages",
        "1",
        "--json",
    ];
    assert_eq!(parse(&fixture, &arguments).status.code(), Some(0));
    let cache = cache_root(&fixture, "text-layer");
    let before = cached_chunks(&cache);
    assert_eq!(before.len(), 2);
    for entry in fs::read_dir(&cache).expect("cache").flatten() {
        let path = entry.path().join("chunk.json");
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let value: Value = serde_json::from_str(&text).expect("chunk");
        if value["range"]["first"].as_u64() == Some(2) {
            fs::write(&path, b"{ this is not the chunk you are looking for")
                .expect("corrupt the chunk");
        }
    }
    let again = parse(&fixture, &arguments);
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    let report = stdout_json(&again);
    assert_eq!(report["parsed_chunks"], 1, "{report}");
    assert_eq!(report["cached_chunks"], 1, "{report}");
    assert_eq!(cached_chunks(&cache).len(), 2);
    let corrupt = document(&fixture, "corrupt");
    assert_eq!(corrupt["pages"][1]["blocks"][0]["text"], "broken page");
}

#[test]
fn pages_without_a_text_layer_are_flagged_and_never_faked() {
    let mixed = fixture(
        "parse-mixed",
        "mixed.pdf",
        &[Some("a real text layer"), None],
    );
    let output = parse(
        &mixed,
        &[
            "sources/mixed.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = stdout_json(&output);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["needs_ocr_pages"], json!([2]), "{report}");
    let mixed_document = document(&mixed, "mixed");
    assert_eq!(mixed_document["complete"], false);
    assert_eq!(mixed_document["pages"][0]["needs_ocr"], false);
    assert_eq!(mixed_document["pages"][1]["needs_ocr"], true);
    assert_eq!(mixed_document["pages"][1]["blocks"], json!([]));
    let human = parse(
        &mixed,
        &[
            "sources/mixed.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
        ],
    );
    assert_eq!(human.status.code(), Some(0), "{human:?}");
    let stderr = String::from_utf8(human.stderr).expect("UTF-8");
    assert!(stderr.contains("need OCR"), "{stderr}");

    // Every page needs OCR: the document is still written, but the command
    // reports a validation failure instead of pretending it succeeded.
    let scanned = fixture("parse-scanned", "scan.pdf", &[None]);
    let output = parse(
        &scanned,
        &[
            "sources/scan.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stdout_json(&output);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["needs_ocr_pages"], json!([1]), "{report}");
    assert!(
        report["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("needs OCR"),
        "{report}"
    );
    let scanned_document = document(&scanned, "scan");
    assert_eq!(scanned_document["complete"], false);
    assert_eq!(scanned_document["pages"][0]["needs_ocr"], true);
    assert_eq!(scanned_document["pages"][0]["blocks"], json!([]));
}

#[test]
fn sources_outside_sources_are_refused() {
    let fixture = fixture("parse-outside", "inside.pdf", &[Some("inside")]);
    let outside = fixture._directory.path().join("outside.pdf");
    fs::write(&outside, minimal_pdf(&[Some("outside")])).expect("outside PDF");
    let output = parse(
        &fixture,
        &[
            outside.to_str().expect("path"),
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report = stdout_json(&output);
    assert!(
        report["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("outside sources/"),
        "{report}"
    );

    #[cfg(unix)]
    {
        let link = fixture.workspace.join("sources").join("link.pdf");
        std::os::unix::fs::symlink(&outside, &link).expect("symlink");
        let output = parse(
            &fixture,
            &[
                "sources/link.pdf",
                "--engine",
                "text-layer",
                "--allow-redirected",
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let report = stdout_json(&output);
        assert!(
            report["errors"][0]["message"]
                .as_str()
                .expect("message")
                .contains("outside sources/"),
            "a symlink may not escape: {report}"
        );
    }
}

#[test]
fn engine_list_install_and_verify_agree_with_doctor() {
    let fixture = fixture("parse-engine", "paper.pdf", &[Some("text")]);
    let list = run_kit(
        &fixture.config,
        &fixture.workspace,
        &["engine", "list", "--json"],
    );
    assert_eq!(list.status.code(), Some(0), "{list:?}");
    let report = stdout_json(&list);
    let engines = report["engines"].as_array().expect("engines");
    assert_eq!(engines.len(), 6, "{report}");
    assert_eq!(engines[0]["name"], "text-layer");
    assert_eq!(engines[0]["builtin"], true);
    assert_eq!(engines[0]["ready"], true);
    assert_eq!(engines[1]["name"], "mineru");
    assert_eq!(engines[1]["version"], "4.0.10");
    assert_eq!(engines[1]["ready"], false);
    assert_eq!(engines[1]["model_license"], "Apache-2.0");
    assert!(
        engines[1]["model_bytes"].as_u64().expect("model bytes") > 800 * 1024 * 1024,
        "{report}"
    );
    assert!(
        engines[1]["license"]
            .as_str()
            .expect("license")
            .contains("LicenseRef-MinerU-Open-Source-License"),
        "{report}"
    );
    assert_eq!(engines[2]["name"], "docling");
    assert_eq!(engines[2]["version"], "2.154.0");
    assert_eq!(engines[2]["ready"], false);
    assert_eq!(engines[2]["license"], "MIT");
    assert!(
        engines[2]["model_license"]
            .as_str()
            .expect("model license")
            .contains("CDLA-Permissive-2.0"),
        "{report}"
    );
    assert_eq!(
        engines[2]["model_dir"].as_str().expect("model directory"),
        "models/docling"
    );
    assert_eq!(engines[3]["name"], "marker");
    assert_eq!(engines[3]["version"], "2.2.1");
    assert_eq!(engines[3]["ready"], false);
    assert_eq!(engines[3]["license"], "Apache-2.0");
    assert!(
        engines[3]["model_license"]
            .as_str()
            .expect("model license")
            .contains("Open RAIL-M"),
        "{report}"
    );
    assert!(
        engines[3]["model_bytes"].as_u64().expect("model bytes") > 100 * 1024 * 1024,
        "{report}"
    );
    assert_eq!(engines[4]["name"], "paddleocr-vl");
    assert_eq!(engines[4]["version"], "0.9B");
    assert_eq!(engines[4]["ready"], false);
    assert_eq!(engines[4]["license"], "Apache-2.0");
    assert_eq!(engines[4]["model_license"], "Apache-2.0");
    assert_eq!(
        engines[4]["model_dir"].as_str().expect("model directory"),
        "models/paddleocr-vl"
    );
    assert_eq!(
        engines[4]["model_bytes"].as_u64().expect("model bytes"),
        paddleocr_vl::MODEL_BYTES
    );
    assert!(
        engines[4]["summary"]
            .as_str()
            .expect("summary")
            .contains("PaddleOCR-VL 0.9B"),
        "{report}"
    );
    assert_eq!(engines[5]["name"], "glm-ocr");
    assert_eq!(engines[5]["version"], "0.9B");
    assert_eq!(engines[5]["ready"], false);
    assert_eq!(engines[5]["license"], "MIT");
    assert_eq!(engines[5]["model_license"], "MIT");
    assert_eq!(
        engines[5]["model_dir"].as_str().expect("model directory"),
        "models/glm-ocr"
    );
    assert_eq!(
        engines[5]["model_bytes"].as_u64().expect("model bytes"),
        glm_ocr::MODEL_BYTES
    );
    assert!(
        engines[5]["summary"]
            .as_str()
            .expect("summary")
            .contains("GLM-OCR 0.9B"),
        "{report}"
    );

    let installed = run_kit(
        &fixture.config,
        &fixture.workspace,
        &["engine", "install", "text-layer", "--yes", "--json"],
    );
    assert_eq!(installed.status.code(), Some(0), "{installed:?}");
    let report = stdout_json(&installed);
    assert_eq!(report["already_installed"], true, "{report}");

    let verified = run_kit(
        &fixture.config,
        &fixture.workspace,
        &["engine", "verify", "text-layer", "--json"],
    );
    assert_eq!(verified.status.code(), Some(0), "{verified:?}");
    assert_eq!(stdout_json(&verified)["ok"], true);

    let removed = run_kit(
        &fixture.config,
        &fixture.workspace,
        &["engine", "remove", "text-layer", "--yes", "--json"],
    );
    assert_eq!(removed.status.code(), Some(2), "{removed:?}");

    // Without an installation the MinerU engine refuses before running
    // anything and never downloads.
    let refused = parse(
        &fixture,
        &[
            "sources/paper.pdf",
            "--engine",
            "mineru",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    let report = stdout_json(&refused);
    let message = report["errors"][0]["message"].as_str().expect("message");
    assert!(message.contains("not ready"), "{message}");
    assert!(message.contains("install mineru"), "{message}");
    assert!(!fixture.workspace.join("parsed/paper").exists());
}

/// One stand-in installation: the environment manifest, the lock copy, the
/// interpreter stub and the pinned file list, where every model file is sparse and
/// only its size is right. That is exactly what the engine's fast probe accepts,
/// which is what lets CI run the real engine against a stand-in executable
/// without downloading anything. Full hashing (`engine verify` and the parse
/// pre-check) is covered by unit tests over the same code with small files.
struct FakeEngine<'a> {
    name: &'a str,
    version: &'a str,
    revision: &'a str,
    source: &'a str,
    license: &'a str,
    lock: &'a str,
    packages: &'a [(&'a str, &'a str)],
    /// Where the model record and the pinned files live.
    record_dir: PathBuf,
    files: Vec<ModelFile>,
    /// Extra directories the engine expects below the record directory.
    extra_dirs: &'a [&'a str],
    stand_in: &'a str,
    program: PathBuf,
}

fn install_fake_engine(install: FakeEngine<'_>) {
    let environment = root_engine_dir(&install);
    fs::create_dir_all(environment.join("bin")).expect("bin");
    #[cfg(windows)]
    fs::create_dir_all(environment.join("Scripts")).expect("Scripts");
    let lock_sha256 = engine::hex(&Sha256::digest(install.lock.as_bytes()));
    let installed: Vec<reinforce_kit::python::InstalledPackage> = install
        .packages
        .iter()
        .map(|(name, version)| reinforce_kit::python::InstalledPackage {
            name: (*name).to_owned(),
            version: (*version).to_owned(),
        })
        .collect();
    let site = if cfg!(windows) {
        environment.join("Lib").join("site-packages")
    } else {
        environment
            .join("lib")
            .join(format!("python{}", &PYTHON[..4]))
            .join("site-packages")
    };
    fs::create_dir_all(&site).expect("site-packages");
    for package in &installed {
        let dist = site.join(format!("{}-{}.dist-info", package.name, package.version));
        fs::create_dir_all(&dist).expect("dist-info");
        fs::write(
            dist.join("METADATA"),
            format!("Name: {}\nVersion: {}\n\n", package.name, package.version),
        )
        .expect("metadata");
    }
    let manifest = reinforce_kit::python::EnvironmentManifest {
        format: reinforce_kit::python::MANIFEST_FORMAT,
        name: install.name.to_owned(),
        python: PYTHON.to_owned(),
        uv_version: "0.13.10".to_owned(),
        lock_sha256: lock_sha256.clone(),
        packages: install.files.len(),
        installed,
        created_at: "2026-11-30T00:00:00Z".to_owned(),
    };
    fs::write(
        environment.join("environment.toml"),
        toml::to_string(&manifest).expect("manifest"),
    )
    .expect("manifest");
    fs::write(environment.join("requirements.lock"), install.lock).expect("lock");
    fs::write(
        environment.join(reinforce_kit::python::interpreter_path()),
        b"",
    )
    .expect("interpreter");
    if let Some(parent) = install.program.parent() {
        fs::create_dir_all(parent).expect("program directory");
    }
    fs::copy(example_binary(install.stand_in), &install.program)
        .expect("copy the stand-in executable");

    fs::create_dir_all(&install.record_dir).expect("model directory");
    for directory in install.extra_dirs {
        fs::create_dir_all(install.record_dir.join(directory)).expect("extra directory");
    }
    for file in &install.files {
        let path = install.record_dir.join(&file.path);
        fs::create_dir_all(path.parent().expect("parent")).expect("parent");
        let handle = fs::File::create(&path).expect("model file");
        handle.set_len(file.size).expect("sparse model file");
    }
    let record = ModelRecord {
        format: MODEL_RECORD_FORMAT,
        engine: install.name.to_owned(),
        version: install.version.to_owned(),
        revision: install.revision.to_owned(),
        source: install.source.to_owned(),
        license: install.license.to_owned(),
        lock_sha256: lock_sha256.clone(),
        inputs_sha256: engine::model_inputs_sha256(&install.files, &lock_sha256),
        installed_at: "2026-11-30T00:00:00Z".to_owned(),
        files: install.files.clone(),
    };
    engine::write_model_record(&install.record_dir, &record).expect("model record");
}

fn root_engine_dir(install: &FakeEngine<'_>) -> PathBuf {
    // The program lives at `engines/<name>/bin/<command>`, so its grandparent is
    // the environment directory on every platform.
    install
        .program
        .parent()
        .and_then(Path::parent)
        .expect("engines/<name>/bin")
        .to_path_buf()
}

fn install_fake_mineru(root: &Root) {
    install_fake_engine(FakeEngine {
        name: "mineru",
        version: "4.0.10",
        revision: MODEL_REVISION,
        source: mineru::MODEL_SOURCE,
        license: "Apache-2.0",
        lock: mineru::LOCK,
        packages: &[("docvortex", "0.5.9"), ("mineru", "4.0.10")],
        record_dir: mineru::models_dir(root),
        files: mineru::pinned_files(),
        extra_dirs: &[".locks"],
        stand_in: "fake-mineru",
        program: mineru::kit_program(root),
    });
}

fn install_fake_docling(root: &Root) {
    install_fake_engine(FakeEngine {
        name: "docling",
        version: "2.154.0",
        revision: docling::MODEL_REVISION,
        source: docling::MODEL_SOURCE,
        license: docling::MODEL_LICENSE,
        lock: docling::LOCK,
        packages: &[("docling", "2.154.0"), ("rapidocr", "3.10.0")],
        record_dir: docling::artifacts_dir(root),
        files: docling::pinned_files(),
        extra_dirs: &[],
        stand_in: "fake-docling",
        program: docling::program(root),
    });
}

fn install_fake_marker(root: &Root) {
    install_fake_engine(FakeEngine {
        name: "marker",
        version: "2.2.1",
        revision: marker::MODEL_REVISION,
        source: marker::MODEL_SOURCE,
        license: marker::MODEL_LICENSE,
        lock: marker::LOCK,
        packages: &[("marker-pdf", "2.2.1"), ("indra-ocr", "1.2.0")],
        record_dir: marker::models_dir(root),
        files: marker::pinned_files(),
        extra_dirs: &[],
        stand_in: "fake-marker",
        program: marker::program(root),
    });
}

fn install_fake_paddleocr_vl(root: &Root) {
    install_fake_engine(FakeEngine {
        name: "paddleocr-vl",
        version: "0.9B",
        revision: paddleocr_vl::MODEL_REVISION,
        source: paddleocr_vl::MODEL_SOURCE,
        license: paddleocr_vl::MODEL_LICENSE,
        lock: paddleocr_vl::LOCK,
        packages: &[("transformers", "5.24.1"), ("torch", "2.15.0")],
        record_dir: paddleocr_vl::models_dir(root),
        files: paddleocr_vl::pinned_files(),
        extra_dirs: &[],
        stand_in: "fake-vlm",
        program: paddleocr_vl::program(root),
    });
}

fn install_fake_glm_ocr(root: &Root) {
    install_fake_engine(FakeEngine {
        name: "glm-ocr",
        version: "0.9B",
        revision: glm_ocr::MODEL_REVISION,
        source: glm_ocr::MODEL_SOURCE,
        license: glm_ocr::MODEL_LICENSE,
        lock: glm_ocr::LOCK,
        packages: &[("transformers", "5.24.1"), ("torch", "2.15.0")],
        record_dir: glm_ocr::models_dir(root),
        files: glm_ocr::pinned_files(),
        extra_dirs: &[],
        stand_in: "fake-vlm",
        program: glm_ocr::program(root),
    });
}

#[test]
fn the_mineru_engine_runs_the_stand_in_and_materialises_images() {
    let fixture = fixture(
        "parse-mineru",
        "exam.pdf",
        &[Some("scanned"), Some("scanned")],
    );
    install_fake_mineru(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let parameters = Mineru.default_parameters();
    let sandbox = Sandbox::detect(&fixture.root);
    let record = engine::read_model_record(&mineru::models_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let chunk = Mineru
        .parse(&job, PageRange::new(1, 2).expect("range"))
        .expect("the stand-in parses");
    assert_eq!(chunk.pages.len(), 2);
    assert_eq!(chunk.pages[0].page, 1);
    assert_eq!(chunk.pages[0].width, Some(595.2));
    assert_eq!(chunk.pages[0].height, Some(841.9));
    assert_eq!(chunk.pages[0].blocks[0].kind, "text");
    assert!(
        chunk.pages[0].blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 1 頁題幹"),
        "{:?}",
        chunk.pages[0].blocks[0]
    );
    assert_eq!(chunk.pages[0].blocks[1].kind, "image");
    assert_eq!(
        chunk.pages[0].blocks[1].images,
        vec!["images/page-0001-00.png".to_owned()]
    );
    let image = chunk
        .images
        .iter()
        .find(|image| image.name == "page-0001-00.png")
        .expect("image");
    assert!(
        image.bytes.starts_with(b"\x89PNG"),
        "the image bytes survive"
    );
    // Page two is even, so the stand-in emits no image for it.
    assert_eq!(chunk.pages[1].blocks.len(), 1);
    assert_eq!(chunk.isolation, sandbox.isolation());

    // A missing model file stops the parse before the child can run; the
    // failure names the model, never the engine's own network fallback.
    fs::remove_file(
        mineru::models_dir(&fixture.root)
            .join(MODEL_ROOT)
            .join(MODELS[0].path),
    )
    .expect("remove a model file");
    fs::write(
        source.with_extension("pdf.fail-page-1"),
        b"make the stand-in fail",
    )
    .expect("control file");
    let error = Mineru
        .parse(&job, PageRange::new(1, 2).expect("range"))
        .expect_err("a missing model must stop the parse");
    let message = error.to_string();
    assert!(message.contains("not ready"), "{message}");
    assert!(message.contains("missing"), "{message}");
    assert!(
        !message.contains("fake mineru-kit") && !message.contains("asked to fail"),
        "the stand-in must never start when a model is missing: {message}"
    );
}

#[test]
fn the_docling_engine_converts_tables_and_pictures_from_the_stand_in() {
    let fixture = fixture(
        "parse-docling",
        "exam.pdf",
        &[Some("scanned"), Some("scanned")],
    );
    install_fake_docling(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let parameters = Docling.default_parameters();
    let sandbox = Sandbox::detect(&fixture.root);
    let record = engine::read_model_record(&docling::artifacts_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let chunk = Docling
        .parse(&job, PageRange::new(1, 2).expect("range"))
        .expect("the stand-in converts");
    assert_eq!(chunk.pages.len(), 2);
    let first = &chunk.pages[0];
    assert_eq!(first.page, 1);
    assert_eq!(first.width, Some(595.2));
    assert_eq!(first.height, Some(841.44));
    assert!(!first.needs_ocr);
    assert_eq!(first.blocks.len(), 3, "{:?}", first.blocks);
    assert_eq!(first.blocks[0].kind, "section_header");
    assert!(
        first.blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 1 頁題幹"),
        "{:?}",
        first.blocks[0]
    );
    assert_eq!(first.blocks[1].kind, "table");
    assert_eq!(
        first.blocks[1].text.as_deref(),
        Some("藥物\t處置\n氯化鈣\t立即停止輸注")
    );
    assert_eq!(first.blocks[2].kind, "picture");
    assert_eq!(first.blocks[2].text, None);
    assert_eq!(
        first.blocks[2].images,
        vec!["images/page-0001-00.png".to_owned()]
    );
    let image = chunk
        .images
        .iter()
        .find(|image| image.name == "page-0001-00.png")
        .expect("image");
    assert!(
        image.bytes.starts_with(b"\x89PNG"),
        "the picture bytes survive"
    );
    // Even pages carry no table or picture in the stand-in.
    assert_eq!(chunk.pages[1].blocks.len(), 1);
    assert_eq!(chunk.isolation, sandbox.isolation());

    // A missing model file stops the parse before the child can run; the
    // failure names the model, never the engine's own network fallback.
    let pinned = docling::pinned_files()
        .into_iter()
        .next()
        .expect("at least one pinned file");
    fs::remove_file(docling::artifacts_dir(&fixture.root).join(&pinned.path))
        .expect("remove a model file");
    fs::write(
        source.with_extension("pdf.fail-page-1"),
        b"make the stand-in fail",
    )
    .expect("control file");
    let error = Docling
        .parse(&job, PageRange::new(1, 2).expect("range"))
        .expect_err("a missing model must stop the parse");
    let message = error.to_string();
    assert!(message.contains("not ready"), "{message}");
    assert!(message.contains("missing"), "{message}");
    assert!(
        !message.contains("asked to fail"),
        "the stand-in must never start when a model is missing: {message}"
    );
}

#[test]
fn docling_exiting_zero_without_a_report_is_not_a_success() {
    let fixture = fixture("parse-empty-report", "exam.pdf", &[Some("scanned")]);
    install_fake_docling(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let parameters = Docling.default_parameters();
    let sandbox = Sandbox::detect(&fixture.root);
    let record = engine::read_model_record(&docling::artifacts_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    fs::write(
        source.with_extension("pdf.no-report"),
        b"exit 0 without converting",
    )
    .expect("control file");
    let error = Docling
        .parse(&job, PageRange::new(1, 1).expect("range"))
        .expect_err("a successful exit without a report is a failure");
    let message = error.to_string();
    assert!(
        message.contains("produced no report"),
        "the failure must name the missing report: {message}"
    );
    assert!(
        message.contains("exited successfully"),
        "the exit code is reported honestly: {message}"
    );
}

#[test]
fn the_marker_engine_converts_figures_and_honours_ocr_mode() {
    let fixture = fixture(
        "parse-marker",
        "exam.pdf",
        &[Some("scanned"), Some("scanned")],
    );
    install_fake_marker(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let sandbox = Sandbox::detect(&fixture.root);
    let record = engine::read_model_record(&marker::models_dir(&fixture.root))
        .expect("record read")
        .expect("record");

    let parameters = Marker.default_parameters();
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let chunk = Marker
        .parse(&job, PageRange::new(1, 2).expect("range"))
        .expect("the stand-in parses");
    assert_eq!(chunk.pages.len(), 2);
    let first = &chunk.pages[0];
    assert_eq!(first.page, 1);
    assert_eq!(first.width, Some(595.2));
    assert_eq!(first.height, Some(841.44));
    assert!(!first.needs_ocr);
    assert_eq!(first.blocks.len(), 3, "{:?}", first.blocks);
    assert_eq!(first.blocks[0].kind, "section_header");
    assert!(
        first.blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 1 頁題幹"),
        "{:?}",
        first.blocks[0]
    );
    assert_eq!(first.blocks[1].kind, "text");
    assert_eq!(
        first.blocks[1].text.as_deref(),
        Some("靜脈注射藥物外滲時，最優先的處置為何？")
    );
    assert_eq!(first.blocks[2].kind, "figure");
    assert_eq!(first.blocks[2].text.as_deref(), Some("圖 1"));
    assert_eq!(
        first.blocks[2].images,
        vec!["images/page-0001-00.png".to_owned()]
    );
    assert_eq!(chunk.images.len(), 1);
    assert_eq!(chunk.images[0].bytes, b"\x89PNG\r\n\x1a\n");
    assert_eq!(chunk.isolation, sandbox.isolation());

    // Without OCR the stand-in reports pages with no text at all, and the
    // document records that instead of pretending the pages are empty.
    let text_parameters = BTreeMap::from([("ocr_mode".to_owned(), "txt".to_owned())]);
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &text_parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let chunk = Marker
        .parse(&job, PageRange::new(1, 2).expect("range"))
        .expect("the stand-in parses");
    assert!(chunk.pages.iter().all(|page| page.needs_ocr));
    assert!(chunk.pages.iter().all(|page| page.blocks.is_empty()));
}

#[test]
fn a_single_page_chunk_past_the_first_page_parses_with_marker() {
    // `--chunk-pages 1` splits a two-page source into 1-1 and 2-2. Marker counts
    // pages from zero, so it answers the second chunk with `/page/1/`, and the
    // engine must map that back to page 2 instead of expecting page 1 again.
    let fixture = fixture(
        "parse-marker-chunks",
        "exam.pdf",
        &[Some("scanned"), Some("scanned")],
    );
    install_fake_marker(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let sandbox = Sandbox::detect(&fixture.root);
    let parameters = Marker.default_parameters();
    let record = engine::read_model_record(&marker::models_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let first = Marker
        .parse(&job, PageRange::new(1, 1).expect("range"))
        .expect("the first chunk parses");
    assert_eq!(first.pages.len(), 1);
    assert_eq!(first.pages[0].page, 1);
    assert!(
        first.pages[0].blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 1 頁題幹"),
        "{:?}",
        first.pages[0].blocks
    );
    let second = Marker
        .parse(&job, PageRange::new(2, 2).expect("range"))
        .expect("the second chunk parses");
    assert_eq!(second.pages.len(), 1);
    assert_eq!(second.pages[0].page, 2);
    assert!(
        second.pages[0].blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 2 頁題幹"),
        "{:?}",
        second.pages[0].blocks
    );
    // The stand-in draws figures on odd pages only, so the second chunk carries
    // no image and cannot inherit the first chunk's picture names.
    assert!(second.images.is_empty(), "{:?}", second.images);
}

#[test]
fn a_single_page_chunk_past_the_first_page_parses_with_docling() {
    let fixture = fixture(
        "parse-docling-chunks",
        "exam.pdf",
        &[Some("scanned"), Some("scanned")],
    );
    install_fake_docling(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let sandbox = Sandbox::detect(&fixture.root);
    let parameters = Docling.default_parameters();
    let record = engine::read_model_record(&docling::artifacts_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let second = Docling
        .parse(&job, PageRange::new(2, 2).expect("range"))
        .expect("the second chunk parses");
    assert_eq!(second.pages.len(), 1);
    assert_eq!(second.pages[0].page, 2);
    assert_eq!(second.pages[0].width, Some(595.2));
    assert!(
        second.pages[0].blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 2 頁題幹"),
        "{:?}",
        second.pages[0].blocks
    );
    assert!(second.images.is_empty(), "{:?}", second.images);
}

#[test]
fn the_cli_verifies_an_engines_files_before_it_parses() {
    let fixture = fixture("parse-verify", "exam.pdf", &[Some("scanned")]);
    install_fake_docling(&fixture.root);
    let output = parse(
        &fixture,
        &[
            "sources/exam.pdf",
            "--engine",
            "docling",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report = stdout_json(&output);
    let message = report["errors"][0]["message"].as_str().expect("message");
    assert!(message.contains("not ready"), "{message}");
    assert!(
        message.contains("SHA-256"),
        "the pre-check re-hashes every model file: {message}"
    );
    assert!(!fixture.workspace.join("parsed/exam").exists());
}

#[test]
fn the_document_directory_may_not_be_a_link() {
    let fixture = fixture("parse-link", "linked.pdf", &[Some("page")]);
    let outside = fixture._directory.path().join("outside-parsed");
    fs::create_dir_all(&outside).expect("outside");
    let parsed = fixture.workspace.join("parsed");
    fs::remove_dir_all(&parsed).expect("remove parsed");
    support::link_dir(&outside, &parsed);
    let output = parse(
        &fixture,
        &[
            "sources/linked.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report = stdout_json(&output);
    assert!(
        report["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("symbolic link"),
        "{report}"
    );
    assert!(
        fs::read_dir(&outside).expect("outside").next().is_none(),
        "nothing may be written through the link"
    );
    support::unlink_dir(&parsed);
}

#[test]
fn force_replaces_a_damaged_document() {
    let fixture = fixture("parse-force", "damaged.pdf", &[Some("rebuilt page")]);
    let arguments = [
        "sources/damaged.pdf",
        "--engine",
        "text-layer",
        "--allow-redirected",
        "--json",
    ];
    assert_eq!(parse(&fixture, &arguments).status.code(), Some(0));
    fs::write(
        fixture.workspace.join("parsed/damaged/document.json"),
        b"{ not a document",
    )
    .expect("damage the document");
    let refused = parse(&fixture, &arguments);
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    let forced = parse(
        &fixture,
        &[
            "sources/damaged.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--force",
            "--json",
        ],
    );
    assert_eq!(forced.status.code(), Some(0), "{forced:?}");
    assert_eq!(
        document(&fixture, "damaged")["pages"][0]["blocks"][0]["text"],
        "rebuilt page"
    );
}

#[test]
fn the_parse_report_is_a_single_json_object_and_human_output_stays_on_stderr() {
    let fixture = fixture("parse-json", "one.pdf", &[Some("json page")]);
    let output = parse(
        &fixture,
        &[
            "sources/one.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is UTF-8");
    assert_eq!(text.lines().count(), 1, "one JSON object: {text}");
    let stdout = stdout_json(&output);
    assert_eq!(stdout["command"], "parse");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8");
    assert!(!stderr.contains("{\"command\""), "{stderr}");
    assert_eq!(
        document(&fixture, "one")["engine"]["isolation"],
        stdout["isolation"]
    );

    // Without --json the report is human text on stderr and stdout stays empty.
    let human = parse(
        &fixture,
        &[
            "sources/one.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
        ],
    );
    assert_eq!(human.status.code(), Some(0), "{human:?}");
    assert!(human.stdout.is_empty(), "{human:?}");
    let stderr = String::from_utf8(human.stderr).expect("UTF-8");
    assert!(stderr.contains("reinforce-kit parse:"), "{stderr}");
}

#[test]
fn image_paths_and_boxes_from_an_engine_are_validated_before_writing() {
    // The document type refuses unsafe image paths and out-of-range boxes, so a
    // hostile or broken engine cannot write outside parsed/<source>/.
    use reinforce_kit::document::{normalize_bbox, validate_image_path};
    assert!(validate_image_path("images/ok.png").is_ok());
    assert!(validate_image_path("../escape.png").is_err());
    assert!(validate_image_path("images/../../escape.png").is_err());
    assert!(
        normalize_bbox([0.1, 0.1, 0.9, 0.9], None, "test")
            .0
            .is_some()
    );
    assert!(
        normalize_bbox([10.0, 10.0, 90.0, 90.0], None, "test")
            .0
            .is_none()
    );
    assert!(
        normalize_bbox([10.0, 10.0, 90.0, 90.0], Some((100.0, 100.0)), "test")
            .0
            .is_some()
    );
    // A generated image name ignores the engine's own name entirely.
    assert_eq!(
        reinforce_kit::document::image_file_name(3, 1, "PNG").expect("name"),
        "page-0003-01.png"
    );
}

#[test]
fn a_document_directory_belongs_to_exactly_one_source() {
    let fixture = fixture("parse-collision", "first.pdf", &[Some("first")]);
    // A second source whose stem normalises to the same parsed/ key.
    fs::write(
        fixture.workspace.join("sources").join("first .pdf"),
        minimal_pdf(&[Some("second")]),
    )
    .expect("second source");
    let first = parse(
        &fixture,
        &[
            "sources/first.pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let second = parse(
        &fixture,
        &[
            "sources/first .pdf",
            "--engine",
            "text-layer",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(second.status.code(), Some(2), "{second:?}");
    let report = stdout_json(&second);
    assert!(
        report["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("already holds the document"),
        "{report}"
    );
    // The first source is untouched.
    assert_eq!(
        document(&fixture, "first")["source"]["path"],
        "sources/first.pdf"
    );
}

#[test]
fn the_glm_ocr_engine_parses_a_page_without_a_layout_model() {
    let fixture = fixture("parse-glm-ocr", "exam.pdf", &[Some("scanned")]);
    install_fake_glm_ocr(&fixture.root);
    let parameters = GlmOcr.default_parameters();
    assert_eq!(parameters["dpi"], "200");
    assert_eq!(parameters["max_tokens"], "2048");
    let source = fixture.workspace.join("sources").join("exam.pdf");
    let sandbox = Sandbox::detect(&fixture.root);
    let record = engine::read_model_record(&glm_ocr::models_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let chunk = GlmOcr
        .parse(&job, PageRange::new(1, 1).expect("range"))
        .expect("the stand-in parses");
    assert_eq!(chunk.isolation, sandbox.isolation());
    assert!(chunk.images.is_empty());
    assert_eq!(chunk.pages.len(), 1);
    let page = &chunk.pages[0];
    assert_eq!(page.page, 1);
    assert_eq!(page.width, Some(595.2));
    assert_eq!(page.height, Some(841.44));
    assert!(!page.needs_ocr);
    assert_eq!(page.blocks.len(), 2, "{:?}", page.blocks);
    assert_eq!(page.blocks[0].kind, "text");
    assert!(
        page.blocks[0]
            .text
            .as_deref()
            .expect("text")
            .contains("第 1 頁題幹"),
        "{:?}",
        page.blocks[0]
    );
    assert_eq!(page.blocks[1].kind, "table");
    assert!(page.blocks.iter().all(|block| block.bbox.is_none()));
    assert!(page.blocks.iter().all(|block| block.confidence.is_none()));
    assert!(chunk.warnings.is_empty(), "{:?}", chunk.warnings);

    // A page the model read nothing from is reported as such instead of turning
    // into an empty success with no explanation.
    fs::write(source.with_extension("pdf.empty-page-1"), b"").expect("control file");
    let chunk = GlmOcr
        .parse(&job, PageRange::new(1, 1).expect("range"))
        .expect("the stand-in parses");
    assert!(chunk.pages[0].blocks.is_empty());
    assert!(!chunk.pages[0].needs_ocr, "OCR already ran on this page");
    assert_eq!(chunk.warnings.len(), 1, "{:?}", chunk.warnings);
    assert!(
        chunk.warnings[0].reason.contains("returned no text"),
        "{:?}",
        chunk.warnings
    );
}

#[test]
fn a_report_for_the_other_engine_is_not_accepted() {
    // The stand-in can write a report for the wrong family: the engine must
    // refuse it instead of caching another engine's text under its own name.
    let fixture = fixture("parse-vlm-family", "exam.pdf", &[Some("scanned")]);
    install_fake_paddleocr_vl(&fixture.root);
    let source = fixture.workspace.join("sources").join("exam.pdf");
    fs::write(source.with_extension("pdf.wrong-family"), b"").expect("control file");
    let sandbox = Sandbox::detect(&fixture.root);
    let record = engine::read_model_record(&paddleocr_vl::models_dir(&fixture.root))
        .expect("record read")
        .expect("record");
    let parameters = PaddleOcrVl.default_parameters();
    let job = ParseJob {
        root: &fixture.root,
        source: &source,
        parameters: &parameters,
        sandbox: &sandbox,
        inputs_sha256: &record.inputs_sha256,
    };
    let error = PaddleOcrVl
        .parse(&job, PageRange::new(1, 1).expect("range"))
        .expect_err("a report for glm-ocr cannot be used by paddleocr-vl");
    assert!(error.to_string().contains("family"), "{error}");
}

#[test]
fn a_cloud_option_in_a_parameter_is_a_usage_error_and_nothing_runs() {
    // None of the vision-language engines has an OCR mode, and the other
    // engines' `--ocr-mode` handling must not silently reach them.
    let fixture = fixture("parse-vlm-parameters", "exam.pdf", &[Some("scanned")]);
    install_fake_glm_ocr(&fixture.root);
    let output = parse(
        &fixture,
        &[
            "sources/exam.pdf",
            "--engine",
            "glm-ocr",
            "--ocr-mode",
            "ocr",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report = stdout_json(&output);
    let message = report["errors"][0]["message"].as_str().expect("message");
    assert!(message.contains("--ocr-mode"), "{message}");
    assert!(!fixture.workspace.join("parsed/exam").exists());
}

/// The driver's own guard, run with the system Python: it stops before it
/// imports a model framework, so no environment is needed to prove it.
#[test]
#[cfg(unix)]
fn the_driver_refuses_a_cloud_variable_before_it_loads_a_model() {
    let driver = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("engine")
        .join("vlm_driver.py");
    let arguments = [
        driver.to_str().expect("driver path"),
        "--family",
        "glm-ocr",
        "--models",
        "/nonexistent/models",
        "--source",
        "/nonexistent/source.pdf",
        "--output",
        "/nonexistent/report.json",
        "--pages",
        "1",
        "--dpi",
        "200",
        "--max-tokens",
        "2048",
        "--prompt",
        "Text Recognition:",
    ];
    let Ok(output) = std::process::Command::new("python3")
        .args(arguments)
        .env("ZAI_API_KEY", "not-a-real-key")
        .output()
    else {
        // No interpreter on this machine: the unit tests still check the list
        // and the child spec.
        return;
    };
    assert!(!output.status.success(), "the guard must stop the run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ZAI_API_KEY"), "{stderr}");
    assert!(
        stderr.contains("would point the model at a hosted service"),
        "{stderr}"
    );
}
