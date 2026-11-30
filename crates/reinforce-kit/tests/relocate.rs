//! Moving a root directory: identity check, settings update, environment
//! rebuild and the promise that data is never touched.

mod support;

use std::fs;

use reinforce_kit::root::Root;

use support::{library_root, stdout_json, tempdir};

fn stored_config(path: &std::path::Path) -> toml::Value {
    let text = fs::read_to_string(path).expect("read settings");
    toml::from_str(&text).expect("parse settings")
}

fn workspace_marker(root: &Root) -> std::path::PathBuf {
    let path = root.path.join("workspaces").join("demo").join("note.toml");
    fs::create_dir_all(path.parent().expect("parent")).expect("create workspace");
    fs::write(&path, b"format = 1\n").expect("write workspace file");
    path
}

fn model_marker(root: &Root) -> std::path::PathBuf {
    let path = root.path.join("models").join("mineru").join("weights.bin");
    fs::create_dir_all(path.parent().expect("parent")).expect("create model dir");
    fs::write(&path, vec![7u8; 128]).expect("write model file");
    path
}

#[test]
fn relocate_adopts_the_moved_root_and_keeps_data() {
    let directory = tempdir("relocate");
    let config = directory.path().join("config.toml");
    let old = directory.path().join("root 中文 'q'");
    let new = directory.path().join("moved 中文 'q'");
    let root = library_root(&config, directory.path(), &old);
    let root_id = root.root_id;
    let _workspace = workspace_marker(&root);
    let model = model_marker(&root);
    drop(root);

    fs::rename(&old, &new).expect("move the root");

    let moved = Root::open_at(&new, Some(root_id)).expect("the moved root keeps its id");
    assert_eq!(moved.root_id, root_id);

    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "root", "relocate", new.to_str().expect("path")],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["root"], new.display().to_string());
    assert_eq!(json["root_id"], root_id.to_string());
    assert_eq!(json["failed"], 0);

    let stored = stored_config(&config);
    assert_eq!(
        stored["root"].as_str().expect("root"),
        moved.path.display().to_string()
    );
    assert_eq!(
        stored["root_id"].as_str().expect("root_id"),
        root_id.to_string()
    );
    // The moved paths are the same files under the new prefix.
    assert!(new.join("workspaces/demo/note.toml").is_file());
    assert!(new.join("models/mineru/weights.bin").is_file());
    assert_eq!(
        fs::read(new.join("models/mineru/weights.bin")).expect("read model"),
        vec![7u8; 128]
    );
    let _ = model;
}

#[test]
fn relocate_refuses_a_different_root_id() {
    let directory = tempdir("relocate-id");
    let config = directory.path().join("config.toml");
    let old = directory.path().join("root");
    let new = directory.path().join("other");
    let root = library_root(&config, directory.path(), &old);
    drop(root);

    // A root created elsewhere has its own id; copying it here must not be
    // accepted as the configured root.
    let other_config = directory.path().join("other-config.toml");
    let other = directory.path().join("other-root");
    library_root(&other_config, directory.path(), &other);
    fs::rename(&other, &new).expect("move the other root");

    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "root", "relocate", new.to_str().expect("path")],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("different root"),
        "{json}"
    );
    let stored = stored_config(&config);
    assert_eq!(
        stored["root"].as_str().expect("root"),
        old.display().to_string()
    );
}

#[test]
fn relocate_requires_a_configured_root() {
    let directory = tempdir("relocate-none");
    let config = directory.path().join("config.toml");
    let target = directory.path().join("root");
    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "root", "relocate", target.to_str().expect("path")],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("nothing to relocate"),
        "{json}"
    );
}

#[test]
fn relocate_retries_the_rebuild_on_the_current_path() {
    let directory = tempdir("relocate-same");
    let config = directory.path().join("config.toml");
    let current = directory.path().join("root");
    library_root(&config, directory.path(), &current);
    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "root",
            "relocate",
            current.to_str().expect("path"),
        ],
    );
    // Re-running on the active path is the documented retry, not a usage error.
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["retried"], true, "{json}");
    assert_eq!(json["failed"], 0);
}

#[test]
#[cfg(unix)]
fn relocate_rebuilds_environments_offline_from_their_recorded_lock() {
    use reinforce_kit::fetch::HttpPolicy;
    use reinforce_kit::python;
    use reinforce_kit::tool::{self, Consent, PlatformSource};
    use support::{TestResponse, TestServer, sha256_hex};

    let directory = tempdir("relocate-env");
    let config = directory.path().join("config.toml");
    let old = directory.path().join("root");
    let new = directory.path().join("moved");
    let root = library_root(&config, directory.path(), &old);

    // A fake uv that only needs to create the interpreter and accept the sync.
    let script = br#"#!/bin/sh
case "$1" in
  venv)
    for last; do :; done
    mkdir -p "$last/bin" "$last/lib/python3.12/site-packages"
    printf '#!/bin/sh\nexit 0\n' > "$last/bin/python"
    chmod +x "$last/bin/python"
    exit 0
    ;;
  pip)
    exit 0
    ;;
esac
exit 2
"#;
    let archive = support::zip(&[("uv", script.as_slice())]);
    let server = TestServer::start(vec![(
        "/uv.zip".to_owned(),
        TestResponse::ok(archive.clone()),
    )]);
    let uv = tool::find("uv").expect("uv is pinned");
    let source = PlatformSource {
        target: "test-target",
        archive: "uv-fake.zip",
        url: Box::leak(format!("{}/uv.zip", server.url).into_boxed_str()),
        sha256: Box::leak(sha256_hex(&archive).into_boxed_str()),
        size: archive.len() as u64,
    };
    tool::install_from(
        &root,
        uv,
        &source,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect("install fake uv");
    support::align_install_record(&root, uv);

    let lock = directory.path().join("requirements.txt");
    let lock_bytes = b"demo-package==1.0.0 --hash=sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
    fs::write(&lock, lock_bytes).expect("write lock");
    let built = python::install(&root, "demo", &lock, "3.12.9", Consent::Granted)
        .expect("build the environment");
    assert!(built.path.ends_with("demo"));
    let env_dir = root.path.join("engines").join("demo");
    assert!(env_dir.join("bin/python").is_file());
    drop(root);

    fs::rename(&old, &new).expect("move the root");
    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "root", "relocate", new.to_str().expect("path")],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["environments"][0]["name"], "demo");
    assert_eq!(json["environments"][0]["rebuilt"], true, "{json}");
    assert_eq!(json["failed"], 0);
    assert!(new.join("engines/demo/bin/python").is_file());
    assert!(new.join("engines/demo/environment.toml").is_file());
    assert!(new.join("engines/demo/requirements.lock").is_file());
}
