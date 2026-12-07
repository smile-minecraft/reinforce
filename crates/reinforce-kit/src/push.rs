//! `push`, `status` and `pull-status`: the server side of the toolkit.
//!
//! The compiler, the checker and the stable ids are reused unchanged; this
//! module only moves an already validated snapshot to a server:
//!
//! 1. read the remote state of every local entity,
//! 2. compare it with the last synced content recorded in `.kit/` and with the
//!    local content (a three-way comparison),
//! 3. upload missing blobs (content addressed, so a re-upload is harmless),
//! 4. group changed entities into proposals small enough for one request, with
//!    every reference satisfied inside the batch or by published content,
//! 5. record the proposal before and after the request so an interrupted run
//!    never sends the same batch twice.
//!
//! Workspace content is a publication. Content operations are sent with
//! `visibility: public`, which is also what a missing field means in the
//! canonical comparison. A token without `publish` is refused. Creating or
//! first publishing stays a review request while review is required; editing
//! content that is already public is a direct write and applies at once.
//!
//! A conflict is reported as exit code 4 and nothing is sent in that run.
//! `status` performs the same comparison without writing to the server.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use reinforce_core::proposal::{BatchOperation, BatchPayload};
use reinforce_core::{
    Anchor, Edge, ExamSet, KnowledgeCard, Note, OperationKind, Proposal, QuestionCard,
    QuestionGroup, Resource, Timestamp,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::compile::{Compiled, ResourceAsset};
use crate::error::{Error, Result};
use crate::manifest::Workspace;
use crate::remote::{Client, Fetched, Origin, UploadFields};
use crate::secret::{self, SecretStore};
use crate::sync_state::{
    EntityState, Intent, PendingRef, ProposalRecord, RejectedRef, ResourceState, ServerState, Store,
};
use crate::workspace::Kind;

/// Default request size for one proposal, counting the encoded operations.
pub const DEFAULT_BATCH_BYTES: usize = 256 * 1024;
/// Default network deadline for one request.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// What the command should do with the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Report the comparison only.
    Status,
    /// Report and send.
    Push,
}

/// Options shared by `push`, `status` and `pull-status`.
#[derive(Debug, Clone)]
pub struct Options {
    /// `--server`; remembered in `.kit` after the first successful run.
    pub server: Option<String>,
    pub batch_bytes: usize,
    pub timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            server: None,
            batch_bytes: DEFAULT_BATCH_BYTES,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Change {
    pub entity: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Waiting {
    pub entities: Vec<String>,
    pub reason: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ProposalInfo {
    pub id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<String>,
}

/// One submitted proposal and what it carried.
#[derive(Debug, Serialize)]
pub struct BatchReport {
    pub proposal: String,
    pub status: String,
    pub operations: usize,
    pub bytes: usize,
    pub entities: Vec<String>,
}

/// One completed run, ready for the CLI to print.
#[derive(Debug, Serialize)]
pub struct SyncReport {
    pub server: String,
    /// `up-to-date`, `changes`, `waiting`, `conflict`, `rejected` or `done`.
    pub status: String,
    pub unchanged: usize,
    pub uploaded: usize,
    /// Changes that were planned but not sent in this run.
    pub unsent: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remote_changes: Vec<Change>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<Change>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub batches: Vec<BatchReport>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<ProposalInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<ProposalInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<ProposalInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl SyncReport {
    pub fn exit_code(&self) -> i32 {
        if self.status == "conflict" { 4 } else { 0 }
    }

    pub fn human(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match self.status.as_str() {
            "conflict" => lines.push(format!(
                "reinforce-kit: {} conflict(s) against {}; nothing was sent",
                self.conflicts.len(),
                self.server
            )),
            "done" => lines.push(format!(
                "reinforce-kit: pushed {} change(s) in {} proposal(s) and {} upload(s) to {}",
                self.changes.len(),
                self.batches.len(),
                self.uploaded,
                self.server
            )),
            "rejected" => lines.push(format!(
                "reinforce-kit: {} proposal(s) were rejected; see the review notes",
                self.rejected.len()
            )),
            "pending" => lines.push(format!(
                "reinforce-kit: {} change(s) were submitted and are waiting for review ({} proposal(s) pending); run pull-status for the result",
                self.changes.len(),
                self.pending.len()
            )),
            "waiting" => lines.push(format!(
                "reinforce-kit: {} change(s) wait for an earlier proposal to be approved",
                self.waiting
                    .iter()
                    .map(|item| item.entities.len())
                    .sum::<usize>()
            )),
            "changes" => lines.push(format!(
                "reinforce-kit: {} change(s) are ready to push to {}",
                self.changes.len(),
                self.server
            )),
            "skipped" => lines.push(format!(
                "reinforce-kit: {} change(s) were not sent; see the notes",
                self.unsent
            )),
            _ => lines.push(format!(
                "reinforce-kit: already in sync with {} ({} entity(s))",
                self.server, self.unchanged
            )),
        }
        for change in &self.changes {
            match &change.detail {
                Some(detail) => lines.push(format!(
                    "  change: {} ({}) — {detail}",
                    change.entity, change.action
                )),
                None => lines.push(format!("  change: {} ({})", change.entity, change.action)),
            }
        }
        for change in &self.conflicts {
            lines.push(format!(
                "  conflict: {} — {}",
                change.entity,
                change.detail.as_deref().unwrap_or("changed on both sides")
            ));
        }
        for change in &self.remote_changes {
            lines.push(format!(
                "  skipped: {} — {}",
                change.entity,
                change.detail.as_deref().unwrap_or("changed on the server")
            ));
        }
        for item in &self.waiting {
            lines.push(format!(
                "  waiting: {} — {}",
                item.entities.join(", "),
                item.reason
            ));
        }
        for item in &self.proposals {
            lines.push(format!(
                "  proposal {}: {}{}",
                item.id,
                item.status,
                item.note
                    .as_deref()
                    .map(|note| format!(" — {note}"))
                    .unwrap_or_default()
            ));
        }
        for batch in &self.batches {
            lines.push(format!(
                "  submitted {}: {} operation(s), {} bytes ({})",
                batch.proposal, batch.operations, batch.bytes, batch.status
            ));
        }
        for item in &self.rejected {
            lines.push(format!(
                "  rejected: proposal {} — {}",
                item.id,
                item.note.as_deref().unwrap_or("no review note")
            ));
        }
        lines.extend(self.notes.iter().map(|note| format!("  note: {note}")));
        lines
    }
}

/// A local entity as the compiler produced it.
#[derive(Debug, Clone)]
struct Local {
    kind: Kind,
    key: String,
    name: String,
    id: String,
    data: Value,
    resource: Option<ResourceAsset>,
}

impl Local {
    fn hash(&self) -> String {
        if let Some(resource) = &self.resource {
            return resource.sha256.as_str().to_owned();
        }
        hash_json(&canonical_local(self.kind, &self.data).unwrap_or_else(|_| self.data.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Unchanged,
    New,
    Update,
    RemoteChanged,
    PendingSame,
    PendingChanged(Vec<String>),
    RejectedSame,
    Conflict(String),
}

#[derive(Debug)]
struct PlanItem {
    local: Local,
    verdict: Verdict,
    detail: Option<String>,
    /// True when the item contributes an operation to a proposal.
    send: bool,
    /// Rejected proposals this item corrects; they are marked superseded when
    /// the new proposal is submitted.
    revives: BTreeSet<String>,
}

#[derive(Debug, Default)]
struct Plan {
    items: Vec<PlanItem>,
    uploads: Vec<ResourceAsset>,
    /// Resource keys that must be published by a proposal in this run.
    metadata_resources: BTreeSet<String>,
    /// Resource key to server id, for resources that already exist.
    resource_ids: BTreeMap<String, String>,
    /// Rejected proposals that a changed member revives.
    revived_proposals: BTreeSet<String>,
}

/// Runs a sync against `options.server` (or the remembered origin).
pub fn sync(
    workspace: &Workspace,
    compiled: &Compiled,
    store: &dyn SecretStore,
    mode: Mode,
    options: &Options,
) -> Result<SyncReport> {
    let mut state = Store::open(workspace)?;
    let target = target_server(&state, options)?;
    let origin = Origin::parse(&target.origin, true)?;
    let token = secret::resolve(store, origin.as_str(), target.environment_token)?;
    let client = Client::new(origin, token, options.timeout);
    let server_origin = client.origin().to_owned();
    let mut server = state.server(&server_origin).cloned().unwrap_or_default();
    let mut report = SyncReport {
        server: server_origin.clone(),
        status: "up-to-date".to_owned(),
        unchanged: 0,
        uploaded: 0,
        unsent: 0,
        changes: Vec::new(),
        remote_changes: Vec::new(),
        conflicts: Vec::new(),
        waiting: Vec::new(),
        batches: Vec::new(),
        pending: Vec::new(),
        rejected: Vec::new(),
        proposals: Vec::new(),
        notes: Vec::new(),
    };

    reconcile_intents(&client, &mut server, &mut report)?;
    reconcile(&client, &mut server, &mut report)?;
    let plan = plan(&client, compiled, &server, &mut report)?;

    if report.conflicts.is_empty() {
        if mode == Mode::Push {
            upload(
                &mut state,
                &server_origin,
                &client,
                &mut server,
                &plan,
                &mut report,
            )?;
        }
        adopt_unchanged(&mut server, &plan);
        let batches = build_batches(&server, &plan, options.batch_bytes, &mut report)?;
        if mode == Mode::Push {
            for batch in &batches {
                submit(
                    &mut state,
                    &server_origin,
                    &client,
                    &mut server,
                    &plan,
                    batch,
                    &mut report,
                )?;
            }
        }
    }
    state.put_server(&server_origin, server.clone());
    state.save()?;

    // A change counts as sent when it travelled in a proposal or its blob was
    // uploaded; everything else was left out (for example a subject-less
    // batch). Uploaded images are not "unsent" just because they never enter a
    // proposal.
    let sent_names: BTreeSet<&str> = report
        .batches
        .iter()
        .flat_map(|batch| batch.entities.iter().map(String::as_str))
        .collect();
    report.unsent = if mode == Mode::Status {
        report.changes.len()
    } else {
        plan.items
            .iter()
            .filter(|item| matches!(item.verdict, Verdict::New | Verdict::Update))
            .filter(|item| !sent_names.contains(item.local.name.as_str()))
            .filter(|item| {
                !item
                    .local
                    .resource
                    .as_ref()
                    .is_some_and(|resource| resource.upload)
            })
            .count()
    };
    report.pending = collect_pending_proposals(&server);
    report.rejected = collect_rejected(&server);
    report.proposals = collect_active(&server);
    // `up-to-date` is reserved for a workspace where nothing is open: no
    // conflict, no rejection, no waiting change and no pending proposal.
    let has_rejected = server
        .proposals
        .values()
        .any(|record| record.status == "rejected");
    let has_pending = server
        .proposals
        .values()
        .any(|record| record.status == "pending");
    report.status = if !report.conflicts.is_empty() {
        "conflict".to_owned()
    } else if has_rejected {
        "rejected".to_owned()
    } else if !report.waiting.is_empty() {
        "waiting".to_owned()
    } else if has_pending {
        "pending".to_owned()
    } else if mode == Mode::Push && report.unsent > 0 {
        "skipped".to_owned()
    } else if mode == Mode::Push && (!report.batches.is_empty() || report.uploaded > 0) {
        "done".to_owned()
    } else if mode == Mode::Status && !report.changes.is_empty() {
        "changes".to_owned()
    } else {
        "up-to-date".to_owned()
    };
    if !report.rejected.is_empty() {
        report.notes.push(
            "a rejected proposal keeps its reason; edit the content before it is pushed again"
                .to_owned(),
        );
    }
    Ok(report)
}

/// `pull-status`: report every recorded proposal and its review note.
pub fn pull_status(
    workspace: &Workspace,
    store: &dyn SecretStore,
    options: &Options,
) -> Result<SyncReport> {
    let mut state = Store::open(workspace)?;
    let target = target_server(&state, options)?;
    let origin = Origin::parse(&target.origin, true)?;
    let token = secret::resolve(store, origin.as_str(), target.environment_token)?;
    let client = Client::new(origin, token, options.timeout);
    let server_origin = client.origin().to_owned();
    let mut server = state.server(&server_origin).cloned().unwrap_or_default();
    let mut report = SyncReport {
        server: server_origin.clone(),
        status: "up-to-date".to_owned(),
        unchanged: 0,
        uploaded: 0,
        unsent: 0,
        changes: Vec::new(),
        remote_changes: Vec::new(),
        conflicts: Vec::new(),
        waiting: Vec::new(),
        batches: Vec::new(),
        pending: Vec::new(),
        rejected: Vec::new(),
        proposals: Vec::new(),
        notes: Vec::new(),
    };
    reconcile_intents(&client, &mut server, &mut report)?;
    reconcile(&client, &mut server, &mut report)?;
    report.pending = collect_pending_proposals(&server);
    report.rejected = collect_rejected(&server);
    report.proposals = collect_proposals(&server);
    report.status = if !report.rejected.is_empty() {
        "rejected".to_owned()
    } else if !report.pending.is_empty() {
        "pending".to_owned()
    } else {
        "up-to-date".to_owned()
    };
    state.put_server(&server_origin, server);
    state.save()?;
    Ok(report)
}

/// The server a command runs against, and whether the environment token may be
/// used for it. Only an explicitly named server (--server or REINFORCE_SERVER)
/// qualifies: a workspace may be untrusted, so an origin it remembers may not
/// receive an environment token.
struct Target {
    origin: String,
    environment_token: bool,
}

fn target_server(state: &Store, options: &Options) -> Result<Target> {
    if let Some(server) = &options.server {
        return Ok(Target {
            origin: server.clone(),
            environment_token: true,
        });
    }
    if let Some(server) = std::env::var_os(secret::SERVER_ENV) {
        let origin = server
            .into_string()
            .map_err(|_| Error::Usage(format!("{} is not valid UTF-8", secret::SERVER_ENV)))?;
        return Ok(Target {
            origin,
            environment_token: true,
        });
    }
    let mut origins = state.state().servers.keys().cloned();
    match (origins.next(), origins.next()) {
        (Some(origin), None) => Ok(Target {
            origin,
            environment_token: false,
        }),
        (None, _) => Err(Error::Usage(format!(
            "no server: pass --server or set {} for the first push of this workspace",
            secret::SERVER_ENV
        ))),
        _ => Err(Error::Usage(
            "this workspace has state for several servers; pass --server to choose one".to_owned(),
        )),
    }
}

fn collect_pending_proposals(server: &ServerState) -> Vec<ProposalInfo> {
    server
        .proposals
        .iter()
        .filter(|(_, record)| record.status == "pending")
        .map(|(id, record)| ProposalInfo {
            id: id.clone(),
            status: record.status.clone(),
            note: record.note.clone(),
            entities: record.entities.clone(),
        })
        .collect()
}

fn collect_rejected(server: &ServerState) -> Vec<ProposalInfo> {
    server
        .proposals
        .iter()
        .filter(|(_, record)| record.status == "rejected")
        .map(|(id, record)| ProposalInfo {
            id: id.clone(),
            status: record.status.clone(),
            note: record.note.clone(),
            entities: record.entities.clone(),
        })
        .collect()
}

fn collect_proposals(server: &ServerState) -> Vec<ProposalInfo> {
    server
        .proposals
        .iter()
        .map(|(id, record)| ProposalInfo {
            id: id.clone(),
            status: record.status.clone(),
            note: record.note.clone(),
            entities: record.entities.clone(),
        })
        .collect()
}

fn collect_active(server: &ServerState) -> Vec<ProposalInfo> {
    server
        .proposals
        .iter()
        .filter(|(_, record)| record.status == "pending" || record.status == "rejected")
        .map(|(id, record)| ProposalInfo {
            id: id.clone(),
            status: record.status.clone(),
            note: record.note.clone(),
            entities: record.entities.clone(),
        })
        .collect()
}

/// Refreshes recorded proposals: a resolved one moves the entity baseline and
/// keeps the review note.
fn reconcile(client: &Client, server: &mut ServerState, report: &mut SyncReport) -> Result<()> {
    let open: Vec<(String, ProposalRecord)> = server
        .proposals
        .iter()
        .filter(|(_, record)| record.status == "pending" || record.status == "unknown")
        .map(|(id, record)| (id.clone(), record.clone()))
        .collect();
    for (id, record) in open {
        let path = format!("/api/proposals/{id}");
        match fetched_proposal(client.get(&path)?)? {
            Fetched::Found(proposal) => {
                let status = proposal.status.as_str().to_owned();
                let note = proposal.review_note.clone();
                if let Some(token_id) = proposal.submitted_by_token_id.clone() {
                    server.token_id = Some(token_id);
                }
                let names: Vec<String> = record.entities.clone();
                record_resource_ids(server, &proposal, &names);
                let sent = sent_from_record(&record);
                record_proposal(server, &id, &status, &record.hash, note.clone(), &sent);
                match status.as_str() {
                    "approved" => report.notes.push(format!(
                        "proposal {id} was approved; the server now holds the sent content"
                    )),
                    "rejected" => report.notes.push(format!(
                        "proposal {id} was rejected: {}",
                        note.as_deref().unwrap_or("no review note")
                    )),
                    _ => {}
                }
            }
            Fetched::Missing => {
                server.proposals.insert(
                    id.clone(),
                    ProposalRecord {
                        status: "unknown".to_owned(),
                        note: Some("the server no longer has this proposal".to_owned()),
                        ..record.clone()
                    },
                );
                for entity in &record.entities {
                    if let Some(state) = server.entities.get_mut(entity) {
                        state.pending.retain(|pending| pending.proposal != id);
                    }
                }
                report.notes.push(format!(
                    "proposal {id} is no longer on the server; its content will be pushed again"
                ));
            }
            Fetched::Denied(_) => {
                report.notes.push(format!(
                    "cannot read proposal {id} with this token; its entities stay pending"
                ));
            }
        }
    }
    Ok(())
}

/// Settles every recorded intent before the plan runs, so a proposal whose
/// response was lost is known to the comparison even if the local content has
/// changed since.
fn reconcile_intents(
    client: &Client,
    server: &mut ServerState,
    report: &mut SyncReport,
) -> Result<()> {
    let intents: Vec<Intent> = server.intents.values().cloned().collect();
    for intent in intents {
        match find_submitted(client, server, &intent)? {
            Some(proposal) => {
                let id = proposal.id.as_str().to_owned();
                let status = proposal.status.as_str().to_owned();
                let note = proposal.review_note.clone();
                if let Some(token_id) = proposal.submitted_by_token_id.clone() {
                    server.token_id = Some(token_id);
                }
                let names: Vec<String> = intent
                    .entities
                    .iter()
                    .map(|entity| entity.name.clone())
                    .collect();
                record_resource_ids(server, &proposal, &names);
                let sent: Vec<SentEntity> = intent
                    .entities
                    .iter()
                    .map(|entity| SentEntity {
                        name: entity.name.clone(),
                        id: entity.id.clone(),
                        hash: entity.hash.clone(),
                    })
                    .collect();
                record_proposal(server, &id, &status, &intent.hash, note, &sent);
                server.intents.remove(&intent.hash);
                report.notes.push(format!(
                    "recovered proposal {id} ({status}) that was submitted before its response was lost"
                ));
            }
            None => {
                // Nothing on the server matches, so the request never reached
                // it; the next run may submit the current content normally.
                server.intents.remove(&intent.hash);
            }
        }
    }
    Ok(())
}

/// Records the resource ids the server resolved inside a stored proposal, so a
/// crash between the POST and the state write cannot lose them.
fn record_resource_ids(server: &mut ServerState, proposal: &Proposal, entities: &[String]) {
    let Ok(payload) = reinforce_core::proposal::batch_from_proposal(proposal) else {
        return;
    };
    for (operation, entity) in payload.operations.iter().zip(entities) {
        if operation.op != OperationKind::Resource {
            continue;
        }
        let Some(temp_ref) = operation.temp_ref.as_deref() else {
            continue;
        };
        let Some(sha) = temp_ref.strip_prefix("$r_") else {
            continue;
        };
        let Some(id) = operation.data.get("id").and_then(Value::as_str) else {
            continue;
        };
        let metadata_only = !server.uploads.contains_key(sha);
        server.resources.insert(
            entity.clone(),
            ResourceState {
                sha256: sha.to_owned(),
                id: id.to_owned(),
                metadata_only,
            },
        );
    }
}

/// Reads the remote side and decides what each entity needs.
fn plan(
    client: &Client,
    compiled: &Compiled,
    server: &ServerState,
    report: &mut SyncReport,
) -> Result<Plan> {
    let locals = collect_locals(compiled);
    let locals_by_name: BTreeMap<String, &Local> = locals
        .iter()
        .map(|local| (local.name.clone(), local))
        .collect();
    let mut resources = ResourceIndex::new(server);
    let mut plan = Plan::default();

    // A rejected proposal is revived when any of its members changed locally:
    // the corrected batch must carry the whole unpublished group again, not
    // just the edited entity.
    let mut revive_names: BTreeSet<String> = BTreeSet::new();
    let mut revive_by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (id, record) in &server.proposals {
        if record.status != "rejected" {
            continue;
        }
        let any_changed = record.entity_hashes.iter().any(|(name, sent)| {
            locals_by_name
                .get(name)
                .is_some_and(|local| local.hash() != *sent)
        });
        if !any_changed {
            continue;
        }
        plan.revived_proposals.insert(id.clone());
        for name in record.entity_hashes.keys() {
            if !locals_by_name.contains_key(name) {
                continue;
            }
            revive_names.insert(name.clone());
            revive_by_name
                .entry(name.clone())
                .or_default()
                .insert(id.clone());
        }
    }

    for local in &locals {
        let Some(asset) = &local.resource else {
            continue;
        };
        let Some(mapped) = server.resources.get(&local.name) else {
            continue;
        };
        if mapped.sha256 != asset.sha256.as_str() {
            continue;
        }
        resources
            .by_sha
            .insert(asset.sha256.as_str().to_owned(), mapped.id.clone());
    }

    // Resources first: every other entity may reference them.
    for local in &locals {
        let Some(asset) = &local.resource else {
            continue;
        };
        // A token submission is rejected when an image has no stored blob, so
        // refuse the workspace before anything is sent.
        if !asset.upload
            && local
                .data
                .get("kind")
                .and_then(Value::as_str)
                .is_none_or(|kind| kind == "image")
        {
            return Err(Error::Environment(format!(
                "image resource {} is marked upload = false, but the server requires the bytes of every image; remove that line or set upload = true",
                local.name
            )));
        }
        let entity_state = server.entities.get(&local.name);
        let pending = entity_state.is_some_and(|state| !state.pending.is_empty());
        let approved = entity_state
            .and_then(|state| state.base.as_ref())
            .is_some_and(|base| base == asset.sha256.as_str());
        let mapped = server.resources.get(&local.name).cloned();
        if pending {
            let same = mapped
                .as_ref()
                .is_some_and(|mapped| mapped.sha256 == asset.sha256.as_str());
            if same {
                if let Some(mapped) = &mapped {
                    resources
                        .by_sha
                        .insert(asset.sha256.as_str().to_owned(), mapped.id.clone());
                    plan.resource_ids
                        .insert(local.key.clone(), mapped.id.clone());
                }
                plan.items.push(PlanItem {
                    local: local.clone(),
                    verdict: Verdict::PendingSame,
                    detail: Some("the resource is waiting for review".to_owned()),
                    send: false,
                    revives: BTreeSet::new(),
                });
            } else {
                let proposals = entity_state
                    .map(|state| state.pending.iter().map(|p| p.proposal.clone()).collect())
                    .unwrap_or_default();
                plan.items.push(PlanItem {
                    local: local.clone(),
                    verdict: Verdict::PendingChanged(proposals),
                    detail: Some(
                        "the pending proposal holds different bytes; approve or reject it before sending this version"
                            .to_owned(),
                    ),
                    send: false,
                    revives: BTreeSet::new(),
                });
            }
            continue;
        }
        if approved {
            let Some(mapped) = &mapped else {
                return Err(Error::Environment(format!(
                    "{} was synced before but .kit lost its resource id; delete .kit/state.json and retry",
                    local.name
                )));
            };
            match client.get::<Resource>(&format!("/api/resources/{}", mapped.id))? {
                Fetched::Found(remote) => {
                    if remote.sha256.as_str() != asset.sha256.as_str() {
                        return Err(Error::Conflict(format!(
                            "resource {} on the server holds different bytes ({}); local content is {}",
                            local.name, remote.sha256, asset.sha256
                        )));
                    }
                    resources.by_sha.insert(
                        asset.sha256.as_str().to_owned(),
                        remote.id.as_str().to_owned(),
                    );
                    plan.resource_ids
                        .insert(local.key.clone(), remote.id.as_str().to_owned());
                    if asset.upload && !resource_metadata_matches(asset, &local.data, &remote) {
                        report.notes.push(format!(
                            "resource {} already exists with the same bytes; the server keeps its original metadata",
                            local.name
                        ));
                    }
                    plan.items.push(PlanItem {
                        local: local.clone(),
                        verdict: Verdict::Unchanged,
                        detail: None,
                        send: false,
                        revives: BTreeSet::new(),
                    });
                }
                Fetched::Missing => {
                    return Err(Error::Conflict(format!(
                        "resource {} was deleted on the server (id {}); restore it or remove the local entity before pushing",
                        local.name, mapped.id
                    )));
                }
                Fetched::Denied(_) => {
                    return Err(Error::Environment(format!(
                        "the token may not read resource {} ({}); refusing to treat it as new",
                        local.name, mapped.id
                    )));
                }
            }
            continue;
        }
        // Never approved: the mapping can only be a leftover from a rejected
        // proposal, so the resource is still new.
        let rejected_note = entity_state
            .and_then(|state| state.last_rejected.as_ref())
            .filter(|rejected| rejected.hash == asset.sha256.as_str())
            .map(|rejected| rejected.note.clone());
        if let Some(note) = rejected_note
            && !revive_names.contains(&local.name)
        {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::RejectedSame,
                detail: note,
                send: false,
                revives: BTreeSet::new(),
            });
            continue;
        }
        let revives = revive_by_name.get(&local.name).cloned().unwrap_or_default();
        if asset.upload {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::New,
                detail: Some(if revives.is_empty() {
                    "upload the blob".to_owned()
                } else {
                    "upload the blob and correct the rejected batch".to_owned()
                }),
                send: false,
                revives,
            });
            plan.uploads.push(asset.clone());
        } else {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::New,
                detail: Some(if revives.is_empty() {
                    "register metadata only".to_owned()
                } else {
                    "register metadata only and correct the rejected batch".to_owned()
                }),
                send: true,
                revives,
            });
            plan.metadata_resources.insert(local.name.clone());
        }
    }

    for local in &locals {
        if local.resource.is_some() {
            continue;
        }
        let entity_state = server.entities.get(&local.name);
        let recorded_id = entity_state
            .map(|state| state.id.as_str())
            .unwrap_or_default();
        if !recorded_id.is_empty() && recorded_id != local.id {
            return Err(Error::Environment(format!(
                "{} is recorded with id {recorded_id} but the workspace now derives {}; delete .kit/state.json to start from a fresh baseline",
                local.name, local.id
            )));
        }
        let local_hash = local.hash();
        if let Some(state) = entity_state
            && !state.pending.is_empty()
        {
            if state
                .pending
                .iter()
                .any(|pending| pending.hash == local_hash)
            {
                plan.items.push(PlanItem {
                    local: local.clone(),
                    verdict: Verdict::PendingSame,
                    detail: Some("the same content is already waiting for review".to_owned()),
                    send: false,
                    revives: BTreeSet::new(),
                });
            } else {
                plan.items.push(PlanItem {
                    local: local.clone(),
                    verdict: Verdict::PendingChanged(
                        state
                            .pending
                            .iter()
                            .map(|pending| pending.proposal.clone())
                            .collect(),
                    ),
                    detail: Some(
                        "the pending proposal holds different content; approve or reject it before sending this version"
                            .to_owned(),
                    ),
                    send: false,
                    revives: BTreeSet::new(),
                });
            }
            continue;
        }
        let rejected_note = entity_state
            .and_then(|state| state.last_rejected.as_ref())
            .filter(|rejected| rejected.hash == local_hash)
            .and_then(|rejected| rejected.note.clone());
        if entity_state
            .and_then(|state| state.last_rejected.as_ref())
            .is_some_and(|rejected| rejected.hash == local_hash)
            && !revive_names.contains(&local.name)
        {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::RejectedSame,
                detail: rejected_note,
                send: false,
                revives: BTreeSet::new(),
            });
            continue;
        }

        if local.kind == Kind::Edge {
            // `GET /api/graph/{kind}/{id}/neighbors` returns only reachable
            // endpoints and their depth, never the edge's own type or both
            // endpoints, so an edge cannot be read back. An edge upsert is
            // idempotent, so edges are compared against the recorded baseline
            // only; without one they are reported as skipped (the server
            // rejects a proposal that carries no subject).
            let verdict = match entity_state.and_then(|state| state.base.as_ref()) {
                Some(base) if base == &local_hash => Verdict::Unchanged,
                Some(_) => Verdict::Update,
                None => Verdict::New,
            };
            let revives = revive_by_name.get(&local.name).cloned().unwrap_or_default();
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: verdict.clone(),
                detail: None,
                send: matches!(verdict, Verdict::New | Verdict::Update),
                revives,
            });
            continue;
        }

        let remote = match client.get::<Value>(&entity_path(local.kind, &local.id))? {
            Fetched::Found(value) => Some(canonical(local.kind, &value)?),
            Fetched::Missing => {
                if entity_state.and_then(|state| state.base.as_ref()).is_none() {
                    prove_absent(client, local, report)?;
                }
                None
            }
            Fetched::Denied(message) => {
                return Err(Error::Environment(format!(
                    "the token may not read {} ({message}); refusing to treat it as new",
                    local.name
                )));
            }
        };
        let base = entity_state.and_then(|state| state.base.clone());
        let (verdict, detail) = classify(
            local,
            base.as_deref(),
            remote.as_ref(),
            &mut resources,
            client,
        )?;
        let send = matches!(verdict, Verdict::New | Verdict::Update);
        let revives = if matches!(verdict, Verdict::RejectedSame | Verdict::Unchanged) {
            BTreeSet::new()
        } else {
            revive_by_name.get(&local.name).cloned().unwrap_or_default()
        };
        plan.items.push(PlanItem {
            local: local.clone(),
            verdict,
            detail,
            send,
            revives,
        });
    }

    for item in &plan.items {
        let entity = &item.local.name;
        match &item.verdict {
            Verdict::Unchanged => report.unchanged += 1,
            Verdict::New | Verdict::Update => report.changes.push(Change {
                entity: entity.clone(),
                action: if item.verdict == Verdict::New {
                    "new".to_owned()
                } else {
                    "update".to_owned()
                },
                detail: item.detail.clone(),
            }),
            Verdict::RemoteChanged => report.remote_changes.push(Change {
                entity: entity.clone(),
                action: "remote".to_owned(),
                detail: item.detail.clone(),
            }),
            Verdict::Conflict(message) => report.conflicts.push(Change {
                entity: entity.clone(),
                action: "conflict".to_owned(),
                detail: Some(message.clone()),
            }),
            Verdict::PendingSame => report.notes.push(format!(
                "{entity}: {}",
                item.detail.as_deref().unwrap_or("waiting for review")
            )),
            Verdict::PendingChanged(proposals) => report.waiting.push(Waiting {
                entities: vec![entity.clone()],
                reason: item
                    .detail
                    .clone()
                    .unwrap_or_else(|| "a pending proposal holds different content".to_owned()),
                proposals: proposals.clone(),
            }),
            Verdict::RejectedSame => report.notes.push(format!(
                "{entity}: rejected earlier and unchanged since: {}",
                item.detail.as_deref().unwrap_or("no review note")
            )),
        }
    }
    Ok(plan)
}

/// The last content the server is known to hold, if any.
type Baseline<'a> = Option<&'a str>;

/// Three-way comparison of local, recorded baseline and remote content.
fn classify(
    local: &Local,
    base: Baseline<'_>,
    remote: Option<&Value>,
    resources: &mut ResourceIndex,
    client: &Client,
) -> Result<(Verdict, Option<String>)> {
    let local_hash = local.hash();
    let Some(remote) = remote else {
        return Ok(match base {
            None => (Verdict::New, None),
            Some(base) if base == local_hash.as_str() => (
                Verdict::RemoteChanged,
                Some("the entity was deleted on the server; deletions are never pushed".to_owned()),
            ),
            Some(_) => (
                Verdict::Conflict(
                    "the entity was deleted on the server after it was synced".to_owned(),
                ),
                None,
            ),
        });
    };
    // The local operation still carries the volatile fields the contract lets
    // the server refresh, so compare the canonical form of both sides.
    // Normalise the remote side on its own terms: the local shape may have
    // gained or lost blocks, so resource ids must not depend on matching it.
    let remote_normalized = normalize_remote_resources(remote, resources, client)?;
    let remote_hash = hash_json(&remote_normalized);
    if remote_hash == *local_hash.as_str() {
        return Ok((Verdict::Unchanged, None));
    }
    let Some(base) = base else {
        return Ok((
            Verdict::Conflict(
                "the server already has different content and .kit holds no baseline".to_owned(),
            ),
            None,
        ));
    };
    if base == local_hash.as_str() {
        return Ok((
            Verdict::RemoteChanged,
            Some("the server changed this entity; the local copy is unchanged".to_owned()),
        ));
    }
    if remote_hash == *base {
        return Ok((Verdict::Update, None));
    }
    Ok((
        Verdict::Conflict(
            "both the local copy and the server content changed after the last sync".to_owned(),
        ),
        None,
    ))
}

/// A 404 on an entity with no recorded baseline can mean "absent" or "hidden
/// from this token". Archived content is the only status a contributor cannot
/// read, so ask the list endpoint for it: a refusal means the answer is not
/// conclusive and creation is refused.
fn prove_absent(client: &Client, local: &Local, report: &mut SyncReport) -> Result<()> {
    let endpoint = match local.kind {
        Kind::KnowledgeCard => "/api/knowledge_cards",
        Kind::QuestionCard => "/api/questions",
        Kind::Note => "/api/notes",
        _ => return Ok(()),
    };
    let subject = local
        .data
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let path = format!(
        "{endpoint}?subject={}&status=archived&limit=1",
        url_encode(subject)
    );
    match client.get::<Vec<Value>>(&path)? {
        Fetched::Found(_) => Ok(()),
        Fetched::Denied(_) => Err(Error::Environment(format!(
            "{} does not exist or is hidden from this token (archived content is not readable); refusing to treat it as new. Use a token with reviewer access to this subject",
            local.name
        ))),
        Fetched::Missing => {
            report.notes.push(format!(
                "{}: the server does not expose {endpoint}; creation was allowed",
                local.name
            ));
            Ok(())
        }
    }
}

fn collect_locals(compiled: &Compiled) -> Vec<Local> {
    let resources: BTreeMap<&str, &ResourceAsset> = compiled
        .resources
        .iter()
        .map(|resource| (resource.key.as_str(), resource))
        .collect();
    let mut locals = Vec::with_capacity(compiled.operations.len());
    for (index, operation) in compiled.operations.iter().enumerate() {
        let kind = kind_of(operation.kind());
        let key = compiled
            .keys
            .get(index)
            .cloned()
            .unwrap_or_else(|| format!("entity-{index}"));
        let name = format!("{}/{key}", kind.token());
        let resource = resources.get(key.as_str()).map(|asset| (*asset).clone());
        let id = operation
            .data()
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        locals.push(Local {
            kind,
            key,
            name,
            id,
            data: operation.data().clone(),
            resource,
        });
    }
    locals
}

fn kind_of(operation: OperationKind) -> Kind {
    match operation {
        OperationKind::Resource => Kind::Resource,
        OperationKind::Anchor => Kind::Anchor,
        OperationKind::KnowledgeCard => Kind::KnowledgeCard,
        OperationKind::Note => Kind::Note,
        OperationKind::ExamSet => Kind::ExamSet,
        OperationKind::QuestionGroup => Kind::QuestionGroup,
        OperationKind::QuestionCard => Kind::QuestionCard,
        OperationKind::Edge => Kind::Edge,
    }
}

fn entity_path(kind: Kind, id: &str) -> String {
    match kind {
        Kind::Resource => format!("/api/resources/{id}"),
        Kind::Anchor => format!("/api/anchors/{id}"),
        Kind::KnowledgeCard => format!("/api/knowledge_cards/{id}"),
        Kind::Note => format!("/api/notes/{id}"),
        Kind::ExamSet => format!("/api/exam_sets/{id}"),
        Kind::QuestionGroup => format!("/api/question_groups/{id}"),
        Kind::QuestionCard => format!("/api/questions/{id}"),
        Kind::Edge => format!("/api/edges/{id}"),
    }
}

/// Fields the server owns or refreshes; they never make content differ.
/// `owner_user_id` is stamped on the server from the submitting account, so
/// it cannot be compared with the client-side placeholder.
const VOLATILE_FIELDS: [&str; 4] = ["created_at", "updated_at", "verification", "owner_user_id"];

fn canonical(kind: Kind, value: &Value) -> Result<Value> {
    canonical_operation(kind.operation(), value)
}

/// A resource operation the compiler emits has no id at all; the server picks
/// one by content hash. The typed form needs a placeholder that is removed
/// again before anything is compared.
const RESOURCE_ID_PLACEHOLDER: &str = "00000000-0000-7000-8000-000000000000";

fn canonical_operation(kind: OperationKind, value: &Value) -> Result<Value> {
    let kind = kind_of(kind);
    let mut prepared = value.clone();
    if kind == Kind::Resource
        && let Some(object) = prepared.as_object_mut()
    {
        object
            .entry("id")
            .or_insert_with(|| Value::String(RESOURCE_ID_PLACEHOLDER.to_owned()));
    }
    let encoded = match kind {
        Kind::Resource => typed::<Resource>(kind, &prepared)?,
        Kind::Anchor => typed::<Anchor>(kind, value)?,
        Kind::KnowledgeCard => typed::<KnowledgeCard>(kind, value)?,
        Kind::Note => typed::<Note>(kind, value)?,
        Kind::ExamSet => typed::<ExamSet>(kind, value)?,
        Kind::QuestionGroup => typed::<QuestionGroup>(kind, value)?,
        Kind::QuestionCard => typed::<QuestionCard>(kind, value)?,
        Kind::Edge => typed::<Edge>(kind, value)?,
    };
    let Value::Object(mut map) = encoded else {
        return Err(Error::Environment(
            "an entity must encode as a JSON object".to_owned(),
        ));
    };
    for field in VOLATILE_FIELDS {
        map.remove(field);
    }
    if kind == Kind::Resource {
        map.remove("id");
    }
    Ok(Value::Object(map))
}

/// Canonical form of a local operation. The compiler writes `$r_<sha>` where a
/// resource is referenced; those aliases are not valid ids for the typed
/// decoder, so each one is substituted with a deterministic placeholder id and
/// restored after the round trip.
fn canonical_local(kind: Kind, value: &Value) -> Result<Value> {
    let mut placeholders = BTreeMap::new();
    let replaced = replace_aliases(value, &mut placeholders);
    let encoded = canonical(kind, &replaced)?;
    Ok(restore_aliases(&encoded, &placeholders))
}

fn replace_aliases(value: &Value, placeholders: &mut BTreeMap<String, String>) -> Value {
    match value {
        Value::String(text) => {
            if let Some(sha) = text.strip_prefix("$r_")
                && sha.len() == 64
                && sha.chars().all(|character| character.is_ascii_hexdigit())
            {
                let placeholder = placeholders
                    .entry(text.clone())
                    .or_insert_with(|| placeholder_id(sha));
                return Value::String(placeholder.clone());
            }
            Value::String(text.clone())
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| replace_aliases(item, placeholders))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), replace_aliases(item, placeholders)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn restore_aliases(value: &Value, placeholders: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(text) => match placeholders
            .iter()
            .find(|(_, placeholder)| *placeholder == text)
        {
            Some((alias, _)) => Value::String(alias.clone()),
            None => Value::String(text.clone()),
        },
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| restore_aliases(item, placeholders))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), restore_aliases(item, placeholders)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A valid UUIDv7 derived from a resource hash; it only exists for one typed
/// decode round trip and is never sent anywhere.
fn placeholder_id(sha: &str) -> String {
    let mut bytes = [0u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let start = index * 2;
        *byte = u8::from_str_radix(&sha[start..start + 2], 16).unwrap_or(0);
    }
    bytes[6] = 0x70 | (bytes[6] & 0x0f);
    bytes[8] = 0x80 | (bytes[8] & 0x3f);
    uuid::Uuid::from_bytes(bytes).to_string()
}

fn typed<T>(kind: Kind, value: &Value) -> Result<Value>
where
    T: serde::de::DeserializeOwned + Serialize,
{
    let decoded: T = serde_json::from_value(value.clone()).map_err(|error| {
        Error::Environment(format!(
            "a {} entity has a shape this build cannot read: {error}",
            kind.token()
        ))
    })?;
    serde_json::to_value(&decoded)
        .map_err(|error| Error::Environment(format!("cannot encode an entity: {error}")))
}

/// Rewrites every resource id field in remote content to the local
/// `$r_<sha>` alias, without looking at the local shape. A lookup that fails
/// because the token may not read the resource is an error, never "equal".
fn normalize_remote_resources(
    value: &Value,
    resources: &mut ResourceIndex,
    client: &Client,
) -> Result<Value> {
    match value {
        Value::Object(map) => {
            let mut normalized = Map::new();
            for (key, item) in map {
                let is_identifier = key == "resource_id" || key.ends_with("_resource_id");
                let is_collection = key == "resource_ids" || key.ends_with("_resource_ids");
                let value = if is_identifier {
                    normalize_resource_id(item, resources, client)?
                } else if is_collection {
                    normalize_resource_ids(item, resources, client)?
                } else {
                    normalize_remote_resources(item, resources, client)?
                };
                normalized.insert(key.clone(), value);
            }
            Ok(Value::Object(normalized))
        }
        Value::Array(items) => {
            let mut normalized = Vec::with_capacity(items.len());
            for item in items {
                normalized.push(normalize_remote_resources(item, resources, client)?);
            }
            Ok(Value::Array(normalized))
        }
        other => Ok(other.clone()),
    }
}

fn normalize_resource_id(
    value: &Value,
    resources: &mut ResourceIndex,
    client: &Client,
) -> Result<Value> {
    match value {
        Value::String(id) if !id.starts_with("$r_") => match resources.sha_for(client, id)? {
            Some(sha) => Ok(Value::String(format!("$r_{sha}"))),
            None => Ok(Value::String(id.clone())),
        },
        other => Ok(other.clone()),
    }
}

fn normalize_resource_ids(
    value: &Value,
    resources: &mut ResourceIndex,
    client: &Client,
) -> Result<Value> {
    match value {
        Value::Array(items) => {
            let mut normalized = Vec::with_capacity(items.len());
            for item in items {
                normalized.push(normalize_resource_id(item, resources, client)?);
            }
            Ok(Value::Array(normalized))
        }
        other => Ok(other.clone()),
    }
}

/// Resource id and sha lookups, cached for one run.
struct ResourceIndex {
    by_sha: BTreeMap<String, String>,
    by_id: BTreeMap<String, String>,
    cache: BTreeMap<String, Option<String>>,
}

impl ResourceIndex {
    fn new(server: &ServerState) -> Self {
        let mut index = Self {
            by_sha: BTreeMap::new(),
            by_id: BTreeMap::new(),
            cache: BTreeMap::new(),
        };
        for resource in server.resources.values() {
            index
                .by_sha
                .insert(resource.sha256.clone(), resource.id.clone());
            index
                .by_id
                .insert(resource.id.clone(), resource.sha256.clone());
        }
        for (resource_sha, id) in &server.uploads {
            index.by_sha.insert(resource_sha.clone(), id.clone());
            index.by_id.insert(id.clone(), resource_sha.clone());
        }
        index
    }

    fn sha_for(&mut self, client: &Client, id: &str) -> Result<Option<String>> {
        if let Some(known) = self.by_id.get(id) {
            return Ok(Some(known.clone()));
        }
        if let Some(cached) = self.cache.get(id) {
            return Ok(cached.clone());
        }
        let resolved = match client.get::<Resource>(&format!("/api/resources/{id}"))? {
            Fetched::Found(resource) => {
                self.by_id
                    .insert(id.to_owned(), resource.sha256.as_str().to_owned());
                self.by_sha
                    .insert(resource.sha256.as_str().to_owned(), id.to_owned());
                Some(resource.sha256.as_str().to_owned())
            }
            Fetched::Missing => None,
            Fetched::Denied(_) => {
                return Err(Error::Environment(format!(
                    "the token may not read resource {id}, so the server content cannot be compared"
                )));
            }
        };
        self.cache.insert(id.to_owned(), resolved.clone());
        Ok(resolved)
    }
}

fn resource_metadata_matches(asset: &ResourceAsset, local: &Value, remote: &Resource) -> bool {
    let field = |name: &str| -> Option<String> {
        local.get(name).and_then(Value::as_str).map(str::to_owned)
    };
    let local_kind = field("kind").unwrap_or_else(|| "image".to_owned());
    let remote_kind = serde_json::to_value(remote.kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    if local_kind != remote_kind {
        return false;
    }
    let local_title = field("title").unwrap_or_else(|| asset.key.clone());
    if local_title != remote.title {
        return false;
    }
    for (name, remote_value) in [
        ("license", &remote.license),
        ("attribution_url", &remote.attribution_url),
        ("attribution_notice", &remote.attribution_notice),
    ] {
        if field(name) != *remote_value {
            return false;
        }
    }
    true
}

/// Adopts the baseline for everything the server already holds.
fn adopt_unchanged(server: &mut ServerState, plan: &Plan) {
    for item in &plan.items {
        if item.verdict != Verdict::Unchanged {
            continue;
        }
        let local = &item.local;
        let entry = server
            .entities
            .entry(local.name.clone())
            .or_insert(EntityState {
                id: local.id.clone(),
                ..EntityState::default()
            });
        entry.base = Some(local.hash());
        entry.pending.clear();
        entry.last_rejected = None;
        if let Some(resource) = &local.resource
            && let Some(id) = plan.resource_ids.get(&local.key)
        {
            server.resources.insert(
                local.name.clone(),
                ResourceState {
                    sha256: resource.sha256.as_str().to_owned(),
                    id: id.clone(),
                    metadata_only: !resource.upload,
                },
            );
        }
    }
    // A rejected metadata-only resource never existed on the server; drop the
    // provisional mapping so the next attempt starts clean.
    for item in &plan.items {
        if item.verdict != Verdict::RejectedSame {
            continue;
        }
        if let Some(resource) = &item.local.resource
            && !resource.upload
            && server
                .entities
                .get(&item.local.name)
                .is_some_and(|state| state.base.is_none())
        {
            server.resources.remove(&item.local.name);
        }
    }
}

/// The server accepts a 2 MiB JSON body by default; a proposal stays below it
/// with room for the envelope, so a valid request is never rejected for size.
const MAX_BATCH_BYTES: usize = 1_900_000;

/// One proposal-to-be.
#[derive(Debug)]
struct Batch {
    operations: Vec<BatchOperation>,
    entities: Vec<String>,
    revives: BTreeSet<String>,
}

/// A group of operations that may be packed with others. A whole component fits
/// when it is small, otherwise one strongly connected group at a time is used
/// so a dependency order is preserved.
struct Unit {
    ops: Vec<usize>,
    bytes: usize,
    packable: bool,
}

fn build_batches(
    server: &ServerState,
    plan: &Plan,
    target: usize,
    report: &mut SyncReport,
) -> Result<Vec<Batch>> {
    let mut send: Vec<&PlanItem> = plan.items.iter().filter(|item| item.send).collect();
    if send.is_empty() {
        return Ok(Vec::new());
    }
    send.sort_by(|left, right| {
        left.local
            .kind
            .cmp(&right.local.kind)
            .then_with(|| left.local.key.cmp(&right.local.key))
    });
    let node_of = |item: &PlanItem| -> String {
        match &item.local.resource {
            Some(resource) => format!("$r_{}", resource.sha256.as_str()),
            None => item.local.id.clone(),
        }
    };
    let mut nodes: BTreeMap<String, usize> = BTreeMap::new();
    for (index, item) in send.iter().enumerate() {
        nodes.insert(node_of(item), index);
    }
    // Connected components: the server resolves references only inside one
    // request or against published rows.
    let mut parent: Vec<usize> = (0..send.len()).collect();
    fn find(parent: &mut [usize], index: usize) -> usize {
        let mut current = index;
        while parent[current] != current {
            parent[current] = parent[parent[current]];
            current = parent[current];
        }
        current
    }
    for (index, item) in send.iter().enumerate() {
        let mut found = BTreeSet::new();
        collect_references(&item.local.data, &nodes, &mut found);
        for target in &found {
            if *target != index {
                let left = find(&mut parent, index);
                let right = find(&mut parent, *target);
                parent[left] = right;
            }
        }
    }
    // Targets that a batch cannot reference yet: an entity whose proposal is
    // still pending, or one rejected and not published.
    let mut blockers: BTreeMap<String, Blocker> = BTreeMap::new();
    for (name, state) in &server.entities {
        if state.base.is_some() {
            continue;
        }
        let blocker = if !state.pending.is_empty() {
            Blocker {
                name: name.clone(),
                kind: "pending",
                proposals: state
                    .pending
                    .iter()
                    .map(|pending| pending.proposal.clone())
                    .collect(),
            }
        } else if let Some(rejected) = &state.last_rejected {
            Blocker {
                name: name.clone(),
                kind: "rejected",
                proposals: vec![rejected.proposal.clone()],
            }
        } else {
            continue;
        };
        if nodes.contains_key(&state.id) {
            continue;
        }
        if !state.id.is_empty() {
            blockers.insert(state.id.clone(), blocker.clone());
        }
        if let Some(resource) = server.resources.get(name) {
            blockers.insert(format!("$r_{}", resource.sha256), blocker);
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..send.len() {
        let root = find(&mut parent, index);
        groups.entry(root).or_default().push(index);
    }
    let mut components: Vec<Vec<usize>> = groups.into_values().collect();
    components.sort_by(|left, right| {
        let sort_key = |component: &Vec<usize>| {
            let item = send[component[0]];
            (item.local.kind, item.local.key.clone())
        };
        sort_key(left).cmp(&sort_key(right))
    });

    // Build packable units; a component larger than the target is split only
    // along its dependency order.
    let mut units: Vec<Unit> = Vec::new();
    for component in &components {
        let mut blocked = BTreeSet::new();
        for index in component {
            collect_pending(&send[*index].local.data, &blockers, &mut blocked);
        }
        if !blocked.is_empty() {
            let mut proposals = BTreeSet::new();
            let mut reasons = Vec::new();
            for blocker in &blocked {
                proposals.extend(blocker.proposals.iter().cloned());
                reasons.push(format!("{} ({})", blocker.name, blocker.kind));
            }
            report.waiting.push(Waiting {
                entities: component
                    .iter()
                    .map(|index| send[*index].local.name.clone())
                    .collect(),
                reason: format!(
                    "references {}; approve or fix those proposals first",
                    reasons.join(", ")
                ),
                proposals: proposals.into_iter().collect(),
            });
            continue;
        }
        let total = encoded_len_of(&send, component);
        if total <= target {
            units.push(Unit {
                ops: component.clone(),
                bytes: total,
                packable: true,
            });
        } else if total <= MAX_BATCH_BYTES {
            // One connected group may exceed the packing target; the server's
            // real limit is what matters.
            units.push(Unit {
                ops: component.clone(),
                bytes: total,
                packable: false,
            });
        } else {
            for group in dependency_order(&send, &nodes, component)? {
                let bytes = encoded_len_of(&send, &group);
                let names: Vec<String> = group
                    .iter()
                    .map(|index| send[*index].local.name.clone())
                    .collect();
                check_group_limit(&names, bytes, MAX_BATCH_BYTES)?;
                units.push(Unit {
                    ops: group,
                    bytes,
                    packable: true,
                });
            }
        }
    }

    // Pack small units together up to the target.
    let mut packed: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_bytes = 0;
    for unit in units {
        if !unit.packable {
            if !current.is_empty() {
                packed.push(std::mem::take(&mut current));
                current_bytes = 0;
            }
            packed.push(unit.ops);
            continue;
        }
        if !current.is_empty() && current_bytes + unit.bytes > target {
            packed.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current.extend(unit.ops);
        current_bytes += unit.bytes;
    }
    if !current.is_empty() {
        packed.push(current);
    }

    // A proposal must carry a subject; merge such a batch into another one when
    // it fits, otherwise leave it out with an explicit note.
    let mut index = 0;
    while index < packed.len() {
        let has_subject = packed[index]
            .iter()
            .any(|op| data_has_subject(&send[*op].local.data));
        if has_subject {
            index += 1;
            continue;
        }
        if packed.len() == 1 {
            let skipped: Vec<String> = packed[index]
                .iter()
                .map(|op| send[*op].local.name.clone())
                .collect();
            report.notes.push(format!(
                "{} was not sent: a proposal must carry a subject, so these changes will travel with the next subject-bearing change",
                skipped.join(", ")
            ));
            packed.clear();
            break;
        }
        // Never merge into a batch that comes before a dependency of this one:
        // the merged batch would reference a later batch and both would wait
        // forever. Prefer the batch holding the last dependency, then any
        // later batch (the merged batch may wait, but the earlier dependency
        // batches can still be approved).
        let node_batch: BTreeMap<String, usize> = {
            let mut map = BTreeMap::new();
            for (batch_index, ops) in packed.iter().enumerate() {
                for op in ops {
                    map.insert(node_of(send[*op]), batch_index);
                }
            }
            map
        };
        let own: BTreeSet<usize> = packed[index].iter().copied().collect();
        let mut last_dependency: Option<usize> = None;
        for op in &packed[index] {
            let mut refs = BTreeSet::new();
            collect_references(&send[*op].local.data, &nodes, &mut refs);
            for target in refs {
                if own.contains(&target) {
                    continue;
                }
                if let Some(batch) = node_batch.get(&node_of(send[target])) {
                    last_dependency =
                        Some(last_dependency.map_or(*batch, |known| known.max(*batch)));
                }
            }
        }
        let candidates: Vec<usize> = match last_dependency {
            Some(last) => (last..packed.len())
                .filter(|candidate| *candidate != index)
                .collect(),
            // No dependency: appending to the last proposal keeps the earlier
            // ones untouched.
            None => (0..packed.len())
                .filter(|candidate| *candidate != index)
                .rev()
                .collect(),
        };
        let mut merged = false;
        for candidate in candidates {
            let mut combined = packed[candidate].clone();
            combined.extend(packed[index].iter().copied());
            if encoded_len_of(&send, &combined) <= MAX_BATCH_BYTES {
                packed[candidate] = combined;
                packed.remove(index);
                merged = true;
                break;
            }
        }
        if !merged {
            let skipped: Vec<String> = packed[index]
                .iter()
                .map(|op| send[*op].local.name.clone())
                .collect();
            report.notes.push(format!(
                "{} was not sent: a proposal must carry a subject and merging it would exceed the request limit",
                skipped.join(", ")
            ));
            packed.remove(index);
            continue;
        }
        index = 0;
    }

    // A batch that references an entity from another batch cannot be sent: the
    // server resolves references only inside one request or against published
    // rows. Such a batch waits for the earlier part to be approved.
    let mut node_batch: BTreeMap<String, usize> = BTreeMap::new();
    for (batch_index, ops) in packed.iter().enumerate() {
        for op in ops {
            node_batch.insert(node_of(send[*op]), batch_index);
        }
    }
    let mut sendable: Vec<Vec<usize>> = Vec::new();
    for (batch_index, ops) in packed.iter().enumerate() {
        let mut blocking: BTreeSet<String> = BTreeSet::new();
        for op in ops {
            let mut refs = BTreeSet::new();
            collect_references(&send[*op].local.data, &nodes, &mut refs);
            for target in refs {
                if node_batch.get(&node_of(send[target])) != Some(&batch_index) {
                    blocking.insert(send[target].local.name.clone());
                }
            }
        }
        if !blocking.is_empty() {
            report.waiting.push(Waiting {
                entities: ops.iter().map(|op| send[*op].local.name.clone()).collect(),
                reason: format!(
                    "needs {} published first; they are an earlier part of the same new group",
                    blocking.into_iter().collect::<Vec<_>>().join(", ")
                ),
                proposals: Vec::new(),
            });
            continue;
        }
        sendable.push(ops.clone());
    }

    let mut published: BTreeMap<String, String> = BTreeMap::new();
    for (name, resource) in &server.resources {
        let approved = !resource.metadata_only
            || server
                .entities
                .get(name)
                .and_then(|state| state.base.as_ref())
                .is_some();
        if approved {
            published.insert(resource.sha256.clone(), resource.id.clone());
        }
    }
    for (resource_sha, id) in &server.uploads {
        published.insert(resource_sha.clone(), id.clone());
    }

    let mut batches = Vec::with_capacity(sendable.len());
    for ops in sendable {
        let in_batch: BTreeSet<String> = ops
            .iter()
            .filter_map(|index| send[*index].local.resource.as_ref())
            .map(|resource| resource.sha256.as_str().to_owned())
            .collect();
        let mut operations = Vec::new();
        let mut entities = Vec::new();
        let mut revives = BTreeSet::new();
        for index in ops {
            let item = send[index];
            let temp_ref = item
                .local
                .resource
                .as_ref()
                .map(|resource| format!("$r_{}", resource.sha256.as_str()));
            let data = with_publication_visibility(
                item.local.kind,
                rewrite_aliases(&item.local.data, &published, &in_batch),
            );
            operations.push(BatchOperation::new(
                item.local.kind.operation(),
                temp_ref,
                data,
            ));
            entities.push(item.local.name.clone());
            revives.extend(item.revives.iter().cloned());
        }
        let bytes = encoded_len(&operations);
        if bytes > MAX_BATCH_BYTES {
            return Err(Error::Environment(format!(
                "{} encodes to {bytes} bytes, above the {} byte request limit; shorten the content or push it in parts",
                entities.join(", "),
                MAX_BATCH_BYTES
            )));
        }
        batches.push(Batch {
            operations,
            entities,
            revives,
        });
    }
    Ok(batches)
}

/// Rejects a group that cannot be sent even as one request: the members refer
/// to each other, so splitting them would break the references.
fn check_group_limit(names: &[String], bytes: usize, limit: usize) -> Result<()> {
    if bytes <= limit {
        return Ok(());
    }
    Err(Error::Environment(format!(
        "{} are mutually dependent and together need {bytes} bytes, above the {limit} byte request limit",
        names.join(", ")
    )))
}

/// Splits a component larger than one request into strongly connected groups
/// in dependency order: a group only references groups that come earlier.
fn dependency_order(
    send: &[&PlanItem],
    nodes: &BTreeMap<String, usize>,
    component: &[usize],
) -> Result<Vec<Vec<usize>>> {
    let index_of: BTreeMap<usize, usize> = component
        .iter()
        .enumerate()
        .map(|(position, op)| (*op, position))
        .collect();
    let count = component.len();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (position, op) in component.iter().enumerate() {
        let mut refs = BTreeSet::new();
        collect_references(&send[*op].local.data, nodes, &mut refs);
        for target in refs {
            if let Some(other) = index_of.get(&target) {
                adjacency[position].push(*other);
            }
        }
    }
    let components = strongly_connected(count, &adjacency);
    let mut scc_of = vec![0_usize; count];
    for (scc, members) in components.iter().enumerate() {
        for member in members {
            scc_of[*member] = scc;
        }
    }
    let mut successors: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); components.len()];
    for (position, targets) in adjacency.iter().enumerate() {
        for target in targets {
            let (from, to) = (scc_of[position], scc_of[*target]);
            if from != to {
                successors[from].insert(to);
            }
        }
    }
    let mut levels = vec![0_usize; components.len()];
    fn level_of(
        node: usize,
        successors: &[BTreeSet<usize>],
        levels: &mut [usize],
        visiting: &mut BTreeSet<usize>,
    ) -> usize {
        if levels[node] > 0 || visiting.contains(&node) {
            return levels[node];
        }
        visiting.insert(node);
        let deepest = successors[node]
            .iter()
            .map(|next| level_of(*next, successors, levels, visiting))
            .max()
            .map_or(0, |value| value + 1);
        visiting.remove(&node);
        levels[node] = deepest;
        deepest
    }
    for node in 0..components.len() {
        let mut visiting = BTreeSet::new();
        level_of(node, &successors, &mut levels, &mut visiting);
    }
    let mut order: Vec<usize> = (0..components.len()).collect();
    order.sort_by_key(|scc| {
        let item = send[component[components[*scc][0]]];
        (levels[*scc], item.local.kind, item.local.key.clone())
    });
    Ok(order
        .into_iter()
        .map(|scc| {
            let mut members = components[scc].clone();
            members.sort_by_key(|member| {
                let item = send[component[*member]];
                (item.local.kind, item.local.key.clone())
            });
            members
                .into_iter()
                .map(|member| component[member])
                .collect()
        })
        .collect())
}

/// Strongly connected groups (Kosaraju), so a reference cycle stays in one
/// request instead of being split illegally.
fn strongly_connected(count: usize, adjacency: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut reverse: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (from, targets) in adjacency.iter().enumerate() {
        for target in targets {
            reverse[*target].push(from);
        }
    }
    let mut visited = vec![false; count];
    let mut order = Vec::with_capacity(count);
    for start in 0..count {
        if visited[start] {
            continue;
        }
        let mut stack = vec![(start, 0_usize)];
        visited[start] = true;
        while let Some((node, next)) = stack.pop() {
            if next < adjacency[node].len() {
                stack.push((node, next + 1));
                let target = adjacency[node][next];
                if !visited[target] {
                    visited[target] = true;
                    stack.push((target, 0));
                }
            } else {
                order.push(node);
            }
        }
    }
    let mut assigned = vec![false; count];
    let mut components = Vec::new();
    for start in order.into_iter().rev() {
        if assigned[start] {
            continue;
        }
        let mut members = Vec::new();
        let mut stack = vec![start];
        assigned[start] = true;
        while let Some(node) = stack.pop() {
            members.push(node);
            for target in &reverse[node] {
                if !assigned[*target] {
                    assigned[*target] = true;
                    stack.push(*target);
                }
            }
        }
        components.push(members);
    }
    components
}

fn data_has_subject(data: &Value) -> bool {
    data.get("subject")
        .and_then(Value::as_str)
        .is_some_and(|subject| !subject.is_empty())
}

/// A conservative encoded size for a group of local operations: the data plus
/// the per-operation envelope. Ids are shorter than the aliases they replace,
/// so the final request is never larger than this estimate.
fn encoded_len_of(send: &[&PlanItem], ops: &[usize]) -> usize {
    let mut total = 16;
    for index in ops {
        total += serde_json::to_vec(&send[*index].local.data)
            .map(|bytes| bytes.len())
            .unwrap_or(MAX_BATCH_BYTES)
            + 64;
    }
    total
}

fn collect_references(value: &Value, nodes: &BTreeMap<String, usize>, found: &mut BTreeSet<usize>) {
    match value {
        Value::String(text) => {
            if let Some(index) = nodes.get(text) {
                found.insert(*index);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_references(item, nodes, found);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_references(item, nodes, found);
            }
        }
        _ => {}
    }
}

/// Information about a target a batch may not reference yet.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Blocker {
    name: String,
    kind: &'static str,
    proposals: Vec<String>,
}

fn collect_pending(
    value: &Value,
    blockers: &BTreeMap<String, Blocker>,
    found: &mut BTreeSet<Blocker>,
) {
    match value {
        Value::String(text) => {
            if let Some(blocker) = blockers.get(text) {
                found.insert(blocker.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_pending(item, blockers, found);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_pending(item, blockers, found);
            }
        }
        _ => {}
    }
}

/// Replaces references to published resources with their ids; resources
/// published in this same batch keep their alias so the server resolves them.
fn rewrite_aliases(
    value: &Value,
    published: &BTreeMap<String, String>,
    in_batch: &BTreeSet<String>,
) -> Value {
    match value {
        Value::String(text) => {
            if let Some(sha) = text.strip_prefix("$r_")
                && !in_batch.contains(sha)
                && let Some(id) = published.get(sha)
            {
                return Value::String(id.clone());
            }
            Value::String(text.clone())
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| rewrite_aliases(item, published, in_batch))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), rewrite_aliases(item, published, in_batch)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn encoded_len(operations: &[BatchOperation]) -> usize {
    serde_json::to_vec(&json!({ "operations": operations }))
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

/// Uploads blobs, then submits the batches.
fn upload(
    state: &mut Store,
    origin: &str,
    client: &Client,
    server: &mut ServerState,
    plan: &Plan,
    report: &mut SyncReport,
) -> Result<()> {
    for asset in &plan.uploads {
        let bytes = std::fs::read(&asset.source)
            .map_err(|error| Error::io(asset.source.display(), error))?;
        let fields = upload_fields(asset, &plan.items);
        let stored: Resource = serde_json::from_value(client.upload(&bytes, &fields)?)
            .map_err(|error| Error::Environment(format!(
                "the server answered the upload with a resource shape this build cannot read: {error}"
            )))?;
        if stored.sha256.as_str() != asset.sha256.as_str() {
            return Err(Error::Environment(format!(
                "the server stored {} with a different hash ({}); refusing to continue",
                asset.key, stored.sha256
            )));
        }
        let name = format!("{}/{}", Kind::Resource.token(), asset.key);
        server.uploads.insert(
            asset.sha256.as_str().to_owned(),
            stored.id.as_str().to_owned(),
        );
        server.resources.insert(
            name.clone(),
            ResourceState {
                sha256: asset.sha256.as_str().to_owned(),
                id: stored.id.as_str().to_owned(),
                metadata_only: false,
            },
        );
        let entry = server.entities.entry(name).or_insert(EntityState {
            id: stored.id.as_str().to_owned(),
            ..EntityState::default()
        });
        entry.base = Some(asset.sha256.as_str().to_owned());
        entry.pending.clear();
        report.uploaded += 1;
        state.put_server(origin, server.clone());
        state.save()?;
    }
    Ok(())
}

/// One entity as it was sent: its name, its server id and the canonical local
/// hash of the content.
#[derive(Debug, Clone)]
struct SentEntity {
    name: String,
    id: String,
    hash: String,
}

fn sent_from_record(record: &ProposalRecord) -> Vec<SentEntity> {
    record
        .entity_hashes
        .iter()
        .map(|(name, hash)| SentEntity {
            name: name.clone(),
            id: String::new(),
            hash: hash.clone(),
        })
        .collect()
}

/// Submits one batch, or adopts the proposal an interrupted run already sent.
fn submit(
    state: &mut Store,
    origin: &str,
    client: &Client,
    server: &mut ServerState,
    plan: &Plan,
    batch: &Batch,
    report: &mut SyncReport,
) -> Result<()> {
    let body = json!({ "operations": batch.operations });
    let bytes = serde_json::to_vec(&body)
        .map_err(|error| Error::Environment(format!("cannot encode a proposal: {error}")))?;
    let hash = hash_bytes(&bytes);
    let sent: Vec<SentEntity> = batch
        .entities
        .iter()
        .map(|name| {
            let local = plan
                .items
                .iter()
                .find(|item| &item.local.name == name)
                .expect("a batch entity comes from the plan");
            let id = if local.local.id.is_empty() {
                server
                    .resources
                    .get(name)
                    .map(|resource| resource.id.clone())
                    .unwrap_or_default()
            } else {
                local.local.id.clone()
            };
            SentEntity {
                name: name.clone(),
                id,
                hash: local.local.hash(),
            }
        })
        .collect();

    if let Some(recorded) = server.intents.get(&hash).cloned() {
        if let Some(proposal) = find_submitted(client, server, &recorded)? {
            let id = proposal.id.as_str().to_owned();
            let status = proposal.status.as_str().to_owned();
            let note = proposal.review_note.clone();
            if let Some(token_id) = proposal.submitted_by_token_id.clone() {
                server.token_id = Some(token_id);
            }
            record_resource_ids(server, &proposal, &batch.entities);
            record_proposal(server, &id, &status, &hash, note, &sent);
            server.intents.remove(&hash);
            mark_superseded(server, &batch.revives, &id);
            state.put_server(origin, server.clone());
            state.save()?;
            report.batches.push(BatchReport {
                proposal: id,
                status,
                operations: batch.operations.len(),
                bytes: bytes.len(),
                entities: batch.entities.clone(),
            });
            return Ok(());
        }
        server.intents.remove(&hash);
    }

    server.intents.insert(
        hash.clone(),
        Intent {
            hash: hash.clone(),
            operations: serde_json::to_value(&batch.operations)
                .map_err(|error| Error::Environment(format!("cannot encode an intent: {error}")))?,
            entities: sent
                .iter()
                .map(|entity| crate::sync_state::IntentEntity {
                    name: entity.name.clone(),
                    id: entity.id.clone(),
                    hash: entity.hash.clone(),
                })
                .collect(),
            created_at: Timestamp::now().to_string(),
        },
    );
    state.put_server(origin, server.clone());
    state.save()?;

    let proposal = decode_proposal(client.post_json("/api/proposals", &body)?)?;
    let id = proposal.id.as_str().to_owned();
    let status = proposal.status.as_str().to_owned();
    let note = proposal.review_note.clone();
    if let Some(token_id) = proposal.submitted_by_token_id.clone() {
        server.token_id = Some(token_id);
    }
    record_resource_ids(server, &proposal, &batch.entities);
    record_proposal(server, &id, &status, &hash, note, &sent);
    server.intents.remove(&hash);
    mark_superseded(server, &batch.revives, &id);
    state.put_server(origin, server.clone());
    state.save()?;
    report.batches.push(BatchReport {
        proposal: id,
        status,
        operations: batch.operations.len(),
        bytes: bytes.len(),
        entities: batch.entities.clone(),
    });
    Ok(())
}

/// Marks the rejected proposals a corrected batch replaces, so they are not
/// revived again on the next run.
fn mark_superseded(server: &mut ServerState, revived: &BTreeSet<String>, new_id: &str) {
    for proposal in revived {
        if let Some(record) = server.proposals.get_mut(proposal) {
            record.status = "superseded".to_owned();
            record.note = Some(format!("resubmitted as {new_id}"));
        }
    }
}

fn record_proposal(
    server: &mut ServerState,
    id: &str,
    status: &str,
    batch_hash: &str,
    note: Option<String>,
    sent: &[SentEntity],
) {
    for entity in sent {
        let resolved_id = if entity.id.is_empty() {
            server
                .resources
                .get(&entity.name)
                .map(|resource| resource.id.clone())
                .unwrap_or_default()
        } else {
            entity.id.clone()
        };
        let entry = server.entities.entry(entity.name.clone()).or_default();
        if entry.id.is_empty() {
            entry.id = resolved_id;
        }
        entry.pending.retain(|pending| pending.proposal != id);
        match status {
            "approved" => {
                entry.base = Some(entity.hash.clone());
                entry.last_rejected = None;
            }
            "rejected" => {
                entry.last_rejected = Some(RejectedRef {
                    proposal: id.to_owned(),
                    hash: entity.hash.clone(),
                    note: note.clone(),
                });
            }
            _ => {
                entry.last_rejected = None;
                entry.pending.push(PendingRef {
                    proposal: id.to_owned(),
                    hash: entity.hash.clone(),
                });
            }
        }
    }
    server.proposals.insert(
        id.to_owned(),
        ProposalRecord {
            status: status.to_owned(),
            note,
            hash: batch_hash.to_owned(),
            entities: sent.iter().map(|entity| entity.name.clone()).collect(),
            entity_hashes: sent
                .iter()
                .map(|entity| (entity.name.clone(), entity.hash.clone()))
                .collect(),
            created_at: Timestamp::now().to_string(),
        },
    );
}

/// Looks for a proposal the interrupted run already submitted.
fn find_submitted(
    client: &Client,
    server: &ServerState,
    intent: &Intent,
) -> Result<Option<Proposal>> {
    let intended: Vec<BatchOperation> =
        serde_json::from_value(intent.operations.clone()).map_err(|error| {
            Error::Environment(format!("the recorded intent is unreadable: {error}"))
        })?;
    // The list endpoint has no "mine only" filter. When this workspace already
    // recorded its token id, only that token counts as ours; otherwise the
    // submission must at least be newer than the recorded intent.
    let submitted_at = intent.created_at.parse::<Timestamp>().ok();
    for status in ["pending", "approved", "rejected"] {
        let proposals =
            decode_proposals(client.get_list(&format!("/api/proposals?status={status}"))?)?;
        for proposal in proposals {
            match server.token_id.as_deref() {
                Some(token) if proposal.submitted_by_token_id.as_deref() != Some(token) => continue,
                None => {
                    if let Some(submitted_at) = submitted_at
                        && proposal.created_at < submitted_at
                    {
                        continue;
                    }
                }
                _ => {}
            }
            let Ok(payload) = reinforce_core::proposal::batch_from_proposal(&proposal) else {
                continue;
            };
            if payload_matches(&payload, &intended) {
                return Ok(Some(proposal));
            }
        }
    }
    Ok(None)
}

/// Content kinds that carry `visibility`. Anchors and edges do not.
fn carries_visibility(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Resource
            | Kind::KnowledgeCard
            | Kind::Note
            | Kind::ExamSet
            | Kind::QuestionGroup
            | Kind::QuestionCard
    )
}

/// Stamps `public` on a content operation that did not name a visibility.
///
/// The compiler omits the field (it is managed, not hand-written). The
/// canonical form then defaults it to public, while the server treats a
/// missing field as private unless the token may publish. Sending `public`
/// keeps the two sides on the publication contract: the write is a publish
/// request, or a direct edit of a row that is already public.
fn with_publication_visibility(kind: Kind, mut data: Value) -> Value {
    if carries_visibility(kind)
        && let Some(object) = data.as_object_mut()
        && !object.contains_key("visibility")
    {
        object.insert("visibility".to_owned(), json!("public"));
    }
    data
}

/// Reads one proposal view. `submitted_by` is either the legacy string or
/// `{ id, display_name, via_token }`. A wrapped `{ proposal, applied }` body
/// is accepted too.
fn decode_proposal(mut value: Value) -> Result<Proposal> {
    if value.get("id").is_none()
        && let Some(inner) = value.get("proposal").cloned()
        && inner.get("id").is_some()
    {
        value = inner;
    }
    if let Some(object) = value.as_object_mut()
        && let Some(submitted) = object.get("submitted_by").cloned()
        && !submitted.is_string()
    {
        let name = submitted
            .get("display_name")
            .or_else(|| submitted.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        object.insert("submitted_by".to_owned(), Value::String(name));
    }
    serde_json::from_value(value).map_err(|error| {
        Error::Environment(format!("the server proposal could not be read: {error}"))
    })
}

fn decode_proposals(values: Vec<Value>) -> Result<Vec<Proposal>> {
    values.into_iter().map(decode_proposal).collect()
}

fn fetched_proposal(fetched: Fetched<Value>) -> Result<Fetched<Proposal>> {
    match fetched {
        Fetched::Found(value) => Ok(Fetched::Found(decode_proposal(value)?)),
        Fetched::Missing => Ok(Fetched::Missing),
        Fetched::Denied(message) => Ok(Fetched::Denied(message)),
    }
}

/// Compares the server's prepared payload with the intended batch.
///
/// An id the server resolved is accepted where the intent holds a `$r_<sha>`
/// alias, and volatile fields are ignored. A public batch may also end with
/// resource or card operations the server carried in, so a private upload can
/// be published together with the rows that reference it.
fn payload_matches(payload: &BatchPayload, intended: &[BatchOperation]) -> bool {
    if payload.operations.len() < intended.len() {
        return false;
    }
    let (head, carried) = payload.operations.split_at(intended.len());
    head.iter().zip(intended).all(|(stored, intended)| {
        stored.op == intended.kind()
            && match (
                canonical_local(kind_of(stored.op), &stored.data),
                canonical_local(kind_of(intended.kind()), intended.data()),
            ) {
                (Ok(stored), Ok(intended)) => values_align(&intended, &stored),
                _ => false,
            }
    }) && carried.iter().all(|operation| {
        matches!(
            operation.op,
            OperationKind::Resource | OperationKind::KnowledgeCard
        )
    })
}

/// Compares two canonical operations where an intended `$r_<sha>` alias may be
/// a resolved resource id on the stored side.
fn values_align(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::String(left), Value::String(right)) => {
            if left == right {
                return true;
            }
            match left.strip_prefix("$r_") {
                Some(sha) => !sha.is_empty() && right.parse::<reinforce_core::ResourceId>().is_ok(),
                None => false,
            }
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, value)| {
                    right
                        .get(key)
                        .is_some_and(|other| values_align(value, other))
                })
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(value, other)| values_align(value, other))
        }
        _ => left == right,
    }
}

fn upload_fields(asset: &ResourceAsset, items: &[PlanItem]) -> UploadFields {
    let data = items
        .iter()
        .find(|item| {
            item.local
                .resource
                .as_ref()
                .is_some_and(|resource| resource.key == asset.key)
        })
        .map(|item| item.local.data.clone())
        .unwrap_or_else(|| Value::Object(Map::new()));
    let text = |name: &str| -> Option<String> {
        data.get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .filter(|value| !value.is_empty())
    };
    let number = |name: &str| -> Option<i64> { data.get(name).and_then(Value::as_i64) };
    UploadFields {
        title: text("title").unwrap_or_else(|| asset.key.clone()),
        kind: text("kind").unwrap_or_else(|| "image".to_owned()),
        page_count: number("page_count"),
        width: number("width"),
        height: number("height"),
        license: text("license"),
        attribution_url: text("attribution_url"),
        attribution_notice: text("attribution_notice"),
        sensitivity: text("sensitivity"),
        export_policy: text("export_policy"),
    }
}

fn hash_json(value: &Value) -> String {
    hash_bytes(&serde_json::to_vec(value).unwrap_or_default())
}

fn hash_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

/// Percent-encodes a query value; only unreserved characters pass through.
fn url_encode(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(char::from(*byte));
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

/// Asked by `login`: the origin a server URL normalizes to.
pub fn resolve_origin(raw: &str) -> Result<String> {
    Ok(Origin::parse(raw, true)?.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_client() -> Client {
        let origin = Origin::parse("https://example.test", false).expect("origin");
        let token = crate::secret::Token::parse("test-token").expect("token");
        Client::new(origin, token, Duration::from_secs(1))
    }

    fn card(title: &str, verification: &str, updated_at: &str) -> Value {
        json!({
            "id": "00000000-0000-7000-8000-000000000000",
            "subject": "anatomy",
            "topics": [],
            "title": title,
            "blocks": [{"type": "markdown", "text": "b"}],
            "anchor_ids": [],
            "status": "draft",
            "verification": verification,
            "unsure_count": 0,
            "metadata": {},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": updated_at
        })
    }

    #[test]
    fn proposal_views_accept_a_submitter_object_or_a_string() {
        let id = "00000000-0000-7000-8000-000000000010";
        let card = "00000000-0000-7000-8000-000000000011";
        let mut view = json!({
            "id": id,
            "target": { "knowledge_card": card },
            "payload": { "operations": [] },
            "submitted_by": {
                "id": "00000000-0000-7000-8000-000000000012",
                "display_name": "member",
                "via_token": true
            },
            "submitted_by_user_id": "00000000-0000-7000-8000-000000000012",
            "submitted_by_token_id": "token-1",
            "status": "pending",
            "kind": "publish_request",
            "review_note": null,
            "outdated": false,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "sync_cursor": 1
        });
        let proposal = decode_proposal(view.clone()).expect("object submitter");
        assert_eq!(proposal.submitted_by, "member");
        assert_eq!(proposal.submitted_by_token_id.as_deref(), Some("token-1"));
        assert_eq!(proposal.status.as_str(), "pending");

        view["submitted_by"] = json!("agent:kit");
        let legacy = decode_proposal(view).expect("string submitter");
        assert_eq!(legacy.submitted_by, "agent:kit");

        let wrapped = decode_proposal(json!({
            "proposal": {
                "id": id,
                "target": { "knowledge_card": card },
                "payload": { "operations": [] },
                "submitted_by": { "id": "member", "display_name": "Member", "via_token": false },
                "status": "approved",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z",
                "sync_cursor": 2
            },
            "applied": 1,
            "published": false
        }))
        .expect("wrapped proposal");
        assert_eq!(wrapped.id.as_str(), id);
        assert_eq!(wrapped.submitted_by, "Member");
        assert_eq!(wrapped.status.as_str(), "approved");
    }

    #[test]
    fn a_content_operation_is_sent_as_public() {
        let data = with_publication_visibility(Kind::KnowledgeCard, json!({"title": "Membrane"}));
        assert_eq!(data["visibility"], "public");
        let explicit = with_publication_visibility(
            Kind::Note,
            json!({"title": "Kept", "visibility": "private"}),
        );
        assert_eq!(explicit["visibility"], "private");
        let edge = with_publication_visibility(Kind::Edge, json!({"edge_type": "tests"}));
        assert!(edge.get("visibility").is_none());
    }

    #[test]
    fn canonical_forms_ignore_volatile_fields() {
        let first = canonical(
            Kind::KnowledgeCard,
            &card("t", "unchecked", "2026-01-01T00:00:00Z"),
        )
        .expect("canonical");
        let second = canonical(
            Kind::KnowledgeCard,
            &card("t", "verified", "2027-01-01T00:00:00Z"),
        )
        .expect("canonical");
        assert_eq!(hash_json(&first), hash_json(&second));
        let changed = canonical(
            Kind::KnowledgeCard,
            &card("u", "unchecked", "2027-01-01T00:00:00Z"),
        )
        .expect("canonical");
        assert_ne!(hash_json(&first), hash_json(&changed));
    }

    #[test]
    fn remote_resource_ids_are_normalised_without_the_local_shape() {
        let remote = json!({
            "blocks": [
                {"type": "image", "resource_id": "00000000-0000-7000-8000-000000000001", "alt": "a"},
                {"type": "interactive_pins", "resource_id": "00000000-0000-7000-8000-000000000001",
                 "overlay_resource_id": null}
            ],
            "source_resource_id": "00000000-0000-7000-8000-000000000001",
            "resource_ids": ["00000000-0000-7000-8000-000000000001"]
        });
        let mut index = ResourceIndex {
            by_sha: BTreeMap::new(),
            by_id: BTreeMap::from([(
                "00000000-0000-7000-8000-000000000001".to_owned(),
                "abc".to_owned(),
            )]),
            cache: BTreeMap::new(),
        };
        let normalized =
            normalize_remote_resources(&remote, &mut index, &test_client()).expect("normalized");
        assert_eq!(normalized["blocks"][0]["resource_id"], "$r_abc");
        assert_eq!(normalized["blocks"][1]["resource_id"], "$r_abc");
        assert_eq!(normalized["source_resource_id"], "$r_abc");
        assert_eq!(normalized["resource_ids"][0], "$r_abc");
        assert_eq!(normalized["blocks"][0]["alt"], "a");
    }

    #[test]
    fn a_cycle_above_the_request_limit_is_rejected_with_its_names() {
        let names = vec!["card/a".to_owned(), "card/b".to_owned()];
        let error = check_group_limit(&names, 500, 100).expect_err("must be rejected");
        let message = error.to_string();
        assert!(message.contains("mutually dependent"), "{message}");
        assert!(message.contains("card/a, card/b"), "{message}");
        assert!(message.contains("500 bytes"), "{message}");
        assert!(message.contains("100 byte request limit"), "{message}");
        assert!(check_group_limit(&names, 100, 100).is_ok());
    }

    #[test]
    fn a_reference_cycle_is_one_strongly_connected_group() {
        // 0 <-> 1, 1 -> 2, 2 independent.
        let adjacency = vec![vec![1], vec![0, 2], vec![]];
        let mut groups = strongly_connected(3, &adjacency);
        groups.sort();
        assert_eq!(groups, vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn url_encoding_never_emits_a_reserved_character() {
        assert_eq!(url_encode("anatomy"), "anatomy");
        assert_eq!(url_encode("醫 學"), "%E9%86%AB%20%E5%AD%B8");
        assert_eq!(url_encode("a+b&c"), "a%2Bb%26c");
    }
}
