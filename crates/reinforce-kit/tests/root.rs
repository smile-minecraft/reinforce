//! End-to-end behaviour of the isolated root: init, use, status and gc.
//!
//! Every test points `REINFORCE_KIT_CONFIG` at its own temporary settings file,
//! so the real per-user configuration is never read or written.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use support::*;

fn setup(prefix: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let directory = tempdir(prefix);
    let config = directory.path().join("config.toml");
    let root = directory.path().join("root dir 根目錄");
    (directory, config, root)
}

fn canonical(path: &Path) -> String {
    reinforce_kit::platform::canonicalize(path)
        .expect("canonical path")
        .display()
        .to_string()
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("path is UTF-8")
}

fn run_json(config: &Path, current: &Path, args: &[&str]) -> (Value, Option<i32>) {
    let output = run_kit(config, current, args);
    let json = stdout_json(&output);
    (json, output.status.code())
}

fn error_text(json: &Value) -> String {
    json["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .map(|error| error["message"].as_str().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn init_creates_the_layout_and_becomes_active() {
    let (directory, config, root) = setup("root-init");
    let json = init_root(&config, directory.path(), &root);
    assert_eq!(json["ok"], true);
    assert_eq!(json["created"], true);
    assert_eq!(json["replaced"], false);
    assert_eq!(json["root"], canonical(&root));
    let root_id = json["root_id"].as_str().expect("root id");
    let uuid = uuid::Uuid::parse_str(root_id).expect("root id is a UUID");
    assert_eq!(uuid.get_version_num(), 7, "root_id must be UUIDv7");

    for name in [
        "engines",
        "runtimes",
        "models",
        "cache",
        "workspaces",
        "logs",
        "tmp",
        "home",
    ] {
        assert!(root.join(name).is_dir(), "missing section {name}");
    }
    let manifest = fs::read_to_string(root.join("reinforce-root.toml")).expect("root manifest");
    assert!(manifest.contains("format = 1"));
    assert!(manifest.contains(root_id));
    let settings = fs::read_to_string(&config).expect("config");
    assert!(settings.contains(root_id), "config records the root id");
    assert!(
        settings.contains(&canonical(&root)),
        "config records the path"
    );

    // `root show` works from another directory and reports the same root.
    let (status, code) = run_json(&config, directory.path(), &["root", "show", "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(status["root_id"], root_id);
    assert_eq!(status["root"], json["root"]);
    assert_eq!(status["sections"].as_array().expect("sections").len(), 8);
    assert!(
        status["available_bytes"].as_u64().expect("free space") > 0,
        "free space must be reported: {status}"
    );
}

#[test]
fn init_refuses_a_missing_parent_without_creating_anything() {
    let (directory, config, _root) = setup("root-init-parent");
    let missing_parent = directory.path().join("not mounted");
    let target = missing_parent.join("child");
    let before = tree_snapshot(directory.path());

    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&target), "--json"],
    );
    assert_eq!(code, Some(3), "a missing parent is refused: {json}");
    let text = error_text(&json);
    assert!(text.contains("does not exist"), "{text}");
    assert!(text.contains("connect the drive"), "{text}");
    assert!(
        !missing_parent.exists(),
        "init must not create the parent tree"
    );
    assert_eq!(tree_snapshot(directory.path()), before);
    assert!(!config.exists(), "a refused init writes no settings");

    // A parent that exists but is not a directory is refused too.
    let file = directory.path().join("plain-file");
    fs::write(&file, b"x").expect("write file");
    let before = tree_snapshot(directory.path());
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&file.join("child")), "--json"],
    );
    assert_eq!(code, Some(3));
    assert!(error_text(&json).contains("not a directory"), "{json}");
    assert_eq!(tree_snapshot(directory.path()), before);
}

#[test]
fn a_second_root_is_refused_before_anything_is_created() {
    let (directory, config, first) = setup("root-replace-early");
    let first_json = init_root(&config, directory.path(), &first);
    let parent = directory.path().join("parent");
    fs::create_dir(&parent).expect("create parent");
    let target = parent.join("child");
    let before = tree_snapshot(directory.path());
    let settings_before = fs::read(&config).expect("read config");

    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&target), "--json"],
    );
    assert_eq!(code, Some(3), "a second root needs --replace: {json}");
    assert!(error_text(&json).contains("--replace"), "{json}");
    assert!(!target.exists(), "no empty target may be left behind");
    assert_eq!(tree_snapshot(directory.path()), before);
    assert_eq!(fs::read(&config).expect("config"), settings_before);
    let (status, _) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(status["root_id"], first_json["root_id"]);
}

#[cfg(unix)]
#[test]
fn a_failed_init_rolls_back_its_manifest_and_directories() {
    use std::os::unix::fs::PermissionsExt;

    let (directory, _default_config, target) = setup("root-rollback");
    // An unwritable settings directory makes the final config write fail after
    // the root tree exists, which must roll back only what init created.
    let config_directory = directory.path().join("readonly");
    fs::create_dir(&config_directory).expect("create config dir");
    let config = config_directory.join("config.toml");
    fs::set_permissions(&config_directory, fs::Permissions::from_mode(0o555))
        .expect("make config dir read-only");
    let before = tree_snapshot(directory.path());

    let output = run_kit(
        &config,
        directory.path(),
        &["root", "init", path_str(&target), "--json"],
    );
    fs::set_permissions(&config_directory, fs::Permissions::from_mode(0o755))
        .expect("restore config dir");
    assert_eq!(output.status.code(), Some(3), "init fails: {output:?}");
    assert!(!target.exists(), "the created root must be rolled back");
    assert_eq!(tree_snapshot(directory.path()), before);
}

#[cfg(unix)]
#[test]
fn non_utf8_root_paths_are_rejected() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let (directory, config, _root) = setup("root-non-utf8");
    let bad = directory.path().join(OsStr::from_bytes(b"bad-\xff-root"));
    let before = tree_snapshot(directory.path());
    let output = kit()
        .env("REINFORCE_KIT_CONFIG", &config)
        .current_dir(directory.path())
        .arg("root")
        .arg("init")
        .arg(&bad)
        .arg("--json")
        .output()
        .expect("run root init");
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        error_text(&json).contains("not valid UTF-8"),
        "the path must be rejected explicitly: {json}"
    );
    assert!(!bad.exists(), "nothing is created");
    assert_eq!(tree_snapshot(directory.path()), before);
    assert!(!config.exists());
}

// APFS rejects non-UTF-8 file names, so a root can only be moved to such a
// name on the other Unix filesystems.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_non_utf8_existing_root_cannot_be_activated() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let (directory, config, root) = setup("root-non-utf8-use");
    init_root(&config, directory.path(), &root);
    let moved = directory.path().join(OsStr::from_bytes(b"moved-\xff-root"));
    fs::rename(&root, &moved).expect("rename root");
    let output = kit()
        .env("REINFORCE_KIT_CONFIG", &config)
        .current_dir(directory.path())
        .arg("root")
        .arg("use")
        .arg(&moved)
        .arg("--json")
        .output()
        .expect("run root use");
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert!(error_text(&json).contains("not valid UTF-8"), "{json}");
}

#[cfg(windows)]
#[test]
fn windows_paths_stay_plain() {
    let (directory, config, root) = setup("root-plain");
    let json = init_root(&config, directory.path(), &root);
    let from_init = json["root"].as_str().expect("root");
    assert!(
        !from_init.starts_with(r"\\?\"),
        "the JSON root must not use a verbatim prefix: {from_init}"
    );

    let settings = fs::read_to_string(&config).expect("config");
    let parsed: toml::Value = toml::from_str(&settings).expect("config toml");
    let stored = parsed["root"].as_str().expect("stored root");
    assert!(
        !stored.starts_with(r"\\?\"),
        "the settings file must not use a verbatim prefix: {stored}"
    );
    assert_eq!(stored, from_init);

    let output = run_kit(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let status = stdout_json(&output);
    assert_eq!(status["root"], json["root"]);
    assert!(
        !status["root"].as_str().expect("root").starts_with(r"\\?\"),
        "status must not leak a verbatim prefix: {status}"
    );

    let output = run_kit(&config, directory.path(), &["doctor", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let doctor = stdout_json(&output);
    assert!(
        !doctor["facts"]["root"]["path"]
            .as_str()
            .expect("root path")
            .starts_with(r"\\?\"),
        "doctor must not leak a verbatim prefix: {doctor}"
    );
}

#[test]
fn init_refuses_a_non_empty_directory_a_file_and_an_existing_root() {
    let (directory, config, root) = setup("root-init-refuse");

    fs::create_dir_all(&root).expect("create target");
    fs::write(root.join("keep.txt"), b"keep").expect("write file");
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&root), "--json"],
    );
    assert_eq!(code, Some(3), "non-empty target is refused: {json}");
    assert!(error_text(&json).contains("not empty"), "{json}");
    assert!(!config.exists(), "a refused init must not write settings");

    let file = directory.path().join("plain-file");
    fs::write(&file, b"x").expect("write file");
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&file), "--json"],
    );
    assert_eq!(code, Some(3));
    assert!(error_text(&json).contains("not a directory"), "{json}");

    let fresh = directory.path().join("fresh root");
    let created = init_root(&config, directory.path(), &fresh);
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&fresh), "--json"],
    );
    assert_eq!(code, Some(3), "an existing root is refused: {json}");
    assert!(
        error_text(&json).contains("already a reinforce-kit root"),
        "{json}"
    );
    assert!(
        error_text(&json).contains("root use"),
        "the message points at `root use`: {json}"
    );
    let settings = fs::read_to_string(&config).expect("config");
    assert!(settings.contains(created["root_id"].as_str().expect("id")));
}

#[test]
fn a_second_root_needs_replace_and_leaves_the_old_root_untouched() {
    let (directory, config, first) = setup("root-replace");
    let first_json = init_root(&config, directory.path(), &first);
    write_sized(&first.join("models/model.bin"), 64);
    write_sized(&first.join("workspaces/ws/keep.bin"), 32);

    let second = directory.path().join("second root");
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "init", path_str(&second), "--json"],
    );
    assert_eq!(code, Some(3), "a second root needs --replace: {json}");
    assert!(error_text(&json).contains("--replace"), "{json}");
    assert!(
        !second.exists(),
        "a refused init leaves no directory behind"
    );

    let (status, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(
        status["root_id"], first_json["root_id"],
        "the first root stays active after a refusal"
    );

    let output = run_kit(
        &config,
        directory.path(),
        &["root", "init", path_str(&second), "--replace", "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "init --replace: {output:?}");
    let replaced = stdout_json(&output);
    assert_eq!(replaced["replaced"], true);
    assert_ne!(replaced["root_id"], first_json["root_id"]);

    // The old root keeps its content and its manifest.
    assert!(first.join("reinforce-root.toml").is_file());
    assert_eq!(
        fs::metadata(first.join("models/model.bin"))
            .expect("model")
            .len(),
        64
    );
    assert_eq!(
        fs::metadata(first.join("workspaces/ws/keep.bin"))
            .expect("workspace")
            .len(),
        32
    );
    let (status, _) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(status["root_id"], replaced["root_id"]);
}

#[test]
fn use_validates_a_root_before_switching() {
    let (directory, config, first) = setup("root-use");
    let first_json = init_root(&config, directory.path(), &first);
    let second = directory.path().join("second");
    let output = run_kit(
        &config,
        directory.path(),
        &["root", "init", path_str(&second), "--replace", "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    let output = run_kit(
        &config,
        directory.path(),
        &["root", "use", path_str(&first), "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "root use: {output:?}");
    let used = stdout_json(&output);
    assert_eq!(used["root_id"], first_json["root_id"]);
    let (status, _) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(status["root_id"], first_json["root_id"]);

    // A directory without a manifest is not a root; settings stay unchanged.
    let plain = directory.path().join("plain");
    fs::create_dir_all(&plain).expect("create plain dir");
    let settings_before = fs::read(&config).expect("read config");
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "use", path_str(&plain), "--json"],
    );
    assert_eq!(code, Some(3));
    assert!(
        error_text(&json).contains("missing reinforce-root.toml"),
        "{json}"
    );
    assert_eq!(fs::read(&config).expect("read config"), settings_before);

    // A manifest that is not TOML is rejected with the file name.
    let broken = directory.path().join("broken");
    fs::create_dir_all(&broken).expect("create broken dir");
    fs::write(broken.join("reinforce-root.toml"), b"this is not toml [")
        .expect("write broken manifest");
    let (json, code) = run_json(
        &config,
        directory.path(),
        &["root", "use", path_str(&broken), "--json"],
    );
    assert_eq!(code, Some(3));
    assert!(
        error_text(&json).contains("not a valid root manifest"),
        "{json}"
    );
}

#[test]
fn a_missing_root_fails_without_creating_anything() {
    let (directory, config, root) = setup("root-missing");
    init_root(&config, directory.path(), &root);
    // Simulate an unplugged drive: the configured path is gone.
    let detached = directory.path().join("detached");
    fs::rename(&root, &detached).expect("move root away");
    let settings_before = fs::read(&config).expect("read config");
    let tree_before = tree_snapshot(directory.path());

    for args in [
        vec!["root", "status", "--json"],
        vec!["root", "show", "--json"],
        vec!["gc", "--json"],
        vec!["gc", "--yes", "--json"],
    ] {
        let output = run_kit(&config, directory.path(), &args);
        assert_eq!(output.status.code(), Some(3), "{args:?}: {output:?}");
        assert_eq!(
            tree_snapshot(directory.path()),
            tree_before,
            "{args:?} must not touch the tree"
        );
        assert_eq!(fs::read(&config).expect("config"), settings_before);
    }

    // Doctor reports the problem instead of failing, and still writes nothing.
    let output = run_kit(&config, directory.path(), &["doctor", "--json"]);
    assert_eq!(output.status.code(), Some(0), "doctor: {output:?}");
    let doctor = stdout_json(&output);
    assert!(
        doctor["facts"]["root"]["problem"]
            .as_str()
            .expect("problem")
            .contains("not available"),
        "a missing drive is named as such: {doctor}"
    );
    assert_eq!(doctor["facts"]["root"]["available_bytes"], Value::Null);
    assert_eq!(tree_snapshot(directory.path()), tree_before);

    // The message distinguishes a missing drive from a different root.
    let output = run_kit(&config, directory.path(), &["root", "status", "--json"]);
    let json = stdout_json(&output);
    assert!(error_text(&json).contains("not available"), "{json}");
    assert!(!error_text(&json).contains("different root"), "{json}");
}

#[test]
fn a_different_root_at_the_same_path_is_named_as_such() {
    let (directory, config, root) = setup("root-mismatch");
    init_root(&config, directory.path(), &root);
    let manifest_path = root.join("reinforce-root.toml");
    let manifest = fs::read_to_string(&manifest_path).expect("read manifest");
    let replaced: Vec<String> = manifest
        .lines()
        .map(|line| {
            if line.starts_with("root_id = ") {
                "root_id = \"019b76da-a800-7236-9870-03d5e6dcb9e2\"".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect();
    fs::write(&manifest_path, replaced.join("\n") + "\n").expect("write manifest");
    let tree_before = tree_snapshot(directory.path());

    let (json, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(code, Some(3));
    let text = error_text(&json);
    assert!(text.contains("different root"), "{text}");
    assert!(
        text.contains("019b76da-a800-7236-9870-03d5e6dcb9e2"),
        "{text}"
    );
    assert_eq!(tree_snapshot(directory.path()), tree_before);

    let (_, code) = run_json(&config, directory.path(), &["gc", "--json"]);
    assert_eq!(code, Some(3));
    assert_eq!(tree_snapshot(directory.path()), tree_before);
}

#[test]
fn status_measures_sections_without_following_links() {
    let (directory, config, root) = setup("root-status");
    init_root(&config, directory.path(), &root);
    write_sized(&root.join("cache/a.bin"), 100);
    write_sized(&root.join("workspaces/ws/keep.bin"), 50);
    write_sized(&root.join("logs/run.log"), 7);

    let external = directory.path().join("external");
    write_sized(&external.join("big.bin"), 1000);
    link_dir(&external, &root.join("cache/external"));

    let (json, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(code, Some(0), "{json}");
    let names: Vec<&str> = json["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .map(|section| section["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        [
            "engines",
            "runtimes",
            "models",
            "cache",
            "workspaces",
            "logs",
            "tmp",
            "home"
        ]
    );
    let cache = section(&json, "cache");
    assert_eq!(cache["files"], 1, "only the regular file counts: {json}");
    assert_eq!(cache["links"], 1);
    assert_eq!(
        cache["bytes"], 100,
        "bytes behind the link are not counted: {json}"
    );
    assert_eq!(section(&json, "workspaces")["bytes"], 50);
    assert_eq!(section(&json, "logs")["bytes"], 7);

    let filesystem = &json["filesystem"];
    #[cfg(unix)]
    {
        assert_eq!(filesystem["symlink"], "supported");
        assert_eq!(filesystem["hardlink"], "supported");
        assert_eq!(filesystem["exec_permission"], "supported");
        assert_eq!(filesystem["engines_usable"], true);
        assert_eq!(filesystem["runtimes_usable"], true);
    }
    #[cfg(windows)]
    {
        let symlink = filesystem["symlink"].as_str().expect("symlink");
        assert!(
            symlink == "supported" || symlink == "permission_denied",
            "unexpected symlink state: {symlink}"
        );
        assert_eq!(filesystem["exec_permission"], "not_applicable");
        assert_eq!(
            filesystem["engines_usable"], true,
            "Windows never blocks engines on a symlink privilege: {json}"
        );
    }
    assert!(
        filesystem["case_sensitive"].is_boolean(),
        "case sensitivity is measured: {json}"
    );

    // The capability probe must clean up after itself.
    let mut entries: Vec<String> = fs::read_dir(&root)
        .expect("read root")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        [
            "cache",
            "engines",
            "home",
            "logs",
            "models",
            "reinforce-root.toml",
            "runtimes",
            "tmp",
            "workspaces"
        ],
        "the probe left something behind"
    );
}

#[cfg(unix)]
#[test]
fn a_read_only_root_cannot_be_probed_and_blocks_engines() {
    use std::os::unix::fs::PermissionsExt;

    let (directory, config, root) = setup("root-readonly");
    init_root(&config, directory.path(), &root);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).expect("make root read-only");
    let (json, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))
        .expect("restore root permissions");
    assert_eq!(code, Some(0), "status still reports what it can: {json}");
    let filesystem = &json["filesystem"];
    assert_eq!(
        filesystem["engines_usable"], false,
        "an unprobeable filesystem cannot host engines: {json}"
    );
    assert_eq!(filesystem["runtimes_usable"], false);
    assert!(
        filesystem["note"]
            .as_str()
            .expect("note")
            .contains("cannot probe filesystem capabilities"),
        "{json}"
    );
    assert_eq!(
        fs::read_dir(&root).expect("root").count(),
        9,
        "a failed probe leaves nothing behind"
    );
}

#[test]
fn gc_is_a_dry_run_by_default_and_only_touches_cache_and_tmp() {
    let (directory, config, root) = setup("root-gc");
    init_root(&config, directory.path(), &root);
    write_sized(&root.join("cache/one.bin"), 100);
    write_sized(&root.join("cache/nested/two.bin"), 25);
    write_sized(&root.join("tmp/scratch.bin"), 10);
    write_sized(&root.join("workspaces/ws/keep.bin"), 50);
    write_sized(&root.join("models/model.bin"), 40);
    write_sized(&root.join("engines/engine.bin"), 30);
    write_sized(&root.join("runtimes/runtime.bin"), 20);
    write_sized(&root.join("logs/run.log"), 5);
    write_sized(&root.join("home/home.txt"), 3);

    let (before, _) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    let (dry, code) = run_json(&config, directory.path(), &["gc", "--json"]);
    assert_eq!(code, Some(0), "{dry}");
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["bytes"], 135, "planned bytes: {dry}");
    let items = dry["items"].as_array().expect("items");
    let paths: Vec<&str> = items
        .iter()
        .map(|item| item["path"].as_str().expect("path"))
        .collect();
    assert_eq!(
        paths,
        ["cache/nested", "cache/one.bin", "tmp/scratch.bin"],
        "sorted, root-relative item list: {dry}"
    );
    assert_eq!(items[0]["kind"], "directory");
    assert_eq!(items[0]["bytes"], 25);
    // Dry run changed nothing.
    assert!(root.join("cache/one.bin").is_file());
    assert!(root.join("tmp/scratch.bin").is_file());

    let (deleted, code) = run_json(&config, directory.path(), &["gc", "--yes", "--json"]);
    assert_eq!(code, Some(0), "{deleted}");
    assert_eq!(deleted["dry_run"], false);
    assert_eq!(deleted["items"].as_array().expect("items").len(), 3);
    assert_eq!(
        fs::read_dir(root.join("cache")).expect("cache").count(),
        0,
        "cache is empty"
    );
    assert_eq!(
        fs::read_dir(root.join("tmp")).expect("tmp").count(),
        0,
        "tmp is empty"
    );
    for kept in [
        "workspaces/ws/keep.bin",
        "models/model.bin",
        "engines/engine.bin",
        "runtimes/runtime.bin",
        "logs/run.log",
        "home/home.txt",
    ] {
        assert!(root.join(kept).is_file(), "{kept} must survive gc");
    }
    for item in deleted["items"].as_array().expect("items") {
        let path = item["path"].as_str().expect("path");
        assert!(
            path.starts_with("cache/") || path.starts_with("tmp/"),
            "gc reported a protected path: {path}"
        );
    }

    // Re-running converges to an empty plan.
    let (again, code) = run_json(&config, directory.path(), &["gc", "--yes", "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(again["items"].as_array().expect("items").len(), 0);
    assert_eq!(again["bytes"], 0);

    // Workspace bytes are unchanged.
    let (after, _) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(
        section(&after, "workspaces")["bytes"],
        section(&before, "workspaces")["bytes"]
    );
    assert_eq!(section(&after, "workspaces")["files"], 1);
}

#[test]
fn gc_removes_links_without_following_them() {
    let (directory, config, root) = setup("root-gc-link");
    init_root(&config, directory.path(), &root);
    let external = directory.path().join("external");
    write_sized(&external.join("big.bin"), 1000);
    link_dir(&external, &root.join("cache/external"));

    let (json, code) = run_json(&config, directory.path(), &["gc", "--yes", "--json"]);
    assert_eq!(code, Some(0), "{json}");
    let items = json["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["path"], "cache/external");
    assert_eq!(items[0]["kind"], "link");
    assert_eq!(
        items[0]["bytes"], 0,
        "a link reports no bytes: it is not followed"
    );
    assert!(
        external.join("big.bin").is_file(),
        "the link target must survive"
    );
    assert_eq!(
        fs::metadata(external.join("big.bin")).expect("big").len(),
        1000
    );
    assert_eq!(fs::read_dir(root.join("cache")).expect("cache").count(), 0);
}

#[test]
fn gc_refuses_a_cache_or_tmp_that_is_a_link() {
    let (directory, config, root) = setup("root-gc-section-link");
    init_root(&config, directory.path(), &root);
    let external = directory.path().join("external");
    write_sized(&external.join("big.bin"), 1000);

    fs::remove_dir(root.join("cache")).expect("remove cache");
    link_dir(&external, &root.join("cache"));
    let (json, code) = run_json(&config, directory.path(), &["gc", "--yes", "--json"]);
    assert_eq!(code, Some(3), "a linked cache is refused: {json}");
    assert!(error_text(&json).contains("symbolic link"), "{json}");
    assert!(external.join("big.bin").is_file());

    // `root status` reports the linked section instead of following it.
    let (status, _) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    let cache = section(&status, "cache");
    assert_eq!(cache["linked"], true);
    assert_eq!(cache["bytes"], 0);

    unlink_dir(&root.join("cache"));
    fs::create_dir(root.join("cache")).expect("restore cache");
    fs::remove_dir(root.join("tmp")).expect("remove tmp");
    link_dir(&external, &root.join("tmp"));
    let (json, code) = run_json(&config, directory.path(), &["gc", "--json"]);
    assert_eq!(code, Some(3), "a linked tmp is refused: {json}");
    assert!(error_text(&json).contains("symbolic link"), "{json}");
}

#[test]
fn broken_settings_are_reported() {
    let directory = tempdir("root-config-broken");
    let config = directory.path().join("config.toml");
    let empty = directory.path().join("empty");
    fs::create_dir_all(&empty).expect("create cwd");

    let output = run_kit(&config, &empty, &["root", "status", "--json"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        error_text(&json).contains("no root directory is configured"),
        "{json}"
    );

    let cases = [
        (
            "format = 1\nroot = \"/nowhere\"\nroot_id = \"019b76da-a800-7236-9870-03d5e6dcb9e2\"\ncolor = \"red\"\n",
            "unknown field",
        ),
        (
            "format = 2\nroot = \"/nowhere\"\nroot_id = \"019b76da-a800-7236-9870-03d5e6dcb9e2\"\n",
            "unsupported config format",
        ),
        (
            "format = 1\nroot = \"/nowhere\"\nroot_id = \"not-a-uuid\"\n",
            "root_id",
        ),
        (
            "format = 1\nroot = \"\"\nroot_id = \"019b76da-a800-7236-9870-03d5e6dcb9e2\"\n",
            "root path is empty",
        ),
    ];
    for (body, expected) in cases {
        fs::write(&config, body).expect("write config");
        let (json, code) = run_json(&config, &empty, &["root", "status", "--json"]);
        assert_eq!(code, Some(3), "{body}");
        assert!(
            error_text(&json).contains(expected),
            "{expected} missing from {json}"
        );
    }
    assert!(!empty.join("cache").exists(), "no directory is created");
}

#[test]
fn broken_root_manifests_are_reported() {
    let (directory, config, root) = setup("root-manifest-broken");
    init_root(&config, directory.path(), &root);
    let manifest_path = root.join("reinforce-root.toml");
    let original = fs::read_to_string(&manifest_path).expect("read manifest");
    let root_id = original
        .lines()
        .find_map(|line| line.strip_prefix("root_id = \"")?.strip_suffix('"'))
        .expect("root id in the manifest")
        .to_owned();

    fs::write(&manifest_path, b"format = 1\nroot_id = [\n").expect("write manifest");
    let (json, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(code, Some(3));
    assert!(
        error_text(&json).contains("not a valid root manifest"),
        "{json}"
    );

    fs::write(
        &manifest_path,
        format!("format = 2\nroot_id = \"{root_id}\"\ncreated_at = \"2026-01-01T00:00:00Z\"\n"),
    )
    .expect("write manifest");
    let (json, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(code, Some(3));
    assert!(
        error_text(&json).contains("unsupported root format"),
        "{json}"
    );

    fs::write(
        &manifest_path,
        format!("format = 1\nroot_id = \"{root_id}\"\ncreated_at = \"yesterday\"\n"),
    )
    .expect("write manifest");
    let (json, code) = run_json(&config, directory.path(), &["root", "status", "--json"]);
    assert_eq!(code, Some(3));
    assert!(error_text(&json).contains("RFC3339"), "{json}");
}
