//! Shared helpers for the integration tests.
//!
//! The fixture is written from scratch here: small generated PNGs, a fake PDF
//! header and original prose. Nothing comes from a textbook.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

pub fn temp_root() -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&directory).expect("create target tmp dir");
    directory
}

pub fn tempdir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(temp_root())
        .expect("create temporary directory inside target")
}

pub fn kit() -> Command {
    Command::new(env!("CARGO_BIN_EXE_reinforce-kit"))
}

pub fn run(current: &Path, args: &[&str]) -> Output {
    kit()
        .current_dir(current)
        .args(args)
        .output()
        .expect("run reinforce-kit")
}

/// Runs the CLI with its settings file redirected so no test can touch the real
/// per-user configuration.
pub fn run_kit(config: &Path, current: &Path, args: &[&str]) -> Output {
    kit()
        .env("REINFORCE_KIT_CONFIG", config)
        .current_dir(current)
        .args(args)
        .output()
        .expect("run reinforce-kit")
}

/// `root init` that must succeed, returning its JSON report.
pub fn init_root(config: &Path, current: &Path, root: &Path) -> Value {
    let output = run_kit(
        config,
        current,
        &["root", "init", root.to_str().expect("root path"), "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "root init: {output:?}");
    stdout_json(&output)
}

/// A section entry from `root status` or `root show`.
pub fn section<'a>(json: &'a Value, name: &str) -> &'a Value {
    json["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .find(|section| section["name"] == name)
        .unwrap_or_else(|| panic!("section {name} missing from {json}"))
}

/// Writes a file of exactly `len` bytes, creating parent directories.
pub fn write_sized(path: &Path, len: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent directory");
    }
    fs::write(path, vec![b'x'; len]).expect("write sized file");
}

/// Every entry below `directory`, with its kind and size, in a stable order.
/// Links are listed but never followed.
pub fn tree_snapshot(directory: &Path) -> Vec<String> {
    fn walk(base: &Path, directory: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<fs::DirEntry> = fs::read_dir(directory)
            .expect("read directory")
            .map(|entry| entry.expect("directory entry"))
            .collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .expect("entry is inside the base")
                .to_string_lossy()
                .replace('\\', "/");
            let metadata = fs::symlink_metadata(&path).expect("symlink metadata");
            let kind = if metadata.file_type().is_symlink() {
                "link"
            } else if metadata.is_dir() {
                "dir"
            } else {
                "file"
            };
            out.push(format!("{kind} {relative} {}", metadata.len()));
            if kind == "dir" {
                walk(base, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(directory, directory, &mut out);
    out
}

/// Removes a directory link itself: a symbolic link on Unix, a junction on
/// Windows.
pub fn unlink_dir(path: &Path) {
    #[cfg(unix)]
    {
        fs::remove_file(path).expect("remove directory symlink");
    }
    #[cfg(windows)]
    {
        fs::remove_dir(path).expect("remove junction");
    }
}

/// Creates a directory link: a symbolic link on Unix, a junction on Windows
/// (junctions need no privilege).
pub fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).expect("create directory symlink");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // cmd parses everything after /c itself, so it must not receive Rust's
        // CommandLineToArgv quoting; `raw_arg` passes the tail verbatim. mklink
        // also reads a forward slash inside a path as a switch, so hand it
        // native separators.
        fn native(path: &Path) -> String {
            path.to_string_lossy().replace('/', "\\")
        }
        let command_line = format!("mklink /J \"{}\" \"{}\"", native(link), native(target));
        let output = std::process::Command::new("cmd")
            .arg("/c")
            .raw_arg(command_line)
            .output()
            .expect("run mklink");
        assert!(
            output.status.success(),
            "mklink /J failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

pub fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is UTF-8");
    assert_eq!(
        text.lines().count(),
        1,
        "--json must print exactly one line, got {text:?}"
    );
    serde_json::from_str(&text).expect("stdout is one JSON object")
}

pub fn init_workspace(root: &Path, subject: &str) {
    let parent = root.parent().unwrap_or_else(|| Path::new("."));
    let output = run(
        parent,
        &[
            "init",
            root.to_str().expect("path"),
            "--subject",
            subject,
            "--json",
        ],
    );
    assert!(output.status.success(), "init failed: {output:?}");
}

fn write_png(path: &Path, width: u32, height: u32) {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([180, 80, 60, 255]));
    image.save(path).expect("write PNG");
}

/// Writes the complete fixture: every entity kind and every content block kind.
pub fn write_fixture(root: &Path) {
    let assets = root.join("assets");
    fs::create_dir_all(&assets).expect("assets dir");
    write_png(&assets.join("fig.png"), 4, 2);
    write_png(&assets.join("overlay.png"), 8, 4);
    fs::write(assets.join("paper.pdf"), b"%PDF-1.4\nfixture text layer\n").expect("write PDF");

    let content = root.join("content");
    for (directory, files) in fixture_files() {
        let target = content.join(directory);
        fs::create_dir_all(&target).expect("content dir");
        for (name, body) in files {
            fs::write(target.join(name), body).expect("write entity");
        }
    }
}

fn fixture_files() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        (
            "resources",
            vec![
                (
                    "fig.toml",
                    r#"kind = "image"
title = "Cell membrane figure"
file = "assets/fig.png"
license = "CC0-1.0"
attribution_notice = "Drawn for the reinforce-kit test fixture."
"#,
                ),
                (
                    "overlay.toml",
                    r#"kind = "image"
file = "assets/overlay.png"
sensitivity = "restricted"
export_policy = "redact"
"#,
                ),
                (
                    "paper.toml",
                    r#"kind = "pdf"
file = "assets/paper.pdf"
"#,
                ),
            ],
        ),
        (
            "anchors",
            vec![
                (
                    "fig-rect.toml",
                    r#"resource_id = "$resource/fig"
anchor_kind = "rect"
rect = { x = 0.0, y = 0.0, w = 1.0, h = 1.0 }
"#,
                ),
                (
                    "paper-page.toml",
                    r#"resource_id = "$resource/paper"
anchor_kind = "pdf_page"
pdf_page = 1
"#,
                ),
            ],
        ),
        (
            "cards",
            vec![
                (
                    "basics.toml",
                    r#"title = "Membrane basics"
topics = ["membrane", "transport"]
anchor_ids = ["$anchor/fig-rect"]
status = "published"

[[blocks]]
type = "markdown"
text = """
The membrane is a lipid bilayer.〔待核對〕
"""

[[blocks]]
type = "math"
latex = 'J = -D \frac{dC}{dx}'
display = true
"#,
                ),
                (
                    "figure.toml",
                    r#"title = "Figure walkthrough"
topics = ["diagram"]
status = "published"

[[blocks]]
type = "image"
resource_id = "$resource/fig"
alt = "Cell membrane cross-section"
caption = "Figure 1"

[[blocks]]
type = "diagram"
source = "graph TD; A-->B"
syntax = "mermaid"
node_bindings = []

[[blocks]]
type = "markdown"
text = "Read the figure left to right."
"#,
                ),
                (
                    "occlusion.toml",
                    r#"title = "Label the membrane"
status = "published"

[[blocks]]
type = "image_occlusion"
resource_id = "$resource/fig"
masks = [{ group_id = "head", rect = { x = 0.1, y = 0.1, w = 0.2, h = 0.2 } }]

[[blocks]]
type = "interactive_pins"
resource_id = "$resource/fig"
overlay_resource_id = "$resource/overlay"
pins = [{ no = 1, x = 0.2, y = 0.3, label_x = 0.4, label_y = 0.5, term_primary = "Phospholipid", linked_card_id = "$card/basics" }]
"#,
                ),
                (
                    "extra.toml",
                    r#"title = "Extra card"
topics = ["misc"]

[[blocks]]
type = "markdown"
text = "Not referenced by any other entity."
"#,
                ),
            ],
        ),
        (
            "notes",
            vec![(
                "overview.toml",
                r#"title = "Membrane overview"
status = "published"

[[outline]]
type = "section"
heading = "Membrane"
intro_markdown = "Start here."

[[outline.children]]
type = "card_ref"
card_id = "$card/basics"

[[outline.children]]
type = "section"
heading = "Figures"

[[outline.children.children]]
type = "card_ref"
card_id = "$card/figure"
"#,
            )],
        ),
        (
            "exam_sets",
            vec![(
                "membrane-quiz.toml",
                r#"title = "Membrane quiz"
source_kind = "original"
source_resource_id = "$resource/paper"
expected_questions = 2
is_complete = true
"#,
            )],
        ),
        (
            "groups",
            vec![(
                "quiz-stem.toml",
                r#"exam_set_id = "$exam_set/membrane-quiz"
title = "Shared passage"

[[shared_stem_blocks]]
type = "markdown"
text = "Both questions refer to the bilayer sketch."

[[shared_stem_blocks]]
type = "math"
latex = 'k = \frac{A}{d}'
display = false
"#,
            )],
        ),
        (
            "questions",
            vec![
                (
                    "q1.toml",
                    r#"exam_set_id = "$exam_set/membrane-quiz"
question_group_id = "$group/quiz-stem"
question_no = 1
question_type = "single_choice"
grading_mode = "exact"
answer = ["B"]
answer_source_kind = "original_authored"
answer_basis = "Authored for the fixture."
status = "published"

[[stem_blocks]]
type = "markdown"
text = "Which layer faces the cytosol?"

[[options]]
key = "A"
content = "The outer leaflet only"

[[options]]
key = "B"
content = "Both leaflets, each facing one side"
explanation = "The bilayer has two leaflets."
"#,
                ),
                (
                    "q2.toml",
                    r#"exam_set_id = "$exam_set/membrane-quiz"
question_no = 2
question_type = "short_answer"
grading_mode = "any_accepted"
answer = ["osmosis"]
accepted_answers = [["osmosis"], ["water diffusion"]]
answer_source_kind = "original_authored"
answer_basis = "Authored for the fixture."

[[stem_blocks]]
type = "image"
resource_id = "$resource/fig"
alt = "Membrane sketch"

[[explanation_blocks]]
type = "markdown"
text = "Water crosses the bilayer by osmosis."
"#,
                ),
                (
                    "q3.toml",
                    r#"question_type = "short_answer"
grading_mode = "any_accepted"
answer = ["glycocalyx"]
answer_source_kind = "inferred"
answer_basis = "Inferred from the figure caption; [unsure] reviewer should confirm."
anchor_ids = ["$anchor/fig-rect"]

[[stem_blocks]]
type = "markdown"
text = "Name the sugar-rich coat on the extracellular side."
"#,
                ),
            ],
        ),
        (
            "edges",
            vec![
                (
                    "q1-tests-basics.toml",
                    r#"edge_type = "tests"

[from]
kind = "question"
id = "$question/q1"

[to]
kind = "card"
id = "$card/basics"
"#,
                ),
                (
                    "figures-confusable.toml",
                    r#"edge_type = "confusable_with"

[from]
kind = "card"
id = "$card/figure"

[to]
kind = "card"
id = "$card/basics"
"#,
                ),
                (
                    "occlusion-prerequisite.toml",
                    r#"edge_type = "prerequisite"

[from]
kind = "card"
id = "$card/occlusion"

[to]
kind = "card"
id = "$card/basics"
"#,
                ),
                (
                    "q2-variant.toml",
                    r#"edge_type = "variant_of"

[from]
kind = "question"
id = "$question/q2"

[to]
kind = "question"
id = "$question/q1"
"#,
                ),
                (
                    "q1-option.toml",
                    r#"edge_type = "tests"

[from]
kind = "option"
id = "$question/q1"
key = "B"

[to]
kind = "card"
id = "$card/basics"
"#,
                ),
            ],
        ),
    ]
}

pub fn check(root: &Path) -> Value {
    let output = run(root, &["check", ".", "--json"]);
    stdout_json(&output)
}

pub fn build(root: &Path, out: &Path) -> Output {
    run(
        root,
        &[
            "build",
            ".",
            "--out",
            out.to_str().expect("out path"),
            "--json",
        ],
    )
}

pub fn bundle_lines(bundle: &Path) -> Vec<Value> {
    let text = fs::read_to_string(bundle.join("bundle.jsonl")).expect("read bundle");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("bundle line is JSON"))
        .collect()
}

pub fn line_ids(bundle: &Path) -> std::collections::BTreeMap<String, String> {
    bundle_lines(bundle)
        .into_iter()
        .filter_map(|line| {
            let data = line.get("data")?.as_object()?;
            let id = data.get("id").and_then(Value::as_str)?.to_owned();
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let name = if title.is_empty() {
                data.get("id")?.as_str()?.to_owned()
            } else {
                title
            };
            Some((name, id))
        })
        .collect()
}

pub fn copy_dir(source: &Path, target: &Path) {
    fs::create_dir_all(target).expect("create target dir");
    for entry in fs::read_dir(source).expect("read source dir") {
        let entry = entry.expect("dir entry");
        let destination = target.join(entry.file_name());
        if entry.file_type().expect("entry type").is_dir() {
            copy_dir(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).expect("copy file");
        }
    }
}

pub const TABLES: [&str; 8] = [
    "resources",
    "anchors",
    "knowledge_cards",
    "notes",
    "exam_sets",
    "question_groups",
    "question_cards",
    "edges",
];

pub fn table_counts(db: &Path) -> Vec<(String, i64)> {
    let database = reinforce_core::Database::open(db).expect("open database");
    let connection = database.connection();
    TABLES
        .iter()
        .map(|table| {
            let count: i64 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("count rows");
            ((*table).to_owned(), count)
        })
        .collect()
}

pub fn table_ids(db: &Path) -> Vec<(String, Vec<String>)> {
    let database = reinforce_core::Database::open(db).expect("open database");
    let connection = database.connection();
    TABLES
        .iter()
        .map(|table| {
            let mut statement = connection
                .prepare(&format!("SELECT id FROM {table} ORDER BY id"))
                .expect("prepare id query");
            let ids = statement
                .query_map([], |row| row.get::<_, String>(0))
                .expect("query ids")
                .collect::<std::result::Result<Vec<_>, _>>()
                .expect("collect ids");
            ((*table).to_owned(), ids)
        })
        .collect()
}

/// Imports through the real server import path in owner mode.
pub async fn import_owner(bundle: &Path, db: &Path, blobs: &Path) {
    let args = reinforce_server::config::ImportArgs {
        bundle: bundle.to_path_buf(),
        db: db.to_path_buf(),
        blobs: blobs.to_path_buf(),
        mode: reinforce_server::config::ImportMode::Owner,
    };
    reinforce_server::cli::import(args)
        .await
        .expect("owner import succeeds");
}
