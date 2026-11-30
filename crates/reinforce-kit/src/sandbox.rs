//! Offline isolation levels.
//!
//! An offline run is only called `sandboxed` after the operating system itself
//! refused a write outside the root and a network connection. Guessing from the
//! presence of a program is not enough:
//!
//! * macOS runs the child through `/usr/bin/sandbox-exec` with a profile that
//!   allows normal execution but denies all network operations and every write
//!   outside the root (only `/dev` is exempt, for `/dev/null` and friends).
//! * Linux runs the child through `bwrap`: the system stays read-only, the root
//!   is bound read-write, the network and pid namespaces are unshared, and the
//!   sandbox dies with its parent.
//! * Windows has no supported mechanism in this version, so every run is
//!   `redirected`: the environment is isolated, but writes and network are not
//!   restricted.
//!
//! Before an offline run the level is measured with a probe executed inside the
//! sandbox. A successful measurement is cached per root and system version; a
//! failure is never cached, so installing `bwrap` takes effect immediately.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::root::Root;

/// Deadline for one sandbox start plus its three probes.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// How strongly a run is isolated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    /// Only the environment is redirected.
    Redirected,
    /// The operating system additionally denies writes outside the root and
    /// all network access.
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
    SandboxExec(String),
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
    /// The root bwrap mounts read-write; the other platforms do not need it.
    #[cfg(target_os = "linux")]
    root: PathBuf,
}

impl Sandbox {
    fn with_plan(
        root: &Root,
        plan: Plan,
        isolation: Isolation,
        reason: String,
        checked: bool,
    ) -> Self {
        // Only bwrap needs the root path; the other platforms record it nowhere.
        #[cfg(not(target_os = "linux"))]
        let _ = root;
        Self {
            plan,
            isolation,
            reason,
            checked,
            #[cfg(target_os = "linux")]
            root: root.path.clone(),
        }
    }

    /// The level used when the platform has no mechanism.
    pub fn redirected(reason: impl Into<String>) -> Self {
        Self {
            plan: Plan::None,
            isolation: Isolation::Redirected,
            reason: reason.into(),
            checked: false,
            #[cfg(target_os = "linux")]
            root: PathBuf::new(),
        }
    }

    /// Measures the best available level for `root`. Never fails: a sandbox
    /// that cannot run is a `redirected` decision with the reason attached.
    pub fn detect(root: &Root) -> Self {
        match std::env::current_exe() {
            Ok(probe) => Self::detect_with(root, &probe),
            // Without a probe program the sandbox cannot be measured, so it is
            // not claimed.
            Err(error) => Self::with_plan(
                root,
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
            return Self::with_plan(root, Plan::None, Isolation::Redirected, reason, false);
        }
        let plan = match kind {
            #[cfg(target_os = "macos")]
            SandboxKind::SandboxExec => Plan::SandboxExec(profile(root)),
            #[cfg(target_os = "linux")]
            SandboxKind::Bubblewrap => match path {
                Some(path) => Plan::Bubblewrap(path),
                None => Plan::None,
            },
            _ => Plan::None,
        };
        if let Some(cached) = read_cache(root, kind) {
            return Self::with_plan(
                root,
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
                    root,
                    plan,
                    Isolation::Sandboxed,
                    format!(
                        "{} passed a live probe: writes outside the root and network access were denied",
                        kind.as_str()
                    ),
                    true,
                )
            }
            Err(error) => {
                reason = format!("{} cannot be used: {error}", kind.as_str());
                Self::with_plan(root, Plan::None, Isolation::Redirected, reason, true)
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
            Plan::SandboxExec(_) => SandboxKind::SandboxExec,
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
    pub fn probe_arguments(&self, inside: &Path, outside: &Path) -> Vec<String> {
        let mut args = vec![
            "internal-sandbox-probe".to_owned(),
            "--inside".to_owned(),
            inside.display().to_string(),
            "--outside".to_owned(),
            outside.display().to_string(),
        ];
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
    pub fn command(&self, program: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
        match &self.plan {
            Plan::None => (program.to_path_buf(), args.to_vec()),
            #[cfg(target_os = "macos")]
            Plan::SandboxExec(profile) => {
                let mut wrapped = vec![
                    "-p".to_owned(),
                    profile.clone(),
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
                    "--bind".to_owned(),
                    self.root.display().to_string(),
                    self.root.display().to_string(),
                    "--unshare-net".to_owned(),
                    "--unshare-pid".to_owned(),
                    "--die-with-parent".to_owned(),
                    "--new-session".to_owned(),
                    "--".to_owned(),
                    program.to_string_lossy().into_owned(),
                ];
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

/// Builds the macOS profile for `root`. Strings are escaped for SBPL, so a
/// root with spaces, quotes, backslashes or non-ASCII characters is safe.
#[cfg(target_os = "macos")]
fn profile(root: &Root) -> String {
    format!(
        "(version 1)\n(allow default)\n(deny network*)\n(deny file-write*)\n(allow file-write* (subpath \"{root}\"))\n(allow file-write* (subpath \"/dev\"))\n",
        root = escape(&root.path.display().to_string())
    )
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
    /// Runs the three probes inside `plan`. A sandbox that fails any of them is
    /// not usable.
    fn probe_with(root: &Root, plan: &Plan, probe_program: &Path) -> Result<()> {
        let probe = ProbePaths::create(root)?;
        let sandbox = Self::with_plan(
            root,
            plan.clone(),
            Isolation::Sandboxed,
            String::new(),
            false,
        );
        let executable = probe_program;
        let args = sandbox.probe_arguments(&probe.inside, &probe.outside);
        let (program, args) = sandbox.command(executable, &args);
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
        Ok(())
    }
}

struct ProbePaths {
    directory: PathBuf,
    inside: PathBuf,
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
        let outside_directory = std::env::temp_dir();
        if outside_directory.starts_with(&root.path) {
            return Err(Error::Environment(format!(
                "the system temporary directory {} is inside the root; the sandbox probe cannot prove that writes outside the root are denied",
                outside_directory.display()
            )));
        }
        let outside = outside_directory.join(format!(
            ".reinforce-kit-sandbox-probe-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_file(&outside);
        Ok(Self {
            inside: directory.join("inside"),
            outside,
            directory,
        })
    }
}

impl Drop for ProbePaths {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
        let _ = fs::remove_file(&self.outside);
    }
}

/// Memory of a successful probe, keyed by root and system version.
#[derive(Debug, Serialize, Deserialize)]
struct CacheEntry {
    format: u32,
    kind: String,
    system: String,
    checked_at: String,
}

fn cache_path(root: &Root, kind: SandboxKind) -> PathBuf {
    let mut hasher = Sha256::new();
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
    (entry.format == 1 && entry.kind == kind.as_str() && entry.system == system_version())
        .then_some(entry)
}

fn write_cache(root: &Root, kind: SandboxKind) {
    let path = cache_path(root, kind);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let entry = CacheEntry {
        format: 1,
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
///
/// Network denial is proven in one of three ways, because the platforms
/// enforce it differently: creating a socket is refused (macOS sandbox), the
/// process runs in a new network namespace (Linux bwrap), or the operating
/// system refuses the connection. A plain host without any sandbox can bind a
/// socket and connect, so it never passes.
pub fn probe_inside(
    inside: &Path,
    outside: &Path,
    parent_netns: Option<&str>,
) -> std::result::Result<(), String> {
    fs::write(inside, b"inside")
        .map_err(|error| format!("write inside the root failed: {error}"))?;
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
