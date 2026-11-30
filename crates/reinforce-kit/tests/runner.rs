//! The child process runner: environment whitelist, redirected writes, real
//! process trees that must die on a deadline, bounded output, the offline gate
//! and the sandbox's own limits.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use reinforce_kit::fetch::HttpPolicy;
use reinforce_kit::root::Root;
use reinforce_kit::runner::{self, RunSpec};
use reinforce_kit::sandbox::{Isolation, Sandbox};
use reinforce_kit::tool::{self, Consent, PlatformSource};

use support::{TestResponse, TestServer, library_root, sha256_hex, stdout_json, tempdir};

/// Installs a fake `uv` whose bytes come from the test. The archive is a zip,
/// which every platform supports here.
fn install_fake_uv(root: &Root, name: &str, bytes: &[u8]) -> TestServer {
    let archive = support::zip(&[(name, bytes)]);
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
fn script_file() -> &'static str {
    "uv"
}

#[cfg(windows)]
fn script_file() -> &'static str {
    "uv.exe"
}

#[cfg(unix)]
fn env_dump_script() -> Vec<u8> {
    br#"#!/bin/sh
printf 'HOME=%s\n' "$HOME"
printf 'TMPDIR=%s\n' "$TMPDIR"
printf 'XDG_CACHE_HOME=%s\n' "$XDG_CACHE_HOME"
printf 'UV_CACHE_DIR=%s\n' "$UV_CACHE_DIR"
printf 'UV_PYTHON_PREFERENCE=%s\n' "$UV_PYTHON_PREFERENCE"
printf 'FAKE_TOKEN=%s\n' "${FAKE_TOKEN-unset}"
printf 'HTTPS_PROXY=%s\n' "${HTTPS_PROXY-unset}"
printf 'PYTHONPATH=%s\n' "${PYTHONPATH-unset}"
printf 'DYLD_FALLBACK=%s\n' "${DYLD_FALLBACK_LIBRARY_PATH-unset}"
printf 'LD_LIBRARY_PATH=%s\n' "${LD_LIBRARY_PATH-unset}"
printf 'SSH_AUTH_SOCK=%s\n' "${SSH_AUTH_SOCK-unset}"
printf 'VIRTUAL_ENV=%s\n' "${VIRTUAL_ENV-unset}"
mkdir -p "$HOME/w" "$TMPDIR/w" "$XDG_CACHE_HOME/w"
printf x > "$HOME/w/f"
printf x > "$TMPDIR/w/f"
printf x > "$XDG_CACHE_HOME/w/f"
"#
    .to_vec()
}

#[cfg(windows)]
fn windows_cmd() -> Vec<u8> {
    let system_root = std::env::var("SystemRoot").expect("SystemRoot is set on Windows");
    fs::read(PathBuf::from(system_root).join("System32").join("cmd.exe")).expect("read cmd.exe")
}

#[test]
#[cfg(unix)]
fn the_child_sees_only_the_whitelisted_environment_and_writes_inside_the_root() {
    let directory = tempdir("runner-env");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, script_file(), &env_dump_script());

    let output = support::kit()
        .env("REINFORCE_KIT_CONFIG", &config)
        .env("FAKE_TOKEN", "secret-token-value")
        .env("HTTPS_PROXY", "http://proxy.invalid:3128")
        .env("PYTHONPATH", "/custom/python")
        // A library search path is safe to set on the kit itself (unlike
        // `DYLD_INSERT_LIBRARIES`, which would make this process fail to load)
        // and still proves that the child does not inherit it.
        .env("DYLD_FALLBACK_LIBRARY_PATH", "/custom/dyld")
        .env("LD_LIBRARY_PATH", "/custom/ld")
        .env("SSH_AUTH_SOCK", "/tmp/agent.sock")
        .env("VIRTUAL_ENV", "/custom/venv")
        .args(["--json", "tool", "run", "uv", "--"])
        .output()
        .expect("run the tool");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    let stdout = json["stdout"].as_str().expect("stdout text");
    assert!(stdout.contains(&format!("HOME={}", root.path.join("home").display())));
    assert!(stdout.contains(&format!("TMPDIR={}", root.path.join("tmp").display())));
    assert!(stdout.contains(&format!(
        "XDG_CACHE_HOME={}",
        root.path.join("cache").join("xdg").display()
    )));
    // A plain run gets a cache inside its own directory so it cannot poison
    // what a later online install reads.
    let uv_cache = stdout
        .lines()
        .find_map(|line| line.strip_prefix("UV_CACHE_DIR="))
        .expect("UV_CACHE_DIR is set");
    assert!(uv_cache.ends_with("/uv-cache"), "{uv_cache}");
    assert!(
        Path::new(uv_cache).starts_with(root.path.join("tmp")),
        "the run cache must live under tmp/: {uv_cache}"
    );
    assert!(stdout.contains("UV_PYTHON_PREFERENCE=only-managed"));
    for secret in [
        "secret-token-value",
        "proxy.invalid",
        "/custom/python",
        "/custom/dyld",
        "/custom/ld",
        "agent.sock",
        "/custom/venv",
    ] {
        assert!(
            !stdout.contains(secret),
            "`{secret}` leaked into the child:\n{stdout}"
        );
        assert!(!json["stderr"].as_str().unwrap_or("").contains(secret));
    }
    for relative in ["home/w/f", "tmp/w/f", "cache/xdg/w/f"] {
        assert!(
            root.path.join(relative).is_file(),
            "{} was not written inside the root",
            root.path.join(relative).display()
        );
    }
}

#[test]
#[cfg(windows)]
fn the_child_sees_only_the_whitelisted_environment() {
    let directory = tempdir("runner-env");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, script_file(), &windows_cmd());

    let output = support::kit()
        .env("REINFORCE_KIT_CONFIG", &config)
        .env("FAKE_TOKEN", "secret-token-value")
        .env("HTTPS_PROXY", "http://proxy.invalid:3128")
        .env("PYTHONPATH", "/custom/python")
        .args(["--json", "tool", "run", "uv", "--", "/C", "set"])
        .output()
        .expect("run the tool");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    let stdout = json["stdout"]
        .as_str()
        .expect("stdout text")
        .to_ascii_lowercase();
    assert!(stdout.contains("home="));
    assert!(stdout.contains("tmp="));
    assert!(stdout.contains("uv_cache_dir="));
    assert!(stdout.contains("uv_python_preference=only-managed"));
    for secret in ["secret-token-value", "proxy.invalid", "/custom/python"] {
        assert!(!stdout.contains(secret), "`{secret}` leaked into the child");
    }
}

fn marker_script(marker: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        format!(
            "#!/bin/sh\n(sleep 3; printf x > '{}') &\nsleep 60\n",
            marker.display()
        )
        .into_bytes()
    }
    #[cfg(windows)]
    {
        // The grandchild is its own batch file so no nested quoting is needed.
        format!(
            "@echo off\r\nstart /B \"\" \"{}\"\r\nping -n 60 127.0.0.1 >nul\r\n",
            marker.with_extension("grandchild.bat").display()
        )
        .into_bytes()
    }
}

fn marker_command(root: &Root, marker: &Path) -> (PathBuf, Vec<String>) {
    #[cfg(unix)]
    {
        let path = root.path.join("home").join("tree.sh");
        fs::write(&path, marker_script(marker)).expect("write script");
        (PathBuf::from("/bin/sh"), vec![path.display().to_string()])
    }
    #[cfg(windows)]
    {
        let grandchild = marker.with_extension("grandchild.bat");
        fs::write(
            &grandchild,
            format!(
                "@echo off\r\nping -n 4 127.0.0.1 >nul\r\necho x > \"{}\"\r\n",
                marker.display()
            ),
        )
        .expect("write grandchild script");
        let script = root.path.join("home").join("tree.bat");
        fs::write(&script, marker_script(marker)).expect("write script");
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_owned());
        (
            PathBuf::from(comspec),
            vec!["/C".to_owned(), script.display().to_string()],
        )
    }
}

#[test]
fn a_timeout_kills_the_whole_process_tree() {
    let directory = tempdir("runner-timeout");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let marker = root.path.join("home").join("grandchild-was-here");
    let (program, args) = marker_command(&root, &marker);
    let sandbox = Sandbox::redirected("runner test");
    let started = Instant::now();
    let outcome = runner::run(
        &root,
        &sandbox,
        &RunSpec::new(
            program,
            args,
            "timeout-tree".to_owned(),
            Duration::from_secs(1),
            false,
        ),
    )
    .expect("run");
    assert!(outcome.timed_out, "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
    // The grandchild would write the marker after three seconds. If the tree
    // survived, the marker appears even though the leader is gone.
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !marker.exists(),
        "the grandchild survived the timeout: {}",
        marker.display()
    );
}

#[test]
fn an_output_overrun_stops_the_child_and_keeps_the_tail() {
    let directory = tempdir("runner-output");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let sandbox = Sandbox::redirected("runner test");
    #[cfg(unix)]
    let (program, args) = (
        PathBuf::from("/bin/sh"),
        vec!["-c".to_owned(), "head -c 20000000 /dev/zero".to_owned()],
    );
    #[cfg(windows)]
    let (program, args) = (
        PathBuf::from("powershell"),
        vec![
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            "[Console]::Out.Write(('x' * 20000000))".to_owned(),
        ],
    );
    let outcome = runner::run(
        &root,
        &sandbox,
        &RunSpec::new(
            program,
            args,
            "output-limit".to_owned(),
            Duration::from_secs(120),
            false,
        ),
    )
    .expect("run");
    assert!(outcome.output_limit_exceeded, "{outcome:?}");
    assert!(!outcome.timed_out);
    assert!(outcome.stdout_tail.len() <= runner::OUTPUT_TAIL_BYTES);
}

#[cfg(unix)]
fn ok_script() -> Vec<u8> {
    b"#!/bin/sh\nprintf 'fake uv ok\\n'\n".to_vec()
}

#[cfg(windows)]
fn ok_script() -> Vec<u8> {
    windows_cmd()
}

fn ok_args() -> Vec<String> {
    #[cfg(unix)]
    {
        Vec::new()
    }
    #[cfg(windows)]
    {
        vec!["/C".to_owned(), "echo fake uv ok".to_owned()]
    }
}

#[test]
fn the_offline_gate_matches_the_measured_isolation() {
    let directory = tempdir("runner-offline");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, script_file(), &ok_script());
    let measured =
        Sandbox::detect_with(&root, Path::new(env!("CARGO_BIN_EXE_reinforce-kit"))).isolation();

    let mut command = support::kit();
    command.env("REINFORCE_KIT_CONFIG", &config).args([
        "--json",
        "tool",
        "run",
        "uv",
        "--offline",
        "--",
    ]);
    command.args(ok_args());
    let output = command.output().expect("run");
    let json = stdout_json(&output);
    if measured == Isolation::Sandboxed {
        assert_eq!(output.status.code(), Some(0), "{json}");
        assert_eq!(json["isolation"], "sandboxed", "{json}");
        assert_eq!(json["ok"], true);
    } else {
        assert_eq!(output.status.code(), Some(3), "{json}");
        assert_eq!(json["ok"], false);
        assert!(
            json["errors"][0]["message"]
                .as_str()
                .unwrap_or("")
                .contains("sandbox"),
            "{json}"
        );
        let mut allowed = support::kit();
        allowed.env("REINFORCE_KIT_CONFIG", &config).args([
            "--json",
            "tool",
            "run",
            "uv",
            "--offline",
            "--allow-redirected",
            "--",
        ]);
        allowed.args(ok_args());
        let output = allowed.output().expect("run with the downgrade");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let json = stdout_json(&output);
        assert_eq!(json["isolation"], "redirected");
        assert_eq!(json["sandboxed"], false);
    }
}

#[test]
fn the_sandbox_blocks_writes_outside_the_root_and_all_network_access() {
    let directory = tempdir("runner-sandbox");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let sandbox = Sandbox::detect(&root);
    if sandbox.isolation() != Isolation::Sandboxed {
        // The redirected case is covered by `the_offline_gate_matches_the_measured_isolation`.
        return;
    }
    let probe_dir = root.path.join("tmp").join("probe-run");
    fs::create_dir_all(&probe_dir).expect("probe run directory");
    let inside = probe_dir.join("inside-probe");
    let sibling = root.path.join("tmp").join("sibling-probe");
    let root_file = root.path.join("reinforce-root.toml");
    let outside =
        std::env::temp_dir().join(format!(".reinforce-kit-test-probe-{}", std::process::id()));
    let _ = fs::remove_file(&outside);
    let _ = fs::remove_file(&sibling);
    let executable = env!("CARGO_BIN_EXE_reinforce-kit");
    let mut probe_args = sandbox.probe_arguments();
    probe_args.extend([
        "--inside".to_owned(),
        inside.display().to_string(),
        "--sibling".to_owned(),
        sibling.display().to_string(),
        "--root-file".to_owned(),
        root_file.display().to_string(),
        "--outside".to_owned(),
        outside.display().to_string(),
    ]);
    let (program, args) = sandbox.command(
        &root,
        std::slice::from_ref(&probe_dir),
        Path::new(executable),
        &probe_args,
    );
    let status = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .status()
        .expect("run the probe");
    assert!(status.success(), "the sandbox did not hold");
    assert!(inside.is_file(), "writes inside the root must work");
    assert!(
        !outside.exists(),
        "the sandbox allowed a write outside the root"
    );
    assert!(
        !sibling.exists(),
        "the sandbox allowed a write inside the root but outside the run directory"
    );
    let _ = fs::remove_file(&outside);
}

#[cfg(unix)]
fn slow_script() -> Vec<u8> {
    br#"#!/bin/sh
printf x > "$HOME/ready"
sleep 8
"#
    .to_vec()
}

#[cfg(windows)]
fn slow_script() -> Vec<u8> {
    windows_cmd()
}

fn slow_args(root: &Root) -> Vec<String> {
    #[cfg(unix)]
    {
        let _ = root;
        Vec::new()
    }
    #[cfg(windows)]
    {
        let script = root.path.join("home").join("slow.bat");
        fs::write(
            &script,
            "@echo off\r\necho x > \"%HOME%\\ready\"\r\nping -n 9 127.0.0.1 >nul\r\n",
        )
        .expect("write slow script");
        vec!["/C".to_owned(), script.display().to_string()]
    }
}

#[test]
fn a_running_tool_holds_a_shared_lock_against_gc() {
    let directory = tempdir("runner-lock");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let _server = install_fake_uv(&root, script_file(), &slow_script());

    let mut child = support::kit()
        .env("REINFORCE_KIT_CONFIG", &config)
        .args(["tool", "run", "uv", "--"])
        .args(slow_args(&root))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("start the tool");

    let ready = root.path.join("home").join("ready");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready.exists() {
        assert!(
            Instant::now() < deadline,
            "the fake tool did not start in time"
        );
        assert!(
            child.try_wait().expect("wait").is_none(),
            "the tool exited before the lock could be tested"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let blocked = support::run_kit(&config, directory.path(), &["gc", "--yes", "--json"]);
    assert_eq!(blocked.status.code(), Some(3), "{blocked:?}");
    let json = stdout_json(&blocked);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("locked"),
        "{json}"
    );

    // Let the tool finish on its own: the lock must be released then, even
    // while another process is waiting to delete.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if child.try_wait().expect("wait for the tool").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the fake tool did not exit in time"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let allowed = support::run_kit(&config, directory.path(), &["gc", "--yes", "--json"]);
    assert_eq!(allowed.status.code(), Some(0), "{allowed:?}");
}
