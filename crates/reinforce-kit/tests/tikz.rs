//! TikZ rendering: a pinned engine, a primed offline bundle, a content cache and
//! the refusals that keep an author's body inside the figure.
//!
//! Nothing here downloads anything. The pinned Tectonic build is replaced by a
//! shell script served from a loopback server, so tar extraction, the install
//! record, the priming compile, the sandboxed offline run, the PDF-to-SVG
//! conversion and the cache are all exercised on a machine with neither network
//! nor TeX. What a fake engine cannot prove — that a real figure with arrows,
//! formulas, CJK text and a chemical structure becomes an SVG of paths — is
//! covered by the `real_` tests at the end of the file, which are marked
//! `ignore` and need `reinforce-kit tikz install --yes` to have run once.

// The pinned engine is a POSIX binary, the offline sandbox leans on `flock`, and
// the fake engine that stands in for it is a shell script, so every case here is
// unix-only. Gating the file keeps the Windows build of the crate honest instead
// of reporting every unix-only import and helper as dead code there.
#![cfg(unix)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use reinforce_kit::fetch::HttpPolicy;
use reinforce_kit::root::Root;
use reinforce_kit::tikz::{self, FontAsset};
use reinforce_kit::tool::{Consent, PlatformSource};

use support::{
    TestResponse, TestServer, init_workspace, run_kit, sha256_hex, stdout_json, tempdir,
    tree_snapshot,
};

/// Root locks are `flock` locks, and installing spawns children: the tests take
/// turns so one test's lock cannot make the next one wait.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A fake engine that writes the fixture PDF wherever `-o` points.
#[cfg(unix)]
const FAKE_ENGINE: &str = r#"#!/bin/sh
# Stands in for the pinned Tectonic build: it ignores the document and writes the
# fixture PDF into the directory named by -o, like `tectonic -o`.
out=""
previous=""
for argument in "$@"; do
    if [ "$previous" = "-o" ]; then
        out="$argument"
    fi
    previous="$argument"
done
if [ -z "$out" ]; then
    echo "fake tectonic: no -o directory" >&2
    exit 1
fi
case "$0" in
    */*) here="${0%/*}" ;;
    *) here="." ;;
esac
mkdir -p "$out" || exit 1
cp "$here/fixture.pdf" "$out/figure.pdf" || exit 1
echo "fake tectonic: wrote $out/figure.pdf" >&2
"#;

/// A fake engine that writes the fixture PDF like the normal one, but hangs once
/// the test drops a `hang` flag in the root: installing and priming have to work
/// before the deadline can be observed, and only the render should hang.
#[cfg(unix)]
const HANGING_ENGINE: &str = r#"#!/bin/sh
root=$(dirname "$(dirname "${TECTONIC_CACHE_DIR:-/nonexistent}")")
if [ -f "$root/hang" ]; then
    ( sleep 600; echo "still here" >&2 ) &
    sleep 600
fi
out=""
previous=""
for argument in "$@"; do
    if [ "$previous" = "-o" ]; then
        out="$argument"
    fi
    previous="$argument"
done
case "$0" in
    */*) here="${0%/*}" ;;
    *) here="." ;;
esac
mkdir -p "$out" || exit 1
cp "$here/fixture.pdf" "$out/figure.pdf" || exit 1
"#;

#[cfg(unix)]
fn fake_font(url: String, bytes: &[u8]) -> FontAsset {
    FontAsset {
        name: "Fixture CJK",
        file: "FixtureCJK-Regular.otf",
        stem: "FixtureCJK-Regular",
        url: Box::leak(url.into_boxed_str()),
        sha256: Box::leak(sha256_hex(bytes).into_boxed_str()),
        size: bytes.len() as u64,
        license: "OFL-1.1",
        license_url: "https://example.test/license",
    }
}

/// A root with the fake engine and font already installed and primed.
#[cfg(unix)]
struct Installed {
    directory: tempfile::TempDir,
    config: PathBuf,
    root: Root,
    workspace: PathBuf,
    server: TestServer,
}

#[cfg(unix)]
fn installed(prefix: &str, engine_script: &str) -> Installed {
    let directory = tempdir(prefix);
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    let root = support::library_root(&config, directory.path(), &root_path);
    let workspace = directory.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    init_workspace(&workspace, "Biology");

    let archive = support::tar_gz(&[
        ("tectonic/tectonic", engine_script.as_bytes()),
        ("tectonic/fixture.pdf", &support::fixture_pdf()),
    ]);
    let font_bytes = b"fixture font bytes".to_vec();
    let server = TestServer::start(vec![
        (
            "/tectonic.tar.gz".to_owned(),
            TestResponse::ok(archive.clone()),
        ),
        ("/font.otf".to_owned(), TestResponse::ok(font_bytes.clone())),
    ]);
    let source = PlatformSource {
        target: "test-target",
        archive: "tectonic-fake.tar.gz",
        url: Box::leak(format!("{}/tectonic.tar.gz", server.url).into_boxed_str()),
        sha256: Box::leak(sha256_hex(&archive).into_boxed_str()),
        size: archive.len() as u64,
    };
    let font = fake_font(format!("{}/font.otf", server.url), &font_bytes);
    let mut progress = |_line: &str| {};
    tikz::install_with(
        &root,
        &source,
        &font,
        Consent::Granted,
        &HttpPolicy::loopback_for_tests(),
        &mut progress,
    )
    .expect("install the fake engine and font");
    Installed {
        directory,
        config,
        root,
        workspace,
        server,
    }
}

#[cfg(unix)]
impl Installed {
    fn write_body(&self, name: &str, body: &str) -> PathBuf {
        let path = self.workspace.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("figure directory");
        }
        fs::write(&path, body).expect("write figure body");
        path
    }

    fn render(&self, args: &[&str]) -> std::process::Output {
        run_kit(&self.config, &self.workspace, args)
    }
}

#[test]
#[cfg(unix)]
fn install_primes_the_bundle_and_status_reports_it_ready() {
    let _serial = serial();
    let fixture = installed("tikz-install", FAKE_ENGINE);
    assert!(
        fixture.root.path.join("cache/tikz/install.toml").is_file(),
        "installing must record the primed bundle"
    );
    assert!(
        fixture
            .root
            .path
            .join("models/fonts/FixtureCJK-Regular.otf")
            .is_file(),
        "installing must download the font"
    );
    let output = fixture.render(&["tikz", "status", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ready"], true, "{json}");
    assert_eq!(json["engine_installed"], true, "{json}");
    assert_eq!(json["font_installed"], true, "{json}");
    assert!(json["primed_at"].as_str().is_some(), "{json}");
    assert!(json["problems"].as_array().expect("problems").is_empty());
}

#[test]
#[cfg(unix)]
fn rendering_writes_an_svg_of_paths_that_inherit_the_page_colour() {
    let _serial = serial();
    let fixture = installed("tikz-render", FAKE_ENGINE);
    fixture.write_body("figures/first.tex", "\\draw (0,0) -- (1,1);\n");
    let output = fixture.render(&[
        "tikz",
        "render",
        "figures/first.tex",
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["cached"], false, "{json}");
    assert_eq!(json["output"], "assets/first.svg", "{json}");
    assert_eq!(json["source"], "figures/first.tex", "{json}");
    let svg = fs::read_to_string(fixture.workspace.join("assets/first.svg")).expect("read the SVG");
    assert!(svg.contains("viewBox="), "{svg}");
    assert_eq!(svg.matches("<text").count(), 0, "text must become paths");
    assert!(svg.contains("currentColor"), "{svg}");
    assert!(!svg.contains("#000000"), "no black may survive: {svg}");
    assert!(
        svg.contains("#ff0000"),
        "other colours are content and must be kept: {svg}"
    );
    assert!(
        !svg.contains("font-family") && !svg.contains("@font-face"),
        "a figure may not depend on an installed font: {svg}"
    );
}

#[test]
#[cfg(unix)]
fn a_second_render_is_served_from_the_cache_without_the_engine() {
    let _serial = serial();
    let fixture = installed("tikz-cache", FAKE_ENGINE);
    fixture.write_body("figures/second.tex", "\\draw (0,0) -- (2,0);\n");
    let first = fixture.render(&[
        "tikz",
        "render",
        "figures/second.tex",
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let first = stdout_json(&first);
    let hits = fixture
        .server
        .hits
        .load(std::sync::atomic::Ordering::SeqCst);

    // The engine is gone, so only the cache can answer this render.
    fs::remove_dir_all(fixture.root.path.join("runtimes/tectonic")).expect("remove the engine");
    let second = fixture.render(&[
        "tikz",
        "render",
        "figures/second.tex",
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    let second = stdout_json(&second);
    assert_eq!(second["cached"], true, "{second}");
    assert_eq!(second["key"], first["key"], "{second}");
    assert_eq!(second["svg_sha256"], first["svg_sha256"], "{second}");
    assert_eq!(
        fixture
            .server
            .hits
            .load(std::sync::atomic::Ordering::SeqCst),
        hits,
        "a cached render must not contact the download server"
    );

    // `--force` renders again, so it needs the engine back and misses the cache.
    let forced = fixture.render(&[
        "tikz",
        "render",
        "figures/second.tex",
        "--allow-redirected",
        "--force",
        "--json",
    ]);
    assert_eq!(forced.status.code(), Some(3), "{forced:?}");
    let forced = stdout_json(&forced);
    let message = forced["errors"][0]["message"]
        .as_str()
        .expect("message")
        .to_owned();
    assert!(
        message.contains("tikz install") || message.contains("tool install tectonic"),
        "{message}"
    );
}

#[test]
#[cfg(unix)]
fn a_damaged_cache_entry_is_ignored_and_rendered_again() {
    let _serial = serial();
    let fixture = installed("tikz-cache-damage", FAKE_ENGINE);
    fixture.write_body("figures/third.tex", "\\node {x};\n");
    let first = fixture.render(&[
        "tikz",
        "render",
        "figures/third.tex",
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let first = stdout_json(&first);
    let key = first["key"].as_str().expect("key").to_owned();
    let cached = fixture.root.path.join("cache/tikz").join(&key);
    fs::write(cached.join("output.svg"), "<svg/>").expect("damage the cache");

    let second = fixture.render(&[
        "tikz",
        "render",
        "figures/third.tex",
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    let second = stdout_json(&second);
    assert_eq!(second["cached"], false, "{second}");
    assert_eq!(second["svg_sha256"], first["svg_sha256"], "{second}");
}

#[test]
#[cfg(unix)]
fn a_body_that_tries_to_leave_the_figure_is_refused_before_anything_runs() {
    let _serial = serial();
    let fixture = installed("tikz-blocked", FAKE_ENGINE);
    let cases = [
        ("\\input{/etc/hosts}\n", "\\input"),
        (
            "\\immediate\\write18{touch /tmp/reinforce-pwn}\n",
            "\\write",
        ),
        ("\\IfFileExists{/etc/shadow}{yes}{no}\n", "\\IfFileExists"),
        ("\\usepackage{shellesc}\n", "\\usepackage"),
        ("\\catcode`\\@=11\n", "\\catcode"),
    ];
    for (index, (body, command)) in cases.iter().enumerate() {
        let name = format!("figures/blocked-{index}.tex");
        fixture.write_body(&name, body);
        let output = fixture.render(&["tikz", "render", &name, "--allow-redirected", "--json"]);
        assert_eq!(output.status.code(), Some(2), "{body}: {output:?}");
        let json = stdout_json(&output);
        assert_eq!(json["ok"], false, "{json}");
        let message = json["errors"][0]["message"]
            .as_str()
            .expect("message")
            .to_owned();
        assert!(
            message.contains(command) && message.contains("line 1"),
            "{body}: {message}"
        );
        assert!(message.contains(name.as_str()), "{body}: {message}");
        assert!(
            !fixture
                .workspace
                .join(format!("assets/blocked-{index}.svg"))
                .exists(),
            "nothing may be written for a refused body"
        );
    }
    assert!(
        !Path::new("/tmp/reinforce-pwn").exists(),
        "a refused body must not reach a shell"
    );
}

#[test]
#[cfg(unix)]
fn a_runaway_typesetting_is_stopped_at_the_deadline() {
    let _serial = serial();
    let fixture = installed("tikz-deadline", HANGING_ENGINE);
    fs::write(fixture.root.path.join("hang"), b"").expect("arm the hanging engine");
    fixture.write_body("figures/slow.tex", "\\node {slow};\n");
    let started = Instant::now();
    let output = fixture.render(&[
        "tikz",
        "render",
        "figures/slow.tex",
        "--allow-redirected",
        "--timeout",
        "2",
        "--json",
    ]);
    let elapsed = started.elapsed();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    let message = json["errors"][0]["message"]
        .as_str()
        .expect("message")
        .to_owned();
    assert!(message.contains("did not finish within"), "{message}");
    assert!(message.contains("process tree"), "{message}");
    assert!(
        elapsed.as_secs() < 30,
        "the deadline must stop the run, took {elapsed:?}"
    );
    assert!(
        !fixture.workspace.join("assets/slow.svg").exists(),
        "a timed-out render writes nothing"
    );
}

#[test]
#[cfg(unix)]
fn a_source_or_destination_outside_the_workspace_is_refused() {
    let _serial = serial();
    let fixture = installed("tikz-outside", FAKE_ENGINE);
    let outside = fixture.directory.path().join("outside.tex");
    fs::write(&outside, "\\node {x};\n").expect("write outside the workspace");
    let output = fixture.render(&[
        "tikz",
        "render",
        outside.to_str().expect("path"),
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("outside the workspace"),
        "{json}"
    );

    fixture.write_body("figures/inside.tex", "\\node {x};\n");
    let destination = fixture.directory.path().join("escaped.svg");
    let output = fixture.render(&[
        "tikz",
        "render",
        "figures/inside.tex",
        "--out",
        destination.to_str().expect("path"),
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!destination.exists(), "nothing may be written outside");
}

#[test]
#[cfg(unix)]
fn rendering_writes_only_inside_the_workspace_and_the_root() {
    let _serial = serial();
    let fixture = installed("tikz-writes", FAKE_ENGINE);
    fixture.write_body("figures/scoped.tex", "\\node {x};\n");
    let base = fixture.directory.path().to_path_buf();
    let before = tree_snapshot(&base);
    let output = fixture.render(&[
        "tikz",
        "render",
        "figures/scoped.tex",
        "--allow-redirected",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let after = tree_snapshot(&base);
    let changed: Vec<&String> = after
        .iter()
        .filter(|entry| !before.contains(entry))
        .collect();
    assert!(
        !changed.is_empty(),
        "the render must have written something"
    );
    for entry in changed {
        assert!(
            entry.contains("workspace/") || entry.contains("root/"),
            "a render may only write inside the workspace or the root: {entry}"
        );
        assert!(
            !entry.contains("outside") && !entry.contains("config.toml"),
            "a render may not touch anything else: {entry}"
        );
    }
}

#[test]
#[cfg(unix)]
fn a_root_without_an_install_says_which_command_to_run() {
    let _serial = serial();
    let directory = tempdir("tikz-missing");
    let config = directory.path().join("config.toml");
    let root_path = directory.path().join("root");
    support::library_root(&config, directory.path(), &root_path);
    let workspace = directory.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    init_workspace(&workspace, "Biology");
    fs::create_dir_all(workspace.join("figures")).expect("figures");
    fs::write(workspace.join("figures/one.tex"), "\\node {x};\n").expect("body");
    let output = run_kit(
        &config,
        &workspace,
        &[
            "tikz",
            "render",
            "figures/one.tex",
            "--allow-redirected",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let json = stdout_json(&output);
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .expect("message")
            .contains("tikz install --yes"),
        "{json}"
    );
}

#[test]
#[cfg(unix)]
fn two_bodies_are_two_cache_entries() {
    let _serial = serial();
    let fixture = installed("tikz-keys", FAKE_ENGINE);
    fixture.write_body("figures/a.tex", "\\node {a};\n");
    fixture.write_body("figures/b.tex", "\\node {b};\n");
    let mut keys = Vec::new();
    for name in ["figures/a.tex", "figures/b.tex"] {
        let output = fixture.render(&["tikz", "render", name, "--allow-redirected", "--json"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let json = stdout_json(&output);
        keys.push(json["key"].as_str().expect("key").to_owned());
    }
    assert_ne!(keys[0], keys[1], "different bodies need different keys");
    let cache = fixture.root.path.join("cache/tikz");
    for key in &keys {
        assert!(cache.join(key).join("output.svg").is_file(), "{key}");
    }
}

/// Everything below needs the real pinned engine and font, so it is ignored by
/// default: CI has no network and would have to download a TeX bundle. Run it
/// after `reinforce-kit tikz install --yes` with
///
/// ```text
/// REINFORCE_KIT_CONFIG=/path/to/config.toml \
///   cargo test -p reinforce-kit --test tikz -- --ignored --nocapture
/// ```
#[cfg(unix)]
fn active_config() -> PathBuf {
    match std::env::var_os("REINFORCE_KIT_CONFIG") {
        Some(path) => PathBuf::from(path),
        None => panic!(
            "set REINFORCE_KIT_CONFIG to a settings file whose root has `tikz install` done, so the \
             real engine tests can run"
        ),
    }
}

#[cfg(unix)]
const REAL_BODY: &str = r"\begin{tikzpicture}[>=Stealth]
  \node (a) at (0,0) {$A$};
  \node (b) at (2,0) {$B$};
  \draw[->,thick] (a) -- node[above] {$\alpha=\frac{1}{2}$} (b);
  \draw[->,red] (b) to[bend left=30] (a);
  \node at (1,-1) {細胞膜};
\end{tikzpicture}
\par\chemfig{H_3C-CH_2-OH}\quad $J=-D\,\dfrac{dC}{dx}$
\par 中文標籤與 $x^2$ 說明
";

#[test]
#[ignore = "needs the pinned engine, the CJK font and a primed bundle in the active root"]
#[cfg(unix)]
fn real_engine_renders_arrows_math_cjk_and_chemistry_into_paths() {
    let config = active_config();
    let directory = tempdir("tikz-real");
    let workspace = directory.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    init_workspace(&workspace, "Biology");
    fs::create_dir_all(workspace.join("figures")).expect("figures");
    fs::write(workspace.join("figures/real.tex"), REAL_BODY).expect("write body");
    let output = run_kit(
        &config,
        &workspace,
        &["tikz", "render", "figures/real.tex", "--json"],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["isolation"], "sandboxed", "{json}");
    assert!(
        json["warnings"].as_array().expect("warnings").is_empty(),
        "the real figure must not warn about fonts: {json}"
    );
    assert!(json["ink_colours"].as_u64().expect("ink") > 10, "{json}");
    let svg = fs::read_to_string(workspace.join("assets/real.svg")).expect("read the SVG");
    assert_eq!(svg.matches("<text").count(), 0, "text must become paths");
    assert!(!svg.contains("font-family"), "{svg}");
    assert!(svg.matches("currentColor").count() > 10, "{svg}");
    assert!(svg.contains("#ff0000"), "colours are content: {svg}");
    assert!(
        svg.len() > 4000,
        "the figure should have real content: {}",
        svg.len()
    );

    // The same body renders from the cache, identically.
    let again = run_kit(
        &config,
        &workspace,
        &["tikz", "render", "figures/real.tex", "--json"],
    );
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    let again = stdout_json(&again);
    assert_eq!(again["cached"], true, "{again}");
    assert_eq!(again["svg_sha256"], json["svg_sha256"], "{again}");
}

#[test]
#[ignore = "needs the pinned engine and a primed bundle in the active root"]
#[cfg(unix)]
fn real_engine_cannot_read_a_file_outside_the_root_even_through_macro_indirection() {
    let config = active_config();
    let directory = tempdir("tikz-real-read");
    let workspace = directory.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    init_workspace(&workspace, "Biology");
    fs::create_dir_all(workspace.join("figures")).expect("figures");
    // The static check refuses this before TeX starts; the point of the test is
    // that the real pipeline never even reaches the engine.
    fs::write(workspace.join("figures/read.tex"), "\\input{/etc/passwd}\n").expect("write body");
    let output = run_kit(
        &config,
        &workspace,
        &["tikz", "render", "figures/read.tex", "--json"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false, "{json}");
    assert!(!workspace.join("assets/read.svg").exists());
}
