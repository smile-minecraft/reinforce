//! Running a tool as a locked-down child process.
//!
//! Every child starts from an empty environment. Only the variables listed in
//! [`environment`] survive, and all of them point inside the root; user
//! tokens, proxy credentials, `PYTHONPATH`, `LD_*`/`DYLD_*` and the SSH agent
//! socket are therefore invisible. The working directory is a fresh
//! `tmp/run-<id>` directory that is removed afterwards, standard input is
//! closed, and both output streams are drained continuously into a bounded
//! tail.
//!
//! A deadline, Ctrl-C or an output overrun terminates the whole process tree:
//! on Unix the child leads its own process group and the group is killed; on
//! Windows the child runs inside a Job Object that is terminated as a unit.
//! Output is captured by two threads because the crate has no async runtime.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::lock::RootLock;
use crate::root::Root;
use crate::sandbox::{Isolation, Sandbox};

/// Retained tail per stream.
pub const OUTPUT_TAIL_BYTES: usize = 256 * 1024;
/// The run is stopped once either stream produced this many bytes.
pub const OUTPUT_TOTAL_LIMIT: u64 = 16 * 1024 * 1024;
/// Default deadline for `tool run`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a killed tree gets to disappear before it is reported as stuck.
const REAP_GRACE: Duration = Duration::from_secs(5);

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
pub fn environment(root: &Root, offline: bool) -> BTreeMap<OsString, OsString> {
    let mut env = BTreeMap::new();
    let join = |relative: &[&str]| {
        let mut path = root.path.clone();
        for part in relative {
            path.push(part);
        }
        path
    };
    let mut set = |name: &str, value: PathBuf| {
        env.insert(OsString::from(name), value.into_os_string());
    };
    let home = join(&["home"]);
    set("HOME", home.clone());
    set("USERPROFILE", home.clone());
    set("TMPDIR", join(&["tmp"]));
    set("TEMP", join(&["tmp"]));
    set("TMP", join(&["tmp"]));
    set("XDG_CACHE_HOME", join(&["cache", "xdg"]));
    set("XDG_CONFIG_HOME", home.join(".config"));
    set("XDG_DATA_HOME", home.join(".local").join("share"));
    set("XDG_STATE_HOME", home.join(".local").join("state"));
    set("XDG_RUNTIME_DIR", join(&["tmp", "runtime"]));
    set("UV_CACHE_DIR", join(&["cache", "uv"]));
    set("UV_PYTHON_INSTALL_DIR", join(&["runtimes", "python"]));
    set("UV_TOOL_DIR", join(&["engines", "uv-tools"]));
    set("UV_TOOL_BIN_DIR", home.join(".local").join("bin"));
    set("UV_PYTHON_PREFERENCE", PathBuf::from("only-managed"));
    set("UV_NO_CONFIG", PathBuf::from("1"));
    set("UV_NO_MODIFY_PATH", PathBuf::from("1"));
    set("HF_HOME", join(&["cache", "huggingface"]));
    set("MODELSCOPE_CACHE", join(&["cache", "modelscope"]));
    set("MINERU_HOME", join(&["cache", "mineru"]));
    set("PYTHONNOUSERSITE", PathBuf::from("1"));
    set("PYTHONDONTWRITEBYTECODE", PathBuf::from("1"));
    if offline {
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
    env.insert(OsString::from("PATH"), OsString::from(path_value(root)));
    env
}

/// Directories on the child's `PATH`: controlled runtimes first, then only the
/// system directories needed to find the operating system's own programs.
fn path_value(root: &Root) -> String {
    let mut entries: Vec<PathBuf> = Vec::new();
    entries.push(root.path.join("home").join(".local").join("bin"));
    let runtimes = root.path.join("runtimes");
    let mut installed: Vec<PathBuf> = Vec::new();
    if let Ok(names) = fs::read_dir(&runtimes) {
        for name in names.flatten() {
            if !name.path().is_dir() {
                continue;
            }
            if let Ok(versions) = fs::read_dir(name.path()) {
                for version in versions.flatten() {
                    if version.path().is_dir() {
                        installed.push(version.path());
                    }
                }
            }
        }
    }
    installed.sort();
    entries.extend(installed);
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
const BASE_DIRECTORIES: [&str; 15] = [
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
    "cache/huggingface",
    "cache/modelscope",
    "cache/mineru",
    "runtimes",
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
}

/// How the run ended.
#[derive(Debug, Clone, Serialize)]
pub struct RunOutcome {
    pub exit_code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub output_limit_exceeded: bool,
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

    /// Kills the child's whole process tree and reaps it.
    fn terminate(&mut self) {
        #[cfg(unix)]
        {
            // The child leads its own process group (see `process_group(0)`),
            // so the group id equals its pid. A group signal reaches every
            // descendant that did not create a new group on purpose.
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(self.pid as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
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

    let (program, args) = sandbox.command(&spec.program, &spec.args);
    let mut command = Command::new(&program);
    command
        .args(&args)
        .env_clear()
        .envs(environment(root, spec.offline))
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
    let stdout_handle = spawn_reader(
        child.take_stdout(),
        Arc::clone(&stdout),
        Arc::clone(&over_limit),
    );
    let stderr_handle = spawn_reader(
        child.take_stderr(),
        Arc::clone(&stderr),
        Arc::clone(&over_limit),
    );

    let mut timed_out = false;
    let mut cancelled = false;
    let mut output_limit_exceeded = false;
    let status = loop {
        if interrupted() {
            cancelled = true;
            child.terminate();
            break child.wait();
        }
        if started.elapsed() >= spec.timeout {
            timed_out = true;
            child.terminate();
            break child.wait();
        }
        if over_limit.load(Ordering::SeqCst) {
            output_limit_exceeded = true;
            child.terminate();
            break child.wait();
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                child.terminate();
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

    // The pipes close once the tree is gone, so both readers finish now.
    let _ = stdout_handle.join();
    let _ = stderr_handle.join();

    let stdout_text = stdout.lock().expect("output capture").text();
    let stderr_text = stderr.lock().expect("output capture").text();
    let duration = started.elapsed();
    let exit_code = status.code();
    let success = status.success() && !timed_out && !cancelled;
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
        stdout_tail: stdout_text,
        stderr_tail: stderr_text,
        duration_ms: duration.as_millis() as u64,
        isolation: sandbox.isolation(),
        log,
    })
}

fn spawn_reader<R: Read + Send + 'static>(
    reader: Option<R>,
    capture: Arc<Mutex<Capture>>,
    over_limit: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut reader) = reader else {
            return;
        };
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
    })
}

/// One run's facts, written to `logs/` without stdin, file contents or
/// environment values.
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

/// Locates an executable installed under `runtimes/<name>/<version>/`.
pub fn runtime_binary(root: &Root, name: &str, binary: &str) -> Result<PathBuf> {
    let directory = root.path.join("runtimes").join(name);
    let versions = fs::read_dir(&directory).map_err(|error| {
        Error::Environment(format!(
            "{} is not installed; run `reinforce-kit tool install {name}` first ({error})",
            name
        ))
    })?;
    let mut candidates: Vec<PathBuf> = versions
        .flatten()
        .map(|entry| entry.path().join(binary))
        .filter(|path| path.is_file())
        .collect();
    candidates.sort();
    candidates.pop().ok_or_else(|| {
        Error::Environment(format!(
            "{} is not installed; run `reinforce-kit tool install {name}` first",
            name
        ))
    })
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
