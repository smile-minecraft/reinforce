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
}

#[derive(Debug, Default)]
struct Plan {
    items: Vec<PlanItem>,
    uploads: Vec<ResourceAsset>,
    /// Resource keys that must be published by a proposal in this run.
    metadata_resources: BTreeSet<String>,
    /// Resource key to server id, for resources that already exist.
    resource_ids: BTreeMap<String, String>,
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
    let raw_server = target_server(&state, options)?;
    let origin = Origin::parse(&raw_server, true)?;
    let token = secret::resolve(store, origin.as_str())?;
    let client = Client::new(origin, token, options.timeout);
    let server_origin = client.origin().to_owned();
    let mut server = state.server(&server_origin).cloned().unwrap_or_default();
    let mut report = SyncReport {
        server: server_origin.clone(),
        status: "up-to-date".to_owned(),
        unchanged: 0,
        uploaded: 0,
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

    report.pending = collect_pending_proposals(&server);
    report.rejected = collect_rejected(&server);
    report.proposals = collect_active(&server);
    report.status = match (mode, report.conflicts.is_empty()) {
        (_, false) => "conflict".to_owned(),
        (Mode::Push, true) if !report.batches.is_empty() => "done".to_owned(),
        (Mode::Push, true) if !report.changes.is_empty() => "skipped".to_owned(),
        (Mode::Push, true) if report.uploaded > 0 => "done".to_owned(),
        (Mode::Push, true) if !report.waiting.is_empty() => "waiting".to_owned(),
        (Mode::Push, true) => "up-to-date".to_owned(),
        (Mode::Status, true) if !report.changes.is_empty() => "changes".to_owned(),
        (Mode::Status, true) if !report.waiting.is_empty() => "waiting".to_owned(),
        (Mode::Status, true) => "up-to-date".to_owned(),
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
    let raw_server = target_server(&state, options)?;
    let origin = Origin::parse(&raw_server, true)?;
    let token = secret::resolve(store, origin.as_str())?;
    let client = Client::new(origin, token, options.timeout);
    let server_origin = client.origin().to_owned();
    let mut server = state.server(&server_origin).cloned().unwrap_or_default();
    let mut report = SyncReport {
        server: server_origin.clone(),
        status: "up-to-date".to_owned(),
        unchanged: 0,
        uploaded: 0,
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
    reconcile(&client, &mut server, &mut report)?;
    report.pending = collect_pending_proposals(&server);
    report.rejected = collect_rejected(&server);
    report.proposals = collect_proposals(&server);
    report.status = if report.rejected.is_empty() {
        "up-to-date".to_owned()
    } else {
        "rejected".to_owned()
    };
    state.put_server(&server_origin, server);
    state.save()?;
    Ok(report)
}

fn target_server(state: &Store, options: &Options) -> Result<String> {
    if let Some(server) = &options.server {
        return Ok(server.clone());
    }
    let mut origins = state.state().servers.keys().cloned();
    match (origins.next(), origins.next()) {
        (Some(origin), None) => Ok(origin),
        (None, _) => Err(Error::Usage(
            "no server: pass --server for the first push of this workspace".to_owned(),
        )),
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
    let pending: Vec<(String, ProposalRecord)> = server
        .proposals
        .iter()
        .filter(|(_, record)| record.status == "pending")
        .map(|(id, record)| (id.clone(), record.clone()))
        .collect();
    for (id, record) in pending {
        let path = format!("/api/proposals/{id}");
        match client.get::<Proposal>(&path)? {
            Fetched::Found(proposal) => {
                record_resource_ids(server, &proposal, &record.entities);
                let status = proposal.status.as_str().to_owned();
                let note = proposal.review_note.clone();
                server.proposals.insert(
                    id.clone(),
                    ProposalRecord {
                        status: status.clone(),
                        note: note.clone(),
                        ..record.clone()
                    },
                );
                if status == "pending" {
                    continue;
                }
                for entity in &record.entities {
                    let Some(state) = server.entities.get_mut(entity) else {
                        continue;
                    };
                    let hash = state
                        .pending
                        .iter()
                        .find(|pending| pending.proposal == id)
                        .map(|pending| pending.hash.clone());
                    state.pending.retain(|pending| pending.proposal != id);
                    match hash {
                        Some(hash) if status == "approved" => state.base = Some(hash),
                        Some(hash) if status == "rejected" => {
                            state.last_rejected = Some(RejectedRef {
                                proposal: id.clone(),
                                hash,
                                note: note.clone(),
                            });
                        }
                        _ => {}
                    }
                }
                match status.as_str() {
                    "approved" => report.notes.push(format!(
                        "proposal {id} was approved; the server now holds the pushed content"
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
    let mut resources = ResourceIndex::new(server);
    let mut plan = Plan::default();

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
            if !same {
                return Err(Error::Environment(format!(
                    "resource {} changed while an earlier proposal is still pending; approve or reject that proposal first",
                    local.name
                )));
            }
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
            });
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
        if let Some(note) = rejected_note {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::RejectedSame,
                detail: note,
                send: false,
            });
            continue;
        }
        if asset.upload {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::New,
                detail: Some("upload the blob".to_owned()),
                send: false,
            });
            plan.uploads.push(asset.clone());
        } else {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::New,
                detail: Some("register metadata only".to_owned()),
                send: true,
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
        if entity_state.is_some_and(|state| state.pending.iter().any(|p| p.hash == local_hash)) {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::PendingSame,
                detail: Some("the same content is already waiting for review".to_owned()),
                send: false,
            });
            continue;
        }
        let rejected_note = entity_state
            .and_then(|state| state.last_rejected.as_ref())
            .filter(|rejected| rejected.hash == local_hash)
            .and_then(|rejected| rejected.note.clone());
        if entity_state
            .and_then(|state| state.last_rejected.as_ref())
            .is_some_and(|rejected| rejected.hash == local_hash)
        {
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: Verdict::RejectedSame,
                detail: rejected_note,
                send: false,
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
            plan.items.push(PlanItem {
                local: local.clone(),
                verdict: verdict.clone(),
                detail: None,
                send: matches!(verdict, Verdict::New | Verdict::Update),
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
        plan.items.push(PlanItem {
            local: local.clone(),
            verdict,
            detail,
            send,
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
    let local_canonical = canonical_local(local.kind, &local.data)?;
    let aligned = align(&local_canonical, remote, resources, client);
    let remote_hash = hash_json(&aligned);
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
const VOLATILE_FIELDS: [&str; 3] = ["created_at", "updated_at", "verification"];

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

/// Rewrites resource ids in `remote` to the local `$r_<sha>` aliases, so the
/// two sides can be compared as text. Content that differs is kept as the
/// remote value: the caller only needs equal content to hash equally.
fn align(local: &Value, remote: &Value, resources: &mut ResourceIndex, client: &Client) -> Value {
    match (local, remote) {
        (Value::Object(local), Value::Object(remote)) => {
            if local.len() != remote.len() || local.keys().any(|key| !remote.contains_key(key)) {
                return Value::Object(remote.clone());
            }
            let mut aligned = Map::new();
            for (key, local_value) in local {
                let remote_value = remote.get(key).expect("keys were checked");
                aligned.insert(
                    key.clone(),
                    align(local_value, remote_value, resources, client),
                );
            }
            Value::Object(aligned)
        }
        (Value::Array(local), Value::Array(remote)) => {
            if local.len() != remote.len() {
                return Value::Array(remote.clone());
            }
            Value::Array(
                local
                    .iter()
                    .zip(remote)
                    .map(|(local_value, remote_value)| {
                        align(local_value, remote_value, resources, client)
                    })
                    .collect(),
            )
        }
        (Value::String(local), Value::String(remote)) => {
            if local == remote {
                return Value::String(local.clone());
            }
            if let Some(sha) = local.strip_prefix("$r_") {
                if let Ok(Some(resolved)) = resources.sha_for(client, remote)
                    && resolved == sha
                {
                    return Value::String(local.clone());
                }
            }
            Value::String(remote.clone())
        }
        _ => {
            if local == remote {
                local.clone()
            } else {
                remote.clone()
            }
        }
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
            Fetched::Missing | Fetched::Denied(_) => None,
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

/// One proposal-to-be.
#[derive(Debug)]
struct Batch {
    operations: Vec<BatchOperation>,
    entities: Vec<String>,
    keys: Vec<String>,
    bytes: usize,
}

fn build_batches(
    server: &ServerState,
    plan: &Plan,
    limit: usize,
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
    // request or against published rows, so a group that references itself must
    // travel together.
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
    // still pending, or one that was rejected and has not been edited since.
    let mut blockers: BTreeMap<String, Blocker> = BTreeMap::new();
    for (name, state) in &server.entities {
        if state.pending.is_empty() && state.last_rejected.is_none() {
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
        } else {
            Blocker {
                name: name.clone(),
                kind: "rejected",
                proposals: state
                    .last_rejected
                    .iter()
                    .map(|rejected| rejected.proposal.clone())
                    .collect(),
            }
        };
        if nodes.contains_key(&state.id) {
            // The target is being sent in this run, so it shares a component
            // with every dependent and needs no blocking.
            continue;
        }
        blockers.insert(state.id.clone(), blocker.clone());
        if let Some(resource) = server.resources.get(name)
            && !nodes.contains_key(&format!("$r_{}", resource.sha256))
        {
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

    let mut batches: Vec<Batch> = Vec::new();
    for component in components {
        let mut blocked = BTreeSet::new();
        for index in &component {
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
        // A resource published in this same batch keeps its alias; the server
        // resolves it against the operation in the same request.
        let in_batch: BTreeSet<String> = component
            .iter()
            .filter_map(|index| send[*index].local.resource.as_ref())
            .map(|resource| resource.sha256.as_str().to_owned())
            .collect();
        let mut operations = Vec::new();
        let mut entities = Vec::new();
        let mut keys = Vec::new();
        for index in component {
            let item = send[index];
            let temp_ref = item
                .local
                .resource
                .as_ref()
                .map(|resource| format!("$r_{}", resource.sha256.as_str()));
            let data = rewrite_aliases(&item.local.data, &published, &in_batch);
            operations.push(BatchOperation::new(
                item.local.kind.operation(),
                temp_ref,
                data,
            ));
            entities.push(item.local.name.clone());
            keys.push(item.local.key.clone());
        }
        let bytes = encoded_len(&operations);
        if bytes > limit {
            if operations.len() == 1 {
                return Err(Error::Environment(format!(
                    "{} encodes to {bytes} bytes, above the {limit}-byte proposal limit; shorten the entity before pushing",
                    entities.join(", ")
                )));
            }
            return Err(Error::Environment(format!(
                "{} need {bytes} bytes in one proposal but the limit is {limit}; these entities reference each other, so they cannot be split across proposals",
                entities.join(", ")
            )));
        }
        batches.push(Batch {
            operations,
            entities,
            keys,
            bytes,
        });
    }

    // Every proposal must carry a subject: a batch with only resources or edges
    // is rejected by the server.
    let mut index = 0;
    while index < batches.len() {
        if batches[index].operations.iter().any(operation_has_subject) {
            index += 1;
            continue;
        }
        if batches.len() == 1 {
            let skipped: Vec<String> = batches.remove(index).entities;
            report.notes.push(format!(
                "{} was not sent: a proposal must carry a subject, so these changes will travel with the next subject-bearing change",
                skipped.join(", ")
            ));
            break;
        }
        let target = if index > 0 { index - 1 } else { 1 };
        let moved = batches.remove(index);
        let target_index = if target > index { target - 1 } else { target };
        let merged_operations: Vec<BatchOperation> = batches[target_index]
            .operations
            .iter()
            .chain(moved.operations.iter())
            .cloned()
            .collect();
        let bytes = encoded_len(&merged_operations);
        if bytes > limit {
            return Err(Error::Environment(format!(
                "{} has no subject, so it must travel with another change, but merging would exceed the {limit}-byte limit",
                moved.entities.join(", ")
            )));
        }
        let target_batch = &mut batches[target_index];
        target_batch.operations = merged_operations;
        target_batch.entities.extend(moved.entities);
        target_batch.keys.extend(moved.keys);
        target_batch.bytes = bytes;
        index = 0;
    }
    Ok(batches)
}

fn operation_has_subject(operation: &BatchOperation) -> bool {
    operation
        .data()
        .get("subject")
        .and_then(Value::as_str)
        .is_some_and(|subject| !subject.is_empty())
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
    let hashes: Vec<(String, String)> = batch
        .entities
        .iter()
        .map(|name| {
            let local = plan
                .items
                .iter()
                .find(|item| &item.local.name == name)
                .expect("a batch entity comes from the plan");
            (name.clone(), local.local.hash())
        })
        .collect();

    if let Some(recorded) = server.intents.get(&hash).cloned() {
        match find_submitted(client, server, &recorded)? {
            Some(proposal) => {
                let id = proposal.id.as_str().to_owned();
                let status = proposal.status.as_str().to_owned();
                if let Some(token_id) = proposal.submitted_by_token_id.clone() {
                    server.token_id = Some(token_id);
                }
                record_resource_ids(server, &proposal, &batch.entities);
                record_proposal(server, &id, &status, &hash, &hashes, batch);
                server.intents.remove(&hash);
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
            None => {
                server.intents.remove(&hash);
            }
        }
    }

    server.intents.insert(
        hash.clone(),
        Intent {
            hash: hash.clone(),
            operations: serde_json::to_value(&batch.operations)
                .map_err(|error| Error::Environment(format!("cannot encode an intent: {error}")))?,
            created_at: Timestamp::now().to_string(),
        },
    );
    state.put_server(origin, server.clone());
    state.save()?;

    let proposal: Proposal = client.post_json("/api/proposals", &body)?;
    let id = proposal.id.as_str().to_owned();
    let status = proposal.status.as_str().to_owned();
    if let Some(token_id) = proposal.submitted_by_token_id.clone() {
        server.token_id = Some(token_id);
    }
    record_resource_ids(server, &proposal, &batch.entities);
    record_proposal(server, &id, &status, &hash, &hashes, batch);
    server.intents.remove(&hash);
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

fn record_proposal(
    server: &mut ServerState,
    id: &str,
    status: &str,
    hash: &str,
    hashes: &[(String, String)],
    batch: &Batch,
) {
    for (name, entity_hash) in hashes {
        let entry = server
            .entities
            .entry(name.clone())
            .or_insert_with(|| EntityState {
                id: String::new(),
                ..EntityState::default()
            });
        if !entry.pending.iter().any(|pending| pending.proposal == id) {
            entry.pending.push(PendingRef {
                proposal: id.to_owned(),
                hash: entity_hash.clone(),
            });
        }
    }
    server.proposals.insert(
        id.to_owned(),
        ProposalRecord {
            status: status.to_owned(),
            note: None,
            hash: hash.to_owned(),
            entities: batch.entities.clone(),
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
        let proposals: Vec<Proposal> =
            client.get_list(&format!("/api/proposals?status={status}"))?;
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

/// Compares the server's prepared payload with the intended batch: an id the
/// server resolved is accepted where the intent holds a `$r_<sha>` alias, and
/// volatile fields are ignored.
fn payload_matches(payload: &BatchPayload, intended: &[BatchOperation]) -> bool {
    if payload.operations.len() != intended.len() {
        return false;
    }
    payload
        .operations
        .iter()
        .zip(intended)
        .all(|(stored, intended)| {
            stored.op == intended.kind()
                && match (
                    canonical_local(kind_of(stored.op), &stored.data),
                    canonical_local(kind_of(intended.kind()), intended.data()),
                ) {
                    (Ok(stored), Ok(intended)) => values_align(&intended, &stored),
                    _ => false,
                }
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
    fn alignment_maps_resource_ids_back_to_hash_aliases() {
        let local = json!({"type": "image", "resource_id": "$r_abc", "alt": null});
        let remote = json!({"type": "image", "resource_id": "00000000-0000-7000-8000-000000000001", "alt": null});
        let mut index = ResourceIndex {
            by_sha: BTreeMap::new(),
            by_id: BTreeMap::from([(
                "00000000-0000-7000-8000-000000000001".to_owned(),
                "abc".to_owned(),
            )]),
            cache: BTreeMap::new(),
        };
        assert_eq!(
            align(&local, &remote, &mut index, &test_client()),
            local.clone()
        );
        let other = json!({"type": "image", "resource_id": "00000000-0000-7000-8000-000000000002", "alt": null});
        assert_ne!(align(&local, &other, &mut index, &test_client()), local);
    }

    #[test]
    fn url_encoding_never_emits_a_reserved_character() {
        assert_eq!(url_encode("anatomy"), "anatomy");
        assert_eq!(url_encode("醫 學"), "%E9%86%AB%20%E5%AD%B8");
        assert_eq!(url_encode("a+b&c"), "a%2Bb%26c");
    }
}
