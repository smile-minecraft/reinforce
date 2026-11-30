//! Shared helpers for the integration tests.
//!
//! The fixture is written from scratch here: small generated PNGs, a fake PDF
//! header and original prose. Nothing comes from a textbook.

#![allow(dead_code)]

use std::fs;
use std::path::{Component, Path, PathBuf};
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

/// A display path must be workspace-relative and use `/` on every platform.
pub fn assert_display_path(value: &str, context: &str) {
    assert!(!value.is_empty(), "{context} is empty");
    assert!(!value.contains('\\'), "{context} has a backslash: {value}");
    let path = Path::new(value);
    assert!(!path.has_root(), "{context} is absolute: {value}");
    assert!(
        path.components()
            .all(|component| matches!(component, Component::Normal(_))),
        "{context} is not a clean relative path: {value}"
    );
}

/// Every diagnostic `file` in a CLI report must be a workspace-relative path.
pub fn assert_diagnostic_paths(json: &Value, context: &str) {
    for key in ["errors", "warnings"] {
        let Some(entries) = json[key].as_array() else {
            continue;
        };
        for (index, entry) in entries.iter().enumerate() {
            if let Some(file) = entry["file"].as_str() {
                assert_display_path(file, &format!("{context} {key}[{index}].file"));
            }
        }
    }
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

/// A deterministic pixel map for crop tests: red encodes x and green encodes y.
pub fn write_gradient_png(path: &Path, width: u32, height: u32) {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x * 20) as u8, (y * 40) as u8, 7, 255])
    });
    image.save(path).expect("write gradient PNG");
}

/// Reads one pixel from a generated PNG.
pub fn png_pixel(path: &Path, x: u32, y: u32) -> image::Rgba<u8> {
    let decoded = image::open(path).expect("read PNG");
    *decoded.to_rgba8().get_pixel(x, y)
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

/// A tiny HTTP server for the pinned-download tests. It only listens on
/// loopback and only answers the routes it was given, so the test suite never
/// touches the network.
pub struct TestServer {
    pub url: String,
    pub hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

pub struct TestResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl TestResponse {
    pub fn ok(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body,
        }
    }

    pub fn redirect(location: &str) -> Self {
        Self {
            status: 302,
            headers: vec![("Location".to_owned(), location.to_owned())],
            body: Vec::new(),
        }
    }
}

impl TestServer {
    pub fn start(routes: Vec<(String, TestResponse)>) -> Self {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener
            .set_nonblocking(true)
            .expect("non-blocking listener");
        let address = listener.local_addr().expect("local address");
        let hits = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_hits = Arc::clone(&hits);
        let thread_shutdown = Arc::clone(&shutdown);
        let handle = std::thread::spawn(move || {
            while !thread_shutdown.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // On macOS an accepted socket inherits the listener's
                        // non-blocking flag, and a single read may see only
                        // part of the request header. Read until the blank line.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                        let mut request = Vec::new();
                        let mut buffer = [0u8; 1024];
                        while request.len() < 8192 {
                            match stream.read(&mut buffer) {
                                Ok(0) => break,
                                Ok(read) => {
                                    request.extend_from_slice(&buffer[..read]);
                                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        let text = String::from_utf8_lossy(&request);
                        let path = text
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/")
                            .to_owned();
                        thread_hits.fetch_add(1, Ordering::SeqCst);
                        let response = routes
                            .iter()
                            .find(|(route, _)| *route == path)
                            .map(|(_, response)| response);
                        let _ = match response {
                            Some(response) => {
                                let mut head = format!(
                                    "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n",
                                    response.status,
                                    response.body.len()
                                );
                                for (name, value) in &response.headers {
                                    head.push_str(&format!("{name}: {value}\r\n"));
                                }
                                head.push_str("\r\n");
                                stream
                                    .write_all(head.as_bytes())
                                    .and_then(|()| stream.write_all(&response.body))
                            }
                            None => stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            ),
                        };
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://{address}"),
            hits,
            shutdown,
            handle: Some(handle),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// A root opened directly through the library, for tests that do not need the
/// CLI. The directory is created through `root init` so every manifest and
/// setting matches production.
pub fn library_root(config: &Path, current: &Path, root: &Path) -> reinforce_kit::root::Root {
    init_root(config, current, root);
    reinforce_kit::root::Root::open_at(root, None).expect("open the new root")
}

/// Builds a `.tar.gz` with one directory containing the given files.
pub fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    for (name, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, name, std::io::Cursor::new(*bytes))
            .expect("append entry");
    }
    builder
        .into_inner()
        .expect("finish tar")
        .finish()
        .expect("finish gzip")
}

/// A hand-written one-page PDF with one black stroke and one red fill.
///
/// The fixtures in this repository are made from scratch: this is a PDF built
/// here, byte by byte, with a real cross-reference table, so the converter has
/// something genuine to read without shipping a document from anywhere else.
pub fn fixture_pdf() -> Vec<u8> {
    let content = b"0 0 0 RG 2 w 10 50 m 190 50 l S\n1 0 0 rg 20 20 40 20 re f\n";
    let objects: [Vec<u8>; 4] = [
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 200 100]>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Resources<<>>/Contents 4 0 R>>".to_vec(),
        [
            b"<</Length ".as_slice(),
            content.len().to_string().as_bytes(),
            b">>\nstream\n".as_slice(),
            content,
            b"endstream".as_slice(),
        ]
        .concat(),
    ];
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_at = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Builds a `.zip` with the given files at the archive root.
pub fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in files {
        writer.start_file(*name, options).expect("start entry");
        writer.write_all(bytes).expect("write entry");
    }
    writer.finish().expect("finish zip").into_inner()
}

/// Rewrites a fake installation's record so it claims this platform's pinned
/// archive. The file hashes stay those of the fake binary; the strict record
/// check only compares the archive identity, which production installs take
/// from the manifest.
pub fn align_install_record(root: &reinforce_kit::root::Root, tool: &reinforce_kit::tool::Tool) {
    let source = reinforce_kit::tool::platform_source(tool).expect("a pinned platform source");
    let path = reinforce_kit::tool::pinned_directory(root, tool).join("install.toml");
    let text = fs::read_to_string(&path).expect("read the install record");
    let mut value: toml::Value = toml::from_str(&text).expect("parse the install record");
    let table = value.as_table_mut().expect("record table");
    table.insert(
        "target".to_owned(),
        toml::Value::String(source.target.to_owned()),
    );
    table.insert(
        "archive_sha256".to_owned(),
        toml::Value::String(source.sha256.to_owned()),
    );
    table.insert(
        "archive_bytes".to_owned(),
        toml::Value::Integer(source.size as i64),
    );
    fs::write(&path, toml::to_string(&value).expect("serialize record"))
        .expect("write the install record");
}

/// A minimal, valid PDF with one page per entry. `Some(text)` writes a text
/// layer with the standard Helvetica encoding; `None` leaves the page without
/// any text, like a scan. The fixture is generated here, never copied.
pub fn minimal_pdf(pages: &[Option<&str>]) -> Vec<u8> {
    assert!(!pages.is_empty(), "a PDF needs at least one page");
    let mut objects: Vec<String> = Vec::new();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_owned());
    let kids: Vec<String> = (0..pages.len())
        .map(|index| format!("{} 0 R", 4 + index * 2))
        .collect();
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned());
    for (index, text) in pages.iter().enumerate() {
        let content_object = 5 + index * 2;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_object} 0 R >>"
        ));
        let content = match text {
            Some(text) => format!("BT /F1 24 Tf 72 720 Td ({}) Tj ET", escape_pdf(text)),
            None => String::new(),
        };
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            content
        ));
    }
    let mut body = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(body.len());
        body.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, object));
    }
    let xref = body.len();
    body.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
    body.push_str("0000000000 65535 f \n");
    for offset in offsets {
        body.push_str(&format!("{offset:010} 00000 n \n"));
    }
    body.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        objects.len() + 1,
        xref
    ));
    body.into_bytes()
}

fn escape_pdf(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

/// Locates an example binary built by `cargo test`. The runner may place the
/// test executable below the target directory (build script output), so the
/// ancestors are searched for the `examples/` directory.
pub fn example_binary(name: &str) -> PathBuf {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let test_binary = std::env::current_exe().expect("locate the test binary");
    let mut candidate: Option<&Path> = test_binary.parent();
    while let Some(directory) = candidate {
        let path = directory.join("examples").join(&file);
        if path.is_file() {
            return path;
        }
        candidate = directory.parent();
    }
    panic!(
        "the `{name}` example was not built; run `cargo test -p reinforce-kit` (all targets) first"
    );
}
