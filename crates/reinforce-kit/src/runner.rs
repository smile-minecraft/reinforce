//! Running a tool as a locked-down child process.
//!
//! Every child starts from an empty environment. Only the variables listed in
//! [`environment`] survive, and all of them point inside the root; user
//! tokens, proxy credentials, `PYTHONPATH`, `LD_*`/`DYLD_*` and the SSH agent
//! socket are therefore invisible. A run gets a fresh `tmp/run-<id>` working
//! directory that is removed afterwards, standard input is closed, and both
//! output streams are drained continuously into a bounded tail.
//!
//! A deadline, Ctrl-C, an output overrun or the leader exiting normally
//! terminates the whole process tree. Unix children lead their own process
//! group, which is killed as a unit; descendants that created a new session are
//! found with `ps` snapshots taken while the run is active and killed one by
//! one. That fallback is best effort: a descendant that both escapes the group
//! and is spawned in the last snapshot interval can survive, which the outcome
//! reports as incomplete output rather than claiming the tree was stopped. On
//! Windows the child runs inside a Job Object that is terminated as a unit.
//! Linux sandboxed runs additionally die with their pid namespace.
//!
//! Output is captured by two threads because the crate has no async runtime; the
//! main loop never joins them without a bound.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::lock::RootLock;
use crate::root::Root;
use crate::sandbox::{Isolation, Sandbox};
use crate::tool;

/// Retained tail per stream.
pub const OUTPUT_TAIL_BYTES: usize = 256 * 1024;
/// The run is stopped once either stream produced this many bytes.
pub const OUTPUT_TOTAL_LIMIT: u64 = 16 * 1024 * 1024;
/// Default deadline for `tool run`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a killed tree gets to disappear before it is reported as stuck.
const REAP_GRACE: Duration = Duration::from_secs(5);
/// How long to wait for the output readers after the tree was stopped.
const READER_GRACE: Duration = Duration::from_secs(3);
/// How often `ps` is sampled to remember descendants that left the process
/// group.
const DESCENDANT_SCAN: Duration = Duration::from_secs(1);

/// On Windows the Job Object wrapper only reports the leader as exited once the
/// whole job is empty, so the leader itself is polled separately.
#[cfg(windows)]
const LEADER_POLL: Duration = Duration::from_millis(100);

/// Directory that a single run may use. It is unique per process and run.
pub struct RunDirectory {
    pub path: PathBuf,
}

impl RunDirectory {
    pub fn create(root: &Root) -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("run-{}-{nanos}-{sequence}", std::process::id());
        let path = root.path.join("tmp").join(name);
        fs::create_dir_all(&path).map_err(|error| Error::io(path.display(), error))?;
        Ok(Self { path })
    }
}

impl Drop for RunDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// The environment every child gets. Nothing else is inherited.
///
/// An offline run keeps HOME, the temporary directories, the XDG directories
/// and the uv cache inside its own run directory, so it cannot change what a
/// later online install would read. An online run keeps the root's home but
/// still uses a run-scoped uv cache unless the caller asks for the root cache
/// (only environment installs and rebuilds do).
pub fn environment(
    root: &Root,
    spec: &RunSpec,
    run_directory: &Path,
) -> BTreeMap<OsString, OsString> {
    let mut env = BTreeMap::new();
    let root_path = |relative: &[&str]| {
        let mut path = root.path.clone();
        for part in relative {
            path.push(part);
        }
        path
    };
    let run_path = |relative: &[&str]| {
        let mut path = run_directory.to_path_buf();
        for part in relative {
            path.push(part);
        }
        path
    };
    let home = if spec.isolated_home {
        run_path(&["home"])
    } else {
        root_path(&["home"])
    };
    let temporary = if spec.isolated_home {
        run_path(&["tmp"])
    } else {
        root_path(&["tmp"])
    };
    let xdg_cache = if spec.isolated_home {
        run_path(&["cache"])
    } else {
        root_path(&["cache", "xdg"])
    };
    let mut set = |name: &str, value: PathBuf| {
        env.insert(OsString::from(name), value.into_os_string());
    };
    set("HOME", home.clone());
    set("USERPROFILE", home.clone());
    set("TMPDIR", temporary.clone());
    set("TEMP", temporary.clone());
    set("TMP", temporary.clone());
    set("XDG_CACHE_HOME", xdg_cache);
    set("XDG_CONFIG_HOME", home.join(".config"));
    set("XDG_DATA_HOME", home.join(".local").join("share"));
    set("XDG_STATE_HOME", home.join(".local").join("state"));
    set("XDG_RUNTIME_DIR", temporary.join("runtime"));
    set(
        "UV_CACHE_DIR",
        spec.uv_cache
            .clone()
            .unwrap_or_else(|| run_path(&["uv-cache"])),
    );
    set("UV_PYTHON_INSTALL_DIR", root_path(&["runtimes", "python"]));
    set("UV_TOOL_DIR", root_path(&["engines", "uv-tools"]));
    set("UV_TOOL_BIN_DIR", root_path(&["home", ".local", "bin"]));
    set("UV_PYTHON_PREFERENCE", PathBuf::from("only-managed"));
    set("UV_NO_CONFIG", PathBuf::from("1"));
    set("UV_NO_MODIFY_PATH", PathBuf::from("1"));
    set("HF_HOME", root_path(&["models", "huggingface"]));
    set("MODELSCOPE_CACHE", root_path(&["models", "modelscope"]));
    set("MINERU_HOME", root_path(&["models", "mineru"]));
    set("PYTHONNOUSERSITE", PathBuf::from("1"));
    set("PYTHONDONTWRITEBYTECODE", PathBuf::from("1"));
    if spec.offline {
        set("UV_OFFLINE", PathBuf::from("1"));
    }
    #[cfg(windows)]
    {
        set("APPDATA", home.join("AppData").join("Roaming"));
        set("LOCALAPPDATA", home.join("AppData").join("Local"));
        // Windows itself needs these to load system DLLs and to report the
        // machine it runs on; Python and uv read the processor variables.
        // They carry no user identity or credential, and none of them can point
        // outside the system installation.
        for name in [
            "SystemRoot",
            "SYSTEMDRIVE",
            "WINDIR",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
        ] {
            if let Some(value) = std::env::var_os(name) {
                env.insert(OsString::from(name), value);
            }
        }
        if let Some(value) = std::env::var_os("PATHEXT") {
            env.insert(OsString::from("PATHEXT"), value);
        }
    }
    // An engine's own variables follow the whitelist: they describe where that
    // engine reads its models and must not be overwritten by inherited ones.
    // They are inserted after the `set` closure above is done with `env`, so the
    // closure cannot hold a second mutable borrow of it.
    for (name, value) in &spec.extra_env {
        env.insert(OsString::from(name), OsString::from(value));
    }
    env.insert(OsString::from("PATH"), OsString::from(path_value(root)));
    for (name, path) in &spec.env_paths {
        env.insert(OsString::from(name), path.clone().into_os_string());
    }
    env
}

/// Rejects an extra environment entry that could reach outside the root or
/// change how the dynamic loader starts the child.
fn validate_env_paths(root: &Root, env_paths: &[(String, PathBuf)]) -> Result<()> {
    for (name, path) in env_paths {
        let valid_name = !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
        if !valid_name || name.starts_with("LD_") || name.starts_with("DYLD_") {
            return Err(Error::Environment(format!(
                "refusing to set the child environment variable `{name}`"
            )));
        }
        if !workspace_inside(&root.path, path) {
            return Err(Error::Environment(format!(
                "refusing to set `{name}` to {}: it is outside the root {}",
                path.display(),
                root.path.display()
            )));
        }
    }
    Ok(())
}

/// Lexical containment: the path is absolute and, once `.` and `..` are folded
/// away, never leaves the root.
fn workspace_inside(root: &Path, path: &Path) -> bool {
    path.is_absolute() && crate::workspace::is_inside(root, path)
}

/// Directories on the child's `PATH`: only the pinned tool versions and the
/// system directories needed to find the operating system's own programs. A
/// stale or user-placed version is never reachable by name.
fn path_value(root: &Root) -> String {
    let mut entries: Vec<PathBuf> = Vec::new();
    for tool in &tool::TOOLS {
        let directory = tool::pinned_directory(root, tool);
        if directory.is_dir() {
            entries.push(directory);
        }
    }
    #[cfg(windows)]
    {
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            let root = PathBuf::from(system_root);
            entries.push(root.join("system32"));
            entries.push(root.clone());
            entries.push(root.join("System32").join("Wbem"));
        }
    }
    #[cfg(not(windows))]
    {
        for directory in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            entries.push(PathBuf::from(directory));
        }
    }
    std::env::join_paths(entries)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Directories every root needs for the redirected environment.
const BASE_DIRECTORIES: [&str; 18] = [
    "home",
    "home/.config",
    "home/.local/share",
    "home/.local/state",
    "home/.local/bin",
    "tmp",
    "tmp/runtime",
    "cache",
    "cache/uv",
    "cache/xdg",
    "models",
    "models/huggingface",
    "models/modelscope",
    "models/mineru",
    "runtimes",
    "runtimes/python",
    "engines",
    "logs",
];

/// Windows keeps `APPDATA` and `LOCALAPPDATA` inside the root home too.
const WINDOWS_DIRECTORIES: [&str; 2] = ["home/AppData/Roaming", "home/AppData/Local"];
const EXTRA_DIRECTORIES: &[&str] = if cfg!(windows) {
    &WINDOWS_DIRECTORIES
} else {
    &[]
};

/// Makes sure the directories the child may write to exist.
pub fn prepare_directories(root: &Root) -> Result<()> {
    for relative in BASE_DIRECTORIES.iter().chain(EXTRA_DIRECTORIES) {
        let directory = root.path.join(relative);
        fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let runtime = root.path.join("tmp").join("runtime");
        let _ = fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// What to run.
pub struct RunSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub label: String,
    pub timeout: Duration,
    pub offline: bool,
    /// Offline runs keep HOME, temporary and XDG directories inside the run
    /// directory.
    pub isolated_home: bool,
    /// `Some` selects the root's uv cache; a run otherwise gets its own cache so
    /// it cannot poison what a later install reads.
    pub uv_cache: Option<PathBuf>,
    /// Extra paths a sandboxed run may write, in addition to its run directory.
    pub write_paths: Vec<PathBuf>,
    /// Extra variables for this run. They are values the caller computed from
    /// the root and the engine, never inherited ones, so the whitelist stays a
    /// whitelist: a token or proxy variable in the parent cannot ride in here.
    pub extra_env: Vec<(String, String)>,
    /// Extra environment variables, each pointing at a directory the kit owns
    /// inside the root. They are applied after the whitelisted environment, so
    /// a tool cache that would otherwise live in the run directory (and be lost
    /// afterwards) can point at the root instead. [`run_with`] rejects a name it
    /// must not set and a path outside the root.
    pub env_paths: Vec<(String, PathBuf)>,
}

impl RunSpec {
    pub fn new(
        program: PathBuf,
        args: Vec<String>,
        label: String,
        timeout: Duration,
        offline: bool,
    ) -> Self {
        Self {
            program,
            args,
            label,
            timeout,
            offline,
            isolated_home: offline,
            uv_cache: None,
            write_paths: Vec::new(),
            extra_env: Vec::new(),
            env_paths: Vec::new(),
        }
    }

    /// Adds an engine-specific variable. Only names the engine's own module
    /// names are accepted by its caller; nothing here is read from the parent
    /// process.
    pub fn with_env(mut self, name: &str, value: impl Into<String>) -> Self {
        self.extra_env.push((name.to_owned(), value.into()));
        self
    }

    /// Points one extra variable at a directory inside the root.
    pub fn with_env_path(mut self, name: &str, path: PathBuf) -> Self {
        self.env_paths.push((name.to_owned(), path));
        self
    }
}

/// How the run ended.
#[derive(Debug, Clone, Serialize)]
pub struct RunOutcome {
    pub exit_code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub output_limit_exceeded: bool,
    /// False when the output readers had to be abandoned because a descendant
    /// still held a pipe; the captured tail may then be incomplete.
    pub output_incomplete: bool,
    pub stdout_tail: String,
    pub stderr_tail: String,
    pub duration_ms: u64,
    pub isolation: Isolation,
    pub log: Option<PathBuf>,
}

/// A captured stream: only the tail is kept, but every byte is counted.
#[derive(Default)]
struct Capture {
    tail: VecDeque<u8>,
    total: u64,
}

impl Capture {
    fn push(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u64;
        self.tail.extend(bytes.iter().copied());
        while self.tail.len() > OUTPUT_TAIL_BYTES {
            self.tail.pop_front();
        }
    }

    fn text(&self) -> String {
        let bytes: Vec<u8> = self.tail.iter().copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

struct ChildTree {
    #[cfg(unix)]
    inner: std::process::Child,
    #[cfg(windows)]
    inner: Box<dyn process_wrap::std::ChildWrapper>,
    /// Unix signals the process group by this id; Windows terminates the job
    /// instead, but the id is still logged.
    pid: u32,
}

impl ChildTree {
    fn spawn(command: Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let mut command = command;
            let inner = command.spawn()?;
            let pid = inner.id();
            Ok(Self { inner, pid })
        }
        #[cfg(windows)]
        {
            use process_wrap::std::{CommandWrap, JobObject};
            let mut wrap = CommandWrap::from(command);
            wrap.wrap(JobObject);
            let inner = wrap.spawn()?;
            let pid = inner.id();
            Ok(Self { inner, pid })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let mut command = command;
            let inner = command.spawn()?;
            let pid = inner.id();
            Ok(Self { inner, pid })
        }
    }

    fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        #[cfg(windows)]
        {
            self.inner.stdout().take()
        }
        #[cfg(not(windows))]
        {
            self.inner.stdout.take()
        }
    }

    fn take_stderr(&mut self) -> Option<std::process::ChildStderr> {
        #[cfg(windows)]
        {
            self.inner.stderr().take()
        }
        #[cfg(not(windows))]
        {
            self.inner.stderr.take()
        }
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.inner.try_wait()
    }

    /// Kills everything that is still part of the child tree and reaps the
    /// leader. Safe to call after the leader already exited.
    fn terminate(&mut self, remembered: &Remembered) {
        // Only the Unix branch kills remembered descendants; Windows terminates
        // the whole Job Object instead.
        #[cfg(not(unix))]
        let _ = remembered;
        #[cfg(unix)]
        {
            // The child leads its own process group (see `process_group(0)`),
            // so the group id equals its pid. A group signal reaches every
            // descendant that did not create a new group on purpose.
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(self.pid as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
            // Descendants that started a new session are not in the group.
            // Only pids whose start time and uid still match the snapshot are
            // signalled, so a reused pid is never killed by mistake.
            let rows = processes::process_table();
            for pid in processes::matching(remembered, &rows) {
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(pid as i32),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
        }
        #[cfg(windows)]
        {
            // `start_kill` on a Job Object child terminates the whole job.
            let _ = self.inner.start_kill();
        }
        let deadline = Instant::now() + REAP_GRACE;
        while Instant::now() < deadline {
            match self.inner.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => return,
            }
        }
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.inner.wait()
    }
}

/// Process identities are only needed on Unix: Windows terminates its Job
/// Object as a unit, so nothing is remembered there.
#[cfg(unix)]
mod processes {
    use std::collections::{BTreeMap, BTreeSet};

    use super::Command;

    /// One process as `ps` reported it: identity is the start time plus the
    /// uid, so a later reuse of the pid cannot be mistaken for the remembered
    /// process.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct ProcessRow {
        pid: u32,
        ppid: u32,
        uid: u32,
        start: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct ProcessIdentity {
        start: String,
        uid: u32,
    }

    pub(super) type Remembered = BTreeMap<u32, ProcessIdentity>;

    pub(super) fn process_table() -> Vec<ProcessRow> {
        let output = match Command::new("/bin/ps")
            .args(["-axo", "pid=,ppid=,uid=,lstart="])
            .env_clear()
            .output()
        {
            Ok(output) if output.status.success() => output,
            _ => return Vec::new(),
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let mut rows = Vec::new();
        for line in text.lines() {
            // The start time contains spaces, so the first three fields are
            // split off and the rest of the line is the start time.
            let mut fields = line.split_whitespace();
            let (Some(pid), Some(ppid), Some(uid)) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (Ok(pid), Ok(ppid), Ok(uid)) =
                (pid.parse::<u32>(), ppid.parse::<u32>(), uid.parse::<u32>())
            else {
                continue;
            };
            let start = fields.collect::<Vec<_>>().join(" ");
            if start.is_empty() {
                continue;
            }
            rows.push(ProcessRow {
                pid,
                ppid,
                uid,
                start,
            });
        }
        rows
    }

    fn identity(rows: &[ProcessRow], pid: u32) -> Option<ProcessIdentity> {
        rows.iter()
            .find(|row| row.pid == pid)
            .map(|row| ProcessIdentity {
                start: row.start.clone(),
                uid: row.uid,
            })
    }

    /// Descendants of `leader`, with the identity captured at the same moment.
    /// A visited set makes an inconsistent snapshot with a cycle terminate.
    pub(super) fn descendants(leader: u32, rows: &[ProcessRow]) -> Vec<(u32, ProcessIdentity)> {
        let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for row in rows {
            children.entry(row.ppid).or_default().push(row.pid);
        }
        let mut found = Vec::new();
        let mut visited = BTreeSet::from([leader]);
        let mut queue = vec![leader];
        while let Some(parent) = queue.pop() {
            if let Some(ids) = children.get(&parent) {
                for id in ids {
                    if !visited.insert(*id) {
                        continue;
                    }
                    if let Some(identity) = identity(rows, *id) {
                        found.push((*id, identity));
                        queue.push(*id);
                    }
                }
            }
        }
        found
    }

    /// Pure selection of remembered pids that still have the same identity.
    /// The current process and pid 1 are never selected, and a reused pid
    /// whose start time or uid differs is dropped.
    pub(super) fn matching(remembered: &Remembered, rows: &[ProcessRow]) -> Vec<u32> {
        let mut selected = Vec::new();
        for (pid, expected) in remembered {
            if *pid == 1 || *pid == std::process::id() {
                continue;
            }
            if identity(rows, *pid).as_ref() == Some(expected) {
                selected.push(*pid);
            }
        }
        selected
    }

    pub(super) fn remember(remembered: &mut Remembered, leader: u32) {
        let rows = process_table();
        for (pid, identity) in descendants(leader, &rows) {
            remembered.insert(pid, identity);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn row(pid: u32, ppid: u32, uid: u32, start: &str) -> ProcessRow {
            ProcessRow {
                pid,
                ppid,
                uid,
                start: start.to_owned(),
            }
        }

        #[test]
        fn a_reused_pid_is_not_selected_for_killing() {
            let rows = vec![
                row(40, 1, 501, "Mon Nov 30 03:00:00 2026"),
                row(41, 1, 501, "Mon Nov 30 04:00:00 2026"),
            ];
            let mut remembered = Remembered::new();
            remembered.insert(
                40,
                ProcessIdentity {
                    start: "Mon Nov 30 03:00:00 2026".to_owned(),
                    uid: 501,
                },
            );
            remembered.insert(
                41,
                ProcessIdentity {
                    start: "Mon Nov 30 03:00:00 2026".to_owned(),
                    uid: 501,
                },
            );
            assert_eq!(matching(&remembered, &rows), vec![40]);
        }

        #[test]
        fn a_cyclic_snapshot_does_not_loop_forever() {
            let rows = vec![
                row(10, 11, 501, "Mon Nov 30 03:00:00 2026"),
                row(11, 10, 501, "Mon Nov 30 03:00:01 2026"),
            ];
            let found = descendants(10, &rows);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].0, 11);
        }
    }
}

#[cfg(unix)]
use processes::{Remembered, remember};

#[cfg(not(unix))]
type Remembered = std::collections::BTreeMap<u32, ()>;

#[cfg(not(unix))]
fn remember(_remembered: &mut Remembered, _leader: u32) {}

#[cfg(windows)]
fn process_alive(pid: u32, started: Option<u64>) -> bool {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]));
    match system.process(Pid::from_u32(pid)) {
        Some(process) => started.is_none_or(|start| process.start_time() == start),
        None => false,
    }
}

#[cfg(windows)]
fn process_start_time(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]));
    system
        .process(Pid::from_u32(pid))
        .map(sysinfo::Process::start_time)
}

/// Set while a child runs and Ctrl-C was pressed. Reset before every run.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static HANDLER: OnceLock<()> = OnceLock::new();

fn install_interrupt_handler() {
    HANDLER.get_or_init(|| {
        let _ = ctrlc::set_handler(|| {
            INTERRUPTED.store(true, Ordering::SeqCst);
        });
    });
}

/// True when the process received an interrupt while the current run was
/// active. Exposed so a caller can report it.
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// Runs `spec.program` inside the root and returns its bounded output.
///
/// The caller must already hold the root lock it needs; this function takes a
/// shared lock so `gc` cannot delete the run directory.
pub fn run(root: &Root, sandbox: &Sandbox, spec: &RunSpec) -> Result<RunOutcome> {
    let shared = RootLock::shared(root)?;
    run_with(root, sandbox, spec, &shared)
}

/// Runs with a lock the caller already holds. Callers that hold the exclusive
/// lock (installs, environment builds) use this so they do not ask for a second
/// lock on the same root.
pub fn run_with(
    root: &Root,
    sandbox: &Sandbox,
    spec: &RunSpec,
    lock: &RootLock,
) -> Result<RunOutcome> {
    if lock.root() != root.path {
        return Err(Error::Environment(format!(
            "the held lock belongs to {} but the run targets {}",
            lock.root().display(),
            root.path.display()
        )));
    }
    install_interrupt_handler();
    INTERRUPTED.store(false, Ordering::SeqCst);
    prepare_directories(root)?;
    let run_directory = RunDirectory::create(root)?;
    prepare_run_directory(&run_directory, spec.isolated_home)?;

    let mut write_paths = vec![run_directory.path.clone()];
    for path in &spec.write_paths {
        write_paths.push(path.clone());
    }
    let write_paths = validate_write_paths(root, &write_paths)?;

    let (program, args) = sandbox.command(root, &write_paths, &spec.program, &spec.args);
    validate_env_paths(root, &spec.env_paths)?;
    let mut command = Command::new(&program);
    command
        .args(&args)
        .env_clear()
        .envs(environment(root, spec, &run_directory.path))
        .current_dir(&run_directory.path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let started = Instant::now();
    let mut child = ChildTree::spawn(command).map_err(|error| {
        Error::Environment(format!("cannot start {}: {error}", spec.program.display()))
    })?;

    let stdout = Arc::new(Mutex::new(Capture::default()));
    let stderr = Arc::new(Mutex::new(Capture::default()));
    let over_limit = Arc::new(AtomicBool::new(false));
    let (stdout_handle, stdout_done) = spawn_reader(
        child.take_stdout(),
        Arc::clone(&stdout),
        Arc::clone(&over_limit),
    );
    let (stderr_handle, stderr_done) = spawn_reader(
        child.take_stderr(),
        Arc::clone(&stderr),
        Arc::clone(&over_limit),
    );

    let mut remembered: Remembered = Remembered::new();
    let mut last_scan = Instant::now();
    #[cfg(windows)]
    let leader_started = process_start_time(child.pid);
    #[cfg(windows)]
    let mut last_leader_poll = Instant::now();
    let mut timed_out = false;
    let mut cancelled = false;
    let mut output_limit_exceeded = false;
    let status = loop {
        if last_scan.elapsed() >= DESCENDANT_SCAN {
            remember(&mut remembered, child.pid);
            last_scan = Instant::now();
        }
        #[cfg(windows)]
        if last_leader_poll.elapsed() >= LEADER_POLL {
            last_leader_poll = Instant::now();
            if !process_alive(child.pid, leader_started) {
                // The Job Object wrapper would not report this until the job is
                // empty, which is exactly the background-descendant case.
                child.terminate(&remembered);
                break child.wait();
            }
        }
        if interrupted() {
            cancelled = true;
            remember(&mut remembered, child.pid);
            child.terminate(&remembered);
            break child.wait();
        }
        if started.elapsed() >= spec.timeout {
            timed_out = true;
            remember(&mut remembered, child.pid);
            child.terminate(&remembered);
            break child.wait();
        }
        if over_limit.load(Ordering::SeqCst) {
            output_limit_exceeded = true;
            remember(&mut remembered, child.pid);
            child.terminate(&remembered);
            break child.wait();
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // The leader is reaped, so its pid must not be used as a scan
                // root again. Stop its group right away, then the remembered
                // descendants that still match their captured identity.
                child.terminate(&remembered);
                break Ok(status);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                child.terminate(&remembered);
                break Err(error);
            }
        }
    };
    let status = status.map_err(|error| {
        Error::Environment(format!(
            "cannot wait for {}: {error}",
            spec.program.display()
        ))
    })?;

    // Never join the readers without a bound: an escaped descendant can keep a
    // pipe open after the tree was stopped.
    let mut output_incomplete = false;
    for receiver in [stdout_done, stderr_done] {
        if receiver.recv_timeout(READER_GRACE) == Err(RecvTimeoutError::Timeout) {
            output_incomplete = true;
        }
    }
    drop(stdout_handle);
    drop(stderr_handle);

    let stdout_text = stdout.lock().expect("output capture").text();
    let stderr_text = stderr.lock().expect("output capture").text();
    let duration = started.elapsed();
    let exit_code = status.code();
    let success = status.success() && !timed_out && !cancelled && !output_limit_exceeded;
    let log = write_log(
        root,
        &RunLog {
            label: &spec.label,
            pid: child.pid,
            program: &spec.program,
            args: &spec.args,
            isolation: sandbox.isolation(),
            exit_code,
            duration,
            timed_out,
            cancelled,
            stdout: &stdout_text,
            stderr: &stderr_text,
        },
    )
    .ok();

    Ok(RunOutcome {
        exit_code,
        success,
        timed_out,
        cancelled,
        output_limit_exceeded,
        output_incomplete,
        stdout_tail: stdout_text,
        stderr_tail: stderr_text,
        duration_ms: duration.as_millis() as u64,
        isolation: sandbox.isolation(),
        log,
    })
}

/// Creates the run-scoped HOME/temp/XDG/cache directories when they are used.
fn prepare_run_directory(run_directory: &RunDirectory, isolated_home: bool) -> Result<()> {
    let mut relative: Vec<&str> = vec!["uv-cache"];
    if isolated_home {
        relative.extend([
            "home",
            "home/.config",
            "home/.local/share",
            "home/.local/state",
            "home/.local/bin",
            "tmp",
            "tmp/runtime",
            "cache",
        ]);
        #[cfg(windows)]
        relative.extend(["home/AppData/Roaming", "home/AppData/Local"]);
    }
    for directory in relative {
        let path = run_directory.path.join(directory);
        fs::create_dir_all(&path).map_err(|error| Error::io(path.display(), error))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let runtime = run_directory.path.join("tmp").join("runtime");
        let _ = fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Confirms every writable path is a canonical directory inside the root, and
/// never the root itself, `runtimes/`, the root manifest or the lock file.
pub fn validate_write_paths(root: &Root, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let manifest = root.path.join(crate::root::ROOT_FILE);
    let lock = root.path.join(crate::lock::LOCK_FILE);
    let runtimes = root.path.join("runtimes");
    let mut validated = Vec::new();
    for path in paths {
        let canonical = crate::platform::canonicalize(path)
            .map_err(|error| Error::io(path.display(), error))?;
        if canonical == root.path {
            return Err(Error::Environment(format!(
                "refusing to make the whole root writable to a child: {}",
                canonical.display()
            )));
        }
        if !canonical.starts_with(&root.path) {
            return Err(Error::Environment(format!(
                "refusing to make {} writable: it is outside the root {}",
                canonical.display(),
                root.path.display()
            )));
        }
        if canonical == runtimes || canonical.starts_with(&runtimes) {
            return Err(Error::Environment(format!(
                "refusing to make {} writable: runtimes/ must stay read-only for children",
                canonical.display()
            )));
        }
        if canonical == manifest || canonical == lock {
            return Err(Error::Environment(format!(
                "refusing to make {} writable: root state must stay read-only for children",
                canonical.display()
            )));
        }
        let cache = root.path.join("cache");
        let sandbox_cache = cache.join("sandbox");
        let logs = root.path.join("logs");
        if canonical == cache
            || canonical == sandbox_cache
            || canonical.starts_with(&sandbox_cache)
            || canonical == logs
            || canonical.starts_with(&logs)
        {
            return Err(Error::Environment(format!(
                "refusing to make {} writable: sandbox measurements and logs must stay read-only for children",
                canonical.display()
            )));
        }
        if !canonical.is_dir() {
            return Err(Error::Environment(format!(
                "refusing to make {} writable: it is not a directory",
                canonical.display()
            )));
        }
        validated.push(canonical);
    }
    Ok(validated)
}

fn spawn_reader<R: Read + Send + 'static>(
    reader: Option<R>,
    capture: Arc<Mutex<Capture>>,
    over_limit: Arc<AtomicBool>,
) -> (std::thread::JoinHandle<()>, Receiver<()>) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        if let Some(mut reader) = reader {
            let mut buffer = [0u8; 8 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        let mut capture = capture.lock().expect("output capture");
                        capture.push(&buffer[..read]);
                        if capture.total > OUTPUT_TOTAL_LIMIT {
                            over_limit.store(true, Ordering::SeqCst);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let _ = sender.send(());
    });
    (handle, receiver)
}

/// One run's facts, written to `logs/` without stdin, file contents or
/// environment values. The command arguments and the output tails are recorded.
struct RunLog<'a> {
    label: &'a str,
    pid: u32,
    program: &'a Path,
    args: &'a [String],
    isolation: Isolation,
    exit_code: Option<i32>,
    duration: Duration,
    timed_out: bool,
    cancelled: bool,
    stdout: &'a str,
    stderr: &'a str,
}

fn write_log(root: &Root, log: &RunLog<'_>) -> Result<PathBuf> {
    let RunLog {
        label,
        pid,
        program,
        args,
        isolation,
        exit_code,
        duration,
        timed_out,
        cancelled,
        stdout,
        stderr,
    } = *log;
    let directory = root.path.join("logs");
    fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let path = directory.join(format!("{label}-{}-{nanos}.log", std::process::id()));
    let mut text = String::new();
    text.push_str(&format!("program: {}\n", program.display()));
    text.push_str(&format!("pid: {pid}\n"));
    text.push_str(&format!("args: {}\n", args.join(" ")));
    text.push_str(&format!("isolation: {:?}\n", isolation));
    match exit_code {
        Some(code) => text.push_str(&format!("exit: {code}\n")),
        None => text.push_str("exit: terminated by a signal\n"),
    }
    if timed_out {
        text.push_str("timed out: yes\n");
    }
    if cancelled {
        text.push_str("cancelled: yes\n");
    }
    text.push_str(&format!("duration_ms: {}\n", duration.as_millis()));
    text.push_str("\nstdout (tail):\n");
    text.push_str(stdout);
    text.push_str("\nstderr (tail):\n");
    text.push_str(stderr);
    crate::config::write_atomic(&path, text.as_bytes())?;
    Ok(path)
}

/// Locates the pinned executable of `tool` inside the root. Only the version
/// named by the manifest is considered, so a higher-numbered directory planted
/// in `runtimes/` can never be executed by accident.
pub fn pinned_binary(root: &Root, tool: &tool::Tool) -> Result<PathBuf> {
    let binary = if cfg!(windows) {
        format!("{}.exe", tool.name)
    } else {
        tool.name.to_owned()
    };
    let path = tool::pinned_directory(root, tool).join(binary);
    if path.is_file() {
        Ok(path)
    } else {
        Err(Error::Environment(format!(
            "{} {} is not installed; run `reinforce-kit tool install {} --yes` first",
            tool.name, tool.version, tool.name
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_keeps_only_the_tail_but_counts_everything() {
        let mut capture = Capture::default();
        capture.push(&[b'a'; OUTPUT_TAIL_BYTES]);
        capture.push(&[b'b'; 10]);
        assert_eq!(capture.tail.len(), OUTPUT_TAIL_BYTES);
        assert_eq!(capture.total as usize, OUTPUT_TAIL_BYTES + 10);
        assert!(capture.text().ends_with(&"b".repeat(10)));
    }
}
