//! Parsing: the intermediate document, the chunked cache and the two engines.
//!
//! The text-layer engine runs the real Rust PDF reader. The MinerU engine is
//! exercised against `examples/fake-mineru.rs`, a real executable that speaks
//! `mineru-kit parse --format zip` and writes the same middle JSON archive; no
//! test downloads models or wheels.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use reinforce_kit::document::FORMAT;
use reinforce_kit::engine::mineru::{self, MODEL_REVISION, MODEL_ROOT, MODELS, Mineru};
use reinforce_kit::engine::{self, Engine, MODEL_RECORD_FORMAT, ModelRecord, PageRange, ParseJob};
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
    assert_eq!(engines.len(), 2, "{report}");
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

/// A MinerU installation whose environment and models are made of the pinned
/// file list but do not contain the real bytes: every file is sparse and only
/// its size is right. The engine's fast probe accepts that, which is exactly
/// what lets CI run the real engine against the stand-in executable. Full
/// hashing (`engine verify` and the parse pre-check) is covered by unit tests
/// over the same code with small files.
fn install_fake_mineru(root: &Root) {
    let environment = root.path.join("engines").join("mineru");
    fs::create_dir_all(environment.join("bin")).expect("bin");
    #[cfg(windows)]
    fs::create_dir_all(environment.join("Scripts")).expect("Scripts");
    let lock_sha256 = engine::hex(&Sha256::digest(mineru::LOCK.as_bytes()));
    let installed = vec![
        reinforce_kit::python::InstalledPackage {
            name: "docvortex".to_owned(),
            version: "0.5.9".to_owned(),
        },
        reinforce_kit::python::InstalledPackage {
            name: "mineru".to_owned(),
            version: "4.0.10".to_owned(),
        },
    ];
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
        name: "mineru".to_owned(),
        python: PYTHON.to_owned(),
        uv_version: "0.13.10".to_owned(),
        lock_sha256: lock_sha256.clone(),
        packages: 145,
        installed,
        created_at: "2026-11-30T00:00:00Z".to_owned(),
    };
    fs::write(
        environment.join("environment.toml"),
        toml::to_string(&manifest).expect("manifest"),
    )
    .expect("manifest");
    fs::write(environment.join("requirements.lock"), mineru::LOCK).expect("lock");
    fs::write(
        environment.join(reinforce_kit::python::interpreter_path()),
        b"",
    )
    .expect("interpreter");
    fs::copy(example_binary("fake-mineru"), mineru::kit_program(root))
        .expect("copy the stand-in executable");

    let directory = mineru::models_dir(root);
    fs::create_dir_all(directory.join(".locks")).expect("locks");
    for model in MODELS {
        let path = directory.join(MODEL_ROOT).join(model.path);
        fs::create_dir_all(path.parent().expect("parent")).expect("parent");
        let file = fs::File::create(&path).expect("model file");
        file.set_len(model.size).expect("sparse model file");
    }
    let files = mineru::pinned_files();
    for file in &files {
        if file.path.ends_with(mineru::MODEL_COMPLETE_MARKER) {
            let path = directory.join(&file.path);
            fs::create_dir_all(path.parent().expect("parent")).expect("parent");
            fs::write(path, b"").expect("marker");
        }
    }
    let record = ModelRecord {
        format: MODEL_RECORD_FORMAT,
        engine: "mineru".to_owned(),
        version: "4.0.10".to_owned(),
        revision: MODEL_REVISION.to_owned(),
        source: mineru::MODEL_SOURCE.to_owned(),
        license: "Apache-2.0".to_owned(),
        lock_sha256: lock_sha256.clone(),
        inputs_sha256: engine::model_inputs_sha256(&files, &lock_sha256),
        installed_at: "2026-11-30T00:00:00Z".to_owned(),
        files,
    };
    engine::write_model_record(&directory, &record).expect("model record");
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
