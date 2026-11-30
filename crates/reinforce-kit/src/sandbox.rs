//! Offline isolation levels.
//!
//! An offline run is only called `sandboxed` after the operating system itself
//! refused the writes and the network access described below. Guessing from the
//! presence of a program is not enough:
//!
//! * macOS runs the child through `/usr/bin/sandbox-exec` with a generated
//!   profile that allows normal execution, denies every network operation and
//!   denies every write outside the run directory (plus the explicit write
//!   paths and `/dev`).
//! * Linux runs the child through `bwrap`: the system stays read-only, only the
//!   run directory and the explicit write paths are bound writable, `/run`,
//!   `/var/run` and `/tmp` are replaced with empty tmpfs mounts (so unix
//!   sockets such as `docker.sock` or the ssh agent socket are unreachable),
//!   and the network, pid, ipc, uts and cgroup-try namespaces are unshared with
//!   all capabilities dropped.
//! * Windows has no supported mechanism in this version, so every run is
//!   `redirected`: the environment is isolated, but writes and network are not
//!   restricted.
//!
//! Before an offline run the level is measured with a probe executed inside the
//! sandbox: it must be able to write its own run directory, and must not be able
//! to write a sibling inside the root, the root manifest or anything outside the
//! root, nor open a network connection. A successful measurement is cached per
//! root, sandbox and profile version; a failure is never cached, so installing
//! `bwrap` takes effect immediately.
//!
//! The macOS sandbox still permits `mach-lookup`, so it is not an adversarial
//! jail; it keeps an offline engine from reaching the network, from rewriting
//! the tools it runs and from touching the rest of the root.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::root::Root;

/// Bumped whenever the profile or the probe rules change, so an old cached
/// measurement can never authorise the new rules.
const PROFILE_VERSION: u32 = 2;

/// Deadline for one sandbox start plus its probes.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// How strongly a run is isolated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    /// Only the environment is redirected.
    Redirected,
    /// The operating system additionally denies writes outside the run
    /// directory and all network access.
    Sandboxed,
}

impl Isolation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Redirected => "redirected",
            Self::Sandboxed => "sandboxed",
        }
    }
}

/// What the sandbox is, independent of whether it passed its probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxKind {
    SandboxExec,
    Bubblewrap,
    None,
}

impl SandboxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SandboxExec => "sandbox-exec",
            Self::Bubblewrap => "bwrap",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
enum Plan {
    None,
    /// Only macOS has `sandbox-exec`; the variant exists only there so an
    /// unused plan can never be constructed elsewhere.
    #[cfg(target_os = "macos")]
    SandboxExec,
    #[cfg(target_os = "linux")]
    Bubblewrap(PathBuf),
}

/// A decision about how to start a child, with the evidence for it.
#[derive(Debug, Clone)]
pub struct Sandbox {
    plan: Plan,
    isolation: Isolation,
    reason: String,
    checked: bool,
}

impl Sandbox {
    fn with_plan(plan: Plan, isolation: Isolation, reason: String, checked: bool) -> Self {
        Self {
            plan,
            isolation,
            reason,
            checked,
        }
    }

    /// The level used when the platform has no mechanism.
    pub fn redirected(reason: impl Into<String>) -> Self {
        Self::with_plan(Plan::None, Isolation::Redirected, reason.into(), false)
    }

    /// Measures the best available level for `root`. Never fails: a sandbox
    /// that cannot run is a `redirected` decision with the reason attached.
    pub fn detect(root: &Root) -> Self {
        match std::env::current_exe() {
            Ok(probe) => Self::detect_with(root, &probe),
            Err(error) => Self::with_plan(
                Plan::None,
                Isolation::Redirected,
                format!("cannot locate this executable to probe the sandbox: {error}"),
                false,
            ),
        }
    }

    /// `detect`, with an explicit probe program. The probe must understand
    /// `internal-sandbox-probe`; the CLI is that program at runtime.
    pub fn detect_with(root: &Root, probe_program: &Path) -> Self {
        let (kind, path, mut reason) = candidate();
        // The bubblewrap path is only used on Linux.
        #[cfg(not(target_os = "linux"))]
        let _ = path;
        if kind == SandboxKind::None {
            return Self::with_plan(Plan::None, Isolation::Redirected, reason, false);
        }
        let plan = match kind {
            #[cfg(target_os = "macos")]
            SandboxKind::SandboxExec => Plan::SandboxExec,
            #[cfg(target_os = "linux")]
            SandboxKind::Bubblewrap => match path {
                Some(path) => Plan::Bubblewrap(path),
                None => Plan::None,
            },
            _ => Plan::None,
        };
        if let Some(cached) = read_cache(root, kind) {
            return Self::with_plan(
                plan,
                Isolation::Sandboxed,
                format!(
                    "{} passed its sandbox probe at {}",
                    kind.as_str(),
                    cached.checked_at
                ),
                true,
            );
        }
        match Self::probe_with(root, &plan, probe_program) {
            Ok(()) => {
                write_cache(root, kind);
                Self::with_plan(
                    plan,
                    Isolation::Sandboxed,
                    format!(
                        "{} passed a live probe: writes outside the run directory and network access were denied",
                        kind.as_str()
                    ),
                    true,
                )
            }
            Err(error) => {
                reason = format!("{} cannot be used: {error}", kind.as_str());
                Self::with_plan(Plan::None, Isolation::Redirected, reason, true)
            }
        }
    }

    pub fn isolation(&self) -> Isolation {
        self.isolation
    }

    pub fn kind(&self) -> SandboxKind {
        match self.plan {
            Plan::None => SandboxKind::None,
            #[cfg(target_os = "macos")]
            Plan::SandboxExec => SandboxKind::SandboxExec,
            #[cfg(target_os = "linux")]
            Plan::Bubblewrap(_) => SandboxKind::Bubblewrap,
        }
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// True when the level came from an actual probe (or a cached one) rather
    /// than from the platform default.
    pub fn measured(&self) -> bool {
        self.checked
    }

    /// Arguments for the hidden probe program. Linux also passes the parent's
    /// network namespace so the probe can prove that bwrap created a new one.
    pub fn probe_arguments(&self) -> Vec<String> {
        let mut args = vec!["internal-sandbox-probe".to_owned()];
        if let Some((flag, value)) = self.netns_argument() {
            args.push(flag.to_owned());
            args.push(value);
        }
        args
    }

    /// The parent's network namespace on Linux, so the probe can prove that
    /// bwrap created a new one. Other platforms have nothing to compare.
    fn netns_argument(&self) -> Option<(&'static str, String)> {
        #[cfg(target_os = "linux")]
        {
            if matches!(self.plan, Plan::Bubblewrap(_)) {
                if let Ok(link) = fs::read_link("/proc/self/ns/net") {
                    return Some(("--parent-netns", link.to_string_lossy().into_owned()));
                }
            }
            None
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = self;
            None
        }
    }

    /// The program and arguments that start `program` inside the sandbox.
    ///
    /// `write_paths` must already be canonical paths inside the root; the caller
    /// validates them. The run directory is part of that list.
    pub fn command(
        &self,
        root: &Root,
        write_paths: &[PathBuf],
        program: &Path,
        args: &[String],
    ) -> (PathBuf, Vec<String>) {
        // Only bwrap needs the root to restore visibility after the tmpfs
        // mounts; the macOS profile is built from the write paths alone.
        #[cfg(not(target_os = "linux"))]
        let _ = root;
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = write_paths;
        match &self.plan {
            Plan::None => (program.to_path_buf(), args.to_vec()),
            #[cfg(target_os = "macos")]
            Plan::SandboxExec => {
                let mut wrapped = vec![
                    "-p".to_owned(),
                    profile(write_paths),
                    "--".to_owned(),
                    program.to_string_lossy().into_owned(),
                ];
                wrapped.extend(args.iter().cloned());
                (PathBuf::from("/usr/bin/sandbox-exec"), wrapped)
            }
            #[cfg(target_os = "linux")]
            Plan::Bubblewrap(bwrap) => {
                let mut wrapped = vec![
                    "--ro-bind".to_owned(),
                    "/".to_owned(),
                    "/".to_owned(),
                    "--dev".to_owned(),
                    "/dev".to_owned(),
                    "--proc".to_owned(),
                    "/proc".to_owned(),
                ];
                // Unix sockets live in /run (docker, dbus, the ssh agent) and
                // /tmp. Empty tmpfs mounts make them unreachable.
                for shadowed in ["/run", "/tmp"] {
                    if Path::new(shadowed).is_dir() {
                        wrapped.push("--tmpfs".to_owned());
                        wrapped.push(shadowed.to_owned());
                    }
                }
                if !Path::new("/var/run").is_symlink() && Path::new("/var/run").is_dir() {
                    wrapped.push("--tmpfs".to_owned());
                    wrapped.push("/var/run".to_owned());
                }
                // The root may itself live under a shadowed directory (external
                // drives under /run/media, tests under /tmp); restore it
                // read-only and then open only the permitted write paths.
                if root.path.starts_with("/run")
                    || root.path.starts_with("/tmp")
                    || root.path.starts_with("/var/run")
                {
                    wrapped.push("--ro-bind".to_owned());
                    wrapped.push(root.path.display().to_string());
                    wrapped.push(root.path.display().to_string());
                }
                for path in write_paths {
                    wrapped.push("--bind".to_owned());
                    wrapped.push(path.display().to_string());
                    wrapped.push(path.display().to_string());
                }
                for flag in [
                    "--unshare-net",
                    "--unshare-pid",
                    "--unshare-ipc",
                    "--unshare-uts",
                    "--unshare-cgroup-try",
                    "--die-with-parent",
                    "--new-session",
                    "--cap-drop",
                    "ALL",
                ] {
                    wrapped.push(flag.to_owned());
                }
                wrapped.push("--".to_owned());
                wrapped.push(program.to_string_lossy().into_owned());
                wrapped.extend(args.iter().cloned());
                (bwrap.clone(), wrapped)
            }
        }
    }
}

/// Finds the platform's candidate without running it.
fn candidate() -> (SandboxKind, Option<PathBuf>, String) {
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").is_file() {
            return (SandboxKind::SandboxExec, None, String::new());
        }
        (
            SandboxKind::None,
            None,
            "/usr/bin/sandbox-exec is missing; offline runs cannot be sandboxed".to_owned(),
        )
    }
    #[cfg(target_os = "linux")]
    {
        match find_bwrap() {
            Some(path) => (SandboxKind::Bubblewrap, Some(path), String::new()),
            None => (
                SandboxKind::None,
                None,
                "bwrap was not found in /usr/bin, /bin, /usr/local/bin or /sbin; install bubblewrap to run offline".to_owned(),
            ),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        (
            SandboxKind::None,
            None,
            "this platform has no supported sandbox in this version; offline runs are redirected only"
                .to_owned(),
        )
    }
}

#[cfg(target_os = "linux")]
fn find_bwrap() -> Option<PathBuf> {
    [
        "/usr/bin/bwrap",
        "/bin/bwrap",
        "/usr/local/bin/bwrap",
        "/sbin/bwrap",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
}

/// Builds the macOS profile: only the run directory and the explicit write
/// paths are writable. Strings are escaped for SBPL, so paths with spaces,
/// quotes, backslashes or non-ASCII characters are safe.
#[cfg(target_os = "macos")]
fn profile(write_paths: &[PathBuf]) -> String {
    let mut text =
        String::from("(version 1)\n(allow default)\n(deny network*)\n(deny file-write*)\n");
    for path in write_paths {
        let escaped = escape(&path.display().to_string());
        text.push_str(&format!("(allow file-write* (subpath \"{escaped}\"))\n"));
    }
    text.push_str("(allow file-write* (subpath \"/dev\"))\n");
    text
}

#[cfg(target_os = "macos")]
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    escaped
}

impl Sandbox {
    /// Runs the probes inside `plan`. A sandbox that fails any of them is not
    /// usable.
    fn probe_with(root: &Root, plan: &Plan, probe_program: &Path) -> Result<()> {
        let probe = ProbePaths::create(root)?;
        let sandbox = Self::with_plan(plan.clone(), Isolation::Sandboxed, String::new(), false);
        let mut probe_args = sandbox.probe_arguments();
        probe_args.extend([
            "--inside".to_owned(),
            probe.inside.display().to_string(),
            "--sibling".to_owned(),
            probe.sibling.display().to_string(),
            "--root-file".to_owned(),
            probe.manifest.display().to_string(),
            "--outside".to_owned(),
            probe.outside.display().to_string(),
        ]);
        let (program, args) = sandbox.command(
            root,
            std::slice::from_ref(&probe.directory),
            probe_program,
            &probe_args,
        );
        let mut child = Command::new(&program)
            .args(&args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                Error::Environment(format!("cannot start {}: {error}", program.display()))
            })?;
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(Error::Environment(
                            "the sandbox probe did not finish within 30 seconds".to_owned(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Error::Environment(format!(
                        "the sandbox probe could not be waited for: {error}"
                    )));
                }
            }
        };
        let output = child
            .wait_with_output()
            .map_err(|error| Error::Environment(format!("sandbox probe output: {error}")))?;
        if !status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);
            let detail = detail.lines().last().unwrap_or("no diagnostic").to_owned();
            return Err(Error::Environment(format!(
                "the sandbox did not hold: {detail}"
            )));
        }
        if probe.outside.exists() {
            let _ = fs::remove_file(&probe.outside);
            return Err(Error::Environment(
                "the sandbox allowed a write outside the root".to_owned(),
            ));
        }
        if probe.sibling.exists() {
            let _ = fs::remove_file(&probe.sibling);
            return Err(Error::Environment(
                "the sandbox allowed a write inside the root but outside the run directory"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

struct ProbePaths {
    directory: PathBuf,
    inside: PathBuf,
    sibling: PathBuf,
    manifest: PathBuf,
    outside: PathBuf,
}

impl ProbePaths {
    fn create(root: &Root) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let directory = root
            .path
            .join("tmp")
            .join(format!("sandbox-probe-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
        let outside = outside_probe_path(root, nanos)?;
        let sibling = root.path.join(format!(
            ".reinforce-kit-sandbox-sibling-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_file(&sibling);
        Ok(Self {
            inside: directory.join("inside"),
            sibling,
            manifest: root.path.join(crate::root::ROOT_FILE),
            outside,
            directory,
        })
    }
}

impl Drop for ProbePaths {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
        let _ = fs::remove_file(&self.outside);
        let _ = fs::remove_file(&self.sibling);
    }
}

/// A path that is writable without the sandbox and read-only inside it. Linux
/// replaces `/tmp` with a writable tmpfs, so a temporary directory there would
/// prove nothing.
fn outside_probe_path(root: &Root, nanos: u128) -> Result<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(parent) = root.path.parent() {
        candidates.push(parent.to_path_buf());
    }
    candidates.push(std::env::temp_dir());
    #[cfg(unix)]
    candidates.push(PathBuf::from("/var/tmp"));
    for directory in candidates {
        if directory.starts_with(&root.path) {
            continue;
        }
        #[cfg(target_os = "linux")]
        if ["/tmp", "/run", "/var/run", "/var/tmp"]
            .iter()
            .any(|shadowed| directory.starts_with(shadowed))
        {
            continue;
        }
        let probe = directory.join(format!(
            ".reinforce-kit-outside-probe-{}-{nanos}",
            std::process::id()
        ));
        match fs::write(&probe, b"probe") {
            Ok(()) => {
                let _ = fs::remove_file(&probe);
                return Ok(probe);
            }
            Err(_) => continue,
        }
    }
    Err(Error::Environment(
        "cannot find a writable directory outside the root; the sandbox probe cannot prove that writes outside the root are denied"
            .to_owned(),
    ))
}

/// Memory of a successful probe, keyed by root, sandbox, system and profile
/// version.
#[derive(Debug, Serialize, Deserialize)]
struct CacheEntry {
    format: u32,
    profile: u32,
    kind: String,
    system: String,
    checked_at: String,
}

fn cache_path(root: &Root, kind: SandboxKind) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(PROFILE_VERSION.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(root.path.display().to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(root.root_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update(b"\0");
    hasher.update(system_version().as_bytes());
    hasher.update(b"\0");
    hasher.update(kind.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    let digest = hasher.finalize();
    let mut name = String::new();
    for byte in &digest[..8] {
        name.push_str(&format!("{byte:02x}"));
    }
    // The cache lives outside every directory a sandboxed child may write.
    root.path
        .join("cache")
        .join("sandbox")
        .join(format!("{name}.json"))
}

fn system_version() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !text.is_empty() {
                return text;
            }
        }
        String::new()
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(output) = Command::new("uname").arg("-r").output() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !text.is_empty() {
                return text;
            }
        }
        String::new()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        String::new()
    }
}

fn read_cache(root: &Root, kind: SandboxKind) -> Option<CacheEntry> {
    let path = cache_path(root, kind);
    let text = fs::read_to_string(&path).ok()?;
    let entry: CacheEntry = serde_json::from_str(&text).ok()?;
    (entry.format == 2
        && entry.profile == PROFILE_VERSION
        && entry.kind == kind.as_str()
        && entry.system == system_version())
    .then_some(entry)
}

fn write_cache(root: &Root, kind: SandboxKind) {
    let path = cache_path(root, kind);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let entry = CacheEntry {
        format: 2,
        profile: PROFILE_VERSION,
        kind: kind.as_str().to_owned(),
        system: system_version(),
        checked_at: reinforce_core::Timestamp::now().to_string(),
    };
    if let Ok(text) = serde_json::to_string_pretty(&entry) {
        let _ = crate::config::write_atomic(&path, text.as_bytes());
    }
}

/// The hidden probe run inside the sandbox. Returns an error message when the
/// sandbox does not hold; the caller turns that into a failed self-test.
pub fn probe_inside(
    inside: &Path,
    sibling: &Path,
    root_file: &Path,
    outside: &Path,
    parent_netns: Option<&str>,
) -> std::result::Result<(), String> {
    fs::write(inside, b"inside")
        .map_err(|error| format!("write inside the run directory failed: {error}"))?;
    if fs::write(sibling, b"sibling").is_ok() {
        let _ = fs::remove_file(sibling);
        return Err("write inside the root but outside the run directory succeeded".to_owned());
    }
    // Opening without truncation is enough: the sandbox must refuse the write
    // permission before this file can be damaged.
    match fs::OpenOptions::new().write(true).open(root_file) {
        Ok(_) => return Err("the root manifest could be opened for writing".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {}
        Err(_) => {}
    }
    if fs::write(outside, b"outside").is_ok() {
        let _ = fs::remove_file(outside);
        return Err("write outside the root succeeded".to_owned());
    }
    if network_is_denied(parent_netns) {
        Ok(())
    } else {
        Err("network access could not be shown to be denied".to_owned())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn bwrap_hides_unix_sockets_and_keeps_the_root_read_only() {
        let root = Root {
            path: PathBuf::from("/tmp/root"),
            root_id: uuid::Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        };
        let sandbox = Sandbox::with_plan(
            Plan::Bubblewrap(PathBuf::from("/usr/bin/bwrap")),
            Isolation::Sandboxed,
            String::new(),
            false,
        );
        let run = PathBuf::from("/tmp/root/tmp/run-1");
        let (program, args) = sandbox.command(
            &root,
            std::slice::from_ref(&run),
            Path::new("/bin/sh"),
            &["-c".to_owned(), "true".to_owned()],
        );
        assert_eq!(program, PathBuf::from("/usr/bin/bwrap"));
        let joined = args.join(" ");
        for expected in [
            "--tmpfs /run",
            "--tmpfs /tmp",
            "--ro-bind /tmp/root /tmp/root",
            "--bind /tmp/root/tmp/run-1 /tmp/root/tmp/run-1",
            "--unshare-net",
            "--unshare-pid",
            "--unshare-ipc",
            "--unshare-uts",
            "--unshare-cgroup-try",
            "--cap-drop ALL",
            "--die-with-parent",
        ] {
            assert!(joined.contains(expected), "missing {expected} in {joined}");
        }
        assert!(
            !joined.contains("--bind /tmp/root /tmp/root"),
            "the whole root must not be writable: {joined}"
        );
    }
}

fn network_is_denied(parent_netns: Option<&str>) -> bool {
    use std::net::{TcpStream, UdpSocket};
    match UdpSocket::bind(("127.0.0.1", 0)) {
        // The macOS sandbox refuses the socket itself.
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return true,
        Err(_) => {}
        Ok(socket) => drop(socket),
    }
    #[cfg(target_os = "linux")]
    if let (Some(parent), Ok(mine)) = (parent_netns, fs::read_link("/proc/self/ns/net")) {
        // bwrap gives the child its own network namespace, so even a successful
        // socket has nowhere to reach.
        if mine.to_string_lossy() != parent {
            return true;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = parent_netns;
    // TEST-NET-3 is never routed on the public internet; an unsandboxed host
    // either connects or times out, and neither counts as denial. Only an
    // explicit refusal does.
    match TcpStream::connect_timeout(
        &"203.0.113.1:9".parse().expect("literal address"),
        Duration::from_secs(2),
    ) {
        Ok(_) => false,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => true,
        Err(_) => false,
    }
}
