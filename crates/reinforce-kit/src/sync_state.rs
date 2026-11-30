//! The `.kit/` sync state.
//!
//! The state is disposable: deleting `.kit/` loses the conflict baseline and
//! the proposal history, never an entity id. It is written after every step so
//! an interrupted run converges on the next attempt, and it is keyed by server
//! origin so pointing the same workspace at another server never reuses a
//! baseline recorded against the first one.
//!
//! Every write goes through a temporary file in the same directory and a
//! rename, and every command that writes holds an exclusive lock on
//! `.kit/push.lock` so two pushes cannot interleave their writes.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use fs4::FileExt;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::manifest::Workspace;
use crate::workspace::KIT_DIR;

pub const STATE_FILE: &str = "state.json";
pub const LOCK_FILE: &str = "push.lock";
pub const FORMAT: u32 = 1;

/// A proposal recorded for one entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRef {
    pub proposal: String,
    /// Canonical hash of the entity content that was sent.
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedRef {
    pub proposal: String,
    pub hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityState {
    /// Entity id on the server (deterministic for everything but resources).
    pub id: String,
    /// Canonical local hash that the server is known to hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<PendingRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rejected: Option<RejectedRef>,
}

/// A resource key and the server row it maps to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceState {
    pub sha256: String,
    pub id: String,
    /// True when the bytes are never uploaded (`upload = false`).
    pub metadata_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalRecord {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Canonical hash of the batch, for matching an interrupted intent.
    pub hash: String,
    #[serde(default)]
    pub entities: Vec<String>,
    /// Entity name to the canonical content hash that was sent, so a rejection
    /// can tell which members changed afterwards.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entity_hashes: BTreeMap<String, String>,
    pub created_at: String,
}

/// A batch that was about to be submitted. Written before the POST so a crash
/// between the request and the response can be reconciled on the next run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentEntity {
    pub name: String,
    pub id: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub hash: String,
    /// The exact operations, with resource aliases kept so they can be compared
    /// with the server's stored payload.
    pub operations: serde_json::Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<IntentEntity>,
    pub created_at: String,
}

/// Everything recorded for one server origin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entities: BTreeMap<String, EntityState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resources: BTreeMap<String, ResourceState>,
    /// sha256 to resource id, for blobs that were uploaded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub uploads: BTreeMap<String, String>,
    /// Id of the agent token that submitted the proposals recorded here, so a
    /// proposal from another token is never mistaken for an interrupted one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proposals: BTreeMap<String, ProposalRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub intents: BTreeMap<String, Intent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub format: u32,
    pub namespace: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub servers: BTreeMap<String, ServerState>,
}

/// The state file of one workspace, plus the lock that protects it.
pub struct Store {
    directory: PathBuf,
    path: PathBuf,
    _lock: File,
    state: State,
}

impl Store {
    /// Locks and loads `.kit/state.json`. The lock is held until the value is
    /// dropped, including on a crash.
    pub fn open(workspace: &Workspace) -> Result<Self> {
        let directory = workspace.root.join(KIT_DIR);
        fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
        let lock_path = directory.join(LOCK_FILE);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| Error::io(lock_path.display(), error))?;
        FileExt::try_lock(&lock).map_err(|error| {
            Error::Environment(format!(
                "another reinforce-kit push is running in this workspace ({}); wait for it to finish",
                error
            ))
        })?;
        let path = directory.join(STATE_FILE);
        let state = load(&path, &workspace.namespace.to_string())?;
        Ok(Self {
            directory,
            path,
            _lock: lock,
            state,
        })
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// State for one origin; absent until the first successful step.
    pub fn server(&self, origin: &str) -> Option<&ServerState> {
        self.state.servers.get(origin)
    }

    pub fn server_mut(&mut self, origin: &str) -> &mut ServerState {
        self.state.servers.entry(origin.to_owned()).or_default()
    }

    /// Replaces the state recorded for one origin, e.g. after a sequence of
    /// uploads and proposals.
    pub fn put_server(&mut self, origin: &str, server: ServerState) {
        self.state.servers.insert(origin.to_owned(), server);
    }

    /// The whole state, for tests that inspect what a run recorded.
    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    /// Writes the state atomically: a temporary file in `.kit/`, flushed, then
    /// renamed over the previous file.
    pub fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(&self.state)
            .map_err(|error| Error::Environment(format!("cannot encode .kit state: {error}")))?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.directory)
            .map_err(|error| Error::io(self.directory.display(), error))?;
        temporary
            .write_all(text.as_bytes())
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|error| Error::io(self.path.display(), error))?;
        temporary
            .persist(&self.path)
            .map_err(|error| Error::io(self.path.display(), error.error))?;
        Ok(())
    }
}

fn load(path: &Path, namespace: &str) -> Result<State> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(State {
                format: FORMAT,
                namespace: namespace.to_owned(),
                servers: BTreeMap::new(),
            });
        }
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    let state: State = serde_json::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not valid .kit state ({error}); delete it to start from a fresh baseline",
            path.display()
        ))
    })?;
    if state.format != FORMAT {
        return Err(Error::Environment(format!(
            "{} uses state format {}; this build understands {FORMAT}. Delete .kit/ to start over",
            path.display(),
            state.format
        )));
    }
    if state.namespace != namespace {
        return Err(Error::Environment(format!(
            "{} belongs to another workspace (namespace {}); delete .kit/ to start from a fresh baseline",
            path.display(),
            state.namespace
        )));
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_and_rejects_another_namespace() {
        let directory = tempfile::tempdir().expect("temp dir");
        let workspace_root = directory.path().join("ws");
        fs::create_dir_all(workspace_root.join(KIT_DIR)).expect("kit dir");
        let workspace = Workspace {
            root: workspace_root,
            manifest_path: directory.path().join("manifest.toml"),
            namespace: "01a21714-c98c-7bfe-8cf8-a60b84573f56"
                .parse()
                .expect("uuid"),
            created_at: "2026-01-01T00:00:00Z".parse().expect("timestamp"),
            created_at_millis: 1,
            subject: "anatomy".to_owned(),
        };
        {
            let mut store = Store::open(&workspace).expect("open");
            assert_eq!(store.state().format, FORMAT);
            store.server_mut("https://example.test").entities.insert(
                "card/a".to_owned(),
                EntityState {
                    id: "id".to_owned(),
                    base: Some("hash".to_owned()),
                    ..EntityState::default()
                },
            );
            store.save().expect("save");
        }
        let store = Store::open(&workspace).expect("reopen");
        assert_eq!(
            store
                .server("https://example.test")
                .and_then(|server| server.entities.get("card/a"))
                .and_then(|entity| entity.base.as_deref()),
            Some("hash")
        );
        // Another server origin starts empty.
        assert!(store.server("https://other.test").is_none());

        let mut other = workspace;
        other.namespace = "01a21714-c98c-7bfe-8cf8-a60b84573f57"
            .parse()
            .expect("uuid");
        assert!(Store::open(&other).is_err());
    }
}
