//! One file lock per root directory.
//!
//! Commands that change what a root contains take an exclusive lock, and a
//! running tool holds a shared lock for its whole lifetime. That keeps
//! `gc --yes` from deleting a temporary directory that a tool is still writing
//! to, and keeps two installs from racing for the same `runtimes/` entry.
//!
//! The lock is advisory and lives at the root itself, so it travels with the
//! data and needs no second per-user state. It is held for as long as the
//! [`RootLock`] value lives and released by the operating system when the
//! process exits, including on a crash.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use fs4::FileExt;

use crate::error::{Error, Result};
use crate::root::Root;

/// Lock file name inside the root directory.
pub const LOCK_FILE: &str = ".reinforce-kit.lock";

/// A held lock. Dropping it releases the lock.
#[derive(Debug)]
pub struct RootLock {
    _file: File,
    root: PathBuf,
}

impl RootLock {
    /// The lock for a command that writes anywhere inside the root. Fails
    /// immediately when another command (or a running tool) holds it.
    pub fn exclusive(root: &Root) -> Result<Self> {
        Self::acquire(root, false)
    }

    /// The lock a running tool holds so disposable paths it uses survive
    /// `gc --yes`.
    pub fn shared(root: &Root) -> Result<Self> {
        Self::acquire(root, true)
    }

    fn acquire(root: &Root, shared: bool) -> Result<Self> {
        let path = root.path.join(LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| Error::io(path.display(), error))?;
        let locked = if shared {
            FileExt::try_lock_shared(&file)
        } else {
            FileExt::try_lock(&file)
        };
        match locked {
            Ok(()) => Ok(Self {
                _file: file,
                root: root.path.clone(),
            }),
            Err(error) => {
                let _ = fs::metadata(&path);
                Err(Error::Environment(format!(
                    "{} is locked by another reinforce-kit command ({}). Wait for it to finish, or stop the running tool, then retry",
                    root.path.display(),
                    describe(&error)
                )))
            }
        }
    }
}

impl RootLock {
    /// The root this lock belongs to. A function that runs a child under an
    /// already-held lock checks this so a lock for another root cannot be
    /// mistaken for one.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn describe(error: &impl std::fmt::Display) -> String {
    let text = error.to_string();
    if text.is_empty() {
        "lock is held".to_owned()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root::Root;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn fake_root(path: PathBuf) -> Root {
        Root {
            path,
            root_id: Uuid::now_v7(),
            created_at: reinforce_core::Timestamp::now(),
        }
    }

    #[test]
    fn exclusive_lock_excludes_second_exclusive_and_shared_lock() {
        let directory = tempfile::tempdir().expect("temp dir");
        let root = fake_root(directory.path().to_path_buf());
        let first = RootLock::exclusive(&root).expect("first exclusive lock");
        assert!(RootLock::exclusive(&root).is_err());
        assert!(RootLock::shared(&root).is_err());
        drop(first);
        let shared = RootLock::shared(&root).expect("shared lock after release");
        assert!(RootLock::exclusive(&root).is_err());
        drop(shared);
        assert!(RootLock::exclusive(&root).is_ok());
    }

    #[test]
    fn a_shared_lock_can_be_taken_again_for_a_child_run() {
        let directory = tempfile::tempdir().expect("temp dir");
        let root = fake_root(directory.path().to_path_buf());
        let outer = RootLock::shared(&root).expect("outer shared lock");
        // The runner takes this lock for every child while a command already
        // holds one; two shared locks must never deadlock.
        let inner = RootLock::shared(&root).expect("inner shared lock");
        drop(inner);
        drop(outer);
        assert!(RootLock::exclusive(&root).is_ok());
    }
}
