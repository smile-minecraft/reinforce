//! Moving a root directory to a new path.
//!
//! The user moves the directory themselves; `root relocate` only checks that
//! the new path holds the same root (the `root_id` must match the settings
//! file), points the settings at it, and rebuilds the Python environments from
//! their recorded lock files. Virtual environments embed absolute paths, so
//! they cannot simply be moved; `workspaces/` and `models/` are data and are
//! never touched.
//!
//! A rebuild failure is reported per environment, leaves the settings pointing
//! at the new path, and can be retried by running the command again.

use std::path::Path;

use serde::Serialize;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::lock::RootLock;
use crate::python::{self, RebuildResult};
use crate::root::Root;
use crate::runner;

#[derive(Debug, Clone, Serialize)]
pub struct RelocateOutcome {
    pub previous_root: String,
    pub root: String,
    pub root_id: String,
    /// True when the path was already active and only the rebuild was retried.
    pub retried: bool,
    pub environments: Vec<RebuildResult>,
    pub failed: usize,
}

impl RelocateOutcome {
    pub fn all_rebuilt(&self) -> bool {
        self.failed == 0
    }
}

/// Adopts the already-moved root at `new_path`.
pub fn relocate(new_path: &Path) -> Result<RelocateOutcome> {
    let config = Config::load()?.ok_or_else(|| {
        Error::Environment(
            "no root directory is configured; there is nothing to relocate".to_owned(),
        )
    })?;
    let absolute = if new_path.is_absolute() {
        new_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| Error::io(".", error))?
            .join(new_path)
    };
    // Opening the new path with the configured id rejects a different root at
    // the same place, which is the whole point of the check.
    let root = Root::open_at(&absolute, Some(config.root_id))?;
    // Re-running on the same path is the documented retry after a failed
    // rebuild: the settings already point here, so only the environments are
    // attempted again.
    let retried = root.path == config.root;
    runner::prepare_directories(&root)?;
    let lock = RootLock::exclusive(&root)?;
    if !retried {
        let new_config = Config {
            root: root.path.clone(),
            root_id: root.root_id,
        };
        new_config.save()?;
    }
    let environments = python::rebuild_all(&root, &lock);
    let failed = environments.iter().filter(|result| !result.rebuilt).count();
    Ok(RelocateOutcome {
        previous_root: config.root.display().to_string(),
        root: root.path.display().to_string(),
        root_id: root.root_id.to_string(),
        retried,
        environments,
        failed,
    })
}
