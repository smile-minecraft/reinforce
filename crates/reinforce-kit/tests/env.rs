//! Python environment commands, driven end to end with a fake `uv` archive so
//! the test suite never downloads a wheel.

mod support;

use std::fs;
use std::path::Path;

#[cfg(unix)]
use reinforce_kit::fetch::HttpPolicy;
#[cfg(unix)]
use reinforce_kit::root::Root;
#[cfg(unix)]
use reinforce_kit::tool::{self, Consent, PlatformSource};

#[cfg(unix)]
use support::{TestResponse, TestServer, sha256_hex};
use support::{library_root, stdout_json, tempdir};

#[cfg(unix)]
const FAKE_UV: &[u8] = br#"#!/bin/sh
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

#[cfg(unix)]
const FAILING_UV: &[u8] = br#"#!/bin/sh
if [ "$1" = "venv" ]; then
  for last; do :; done
  mkdir -p "$last/bin"
  printf '#!/bin/sh\nexit 0\n' > "$last/bin/python"
  chmod +x "$last/bin/python"
  exit 0
fi
printf 'the lock cannot be resolved\n' >&2
exit 1
"#;

#[cfg(unix)]
fn install_fake_uv(root: &Root, bytes: &[u8]) -> TestServer {
    let archive = support::zip(&[("uv", bytes)]);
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
        root,
        uv,
        &source,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect("install the fake tool");
    support::align_install_record(root, uv);
    server
}

fn write_lock(path: &Path) -> Vec<u8> {
    let bytes = b"demo-package==1.0.0 --hash=sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n".to_vec();
    fs::write(path, &bytes).expect("write lock");
    bytes
}

#[test]
#[cfg(unix)]
fn a_hashed_lock_builds_an_environment_and_remove_deletes_only_it() {
    let directory = tempdir("env-build");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, FAKE_UV);
    let lock = directory.path().join("requirements.txt");
    write_lock(&lock);

    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "demo",
            "--lock",
            lock.to_str().expect("lock path"),
            "--python",
            "3.12.9",
            "--yes",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["name"], "demo");
    assert_eq!(json["python"], "3.12.9");
    assert_eq!(json["packages"], 1);
    assert!(
        root.path
            .join("engines")
            .join("demo")
            .join("bin/python")
            .is_file()
    );
    assert!(
        root.path
            .join("engines")
            .join("demo")
            .join("environment.toml")
            .is_file()
    );

    let listed = support::run_kit(&config, directory.path(), &["--json", "env", "list"]);
    assert_eq!(listed.status.code(), Some(0), "{listed:?}");
    let json = stdout_json(&listed);
    assert_eq!(json["environments"][0]["name"], "demo");
    assert_eq!(json["environments"][0]["python_present"], true);

    let removed = support::run_kit(
        &config,
        directory.path(),
        &["--json", "env", "remove", "demo"],
    );
    assert_eq!(removed.status.code(), Some(0), "{removed:?}");
    assert!(!root.path.join("engines").join("demo").exists());
}

#[test]
#[cfg(unix)]
fn a_failed_sync_leaves_no_environment_behind() {
    let directory = tempdir("env-failure");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, FAILING_UV);
    let lock = directory.path().join("requirements.txt");
    write_lock(&lock);
    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "demo",
            "--lock",
            lock.to_str().expect("lock path"),
            "--python",
            "3.12.9",
            "--yes",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("the lock cannot be resolved"),
        "{json}"
    );
    assert!(!root.path.join("engines").join("demo").exists());
    let leftovers: Vec<String> = fs::read_dir(root.path.join("engines"))
        .expect("engines exists")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "uv-tools")
        .collect();
    assert!(leftovers.is_empty(), "staging left behind: {leftovers:?}");
}

#[test]
fn a_lock_without_hashes_is_a_usage_error() {
    let directory = tempdir("env-lock");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let _root = library_root(&config, directory.path(), &root_path);
    let lock = directory.path().join("requirements.txt");
    fs::write(&lock, b"demo-package==1.0.0\n").expect("write lock");
    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "demo",
            "--lock",
            lock.to_str().expect("lock path"),
            "--python",
            "3.12.9",
            "--yes",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("no SHA-256 hash"),
        "{json}"
    );
}

#[test]
fn installing_without_consent_is_refused_before_uv_runs() {
    let directory = tempdir("env-consent");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let lock = directory.path().join("requirements.txt");
    write_lock(&lock);
    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "demo",
            "--lock",
            lock.to_str().expect("lock path"),
            "--python",
            "3.12.9",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.path.join("engines").join("demo").exists());
}

#[test]
fn an_invalid_environment_name_is_a_usage_error() {
    let directory = tempdir("env-name");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let _root = library_root(&config, directory.path(), &root_path);
    let lock = directory.path().join("requirements.txt");
    write_lock(&lock);
    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "../escape",
            "--lock",
            lock.to_str().expect("lock path"),
            "--python",
            "3.12.9",
            "--yes",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}
