//! Everything that differs between macOS, Linux and Windows.
//!
//! The rest of the crate works on the common `std::fs` surface. This module
//! keeps the platform rules in one place: where per-user settings live, how a
//! symbolic link or a Windows junction is recognized, how it is removed, and
//! how a short-lived probe program is run with a timeout.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `std::env::consts::OS`, used verbatim in JSON output.
pub fn os() -> &'static str {
    std::env::consts::OS
}

/// `std::env::consts::ARCH`, used verbatim in JSON output.
pub fn arch() -> &'static str {
    std::env::consts::ARCH
}

/// Per-user configuration directory, following each platform's convention.
///
/// The toolkit stores one small settings file there. Everything else lives in
/// the root directory, which is why this is the only platform location the CLI
/// ever writes to.
#[cfg(target_os = "macos")]
pub fn config_dir() -> Option<PathBuf> {
    home().map(|home| home.join("Library").join("Application Support"))
}

#[cfg(windows)]
pub fn config_dir() -> Option<PathBuf> {
    absolute_env("APPDATA")
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn config_dir() -> Option<PathBuf> {
    // XDG requires an absolute path; a relative value is ignored by spec.
    absolute_env("XDG_CONFIG_HOME").or_else(|| home().map(|home| home.join(".config")))
}

#[cfg(not(any(unix, windows)))]
pub fn config_dir() -> Option<PathBuf> {
    None
}

#[cfg(unix)]
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn absolute_env(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name).filter(|value| !value.is_empty())?;
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

/// Canonicalizes a path for storage, JSON output and containment checks.
///
/// On Windows, `std::fs::canonicalize` returns a verbatim `\\?\` path, which
/// would leak into the settings file, JSON and any later child process
/// arguments. `dunce` keeps the plain form whenever it stays valid. Every
/// canonical path in the root code goes through this function so all
/// containment comparisons share one normalization.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    dunce::canonicalize(path)
}

/// True for a symbolic link on Unix and for any Windows reparse point, which
/// covers both symlinks and junctions. Measurements, directory walks and
/// deletions must never follow these.
#[cfg(unix)]
pub fn is_link_like(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
pub fn is_link_like(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(any(unix, windows)))]
pub fn is_link_like(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// Removes a link itself, never its target. Windows needs `remove_dir` for
/// junctions and directory symlinks because they carry the directory attribute.
#[cfg(windows)]
pub fn remove_link(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    if metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(not(windows))]
pub fn remove_link(path: &Path, _metadata: &fs::Metadata) -> io::Result<()> {
    fs::remove_file(path)
}

/// Creates a symbolic link to a file.
#[cfg(unix)]
pub fn symlink_file(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub fn symlink_file(target: &Path, link: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(not(any(unix, windows)))]
pub fn symlink_file(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symbolic links are not supported on this platform",
    ))
}

/// Runs a probe program with a deadline and returns its standard output.
///
/// Doctor uses this only for vendor detection (NVIDIA). The program is invoked
/// through `argv` without a shell, its input is closed, stderr is discarded and
/// a program that outlives the deadline is killed. A missing program is simply
/// `None`; nothing is installed or downloaded.
pub fn run_probe(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}
