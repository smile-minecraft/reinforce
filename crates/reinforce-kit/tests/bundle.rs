//! `check --bundle` against flat and content-addressed asset layouts.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use support::*;

fn built_bundle(directory: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    let bundle = directory.path().join("bundle");
    let output = build(&workspace, &bundle);
    assert!(output.status.success(), "build: {output:?}");
    (workspace, bundle)
}

fn check_bundle(bundle: &Path) -> std::process::Output {
    run(
        bundle.parent().expect("bundle parent"),
        &[
            "check",
            "--bundle",
            bundle.to_str().expect("bundle path"),
            "--json",
        ],
    )
}

fn image_shards(bundle: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(bundle.join("assets")).expect("assets dir") {
        let entry = entry.expect("asset entry");
        if entry.file_type().expect("type").is_dir() {
            for file in fs::read_dir(entry.path()).expect("shard") {
                paths.push(file.expect("shard file").path());
            }
        }
    }
    paths.sort();
    paths
}

#[test]
fn sharded_bundle_passes_and_reports_metadata_only_assets() {
    let directory = tempdir("bundle-sharded");
    let (_, bundle) = built_bundle(&directory);
    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(0), "check: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["source"], "bundle");
    assert_eq!(json["stats"]["assets"]["uploaded"], 2);
    assert_eq!(
        json["stats"]["assets"]["missing"]
            .as_array()
            .expect("missing")
            .len(),
        1,
        "the metadata-only PDF has no blob: {json}"
    );
    assert_eq!(json["warnings"].as_array().expect("warnings").len(), 1);
}

#[test]
fn flat_asset_layout_is_accepted() {
    let directory = tempdir("bundle-flat");
    let (_, bundle) = built_bundle(&directory);
    let flat = directory.path().join("flat");
    fs::create_dir_all(flat.join("assets")).expect("flat assets");
    fs::copy(bundle.join("bundle.jsonl"), flat.join("bundle.jsonl")).expect("copy bundle");
    for shard in image_shards(&bundle) {
        let digest = shard
            .file_name()
            .expect("digest")
            .to_string_lossy()
            .into_owned();
        fs::copy(&shard, flat.join("assets").join(format!("{digest}.png")))
            .expect("copy flat asset");
    }
    let output = check_bundle(&flat);
    assert_eq!(output.status.code(), Some(0), "flat: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["stats"]["assets"]["uploaded"], 2);
}

#[test]
fn missing_image_asset_fails_but_missing_pdf_only_warns() {
    let directory = tempdir("bundle-missing");
    let (_, bundle) = built_bundle(&directory);
    let shards = image_shards(&bundle);
    let removed = shards.first().expect("shard").clone();
    let digest = removed
        .file_name()
        .expect("digest")
        .to_string_lossy()
        .into_owned();
    fs::remove_file(&removed).expect("remove shard");

    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(1), "missing image: {output:?}");
    let json: Value = stdout_json(&output);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| error["message"]
                .as_str()
                .is_some_and(|message| message.contains(&digest))),
        "missing image must name the digest: {json}"
    );
}

#[test]
fn corrupted_sharded_asset_fails_the_hash_check() {
    let directory = tempdir("bundle-corrupt");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    fs::write(&shard, b"different bytes").expect("corrupt shard");
    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(1), "corrupt: {output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| error["message"]
                .as_str()
                .is_some_and(|message| message.contains("hashes to"))),
        "hash mismatch must be reported: {json}"
    );
}

#[test]
fn bundle_parse_errors_name_the_line() {
    let directory = tempdir("bundle-lines");
    let (_, bundle) = built_bundle(&directory);
    let broken = directory.path().join("broken");
    fs::create_dir_all(&broken).expect("broken bundle");
    let text = fs::read_to_string(bundle.join("bundle.jsonl")).expect("bundle");
    let mut lines: Vec<&str> = text.lines().collect();
    lines[1] = "{\"op\": \"not_an_operation\"}";
    fs::write(broken.join("bundle.jsonl"), lines.join("\n")).expect("write bundle");
    let output = check_bundle(&broken);
    assert_eq!(output.status.code(), Some(1), "parse: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["errors"][0]["field"], "line 2");
}

#[test]
fn missing_bundle_file_is_an_environment_error() {
    let directory = tempdir("bundle-absent");
    let output = check_bundle(&directory.path().join("absent"));
    assert_eq!(output.status.code(), Some(3), "absent: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
}

#[test]
fn the_committed_demo_bundle_passes() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let demo = manifest_dir.join("../../fixtures/demo");
    let output = check_bundle(&demo);
    assert_eq!(output.status.code(), Some(0), "demo: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["stats"]["assets"]["uploaded"], 2);
}
