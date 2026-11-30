//! Regression tests for the security boundary: what a sandboxed run may write,
//! which executable is used, how a finished child's tree is cleaned up, where
//! models live and what `gc` keeps.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reinforce_kit::fetch::HttpPolicy;
use reinforce_kit::root::Root;
#[cfg(unix)]
use reinforce_kit::sandbox::Isolation;
use reinforce_kit::sandbox::Sandbox;
use reinforce_kit::tool::{self, Consent, PlatformSource};

use support::{TestResponse, TestServer, library_root, sha256_hex, stdout_json, tempdir};

/// On macOS a sandbox always exists; CI sets the variable so Linux must prove
/// bwrap works instead of accepting the two-branch fallback.
#[cfg(unix)]
fn sandbox_is_required() -> bool {
    cfg!(target_os = "macos")
        || std::env::var("REINFORCE_KIT_REQUIRE_SANDBOX").as_deref() == Ok("1")
}

fn install_fake_uv(root: &Root, files: &[(&str, &[u8])]) -> TestServer {
    let archive = support::zip(files);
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

#[cfg(unix)]
fn write_probe_script() -> Vec<u8> {
    let version = tool::find("uv").expect("uv is pinned").version;
    format!(
        r#"#!/bin/sh
root=$(cd "$HOME/../../.." && pwd)
probe() {{
  if printf x > "$1" 2>/dev/null; then echo "WROTE $2"; else echo "DENIED $2"; fi
}}
probe "$root/runtimes/uv/{version}/uv" runtime
probe "$root/reinforce-root.toml" manifest
probe "$root/engines/probe" engines
probe "$root/workspaces/probe" workspaces
printf x > ./cwd-ok && echo CWD_OK
printf x > "$HOME/home-ok" && echo HOME_OK
"#
    )
    .into_bytes()
}

#[test]
#[cfg(unix)]
fn an_offline_run_may_only_write_its_own_directory() {
    let directory = tempdir("safety-offline-write");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let script = write_probe_script();
    let _server = install_fake_uv(&root, &[("uv", &script)]);

    let measured =
        Sandbox::detect_with(&root, Path::new(env!("CARGO_BIN_EXE_reinforce-kit"))).isolation();
    if measured != Isolation::Sandboxed {
        assert!(
            !sandbox_is_required(),
            "this machine must provide a sandbox for the offline write test: {}",
            root.path.display()
        );
        return;
    }

    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "tool", "run", "uv", "--offline", "--"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["isolation"], "sandboxed", "{json}");
    let stdout = json["stdout"].as_str().expect("stdout");
    for denied in ["runtime", "manifest", "engines", "workspaces"] {
        assert!(
            stdout.contains(&format!("DENIED {denied}")),
            "{denied} was writable inside the sandbox:\n{stdout}"
        );
    }
    assert!(stdout.contains("CWD_OK"), "{stdout}");
    assert!(stdout.contains("HOME_OK"), "{stdout}");

    // The pinned uv is still intact, so verification keeps passing.
    let verify = support::run_kit(
        &config,
        directory.path(),
        &["--json", "tool", "verify", "uv"],
    );
    assert_eq!(verify.status.code(), Some(0), "{verify:?}");
}

#[test]
#[cfg(unix)]
fn only_the_pinned_uv_version_is_executed() {
    let directory = tempdir("safety-pinned");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, &[("uv", b"#!/bin/sh\nprintf 'pinned\\n'\n")]);

    let imposter_dir = root.path.join("runtimes/uv/9.9.9");
    fs::create_dir_all(&imposter_dir).expect("create imposter directory");
    let marker = root.path.join("home/imposter-ran");
    fs::write(
        imposter_dir.join("uv"),
        format!(
            "#!/bin/sh\nprintf x > '{}'\nprintf 'imposter\\n'\n",
            marker.display()
        ),
    )
    .expect("write imposter");

    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "tool", "run", "uv", "--"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    let stdout = json["stdout"].as_str().expect("stdout");
    assert!(stdout.contains("pinned"), "{stdout}");
    assert!(!stdout.contains("imposter"), "{stdout}");
    assert!(!marker.exists(), "the unpinned version was executed");
}

#[test]
#[cfg(unix)]
fn a_non_zero_child_exit_becomes_exit_one_with_its_code_in_json() {
    let directory = tempdir("safety-exit-code");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, &[("uv", b"#!/bin/sh\nexit 7\n")]);
    let output = support::run_kit(
        &config,
        directory.path(),
        &["--json", "tool", "run", "uv", "--"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["exit_code"], 7);
    assert_eq!(json["ok"], false);
}

#[cfg(unix)]
fn background_script(marker: &Path) -> Vec<u8> {
    format!(
        "#!/bin/sh\n(sleep 3; printf x > '{}') &\nsleep 0.5\nexit 0\n",
        marker.display()
    )
    .into_bytes()
}

#[cfg(windows)]
fn background_script(marker: &Path) -> Vec<u8> {
    format!(
        "@echo off\r\nstart /B \"\" \"{}\"\r\nexit /b 0\r\n",
        marker.with_extension("bg.bat").display()
    )
    .into_bytes()
}

fn background_grandchild(marker: &Path) {
    #[cfg(windows)]
    {
        let path = marker.with_extension("bg.bat");
        fs::write(
            &path,
            format!(
                "@echo off\r\nping -n 4 127.0.0.1 >nul\r\necho x > \"{}\"\r\n",
                marker.display()
            ),
        )
        .expect("write grandchild");
    }
    #[cfg(unix)]
    let _ = marker;
}

fn background_command(root: &Root, marker: &Path) -> (PathBuf, Vec<String>) {
    #[cfg(unix)]
    {
        let path = root.path.join("home").join("background.sh");
        fs::write(&path, background_script(marker)).expect("write script");
        (PathBuf::from("/bin/sh"), vec![path.display().to_string()])
    }
    #[cfg(windows)]
    {
        background_grandchild(marker);
        let path = root.path.join("home").join("background.bat");
        fs::write(&path, background_script(marker)).expect("write script");
        (
            PathBuf::from(std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_owned())),
            vec!["/C".to_owned(), path.display().to_string()],
        )
    }
}

#[test]
fn a_child_that_exits_cleanly_leaves_no_background_process() {
    let directory = tempdir("safety-background");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let marker = root.path.join("marker-from-grandchild");
    background_grandchild(&marker);
    let (program, args) = background_command(&root, &marker);
    let sandbox = Sandbox::redirected("runner test");
    let outcome = reinforce_kit::runner::run(
        &root,
        &sandbox,
        &reinforce_kit::runner::RunSpec::new(
            program,
            args,
            "background".to_owned(),
            Duration::from_secs(10),
            false,
        ),
    )
    .expect("run");
    assert!(outcome.success, "{outcome:?}");
    assert!(!outcome.timed_out);
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !marker.exists(),
        "a background descendant survived a clean exit: {}",
        marker.display()
    );
}

#[test]
fn models_live_under_models_and_gc_keeps_the_uv_cache_for_environments() {
    let directory = tempdir("safety-models");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    #[cfg(unix)]
    let script: Vec<u8> = {
        let mut text = String::from("#!/bin/sh\n");
        for (name, path) in [
            ("HF_HOME", "huggingface"),
            ("MODELSCOPE_CACHE", "modelscope"),
            ("MINERU_HOME", "mineru"),
        ] {
            text.push_str(&format!(
                "printf x > \"${name}/model.bin\" || exit 1\necho wrote-{path}\n"
            ));
        }
        text.into_bytes()
    };
    #[cfg(unix)]
    let _server = install_fake_uv(&root, &[("uv", &script)]);
    #[cfg(windows)]
    let _server = {
        // Only a real executable is accepted as the pinned uv, so the fake tool
        // is a copy of cmd.exe driven by a batch file.
        let system_root = std::env::var("SystemRoot").expect("SystemRoot");
        let cmd = std::fs::read(PathBuf::from(system_root).join("System32").join("cmd.exe"))
            .expect("read cmd.exe");
        install_fake_uv(&root, &[("uv.exe", &cmd)])
    };
    #[cfg(windows)]
    let batch = {
        let path = directory.path().join("models.bat");
        fs::write(
            &path,
            "@echo off\r\necho x > \"%HF_HOME%\\model.bin\"\r\necho x > \"%MODELSCOPE_CACHE%\\model.bin\"\r\necho x > \"%MINERU_HOME%\\model.bin\"\r\n",
        )
        .expect("write batch file");
        path
    };

    #[cfg(unix)]
    let run_args: Vec<String> = vec![
        "--json".to_owned(),
        "tool".to_owned(),
        "run".to_owned(),
        "uv".to_owned(),
        "--".to_owned(),
    ];
    #[cfg(windows)]
    let run_args: Vec<String> = vec![
        "--json".to_owned(),
        "tool".to_owned(),
        "run".to_owned(),
        "uv".to_owned(),
        "--".to_owned(),
        "/C".to_owned(),
        batch.display().to_string(),
    ];
    let run_refs: Vec<&str> = run_args.iter().map(String::as_str).collect();
    let output = support::run_kit(&config, directory.path(), &run_refs);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    for directory in ["huggingface", "modelscope", "mineru"] {
        assert!(
            root.path
                .join("models")
                .join(directory)
                .join("model.bin")
                .is_file(),
            "the model cache escaped models/: {directory}"
        );
    }

    // An engine environment makes cache/uv the only source for a rebuild.
    let engines = root.path.join("engines/demo");
    fs::create_dir_all(&engines).expect("create engine");
    fs::write(
        engines.join("environment.toml"),
        b"format = 1\nname = \"demo\"\npython = \"3.12.9\"\nuv_version = \"0.13.10\"\nlock_sha256 = \"x\"\npackages = 0\ncreated_at = \"2026-01-01T00:00:00Z\"\n",
    )
    .expect("write environment manifest");
    fs::create_dir_all(root.path.join("cache/uv")).expect("create uv cache");
    fs::write(root.path.join("cache/uv/marker"), b"x").expect("write cache marker");

    let kept = support::run_kit(&config, directory.path(), &["--json", "gc", "--yes"]);
    assert_eq!(kept.status.code(), Some(0), "{kept:?}");
    let json = stdout_json(&kept);
    assert!(
        json["retained"]
            .as_array()
            .expect("retained list")
            .iter()
            .any(|entry| entry["path"] == "cache/uv"),
        "{json}"
    );
    assert!(root.path.join("cache/uv/marker").is_file());

    let cleared = support::run_kit(
        &config,
        directory.path(),
        &["--json", "gc", "--yes", "--include-uv-cache"],
    );
    assert_eq!(cleared.status.code(), Some(0), "{cleared:?}");
    assert!(!root.path.join("cache/uv/marker").exists());
    assert!(root.path.join("models/mineru/model.bin").is_file());
}

#[test]
#[cfg(unix)]
fn a_multiline_hashed_lock_counts_requirements_and_rejects_missing_hashes() {
    let directory = tempdir("safety-lock");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(
        &root,
        &[(
            "uv",
            b"#!/bin/sh\nif [ \"$1\" = venv ]; then for last; do :; done; mkdir -p \"$last/bin\" \"$last/lib/python3.12/site-packages\"; printf '#!/bin/sh\\nexit 0\\n' > \"$last/bin/python\"; chmod +x \"$last/bin/python\"; fi\nexit 0\n",
        )],
    );
    let lock = directory.path().join("requirements.txt");
    fs::write(
        &lock,
        br#"# This file was autogenerated by uv via the following command:
#    uv pip compile requirements.in --generate-hashes
demo-package==1.0.0 \
    --hash=sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef \
    --hash=sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
other[extra]==2.0.0 ; python_version >= "3.9" \
    --hash=sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
"#,
    )
    .expect("write lock");
    let output = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "demo",
            "--lock",
            lock.to_str().expect("lock"),
            "--python",
            "3.12.9",
            "--yes",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["packages"], 2, "{json}");

    fs::write(
        &lock,
        b"demo-package==1.0.0 \\\n    --hash=sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\nother==2.0.0\n",
    )
    .expect("write bad lock");
    let rejected = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "env",
            "install",
            "demo2",
            "--lock",
            lock.to_str().expect("lock"),
            "--python",
            "3.12.9",
            "--yes",
        ],
    );
    assert_eq!(rejected.status.code(), Some(2), "{rejected:?}");
    let json = stdout_json(&rejected);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("other==2.0.0"),
        "{json}"
    );
}

#[test]
#[cfg(unix)]
fn relocate_retry_after_a_failed_rebuild_succeeds_on_the_same_path() {
    let directory = tempdir("safety-relocate");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    // An environment exists but uv is missing, so the rebuild fails.
    let engines = root.path.join("engines/demo");
    fs::create_dir_all(&engines).expect("create engine");
    let lock = b"demo==1.0.0 --hash=sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
    fs::write(engines.join("requirements.lock"), lock).expect("write lock");
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    use sha2::Digest as _;
    hasher.update(lock);
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    fs::write(
        engines.join("environment.toml"),
        format!(
            "format = 1\nname = \"demo\"\npython = \"3.12.9\"\nuv_version = \"0.13.10\"\nlock_sha256 = \"{digest}\"\npackages = 1\ncreated_at = \"2026-01-01T00:00:00Z\"\n"
        ),
    )
    .expect("write environment manifest");

    let failed = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "root",
            "relocate",
            root.path.to_str().expect("root"),
        ],
    );
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let json = stdout_json(&failed);
    assert_eq!(json["failed"], 1, "{json}");

    {
        let _server = install_fake_uv(
            &root,
            &[(
                "uv",
                b"#!/bin/sh\nif [ \"$1\" = venv ]; then for last; do :; done; mkdir -p \"$last/bin\" \"$last/lib/python3.12/site-packages\"; printf '#!/bin/sh\\nexit 0\\n' > \"$last/bin/python\"; chmod +x \"$last/bin/python\"; fi\nexit 0\n",
            )],
        );
    }

    let retried = support::run_kit(
        &config,
        directory.path(),
        &[
            "--json",
            "root",
            "relocate",
            root.path.to_str().expect("root"),
        ],
    );
    assert_eq!(retried.status.code(), Some(0), "{retried:?}");
    let json = stdout_json(&retried);
    assert_eq!(json["retried"], true, "{json}");
    assert_eq!(json["failed"], 0, "{json}");
}
