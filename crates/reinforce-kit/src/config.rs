//! The settings file that remembers which root directory is active.
//!
//! Only two things live here: the absolute root path and its `root_id`. The
//! rest of the machine state belongs to the root itself. The file is replaced
//! atomically so an interrupted write can never leave a half-written config.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::platform;

pub const CONFIG_FILE: &str = "config.toml";
/// Overrides the full settings file path, for tests and unusual setups.
pub const CONFIG_ENV: &str = "REINFORCE_KIT_CONFIG";
pub const CONFIG_FORMAT: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    format: u32,
    root: String,
    root_id: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub root: PathBuf,
    pub root_id: Uuid,
}

/// Full path of the settings file. `REINFORCE_KIT_CONFIG` wins when it is set
/// to a non-empty value; otherwise the platform convention is used.
pub fn config_path() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os(CONFIG_ENV) {
        let path = PathBuf::from(value);
        if path.as_os_str().is_empty() {
            return Err(Error::Environment(format!(
                "{CONFIG_ENV} is set but empty; give it a file path or unset it"
            )));
        }
        return Ok(path);
    }
    let directory = platform::config_dir().ok_or_else(|| {
        Error::Environment(format!(
            "cannot locate the per-user configuration directory; set {CONFIG_ENV} to a file path"
        ))
    })?;
    Ok(directory.join("reinforce-kit").join(CONFIG_FILE))
}

impl Config {
    /// Reads the settings file. A missing file means "no root configured";
    /// every other problem is an error, including unknown fields and a format
    /// this build does not understand.
    pub fn load() -> Result<Option<Self>> {
        let path = config_path()?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Error::io(path.display(), error)),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|error| {
            Error::Environment(format!(
                "{} is not a valid reinforce-kit config: {error}",
                path.display()
            ))
        })?;
        if file.format != CONFIG_FORMAT {
            return Err(Error::Environment(format!(
                "{}: unsupported config format {}; this build supports {CONFIG_FORMAT}",
                path.display(),
                file.format
            )));
        }
        let root_id = parse_root_id(&file.root_id, &path)?;
        if file.root.trim().is_empty() {
            return Err(Error::Environment(format!(
                "{}: root path is empty",
                path.display()
            )));
        }
        Ok(Some(Self {
            root: PathBuf::from(file.root),
            root_id,
        }))
    }

    pub fn save(&self) -> Result<()> {
        let path = config_path()?;
        let root = self.root.to_str().ok_or_else(|| {
            Error::Environment(format!(
                "root path {} is not valid UTF-8; the settings file stores paths as UTF-8",
                self.root.display()
            ))
        })?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
        }
        let text = toml::to_string_pretty(&ConfigFile {
            format: CONFIG_FORMAT,
            root: root.to_owned(),
            root_id: self.root_id.to_string(),
        })
        .map_err(|error| {
            Error::Environment(format!("cannot serialize reinforce-kit config: {error}"))
        })?;
        write_atomic(&path, text.as_bytes())
    }
}

/// Rejects a root path that the settings file could not reproduce exactly.
///
/// The settings file is TOML and stores the path as UTF-8, so a non-UTF-8 path
/// would be rewritten by `display()` and point somewhere else on the next run.
/// `root init` and `root use` call this before creating or storing anything.
pub fn store_root(path: &Path) -> Result<()> {
    if path.to_str().is_none() {
        return Err(Error::Environment(format!(
            "root path {} is not valid UTF-8; the settings file stores paths as UTF-8 and could not reopen it",
            path.display()
        )));
    }
    Ok(())
}

pub fn parse_root_id(value: &str, source: &Path) -> Result<Uuid> {
    let root_id = Uuid::parse_str(value).map_err(|_| {
        Error::Environment(format!(
            "{}: root_id `{value}` is not a UUID",
            source.display()
        ))
    })?;
    if root_id.get_version_num() != 7 {
        return Err(Error::Environment(format!(
            "{}: root_id `{value}` is not a UUIDv7",
            source.display()
        )));
    }
    Ok(root_id)
}

/// Writes a uniquely named temporary file in the target directory, flushes it
/// to disk and renames it over the target.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| CONFIG_FILE.to_owned());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let temporary = parent.join(format!("{name}.{}.{nanos}.tmp", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map_err(|error| Error::io(path.display(), error))
}
