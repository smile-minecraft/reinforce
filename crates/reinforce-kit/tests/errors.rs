//! Diagnostics, rejected inputs and exit codes.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use support::*;

fn fixture(directory: &tempfile::TempDir) -> PathBuf {
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    workspace
}

fn check_failure(workspace: &Path) -> (Value, i32) {
    let output = run(workspace, &["check", ".", "--json"]);
    assert_eq!(output.status.code(), Some(1), "check must fail: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
    (json, output.status.code().expect("exit code"))
}

fn error_text(json: &Value) -> String {
    json["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .map(|error| {
            format!(
                "{}:{}:{}",
                error["file"].as_str().unwrap_or("-"),
                error["field"].as_str().unwrap_or("-"),
                error["message"].as_str().unwrap_or("-")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn unknown_fields_are_rejected_with_their_path() {
    let directory = tempdir("unknown-field");
    let workspace = fixture(&directory);
    let path = workspace.join("content/resources/fig.toml");
    let mut body = fs::read_to_string(&path).expect("read entity");
    body.push_str("\ncolr = \"red\"\n");
    fs::write(&path, body).expect("write entity");

    let (json, _) = check_failure(&workspace);
    let errors = json["errors"].as_array().expect("errors");
    assert!(
        errors.iter().any(|error| {
            error["file"] == "content/resources/fig.toml" && error["field"] == "colr"
        }),
        "missing unknown-field diagnostic: {json}"
    );
    assert!(error_text(&json).contains("unknown field `colr`"));
}

#[test]
fn hand_written_managed_fields_are_rejected() {
    let directory = tempdir("managed");
    let workspace = fixture(&directory);
    let path = workspace.join("content/cards/managed.toml");
    fs::write(
        &path,
        r#"id = "01a21714-c98d-7931-a48a-6a1d5cd348bd"
title = "Managed fields"
[[blocks]]
type = "markdown"
text = "hand-written id"
"#,
    )
    .expect("write entity");

    let (json, _) = check_failure(&workspace);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| error["file"] == "content/cards/managed.toml" && error["field"] == "id"),
        "hand-written id must point at the field: {json}"
    );
}

#[test]
fn toml_syntax_and_duplicate_keys_report_a_position() {
    let directory = tempdir("toml");
    let workspace = fixture(&directory);
    fs::write(
        workspace.join("content/cards/broken.toml"),
        "title = [\"unterminated\"\n",
    )
    .expect("write broken TOML");
    let (json, _) = check_failure(&workspace);
    let broken = json["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .find(|error| error["file"] == "content/cards/broken.toml")
        .expect("syntax error for the file");
    let message = broken["message"].as_str().expect("message");
    assert!(message.contains("line"), "position missing: {message}");

    let duplicate_dir = tempdir("toml-dup");
    let duplicate = fixture(&duplicate_dir);
    fs::write(
        duplicate.join("content/cards/dup.toml"),
        "title = \"a\"\ntitle = \"b\"\n",
    )
    .expect("write duplicate TOML");
    let (json, _) = check_failure(&duplicate);
    assert!(
        error_text(&json).contains("duplicate key"),
        "duplicate key must be reported: {json}"
    );
}

#[test]
fn unknown_references_name_the_file_and_field() {
    let directory = tempdir("unknown-ref");
    let workspace = fixture(&directory);
    let path = workspace.join("content/cards/basics.toml");
    let body = fs::read_to_string(&path)
        .expect("read entity")
        .replace("$anchor/fig-rect", "$anchor/missing");
    fs::write(&path, body).expect("write entity");

    let (json, _) = check_failure(&workspace);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| {
                error["file"] == "content/cards/basics.toml"
                    && error["field"] == "anchor_ids[0]"
                    && error["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("$anchor/missing"))
            }),
        "unknown reference diagnostic: {json}"
    );
}

#[test]
fn dollar_text_is_preserved_verbatim_by_the_compiler() {
    let directory = tempdir("dollar-text");
    let workspace = fixture(&directory);
    let card = workspace.join("content/cards/basics.toml");
    let body = fs::read_to_string(&card).expect("read card");
    let replaced = body.replace(
        "The membrane is a lipid bilayer.〔待核對〕",
        "Inline math $x^2$ is positive. Display math $$E=mc^2$$ stays. A price $100 is not a reference.〔待核對〕",
    );
    assert_ne!(body, replaced, "fixture text must have been replaced");
    fs::write(&card, replaced).expect("write card");

    let opened = reinforce_kit::manifest::Workspace::open(&workspace).expect("open workspace");
    let result = reinforce_kit::compile::compile(&opened).expect("compile");
    assert!(
        result.report.errors.is_empty(),
        "literal dollars are content, not references: {:?}",
        result.report.errors
    );
    let compiled = result.compiled.expect("compiled workspace");
    let operation = compiled
        .operations
        .iter()
        .find(|operation| {
            operation.data()["title"] == "Membrane basics"
                && operation.kind() == reinforce_core::OperationKind::KnowledgeCard
        })
        .expect("basics card operation");
    let text = operation.data()["blocks"][0]["text"]
        .as_str()
        .expect("markdown text");
    for literal in [
        "$x^2$ is positive",
        "$$E=mc^2$$ stays",
        "$100 is not a reference",
    ] {
        assert!(
            text.contains(literal),
            "{literal} must survive verbatim: {text}"
        );
    }
    // Real references still resolve to their alias or deterministic id.
    let figure = compiled
        .operations
        .iter()
        .find(|operation| operation.data()["title"] == "Figure walkthrough")
        .expect("figure card");
    let resource_id = figure.data()["blocks"][0]["resource_id"]
        .as_str()
        .expect("resource id");
    assert!(
        resource_id.starts_with("$r_"),
        "the resource reference resolves: {resource_id}"
    );
}

#[test]
fn errors_in_one_file_do_not_hide_references_in_others() {
    let directory = tempdir("all-errors");
    let workspace = fixture(&directory);
    // The anchor file exists but is invalid.
    let anchor = workspace.join("content/anchors/fig-rect.toml");
    let mut body = fs::read_to_string(&anchor).expect("read anchor");
    body.push_str("\ncolr = \"red\"\n");
    fs::write(&anchor, body).expect("write anchor");
    // Another file points at a key that does not exist.
    let note = workspace.join("content/notes/overview.toml");
    let body = fs::read_to_string(&note)
        .expect("read note")
        .replace("$card/figure", "$card/missing");
    fs::write(&note, body).expect("write note");

    let (json, _) = check_failure(&workspace);
    let errors = json["errors"].as_array().expect("errors");
    assert!(
        errors.iter().any(|error| {
            error["file"] == "content/anchors/fig-rect.toml" && error["field"] == "colr"
        }),
        "the broken anchor must be reported: {json}"
    );
    assert!(
        errors.iter().any(|error| {
            error["file"] == "content/notes/overview.toml"
                && error["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("$card/missing"))
        }),
        "reference errors must still be reported: {json}"
    );
    assert!(
        !errors.iter().any(|error| {
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("no anchor entity with key `fig-rect`"))
        }),
        "a broken target is not reported again as missing: {json}"
    );
}

#[test]
fn mistyped_reference_kind_in_an_id_field_is_a_core_error() {
    let directory = tempdir("mistyped-kind");
    let workspace = fixture(&directory);
    let anchor = workspace.join("content/anchors/fig-rect.toml");
    let body = fs::read_to_string(&anchor)
        .expect("read anchor")
        .replace("$resource/fig", "$ressource/fig");
    fs::write(&anchor, body).expect("write anchor");

    let (json, _) = check_failure(&workspace);
    let error = json["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .find(|error| error["file"] == "content/anchors/fig-rect.toml")
        .expect("the anchor file must carry the error");
    assert_eq!(
        error["field"], "resource_id",
        "core must report the precise field: {json}"
    );
    assert_eq!(error["rule"], "temp_ref");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("$ressource/fig")),
        "the typo must be named: {json}"
    );
}

#[test]
fn every_error_is_reported_in_one_run() {
    let directory = tempdir("many-errors");
    let workspace = fixture(&directory);
    let card = workspace.join("content/cards/basics.toml");
    let body = fs::read_to_string(&card)
        .expect("read entity")
        .replace("$anchor/fig-rect", "$anchor/missing");
    fs::write(&card, body).expect("write entity");
    let occlusion = workspace.join("content/cards/occlusion.toml");
    let body = fs::read_to_string(&occlusion)
        .expect("read entity")
        .replace("$card/basics", "$card/nope")
        .replace("$resource/overlay", "$resource/nope");
    fs::write(&occlusion, body).expect("write entity");

    let (json, _) = check_failure(&workspace);
    let errors = json["errors"].as_array().expect("errors");
    assert!(errors.len() >= 3, "expected every error, got {json}");
    let files: Vec<&str> = errors
        .iter()
        .filter_map(|error| error["file"].as_str())
        .collect();
    assert!(files.contains(&"content/cards/basics.toml"));
    assert!(files.contains(&"content/cards/occlusion.toml"));
}

#[test]
fn broken_and_missing_assets_are_rejected() {
    let directory = tempdir("assets");
    let workspace = fixture(&directory);
    let resource = workspace.join("content/resources/fig.toml");
    let body = fs::read_to_string(&resource).expect("read entity");
    fs::write(
        &resource,
        body.replace("assets/fig.png", "assets/missing.png"),
    )
    .expect("write entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("missing.png"),
        "missing asset must name the file: {json}"
    );

    fs::write(workspace.join("assets/broken.png"), b"this is not a PNG").expect("write fake png");
    fs::write(
        &resource,
        fs::read_to_string(&resource)
            .expect("read entity")
            .replace("assets/missing.png", "assets/broken.png"),
    )
    .expect("write entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("decode"),
        "corrupt image must fail to decode: {json}"
    );
}

#[test]
fn duplicate_resource_content_names_both_files() {
    let directory = tempdir("duplicate");
    let workspace = fixture(&directory);
    fs::copy(
        workspace.join("assets/fig.png"),
        workspace.join("assets/fig-copy.png"),
    )
    .expect("copy asset");
    fs::write(
        workspace.join("content/resources/fig-copy.toml"),
        "kind = \"image\"\nfile = \"assets/fig-copy.png\"\n",
    )
    .expect("write entity");

    let (json, _) = check_failure(&workspace);
    let duplicate = json["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .find(|error| {
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("is already used by"))
        })
        .expect("duplicate diagnostic");
    let file = duplicate["file"].as_str().expect("file");
    let other = if file.ends_with("fig-copy.toml") {
        "content/resources/fig.toml"
    } else {
        "content/resources/fig-copy.toml"
    };
    let message = duplicate["message"].as_str().expect("message");
    assert!(
        message.contains(other),
        "both files must be named: {message}"
    );
    assert!(
        message.contains("sha256"),
        "the shared digest must be named: {message}"
    );
}

#[test]
fn paths_that_escape_the_workspace_are_rejected() {
    let directory = tempdir("escape");
    let workspace = fixture(&directory);
    fs::write(directory.path().join("outside.png"), b"outside").expect("write outside file");
    let resource = workspace.join("content/resources/fig.toml");
    let body = fs::read_to_string(&resource).expect("read entity");
    fs::write(&resource, body.replace("assets/fig.png", "../outside.png")).expect("write entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("../outside.png"),
        "parent escape must name the path: {json}"
    );

    fs::write(&resource, body.replace("assets/fig.png", "/etc/passwd")).expect("write entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("must be relative"),
        "absolute path must be rejected: {json}"
    );
}

#[cfg(unix)]
#[test]
fn symlinks_must_resolve_inside_the_workspace() {
    use std::os::unix::fs::symlink;

    let directory = tempdir("symlink");
    let workspace = fixture(&directory);
    let outside = directory.path().join("outside.png");
    fs::write(&outside, b"outside image").expect("write outside file");
    symlink(&outside, workspace.join("assets/link.png")).expect("symlink asset");
    let resource = workspace.join("content/resources/fig.toml");
    let body = fs::read_to_string(&resource).expect("read entity");
    fs::write(&resource, body.replace("assets/fig.png", "assets/link.png")).expect("write entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("outside the workspace"),
        "symlink escape must be rejected: {json}"
    );

    // A symlinked entity file must not smuggle content in either.
    let outside_card = directory.path().join("outside-card.toml");
    fs::write(
        &outside_card,
        "title = \"Outside\"\n[[blocks]]\ntype = \"markdown\"\ntext = \"outside\"\n",
    )
    .expect("write outside card");
    symlink(&outside_card, workspace.join("content/cards/linked.toml")).expect("symlink entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("content/cards/linked.toml"),
        "symlinked entity must be rejected: {json}"
    );
}

#[cfg(windows)]
#[test]
fn junctions_must_resolve_inside_the_workspace() {
    let directory = tempdir("junction");
    let workspace = fixture(&directory);
    let outside = directory.path().join("outside-dir");
    fs::create_dir_all(&outside).expect("create outside dir");
    fs::write(outside.join("fig.png"), b"outside image").expect("write outside file");
    link_dir(&outside, &workspace.join("assets/linked"));
    let resource = workspace.join("content/resources/fig.toml");
    let body = fs::read_to_string(&resource).expect("read entity");
    fs::write(
        &resource,
        body.replace("assets/fig.png", "assets/linked/fig.png"),
    )
    .expect("write entity");
    let (json, _) = check_failure(&workspace);
    assert!(
        error_text(&json).contains("outside the workspace"),
        "a junction escape must be rejected: {json}"
    );
}

#[test]
fn exit_codes_and_single_json_object_follow_the_contract() {
    let directory = tempdir("exit");
    let workspace = fixture(&directory);
    let ok = run(&workspace, &["check", ".", "--json"]);
    assert_eq!(ok.status.code(), Some(0));
    let _ = stdout_json(&ok);

    let usage = run(&workspace, &["check", ".", "--nope"]);
    assert_eq!(usage.status.code(), Some(2));
    let both = run(
        &workspace,
        &["check", ".", "--bundle", "elsewhere", "--json"],
    );
    assert_eq!(both.status.code(), Some(2));
    let json = stdout_json(&both);
    assert_eq!(json["ok"], false);

    let missing = run(directory.path(), &["check", "absent", "--json"]);
    assert_eq!(missing.status.code(), Some(3));
    let json = stdout_json(&missing);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not a reinforce-kit workspace"))
    );

    let card = workspace.join("content/cards/extra.toml");
    let mut body = fs::read_to_string(&card).expect("read entity");
    body.push_str("\ncolr = 1\n");
    fs::write(&card, body).expect("write entity");
    let failed = run(&workspace, &["check", ".", "--json"]);
    assert_eq!(failed.status.code(), Some(1));
    let _ = stdout_json(&failed);
}

#[test]
fn core_validation_errors_map_back_to_files_and_fields() {
    let directory = tempdir("core-count");
    let workspace = fixture(&directory);
    let exam = workspace.join("content/exam_sets/membrane-quiz.toml");
    let body = fs::read_to_string(&exam).expect("read exam set");
    fs::write(
        &exam,
        body.replace("expected_questions = 2", "expected_questions = 3"),
    )
    .expect("write exam set");
    let (json, _) = check_failure(&workspace);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| {
                error["file"] == "content/exam_sets/membrane-quiz.toml"
                    && error["field"] == "expected_questions"
                    && error["rule"] == "count_conservation"
            }),
        "count rule must point at the exam set: {json}"
    );

    let directory = tempdir("core-decode");
    let workspace = fixture(&directory);
    let question = workspace.join("content/questions/q1.toml");
    let body = fs::read_to_string(&question)
        .expect("read question")
        .replace("question_no = 1", "question_no = \"one\"");
    fs::write(&question, body).expect("write question");
    let (json, _) = check_failure(&workspace);
    let decode = json["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .find(|error| {
            error["file"] == "content/questions/q1.toml" && error["rule"] == "operation_shape"
        })
        .expect("decode error must point at the question file");
    let field = decode["field"].as_str().expect("field");
    assert!(
        !field.starts_with("data"),
        "internal `data` prefix must not leak: {field}"
    );
}

#[test]
fn build_refuses_unsafe_output_directories() {
    let directory = tempdir("build-out");
    let workspace = fixture(&directory);
    let non_empty = directory.path().join("not-empty");
    fs::create_dir_all(&non_empty).expect("create out");
    fs::write(non_empty.join("keep.txt"), b"keep").expect("write file");
    let output = build(&workspace, &non_empty);
    assert_eq!(output.status.code(), Some(3), "non-empty out: {output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not empty"))
    );

    let inside = workspace.join("bundle-out");
    let output = build(&workspace, &inside);
    assert_eq!(output.status.code(), Some(3), "inside out: {output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("inside the workspace"))
    );
}
