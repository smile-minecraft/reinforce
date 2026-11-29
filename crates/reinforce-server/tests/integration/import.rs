//! End-to-end coverage for `reinforce import` asset discovery.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use reinforce_core::content::ContentBlock;
use reinforce_core::{ContentHash, Database, content_store};
use serde_json::{Value, json};

static TEST_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

const WARNING: &str = "have no file in assets/ or the blob store";

/// Scratch space under Cargo's target directory instead of the shared system
/// temporary directory.
struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("import-assets");
        std::fs::create_dir_all(&root).expect("create scratch root");
        let path = root.join(format!(
            "{}-{}",
            std::process::id(),
            TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }

    fn join(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ImportRun {
    success: bool,
    report: Value,
    stderr: String,
}

fn write_bundle(directory: &Path, operations: &[Value]) -> PathBuf {
    std::fs::create_dir_all(directory).expect("create bundle directory");
    let mut lines = String::new();
    for operation in operations {
        lines.push_str(&serde_json::to_string(operation).expect("serialize operation"));
        lines.push('\n');
    }
    std::fs::write(directory.join("bundle.jsonl"), lines).expect("write bundle");
    directory.to_path_buf()
}

fn image_resource(id: &str, sha256: &str, byte_size: usize) -> Value {
    json!({
        "op": "resource",
        "data": {
            "id": id,
            "kind": "image",
            "title": format!("{id}.svg"),
            "sha256": sha256,
            "byte_size": byte_size,
            "page_count": null,
            "width": 8,
            "height": 5,
            "license": "CC0-1.0",
            "attribution_url": null,
            "attribution_notice": null,
            "sensitivity": "normal",
            "export_policy": "allow",
            "created_at": "2026-01-01T00:00:00.000000Z",
        },
    })
}

fn document_resource(id: &str, sha256: &str, byte_size: usize) -> Value {
    json!({
        "op": "resource",
        "data": {
            "id": id,
            "kind": "pdf",
            "title": format!("{id}.pdf"),
            "sha256": sha256,
            "byte_size": byte_size,
            "page_count": 3,
            "width": null,
            "height": null,
            "license": null,
            "attribution_url": null,
            "attribution_notice": null,
            "sensitivity": "normal",
            "export_policy": "allow",
            "created_at": "2026-01-01T00:00:00.000000Z",
        },
    })
}

fn import(bundle: &Path, db: &Path, blobs: &Path) -> ImportRun {
    let output = Command::new(env!("CARGO_BIN_EXE_reinforce"))
        .args(["import", bundle.to_str().expect("bundle path")])
        .args(["--mode", "owner"])
        .args(["--db", db.to_str().expect("db path")])
        .args(["--blobs", blobs.to_str().expect("blobs path")])
        .output()
        .expect("run reinforce import");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report = serde_json::from_str(stdout.trim()).unwrap_or_else(|error| {
        panic!(
            "import did not print a JSON report: {error}\nstdout: {stdout}\nstderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    ImportRun {
        success: output.status.success(),
        report,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn blob_file(blobs: &Path, sha256: &str) -> PathBuf {
    blobs.join(&sha256[..2]).join(sha256)
}

fn hash_of(bytes: &[u8]) -> String {
    ContentHash::from_bytes(bytes).as_str().to_owned()
}

#[test]
fn cli_import_reads_assets_from_sharded_directories() {
    let dir = TestDir::new();
    let payload = b"<svg><title>sharded</title></svg>";
    let sha256 = hash_of(payload);
    let bundle = dir.join("bundle");
    std::fs::create_dir_all(bundle.join("assets").join(&sha256[..2])).expect("create shard");
    std::fs::write(
        bundle.join("assets").join(&sha256[..2]).join(&sha256),
        payload,
    )
    .expect("write sharded asset");
    write_bundle(
        &bundle,
        &[image_resource(
            "01a2b4c6-d8ea-7f00-8000-000000000001",
            &sha256,
            payload.len(),
        )],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["blobs_written"], 1, "{}", run.report);
    assert_eq!(run.report["assets_missing"], 0, "{}", run.report);
    assert_eq!(
        std::fs::read(blob_file(&blobs, &sha256)).expect("published blob"),
        payload
    );
    assert!(!run.stderr.contains(WARNING), "{}", run.stderr);
}

#[test]
fn cli_import_reads_flat_assets_and_publishes_duplicate_hashes_once() {
    let dir = TestDir::new();
    let payload = b"<svg><title>flat</title></svg>";
    let sha256 = hash_of(payload);
    let bundle = dir.join("bundle");
    std::fs::create_dir_all(bundle.join("assets")).expect("create assets");
    std::fs::write(bundle.join("assets").join("diagram.svg"), payload).expect("write flat asset");
    std::fs::write(bundle.join("assets").join("copy.svg"), payload).expect("write duplicate asset");
    write_bundle(
        &bundle,
        &[image_resource(
            "01a2b4c6-d8ea-7f00-8000-000000000002",
            &sha256,
            payload.len(),
        )],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["blobs_written"], 1, "{}", run.report);
    assert_eq!(run.report["assets_missing"], 0, "{}", run.report);
    assert_eq!(
        std::fs::read(blob_file(&blobs, &sha256)).expect("published blob"),
        payload
    );
}

#[test]
fn cli_import_without_assets_keeps_metadata_only_import() {
    let dir = TestDir::new();
    let sha256 = "ab".repeat(32);
    let bundle = dir.join("bundle");
    write_bundle(
        &bundle,
        &[document_resource(
            "01a2b4c6-d8ea-7f00-8000-000000000003",
            &sha256,
            987,
        )],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["blobs_written"], 0, "{}", run.report);
    assert_eq!(run.report["assets_missing"], 0, "{}", run.report);
    assert_eq!(run.report["applied"], 1, "{}", run.report);
    assert!(!run.stderr.contains(WARNING), "{}", run.stderr);
    assert!(!blob_file(&blobs, &sha256).exists());
}

#[cfg(unix)]
#[test]
fn cli_import_ignores_symlinked_asset_files() {
    let dir = TestDir::new();
    let payload = b"<svg><title>linked file</title></svg>";
    let sha256 = hash_of(payload);
    let bundle = dir.join("bundle");
    std::fs::create_dir_all(bundle.join("assets")).expect("create assets");
    std::fs::write(dir.join("outside.svg"), payload).expect("write real asset");
    std::os::unix::fs::symlink(
        dir.join("outside.svg"),
        bundle.join("assets").join("diagram.svg"),
    )
    .expect("create symlink");
    write_bundle(
        &bundle,
        &[image_resource(
            "01a2b4c6-d8ea-7f00-8000-000000000004",
            &sha256,
            payload.len(),
        )],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["blobs_written"], 0, "{}", run.report);
    assert_eq!(run.report["assets_missing"], 1, "{}", run.report);
    assert!(run.stderr.contains(WARNING), "{}", run.stderr);
    assert!(!blob_file(&blobs, &sha256).exists());
}

#[cfg(unix)]
#[test]
fn cli_import_ignores_symlinked_asset_directories() {
    let dir = TestDir::new();
    let payload = b"<svg><title>linked directory</title></svg>";
    let sha256 = hash_of(payload);
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).expect("create outside directory");
    std::fs::write(outside.join(&sha256), payload).expect("write real asset");
    let bundle = dir.join("bundle");
    std::fs::create_dir_all(bundle.join("assets")).expect("create assets");
    std::os::unix::fs::symlink(&outside, bundle.join("assets").join("linked"))
        .expect("create directory symlink");
    write_bundle(
        &bundle,
        &[image_resource(
            "01a2b4c6-d8ea-7f00-8000-000000000005",
            &sha256,
            payload.len(),
        )],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["blobs_written"], 0, "{}", run.report);
    assert_eq!(run.report["assets_missing"], 1, "{}", run.report);
    assert!(run.stderr.contains(WARNING), "{}", run.stderr);
    assert!(!blob_file(&blobs, &sha256).exists());
}

#[test]
fn cli_import_reports_missing_image_assets() {
    let dir = TestDir::new();
    let missing = "cd".repeat(32);
    let bundle = dir.join("bundle");
    std::fs::create_dir_all(bundle.join("assets")).expect("create assets");
    std::fs::write(bundle.join("assets").join("unreferenced.svg"), b"unused").expect("write extra");
    write_bundle(
        &bundle,
        &[
            image_resource("01a2b4c6-d8ea-7f00-8000-000000000006", &missing, 42),
            document_resource("01a2b4c6-d8ea-7f00-8000-000000000008", &"ef".repeat(32), 7),
        ],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["assets_missing"], 1, "{}", run.report);
    assert_eq!(run.report["blobs_written"], 0, "{}", run.report);
    assert!(
        run.stderr
            .contains("warning: 1 image resource(s) have no file in assets/ or the blob store"),
        "{}",
        run.stderr
    );
    assert!(!blob_file(&blobs, &missing).exists());
}

#[test]
fn cli_import_accepts_question_text_starting_with_latex() {
    let dir = TestDir::new();
    let question_id = "01a2b4c6-d8ea-7f00-8000-000000000011";
    let bundle = dir.join("bundle");
    write_bundle(
        &bundle,
        &[json!({
            "op": "question_card",
            "data": {
                "id": question_id,
                "exam_set_id": null,
                "question_group_id": null,
                "question_no": null,
                "subject": "mathematics",
                "topics": ["$x^2$"],
                "stem_blocks": [{"type": "markdown", "text": "$x^2$ is positive"}],
                "explanation_blocks": [{"type": "math", "latex": "$$E=mc^2$$", "display": true}],
                "anchor_ids": [],
                "question_type": "single_choice",
                "grading_mode": "exact",
                "options": [
                    {"key": "A", "content": "$100", "explanation": "$$E=mc^2$$", "linked_card_ids": []},
                    {"key": "B", "content": "$x^2$", "explanation": null, "linked_card_ids": []}
                ],
                "answer": ["A"],
                "accepted_answers": [],
                "answer_source_kind": "official",
                "answer_basis": null,
                "duplicate_question_id": null,
                "status": "draft",
                "verification": "unchecked",
                "unsure_count": 0,
                "metadata": {},
                "created_at": "2026-01-01T00:00:00.000000Z",
                "updated_at": "2026-01-01T00:00:00.000000Z"
            }
        })],
    );

    let db = dir.join("reinforce.db");
    let blobs = dir.join("blobs");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["applied"], 1, "{}", run.report);

    let database = Database::open(&db).expect("open imported store");
    let stored = content_store::get_question_card(
        database.connection(),
        &question_id.parse().expect("question id"),
    )
    .expect("read question")
    .expect("question is stored");
    assert_eq!(
        stored.stem_blocks,
        vec![ContentBlock::Markdown {
            text: "$x^2$ is positive".to_owned(),
        }]
    );
    assert_eq!(stored.options[0].content, "$100");
    assert_eq!(stored.options[1].content, "$x^2$");
}

#[test]
fn cli_import_treats_images_already_in_blob_store_as_present() {
    let dir = TestDir::new();
    let payload = b"<svg><title>already stored</title></svg>";
    let sha256 = hash_of(payload);
    let blobs = dir.join("blobs");
    std::fs::create_dir_all(blobs.join(&sha256[..2])).expect("create blob shard");
    std::fs::write(blob_file(&blobs, &sha256), payload).expect("write stored blob");
    let bundle = dir.join("bundle");
    write_bundle(
        &bundle,
        &[image_resource(
            "01a2b4c6-d8ea-7f00-8000-000000000009",
            &sha256,
            payload.len(),
        )],
    );

    let db = dir.join("reinforce.db");
    let run = import(&bundle, &db, &blobs);

    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.report["blobs_written"], 0, "{}", run.report);
    assert_eq!(run.report["assets_missing"], 0, "{}", run.report);
    assert!(!run.stderr.contains(WARNING), "{}", run.stderr);
    assert_eq!(
        std::fs::read(blob_file(&blobs, &sha256)).expect("stored blob"),
        payload
    );
}
