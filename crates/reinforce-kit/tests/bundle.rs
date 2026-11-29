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
    assert!(
        json["stats"]["assets"]["missing"].is_null(),
        "only image resources count as missing artwork: {json}"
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
fn arbitrary_subdirectories_are_scanned() {
    let directory = tempdir("bundle-nested");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    let nested = bundle.join("assets/images/figures/figure.png");
    fs::create_dir_all(nested.parent().expect("nested parent")).expect("nested dirs");
    fs::rename(&shard, &nested).expect("move asset deeper");
    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(0), "nested: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["stats"]["assets"]["uploaded"], 2);
}

#[cfg(unix)]
#[test]
fn symlinked_assets_are_not_followed() {
    use std::os::unix::fs::symlink;

    let directory = tempdir("bundle-symlink");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    let outside = directory.path().join("outside.png");
    fs::rename(&shard, &outside).expect("move image outside the bundle");
    symlink(&outside, &shard).expect("symlink asset");
    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(1), "symlink: {output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| error["message"]
                .as_str()
                .is_some_and(|message| message.contains("missing from assets/"))),
        "a symlinked asset must be treated as missing: {json}"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_asset_directories_are_not_followed() {
    use std::os::unix::fs::symlink;

    let directory = tempdir("bundle-symlink-dir");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    let shard_dir = shard.parent().expect("shard dir").to_path_buf();
    let outside_dir = directory.path().join("outside-dir");
    fs::create_dir_all(&outside_dir).expect("outside dir");
    let moved = outside_dir.join(shard.file_name().expect("digest"));
    fs::rename(&shard, &moved).expect("move shard outside");
    fs::remove_dir(&shard_dir).expect("remove empty shard dir");
    symlink(&outside_dir, &shard_dir).expect("symlink shard dir");
    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(1), "symlink dir: {output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|error| error["message"]
                .as_str()
                .is_some_and(|message| message.contains("missing from assets/"))),
        "a symlinked directory must not be traversed: {json}"
    );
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
fn image_named_as_its_digest_with_wrong_content_is_missing() {
    let directory = tempdir("bundle-corrupt");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    let digest = shard
        .file_name()
        .expect("digest")
        .to_string_lossy()
        .into_owned();
    fs::write(&shard, b"different bytes").expect("corrupt shard");
    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(1), "corrupt: {output:?}");
    let json = stdout_json(&output);
    let errors = json["errors"].as_array().expect("errors");
    assert!(
        errors.iter().any(|error| error["message"]
            .as_str()
            .is_some_and(|message| message.contains(&digest))),
        "the declared digest must be reported missing: {json}"
    );
    assert!(
        !errors.iter().any(|error| error["message"]
            .as_str()
            .is_some_and(|m| m.contains("hashes to"))),
        "assets are matched by content hash, never by file name: {json}"
    );
}

fn checked_missing_images(bundle: &Path) -> usize {
    let output = check_bundle(bundle);
    let json = stdout_json(&output);
    json["stats"]["assets"]["missing"]
        .as_array()
        .map_or(0, Vec::len)
}

fn image_digests(bundle: &Path) -> Vec<String> {
    bundle_lines(bundle)
        .into_iter()
        .filter(|line| line["op"] == "resource" && line["data"]["kind"] == "image")
        .filter_map(|line| line["data"]["sha256"].as_str().map(str::to_owned))
        .collect()
}

fn missing_from_blobs(bundle: &Path, blobs: &Path) -> usize {
    image_digests(bundle)
        .into_iter()
        .filter(|digest| !blobs.join(&digest[..2]).join(digest).is_file())
        .count()
}

#[tokio::test]
async fn nested_assets_match_the_blob_store_after_real_import() {
    let directory = tempdir("bundle-import-nested");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    let nested = bundle.join("assets/images/figures/figure.png");
    fs::create_dir_all(nested.parent().expect("nested parent")).expect("nested dirs");
    fs::rename(&shard, &nested).expect("move asset deeper");

    assert_eq!(checked_missing_images(&bundle), 0);
    let db = directory.path().join("reinforce.db");
    let blobs = directory.path().join("blobs");
    import_owner(&bundle, &db, &blobs).await;
    assert_eq!(missing_from_blobs(&bundle, &blobs), 0);
    for digest in image_digests(&bundle) {
        assert!(
            blobs.join(&digest[..2]).join(&digest).is_file(),
            "real import publishes nested assets"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_assets_match_the_blob_store_after_real_import() {
    use std::os::unix::fs::symlink;

    let directory = tempdir("bundle-import-symlink");
    let (_, bundle) = built_bundle(&directory);
    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    let outside = directory.path().join("outside.png");
    fs::rename(&shard, &outside).expect("move image outside the bundle");
    symlink(&outside, &shard).expect("symlink asset");

    assert_eq!(checked_missing_images(&bundle), 1);
    let db = directory.path().join("reinforce.db");
    let blobs = directory.path().join("blobs");
    import_owner(&bundle, &db, &blobs).await;
    assert_eq!(missing_from_blobs(&bundle, &blobs), 1);
}

#[test]
fn missing_image_count_matches_the_real_import_count() {
    let directory = tempdir("bundle-parity");
    let (_, bundle) = built_bundle(&directory);
    let blobs = directory.path().join("blobs");

    let imported_count = |bundle: &Path, blobs: &Path| -> usize {
        let operations =
            reinforce_server::bundle::read_operations(bundle).expect("server reads operations");
        let assets = reinforce_server::bundle::referenced_assets(bundle, &operations)
            .expect("server reads assets");
        reinforce_server::bundle::missing_image_assets(blobs, &operations, &assets)
    };
    let checked_count = |bundle: &Path| -> (usize, usize) {
        let output = check_bundle(bundle);
        let json = stdout_json(&output);
        let missing = json["stats"]["assets"]["missing"]
            .as_array()
            .map_or(0, Vec::len);
        let reported = json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .filter(|error| {
                error["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("image resource asset"))
            })
            .count();
        (missing, reported)
    };

    assert_eq!(imported_count(&bundle, &blobs), 0);
    assert_eq!(checked_count(&bundle), (0, 0));

    let shard = image_shards(&bundle).into_iter().next().expect("shard");
    fs::remove_file(&shard).expect("remove shard");

    let output = check_bundle(&bundle);
    assert_eq!(output.status.code(), Some(1), "missing: {output:?}");
    assert_eq!(imported_count(&bundle, &blobs), 1);
    assert_eq!(checked_count(&bundle), (1, 1));
}

#[test]
fn blank_lines_do_not_shift_reported_line_numbers() {
    let directory = tempdir("bundle-blank");
    let (_, bundle) = built_bundle(&directory);
    let lines: Vec<String> = fs::read_to_string(bundle.join("bundle.jsonl"))
        .expect("bundle")
        .lines()
        .map(str::to_owned)
        .collect();
    let broken = directory.path().join("broken");
    fs::create_dir_all(&broken).expect("broken bundle");
    // Lines 1 and 2 are blank, line 4 is blank, line 5 is invalid.
    let content = format!("\n\n{}\n\n{{not json}}\n", lines[0]);
    fs::write(broken.join("bundle.jsonl"), content).expect("write bundle");
    let output = check_bundle(&broken);
    assert_eq!(output.status.code(), Some(1), "parse: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["errors"][0]["field"], "line 5");

    let padded = directory.path().join("padded");
    fs::create_dir_all(padded.join("assets")).expect("padded assets");
    copy_dir(&bundle.join("assets"), &padded.join("assets"));
    let padded_bundle = format!("\n\n{}\n", lines.join("\n\n"));
    fs::write(padded.join("bundle.jsonl"), padded_bundle).expect("write padded bundle");
    let output = check_bundle(&padded);
    assert_eq!(output.status.code(), Some(0), "padded: {output:?}");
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
