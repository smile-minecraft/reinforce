//! Pinned downloads: consent, transport rules, hash checks, install records and
//! tamper detection. Every download goes to a loopback server, so the suite
//! never touches the network.

mod support;

use std::fs;
use std::path::PathBuf;

use reinforce_kit::error::Error;
use reinforce_kit::fetch::HttpPolicy;
use reinforce_kit::root::Root;
use reinforce_kit::tool::{self, Consent, PlatformSource};

use support::{TestResponse, TestServer, library_root, sha256_hex, tempdir};

/// Root locks are `flock` locks: a child spawned by another test thread while
/// this thread holds the lock inherits the open file description until it execs,
/// which can make an immediate second acquisition fail. Production has one
/// thread per command, so the tests take turns instead.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn source(url: String, archive: &'static str, bytes: &[u8]) -> PlatformSource {
    PlatformSource {
        target: "test-target",
        archive,
        url: Box::leak(url.into_boxed_str()),
        sha256: Box::leak(sha256_hex(bytes).into_boxed_str()),
        size: bytes.len() as u64,
    }
}

fn fake_archive() -> Vec<u8> {
    support::tar_gz(&[
        ("uv-test/uv", b"#!/bin/sh\nprintf 'fake uv\\n'\n"),
        ("uv-test/uvx", b"#!/bin/sh\nprintf 'fake uvx\\n'\n"),
    ])
}

/// A root and a download that would succeed, for tests that only vary one
/// property.
fn fixture(name: &str) -> (tempfile::TempDir, Root, TestServer, PlatformSource) {
    let directory = tempdir(name);
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = library_root(&config, directory.path(), &root_path);
    let archive = fake_archive();
    let server = TestServer::start(vec![(
        "/uv.tar.gz".to_owned(),
        TestResponse::ok(archive.clone()),
    )]);
    let download = source(
        format!("{}/uv.tar.gz", server.url),
        "uv-fake.tar.gz",
        &archive,
    );
    (directory, root, server, download)
}

#[test]
fn refused_consent_never_contacts_the_server() {
    let _serial = serial();
    let (_directory, root, server, download) = fixture("tool-consent");
    let uv = tool::find("uv").expect("uv is pinned");
    let error = tool::install_from(
        &root,
        uv,
        &download,
        Consent::Refused,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect_err("without consent the install must fail");
    assert!(matches!(error, Error::Usage(_)), "{error:?}");
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no request may be made before consent"
    );
    assert!(!root.path.join("runtimes").join("uv").exists());
}

#[test]
fn a_hash_mismatch_is_refused_and_leaves_nothing() {
    let _serial = serial();
    let (_directory, root, server, download) = fixture("tool-hash");
    let uv = tool::find("uv").expect("uv is pinned");
    let wrong = PlatformSource {
        sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        ..download
    };
    let error = tool::install_from(
        &root,
        uv,
        &wrong,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect_err("a hash mismatch must fail");
    assert!(error.to_string().contains("SHA-256"), "{error}");
    assert_eq!(server.hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        !root.path.join("runtimes").join("uv").exists(),
        "no installation directory may be left behind"
    );
    // `tmp/runtime` is a stable directory the runner creates for XDG_RUNTIME_DIR.
    let leftovers: Vec<String> = fs::read_dir(root.path.join("tmp"))
        .expect("tmp exists")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "runtime")
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary files left behind: {leftovers:?}"
    );
}

#[test]
fn a_truncated_download_is_refused() {
    let _serial = serial();
    let (_directory, root, _server, download) = fixture("tool-truncated");
    let uv = tool::find("uv").expect("uv is pinned");
    let truncated = PlatformSource {
        size: download.size + 64,
        ..download
    };
    let error = tool::install_from(
        &root,
        uv,
        &truncated,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect_err("a truncated body must fail");
    assert!(error.to_string().contains("bytes"), "{error}");
    assert!(!root.path.join("runtimes").join("uv").exists());
}

#[test]
fn redirects_must_stay_on_https_and_the_allowlist() {
    let _serial = serial();
    let (_directory, root, _server, download) = fixture("tool-redirect");
    let uv = tool::find("uv").expect("uv is pinned");
    for (path, location, expected) in [
        (
            "/to-http",
            "http://example.com/uv.tar.gz".to_owned(),
            "plain HTTP",
        ),
        (
            "/to-other",
            "https://example.com/uv.tar.gz".to_owned(),
            "allowlist",
        ),
    ] {
        let server = TestServer::start(vec![(path.to_owned(), TestResponse::redirect(&location))]);
        let redirected = PlatformSource {
            url: Box::leak(format!("{}{path}", server.url).into_boxed_str()),
            ..download
        };
        let error = tool::install_from(
            &root,
            uv,
            &redirected,
            Consent::Granted,
            &HttpPolicy::loopback_for_tests(),
        )
        .expect_err("an unsafe redirect must fail");
        assert!(
            error.to_string().contains(expected),
            "expected `{expected}` in {error}"
        );
        assert!(!root.path.join("runtimes").join("uv").exists());
    }
}

#[test]
fn install_records_every_file_and_verify_detects_tampering() {
    let _serial = serial();
    let (_directory, root, server, download) = fixture("tool-install");
    let uv = tool::find("uv").expect("uv is pinned");
    let policy = HttpPolicy::loopback_for_tests();
    let outcome =
        tool::install_from(&root, uv, &download, Consent::Granted, &policy).expect("install");
    assert!(outcome.installed);
    assert!(!outcome.already_installed);
    assert_eq!(outcome.files, 2);

    let report = tool::verify(&root, uv).expect("verify");
    assert!(report.ok(), "{:?}", report.problems);
    assert_eq!(report.files, 2);

    let binary = root
        .path
        .join("runtimes")
        .join("uv")
        .join(uv.version)
        .join("uv");
    fs::write(&binary, b"#!/bin/sh\nprintf 'tampered\\n'\n").expect("tamper");
    let report = tool::verify(&root, uv).expect("verify after tampering");
    assert!(!report.ok());
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("modified")),
        "{:?}",
        report.problems
    );

    // A damaged installation is replaced on the next install, and the download
    // is fetched again because the recorded files no longer match.
    let hits_before = server.hits.load(std::sync::atomic::Ordering::SeqCst);
    let outcome =
        tool::install_from(&root, uv, &download, Consent::Granted, &policy).expect("reinstall");
    assert!(outcome.replaced_damaged);
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst),
        hits_before + 1
    );
    let report = tool::verify(&root, uv).expect("verify after reinstall");
    assert!(report.ok(), "{:?}", report.problems);
}

#[test]
fn a_verified_installation_skips_the_download() {
    let _serial = serial();
    let (_directory, root, server, download) = fixture("tool-skip");
    let uv = tool::find("uv").expect("uv is pinned");
    let policy = HttpPolicy::loopback_for_tests();
    tool::install_from(&root, uv, &download, Consent::Granted, &policy).expect("install");
    let hits = server.hits.load(std::sync::atomic::Ordering::SeqCst);
    let outcome =
        tool::install_from(&root, uv, &download, Consent::Granted, &policy).expect("second call");
    assert!(outcome.already_installed);
    assert_eq!(server.hits.load(std::sync::atomic::Ordering::SeqCst), hits);
}

#[test]
fn an_extra_file_fails_verification() {
    let _serial = serial();
    let (_directory, root, _server, download) = fixture("tool-extra");
    let uv = tool::find("uv").expect("uv is pinned");
    tool::install_from(
        &root,
        uv,
        &download,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect("install");
    let directory = root.path.join("runtimes").join("uv").join(uv.version);
    fs::write(directory.join("injected"), b"x").expect("write extra file");
    let report = tool::verify(&root, uv).expect("verify");
    assert!(!report.ok());
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("not part of the recorded installation")),
        "{:?}",
        report.problems
    );
}

#[test]
fn a_platform_without_a_pinned_build_is_refused() {
    let _serial = serial();
    static ODD: &[PlatformSource] = &[PlatformSource {
        target: "mips-unknown-none",
        archive: "uv-mips.tar.gz",
        url: "https://github.com/astral-sh/uv/releases/download/0.0.0/uv-mips.tar.gz",
        sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        size: 1,
    }];
    let tool = tool::Tool {
        name: "uv",
        version: "0.0.0",
        summary: "test",
        homepage: "https://github.com/astral-sh/uv",
        releases: "https://github.com/astral-sh/uv/releases",
        license: "MIT",
        license_url: "https://github.com/astral-sh/uv",
        sources: ODD,
    };
    let error = tool::platform_source(&tool).expect_err("this platform has no build");
    assert!(error.to_string().contains("no pinned build"));
}

#[test]
fn list_reports_missing_and_installed_tools() {
    let _serial = serial();
    let (_directory, root, _server, download) = fixture("tool-list");
    let uv = tool::find("uv").expect("uv is pinned");
    let states = tool::list(&root);
    assert_eq!(states.len(), tool::TOOLS.len());
    let state = states
        .iter()
        .find(|state| state.tool == "uv")
        .expect("uv is listed");
    assert!(!state.installed);
    tool::install_from(
        &root,
        uv,
        &download,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
    )
    .expect("install");
    let states = tool::list(&root);
    let state = states
        .iter()
        .find(|state| state.tool == "uv")
        .expect("uv is listed");
    assert!(state.installed);
    assert!(state.verified);
    assert_eq!(state.target.as_deref(), Some("test-target"));
}

#[test]
fn the_manifest_covers_the_documented_platforms() {
    let _serial = serial();
    let uv = tool::find("uv").expect("uv is pinned");
    assert_eq!(uv.name, "uv");
    assert_eq!(uv.version, "0.13.10");
    assert_eq!(uv.sources.len(), 5);
    let tectonic = tool::find("tectonic").expect("tectonic is pinned");
    assert_eq!(tectonic.version, "0.17.0");
    assert_eq!(tectonic.sources.len(), 5);
    for source in tectonic.sources {
        // Tectonic publishes a Musl build where no glibc build exists; either
        // way the artifact must be a small, hash-pinned archive.
        assert!(
            source.archive.starts_with("tectonic-0.17.0-"),
            "{}",
            source.archive
        );
        assert!(source.size < 32 * 1024 * 1024, "{}", source.archive);
    }
    assert!(tool::current_target().is_some());
}

fn _unused(_: PathBuf) {}
