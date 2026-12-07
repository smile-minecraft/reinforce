//! The one content-write flow behind HTTP and MCP.
//!
//! Every create, update, publish, review, rewind and comment goes through the
//! core write engine (or the comment store). Callers never grow a second path.

use std::path::Path;

use reinforce_core::access::{AccessPolicy, Capability};
use reinforce_core::auth::Role;
use reinforce_core::catalog_store;
use reinforce_core::comments_store;
use reinforce_core::content_store;
use reinforce_core::primitives::{ProposalKind, ProposalStatus, Visibility};
use reinforce_core::proposal::{
    BatchOperation, BatchPayload, DeleteOutcome, EditOptions, OperationKind, RestoreOutcome,
    ReviewOptions, ReviewOutcome, WithdrawOutcome, WriteOptions, WriteOutcome, approve_request,
    delete_entity, list_versions, outdated_targets, reject_request, restore_version, submit_write,
    withdraw_pending_proposal,
};
use reinforce_core::validation::Actor;
use reinforce_core::{
    AgentTokenIdentity, Comment, CommentId, ExamSetId, KnowledgeCardId, NoteId, Proposal,
    ProposalId, ProposalTarget, QuestionCardId, QuestionGroupId, Timestamp, UserId,
};
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};

const KINDS: &[&str] = &[
    "knowledge_card",
    "note",
    "exam_set",
    "question_group",
    "question_card",
];

const LOCKED_FIELDS: &[&str] = &[
    "id",
    "owner_user_id",
    "visibility",
    "created_at",
    "owner",
    "can",
];

/// Who is calling, already resolved to an account and a policy.
pub struct Caller {
    pub actor: Actor,
    pub user_id: UserId,
    pub policy: AccessPolicy,
    pub token: Option<AgentTokenIdentity>,
    /// Single-user mode has no account to record, matching the local owner.
    pub record_account: bool,
}

impl Caller {
    fn recorded(&self) -> Option<&UserId> {
        self.record_account.then_some(&self.user_id)
    }

    fn options<'a>(&'a self, blobs: Option<&'a Path>) -> WriteOptions<'a> {
        WriteOptions {
            actor: &self.actor,
            user_id: self.recorded(),
            policy: Some(&self.policy),
            token: self.token.as_ref(),
            blobs_root: blobs,
        }
    }
}

struct Loaded {
    op: OperationKind,
    value: Value,
    owner: UserId,
    visibility: Visibility,
    updated_at: Option<Timestamp>,
}

fn bad_kind(kind: &str) -> ApiError {
    ApiError::bad_request(
        "kind",
        format!("unknown entity kind {kind}; use {}", KINDS.join(", ")),
    )
}

/// A read-only token, or any caller without a write capability, cannot start
/// a write. The engine still decides whether this particular batch is allowed.
pub fn can_attempt_write(policy: &AccessPolicy) -> bool {
    policy.has(Capability::WriteOwn)
        || policy.has(Capability::EditPublicAny)
        || policy.has(Capability::EditPublicOwn)
        || policy.has(Capability::Publish)
}

fn readable(policy: &AccessPolicy, loaded: &Loaded) -> bool {
    if !policy.can_read(&loaded.owner, loaded.visibility) {
        return false;
    }
    let Some(status) = loaded.value.get("status").and_then(Value::as_str) else {
        return true;
    };
    status == "published" || loaded.owner == policy.user_id || policy.base_role >= Role::Contributor
}

fn load(connection: &Connection, kind: &str, id: &str) -> ApiResult<Option<Loaded>> {
    let loaded = match kind {
        "knowledge_card" => {
            let id: KnowledgeCardId = id
                .parse()
                .map_err(|_| ApiError::bad_request("id", "invalid knowledge card id"))?;
            let Some(card) = content_store::get_knowledge_card(connection, &id)? else {
                return Ok(None);
            };
            Loaded {
                op: OperationKind::KnowledgeCard,
                updated_at: Some(card.updated_at),
                owner: card.owner_user_id.clone(),
                visibility: card.visibility,
                value: serde_json::to_value(card)?,
            }
        }
        "note" => {
            let id: NoteId = id
                .parse()
                .map_err(|_| ApiError::bad_request("id", "invalid note id"))?;
            let Some(note) = content_store::get_note(connection, &id)? else {
                return Ok(None);
            };
            Loaded {
                op: OperationKind::Note,
                updated_at: Some(note.updated_at),
                owner: note.owner_user_id.clone(),
                visibility: note.visibility,
                value: serde_json::to_value(note)?,
            }
        }
        "exam_set" => {
            let id: ExamSetId = id
                .parse()
                .map_err(|_| ApiError::bad_request("id", "invalid exam set id"))?;
            let Some(set) = content_store::get_exam_set(connection, &id)? else {
                return Ok(None);
            };
            Loaded {
                op: OperationKind::ExamSet,
                updated_at: None,
                owner: set.owner_user_id.clone(),
                visibility: set.visibility,
                value: serde_json::to_value(set)?,
            }
        }
        "question_group" => {
            let id: QuestionGroupId = id
                .parse()
                .map_err(|_| ApiError::bad_request("id", "invalid question group id"))?;
            let Some(group) = content_store::get_question_group(connection, &id)? else {
                return Ok(None);
            };
            Loaded {
                op: OperationKind::QuestionGroup,
                updated_at: None,
                owner: group.owner_user_id.clone(),
                visibility: group.visibility,
                value: serde_json::to_value(group)?,
            }
        }
        "question_card" => {
            let id: QuestionCardId = id
                .parse()
                .map_err(|_| ApiError::bad_request("id", "invalid question card id"))?;
            let Some(card) = content_store::get_question_card(connection, &id)? else {
                return Ok(None);
            };
            Loaded {
                op: OperationKind::QuestionCard,
                updated_at: Some(card.updated_at),
                owner: card.owner_user_id.clone(),
                visibility: card.visibility,
                value: serde_json::to_value(card)?,
            }
        }
        other => return Err(bad_kind(other)),
    };
    Ok(Some(loaded))
}

fn require_loaded(
    connection: &Connection,
    policy: &AccessPolicy,
    kind: &str,
    id: &str,
) -> ApiResult<Loaded> {
    match load(connection, kind, id)? {
        Some(loaded) if readable(policy, &loaded) => Ok(loaded),
        _ => Err(ApiError::not_found(kind)),
    }
}

fn target_of(kind: &str, id: &str) -> ApiResult<ProposalTarget> {
    match kind {
        "knowledge_card" => {
            Ok(ProposalTarget::KnowledgeCard(id.parse().map_err(|_| {
                ApiError::bad_request("id", "invalid knowledge card id")
            })?))
        }
        "note" => {
            Ok(ProposalTarget::Note(id.parse().map_err(|_| {
                ApiError::bad_request("id", "invalid note id")
            })?))
        }
        "exam_set" => {
            Ok(ProposalTarget::ExamSet(id.parse().map_err(|_| {
                ApiError::bad_request("id", "invalid exam set id")
            })?))
        }
        "question_group" => {
            Ok(ProposalTarget::QuestionGroup(id.parse().map_err(|_| {
                ApiError::bad_request("id", "invalid question group id")
            })?))
        }
        "question_card" => {
            Ok(ProposalTarget::QuestionCard(id.parse().map_err(|_| {
                ApiError::bad_request("id", "invalid question card id")
            })?))
        }
        other => Err(bad_kind(other)),
    }
}

fn overlay(base: &mut Value, data: &Value) -> ApiResult<()> {
    let Some(incoming) = data.as_object() else {
        return Err(ApiError::bad_request("data", "must be an object"));
    };
    if incoming.contains_key("id") || incoming.contains_key("verification") {
        let field = if incoming.contains_key("id") {
            "id"
        } else {
            "verification"
        };
        return Err(ApiError::bad_request(
            field,
            "cannot be changed through a patch",
        ));
    }
    let Some(fields) = base.as_object_mut() else {
        return Err(ApiError::internal("entity skeleton is not an object"));
    };
    for (key, value) in incoming {
        if LOCKED_FIELDS.contains(&key.as_str()) || key == "updated_at" {
            continue;
        }
        if !fields.contains_key(key) {
            return Err(ApiError::bad_request(
                key.clone(),
                "is not a field of this entity",
            ));
        }
        fields.insert(key.clone(), value.clone());
    }
    Ok(())
}

fn stamp_identity(
    value: &mut Value,
    id: &str,
    owner: &UserId,
    visibility: Visibility,
    now: Timestamp,
) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    fields.insert("id".to_owned(), json!(id));
    fields.insert("owner_user_id".to_owned(), json!(owner));
    fields.insert("visibility".to_owned(), json!(visibility));
    if fields.contains_key("created_at") && fields.get("created_at").is_none_or(Value::is_null) {
        fields.insert("created_at".to_owned(), json!(now));
    }
    if fields.contains_key("updated_at") {
        fields.insert("updated_at".to_owned(), json!(now));
    }
}

fn skeleton(kind: &str, id: &str, owner: &UserId, now: Timestamp) -> ApiResult<Value> {
    let mut value = match kind {
        "note" => json!({
            "id": id,
            "subject": "",
            "title": "",
            "outline": [],
            "view_settings": {},
            "status": "draft",
            "created_at": now,
            "updated_at": now,
            "owner_user_id": owner,
            "visibility": "private"
        }),
        "knowledge_card" => json!({
            "id": id,
            "subject": "",
            "topics": [],
            "title": "",
            "blocks": [],
            "anchor_ids": [],
            "status": "draft",
            "verification": "unchecked",
            "unsure_count": 0,
            "metadata": {},
            "created_at": now,
            "updated_at": now,
            "owner_user_id": owner,
            "visibility": "private"
        }),
        "exam_set" => json!({
            "id": id,
            "subject": "",
            "title": "",
            "source_kind": "custom",
            "exam_year": null,
            "source_resource_id": null,
            "expected_questions": null,
            "metadata": {},
            "is_complete": false,
            "owner_user_id": owner,
            "visibility": "private"
        }),
        "question_group" => json!({
            "id": id,
            "exam_set_id": null,
            "title": null,
            "shared_stem_blocks": [],
            "owner_user_id": owner,
            "visibility": "private"
        }),
        "question_card" => json!({
            "id": id,
            "exam_set_id": null,
            "question_group_id": null,
            "question_no": null,
            "subject": "",
            "topics": [],
            "stem_blocks": [],
            "explanation_blocks": [],
            "anchor_ids": [],
            "question_type": "single_choice",
            "grading_mode": "exact",
            "options": [],
            "answer": [],
            "accepted_answers": [],
            "answer_source_kind": "original_authored",
            "answer_basis": null,
            "duplicate_question_id": null,
            "status": "draft",
            "verification": "unchecked",
            "unsure_count": 0,
            "metadata": {},
            "created_at": now,
            "updated_at": now,
            "owner_user_id": owner,
            "visibility": "private"
        }),
        other => return Err(bad_kind(other)),
    };
    // Touch owner so a fresh id is the only identity; the stamp below is authoritative.
    let _ = owner;
    stamp_identity(&mut value, id, owner, Visibility::Private, now);
    Ok(value)
}

fn fresh_id(kind: &str) -> ApiResult<String> {
    Ok(match kind {
        "note" => NoteId::generate().to_string(),
        "knowledge_card" => KnowledgeCardId::generate().to_string(),
        "exam_set" => ExamSetId::generate().to_string(),
        "question_group" => QuestionGroupId::generate().to_string(),
        "question_card" => QuestionCardId::generate().to_string(),
        other => return Err(bad_kind(other)),
    })
}

fn operation(kind: OperationKind, value: Value) -> BatchOperation {
    BatchOperation::new(kind, None, value)
}

fn stamp_owner_defaults(caller: &Caller, operations: &mut [BatchOperation]) -> ApiResult<()> {
    for operation in operations.iter_mut() {
        if !matches!(
            operation.kind(),
            OperationKind::Resource
                | OperationKind::KnowledgeCard
                | OperationKind::Note
                | OperationKind::ExamSet
                | OperationKind::QuestionGroup
                | OperationKind::QuestionCard
        ) {
            continue;
        }
        let mut data = operation.data().clone();
        let Some(fields) = data.as_object_mut() else {
            continue;
        };
        let mut changed = false;
        if !fields.get("owner_user_id").is_some_and(Value::is_string) {
            fields.insert("owner_user_id".to_owned(), json!(caller.user_id));
            changed = true;
        }
        if !fields.contains_key("visibility") {
            let value = if caller.policy.has(Capability::Publish) {
                Visibility::Public
            } else {
                Visibility::Private
            };
            fields.insert("visibility".to_owned(), json!(value));
            changed = true;
        }
        if changed {
            *operation = BatchOperation::new(
                operation.kind(),
                operation.temp_ref().map(str::to_owned),
                data,
            );
        }
    }
    Ok(())
}

fn submit(
    connection: &mut Connection,
    caller: &Caller,
    blobs: Option<&Path>,
    mut operations: Vec<BatchOperation>,
) -> ApiResult<WriteOutcome> {
    stamp_owner_defaults(caller, &mut operations)?;
    Ok(submit_write(connection, caller.options(blobs), operations)?)
}

fn outcome_proposal(outcome: &WriteOutcome) -> ApiResult<Proposal> {
    match outcome {
        WriteOutcome::Applied { proposal, .. } | WriteOutcome::Staged { proposal } => {
            Ok((**proposal).clone())
        }
        WriteOutcome::NotEligible => Err(ApiError::forbidden("you cannot change these records")),
        WriteOutcome::Rejected { errors } => Err(ApiError::validation(errors.clone())),
    }
}

fn decorate(connection: &Connection, policy: &AccessPolicy, loaded: &Loaded) -> ApiResult<Value> {
    Ok(catalog_store::view_value(
        connection,
        policy,
        &loaded.value,
        &loaded.owner,
        loaded.visibility,
    )?)
}

fn check_expected(loaded: &Loaded, expected: Option<Timestamp>) -> ApiResult<()> {
    match (loaded.updated_at, expected) {
        (Some(current), Some(expected)) if current == expected => Ok(()),
        (Some(current), Some(_)) => Err(ApiError {
            details: Some(json!({ "current_updated_at": current })),
            ..ApiError::conflict("the entity changed since expected_updated_at; read it again")
        }),
        (Some(_), None) => Err(ApiError::bad_request(
            "expected_updated_at",
            "is required for this entity",
        )),
        (None, Some(_)) => Err(ApiError::bad_request(
            "expected_updated_at",
            "is not supported for this entity kind",
        )),
        (None, None) => Ok(()),
    }
}

/// `POST /entities`: a new record is always private and owned by the caller.
pub fn create_entity(
    connection: &mut Connection,
    caller: &Caller,
    blobs: Option<&Path>,
    kind: &str,
    data: &Value,
) -> ApiResult<Value> {
    if !can_attempt_write(&caller.policy) {
        return Err(ApiError::forbidden("you cannot create content"));
    }
    let id = fresh_id(kind)?;
    let now = Timestamp::now();
    let mut value = skeleton(kind, &id, &caller.user_id, now)?;
    overlay(&mut value, data)?;
    stamp_identity(&mut value, &id, &caller.user_id, Visibility::Private, now);
    let op = match kind {
        "note" => OperationKind::Note,
        "knowledge_card" => OperationKind::KnowledgeCard,
        "exam_set" => OperationKind::ExamSet,
        "question_group" => OperationKind::QuestionGroup,
        "question_card" => OperationKind::QuestionCard,
        other => return Err(bad_kind(other)),
    };
    let outcome = submit(connection, caller, blobs, vec![operation(op, value)])?;
    let proposal = outcome_proposal(&outcome)?;
    if proposal.status != ProposalStatus::Approved {
        return Err(ApiError::internal(
            "creating a private record did not apply immediately",
        ));
    }
    let loaded = require_loaded(connection, &caller.policy, kind, &id)?;
    decorate(connection, &caller.policy, &loaded)
}

/// `PUT /entities/{kind}/{id}`: merge fields and apply at once.
pub fn update_entity(
    connection: &mut Connection,
    caller: &Caller,
    blobs: Option<&Path>,
    kind: &str,
    id: &str,
    expected_updated_at: Option<Timestamp>,
    data: &Value,
) -> ApiResult<Value> {
    if !can_attempt_write(&caller.policy) {
        return Err(ApiError::forbidden("you cannot edit content"));
    }
    let loaded = require_loaded(connection, &caller.policy, kind, id)?;
    if !caller.policy.can_edit(&loaded.owner, loaded.visibility) {
        return Err(ApiError::forbidden("you cannot edit this record"));
    }
    check_expected(&loaded, expected_updated_at)?;
    let mut value = loaded.value.clone();
    overlay(&mut value, data)?;
    let now = Timestamp::now();
    stamp_identity(&mut value, id, &loaded.owner, loaded.visibility, now);
    if let Some(fields) = value.as_object_mut()
        && loaded.value.get("created_at").is_some()
    {
        if let Some(created) = loaded.value.get("created_at") {
            fields.insert("created_at".to_owned(), created.clone());
        }
    }
    let outcome = submit(connection, caller, blobs, vec![operation(loaded.op, value)])?;
    let proposal = outcome_proposal(&outcome)?;
    if proposal.status != ProposalStatus::Approved {
        return Err(ApiError::internal(
            "a direct edit did not apply immediately",
        ));
    }
    let stored = require_loaded(connection, &caller.policy, kind, id)?;
    decorate(connection, &caller.policy, &stored)
}

/// `DELETE /entities/{kind}/{id}`.
pub fn remove_entity(
    connection: &mut Connection,
    caller: &Caller,
    kind: &str,
    id: &str,
) -> ApiResult<Value> {
    let loaded = require_loaded(connection, &caller.policy, kind, id)?;
    if !caller.policy.can_delete(&loaded.owner, loaded.visibility) {
        return Err(ApiError::forbidden("you cannot delete this record"));
    }
    let target = target_of(kind, id)?;
    match delete_entity(connection, &caller.policy, &target)? {
        DeleteOutcome::Deleted => Ok(json!({ "ok": true })),
        DeleteOutcome::NotFound => Err(ApiError::not_found(kind)),
        DeleteOutcome::Forbidden => Err(ApiError::forbidden("you cannot delete this record")),
    }
}

/// `POST /entities/{kind}/{id}/publish`.
pub fn publish_entity(
    connection: &mut Connection,
    caller: &Caller,
    blobs: Option<&Path>,
    kind: &str,
    id: &str,
) -> ApiResult<Value> {
    if !caller.policy.has(Capability::Publish) {
        return Err(ApiError::forbidden("you cannot publish content"));
    }
    let loaded = require_loaded(connection, &caller.policy, kind, id)?;
    if !caller.policy.can_publish(&loaded.owner, loaded.visibility) {
        return Err(ApiError::forbidden(
            "only the owner can publish a private record",
        ));
    }
    let mut value = loaded.value.clone();
    let now = Timestamp::now();
    if let Some(fields) = value.as_object_mut() {
        fields.insert("visibility".to_owned(), json!(Visibility::Public));
        if fields.contains_key("status") {
            fields.insert("status".to_owned(), json!("published"));
        }
        if fields.contains_key("updated_at") {
            fields.insert("updated_at".to_owned(), json!(now));
        }
    }
    let outcome = submit(connection, caller, blobs, vec![operation(loaded.op, value)])?;
    let proposal = outcome_proposal(&outcome)?;
    proposal_view(connection, &proposal)
}

pub fn submit_batch(
    connection: &mut Connection,
    caller: &Caller,
    blobs: Option<&Path>,
    operations: Vec<BatchOperation>,
) -> ApiResult<Value> {
    if !can_attempt_write(&caller.policy) {
        return Err(ApiError::forbidden("you cannot change these records"));
    }
    let outcome = submit(connection, caller, blobs, operations)?;
    let (proposal, applied, published) = match outcome {
        WriteOutcome::Applied { proposal, applied } => {
            let published = proposal.kind == ProposalKind::PublishRequest;
            (*proposal, applied, published)
        }
        WriteOutcome::Staged { proposal } => (*proposal, 0, false),
        WriteOutcome::NotEligible => {
            return Err(ApiError::forbidden("you cannot change these records"));
        }
        WriteOutcome::Rejected { errors } => return Err(ApiError::validation(errors)),
    };
    Ok(json!({
        "proposal": proposal_view(connection, &proposal)?,
        "applied": applied,
        "published": published,
    }))
}

/// List or fetch proposals with the contract's submitter and outdated fields.
pub fn proposal_view(connection: &Connection, proposal: &Proposal) -> ApiResult<Value> {
    let mut value = serde_json::to_value(proposal)?;
    let (id, display_name) = match &proposal.submitted_by_user_id {
        Some(user_id) => {
            let display_name = match reinforce_core::auth::user_by_id(connection, user_id)? {
                Some(user) => user.display_name,
                None => user_id.as_str().to_owned(),
            };
            (user_id.as_str().to_owned(), display_name)
        }
        None => (proposal.submitted_by.clone(), proposal.submitted_by.clone()),
    };
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "submitted_by".to_owned(),
            json!({
                "id": id,
                "display_name": display_name,
                "via_token": proposal.submitted_by_token_id.is_some(),
            }),
        );
        object.insert(
            "outdated".to_owned(),
            json!(is_outdated(connection, proposal)?),
        );
    }
    Ok(value)
}

fn is_outdated(connection: &Connection, proposal: &Proposal) -> ApiResult<bool> {
    if proposal.kind != ProposalKind::PublishRequest || proposal.status != ProposalStatus::Pending {
        return Ok(false);
    }
    let Some(raw) = &proposal.base_payload else {
        return Ok(false);
    };
    let base: BatchPayload = serde_json::from_value(raw.clone())?;
    Ok(!outdated_targets(connection, &base)?.is_empty())
}

pub fn list_proposals(
    connection: &Connection,
    caller: &Caller,
    status: ProposalStatus,
    mine: Option<bool>,
) -> ApiResult<Vec<Value>> {
    if mine == Some(false) && !caller.policy.has(Capability::Review) {
        return Err(ApiError::forbidden(
            "review access is required to list the review queue",
        ));
    }
    let all = content_store::list_proposals(connection, status)?;
    let mut visible = Vec::new();
    for proposal in all {
        let own = proposal.submitted_by_user_id.as_ref() == Some(&caller.user_id);
        let include = match mine {
            Some(true) => own,
            Some(false) => {
                !own && caller
                    .policy
                    .can_view_proposal_with_db(connection, &proposal)?
            }
            None => caller
                .policy
                .can_view_proposal_with_db(connection, &proposal)?,
        };
        if include {
            visible.push(proposal_view(connection, &proposal)?);
        }
    }
    Ok(visible)
}

pub fn get_proposal(connection: &Connection, caller: &Caller, id: &ProposalId) -> ApiResult<Value> {
    let Some(proposal) = content_store::get_proposal(connection, id)? else {
        return Err(ApiError::not_found("proposal"));
    };
    if !caller
        .policy
        .can_view_proposal_with_db(connection, &proposal)?
    {
        return Err(ApiError::not_found("proposal"));
    }
    proposal_view(connection, &proposal)
}

pub fn withdraw_proposal(
    connection: &mut Connection,
    caller: &Caller,
    id: &ProposalId,
    expected_updated_at: Option<Timestamp>,
) -> ApiResult<Value> {
    if !caller.policy.has(Capability::Withdraw) {
        return Err(ApiError::forbidden("you cannot withdraw requests"));
    }
    let Some(existing) = content_store::get_proposal(connection, id)? else {
        return Err(ApiError::not_found("proposal"));
    };
    if !caller.policy.can_withdraw_proposal(&existing) {
        return Err(ApiError::not_found("proposal"));
    }
    let expected = expected_updated_at.unwrap_or(existing.updated_at);
    let actor_name = match &caller.actor {
        Actor::Agent { name } => format!("agent:{name}"),
        Actor::Member { user_id } => format!("member:{user_id}"),
        Actor::Owner => "owner".to_owned(),
    };
    let outcome = withdraw_pending_proposal(
        connection,
        id,
        expected,
        EditOptions {
            user_id: &caller.user_id,
            policy: &caller.policy,
            token: caller.token.as_ref(),
            actor_name: &actor_name,
        },
    )?;
    match outcome {
        WithdrawOutcome::Withdrawn { proposal } => proposal_view(connection, &proposal),
        WithdrawOutcome::NotFound | WithdrawOutcome::NotOwned => {
            Err(ApiError::not_found("proposal"))
        }
        WithdrawOutcome::NotPending => Err(ApiError::conflict(
            "only a pending request can be withdrawn",
        )),
        WithdrawOutcome::Conflict { .. } => Err(ApiError::conflict(
            "the proposal changed since expected_updated_at; read it again",
        )),
    }
}

pub fn approve_proposal(
    connection: &mut Connection,
    caller: &Caller,
    id: &ProposalId,
    expected_updated_at: Timestamp,
    verify: bool,
) -> ApiResult<Value> {
    if !caller.policy.has(Capability::Review) {
        // Owning the request is still a self-review refusal, not a missing row.
        if content_store::get_proposal(connection, id)?
            .is_some_and(|proposal| proposal.submitted_by_user_id.as_ref() == Some(&caller.user_id))
        {
            return Err(ApiError::forbidden("you cannot review your own request"));
        }
    }
    let outcome = approve_request(
        connection,
        id,
        ReviewOptions {
            reviewer: &caller.actor,
            reviewer_user_id: caller.recorded(),
            policy: Some(&caller.policy),
            expected_updated_at: Some(expected_updated_at),
            promote_verified: verify,
        },
    )?;
    review_to_view(connection, outcome, true)
}

pub fn reject_proposal(
    connection: &mut Connection,
    caller: &Caller,
    id: &ProposalId,
    expected_updated_at: Option<Timestamp>,
    review_note: &str,
) -> ApiResult<Value> {
    if review_note.trim().is_empty() {
        return Err(ApiError::bad_request("review_note", "cannot be empty"));
    }
    let Some(existing) = content_store::get_proposal(connection, id)? else {
        return Err(ApiError::not_found("proposal"));
    };
    if !caller.policy.can_review(&existing) {
        let own = existing.submitted_by_user_id.as_ref() == Some(&caller.user_id);
        return Err(if own {
            ApiError::forbidden("you cannot review your own request")
        } else {
            ApiError::forbidden("you cannot review this request")
        });
    }
    if let Some(expected) = expected_updated_at
        && expected != existing.updated_at
    {
        return Err(ApiError::conflict(
            "the proposal changed since expected_updated_at; read it again",
        ));
    }
    let outcome = reject_request(connection, id, review_note)?;
    review_to_view(connection, outcome, false)
}

fn review_to_view(
    connection: &Connection,
    outcome: ReviewOutcome,
    approving: bool,
) -> ApiResult<Value> {
    match outcome {
        ReviewOutcome::Applied { proposal, .. } => proposal_view(connection, &proposal),
        ReviewOutcome::Rejected { errors, .. } => Err(ApiError::validation(errors)),
        ReviewOutcome::NotFound => Err(ApiError::not_found("proposal")),
        ReviewOutcome::NotPending { .. } => Err(ApiError::conflict(if approving {
            "only a pending publish request can be approved"
        } else {
            "only a pending request can be rejected"
        })),
        ReviewOutcome::Conflict { .. } => Err(ApiError::conflict(
            "the proposal changed since expected_updated_at; read it again",
        )),
        ReviewOutcome::Outdated { .. } => Err(ApiError::conflict(
            "the original changed after this request was submitted",
        )),
        ReviewOutcome::SelfReview { .. } => {
            Err(ApiError::forbidden("you cannot review your own request"))
        }
        ReviewOutcome::Forbidden { .. } => {
            Err(ApiError::forbidden("you cannot review this request"))
        }
    }
}

fn can_restore(policy: &AccessPolicy, proposal: &Proposal) -> bool {
    policy.has(Capability::RevertRevision)
        && proposal.kind == ProposalKind::Direct
        && proposal.status == ProposalStatus::Approved
        && proposal.base_payload.is_some()
}

fn revision_summary(
    connection: &Connection,
    policy: &AccessPolicy,
    proposal: &Proposal,
) -> ApiResult<Value> {
    let mut value = proposal_view(connection, proposal)?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "can".to_owned(),
            json!({ "restore": can_restore(policy, proposal) }),
        );
    }
    Ok(value)
}

/// `GET /entities/{kind}/{id}/revisions`.
pub fn list_revisions(
    connection: &Connection,
    caller: &Caller,
    kind: &str,
    id: &str,
) -> ApiResult<Vec<Value>> {
    let _loaded = require_loaded(connection, &caller.policy, kind, id)?;
    let target = target_of(kind, id)?;
    let versions = list_versions(connection, &target)?;
    versions
        .iter()
        .map(|proposal| revision_summary(connection, &caller.policy, proposal))
        .collect()
}

/// `GET /revisions/{id}` includes `base` and `after` for a diff.
pub fn get_revision(connection: &Connection, caller: &Caller, id: &ProposalId) -> ApiResult<Value> {
    let Some(proposal) = content_store::get_proposal(connection, id)? else {
        return Err(ApiError::not_found("revision"));
    };
    let kind = target_kind(&proposal.target);
    let entity_id = proposal.target.id();
    let _loaded = require_loaded(connection, &caller.policy, kind, &entity_id)?;
    let mut value = revision_summary(connection, &caller.policy, &proposal)?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "base".to_owned(),
            proposal.base_payload.clone().unwrap_or(Value::Null),
        );
        object.insert("after".to_owned(), proposal.payload.clone());
    }
    Ok(value)
}

fn target_kind(target: &ProposalTarget) -> &'static str {
    match target {
        ProposalTarget::Resource(_) => "resource",
        ProposalTarget::KnowledgeCard(_) => "knowledge_card",
        ProposalTarget::Note(_) => "note",
        ProposalTarget::ExamSet(_) => "exam_set",
        ProposalTarget::QuestionGroup(_) => "question_group",
        ProposalTarget::QuestionCard(_) => "question_card",
        ProposalTarget::Edge(_) => "edge",
    }
}

/// `POST /revisions/{id}/revert` (administrator).
pub fn revert_revision(
    connection: &mut Connection,
    caller: &Caller,
    id: &ProposalId,
) -> ApiResult<Value> {
    if !caller.policy.has(Capability::RevertRevision) {
        return Err(ApiError::forbidden(
            "only an administrator can restore a revision",
        ));
    }
    let existing = content_store::get_proposal(connection, id)?;
    let Some(existing) = existing else {
        return Err(ApiError::not_found("revision"));
    };
    let kind = target_kind(&existing.target);
    let entity_id = existing.target.id();
    let _loaded = require_loaded(connection, &caller.policy, kind, &entity_id)?;
    match restore_version(connection, &caller.policy, id)? {
        RestoreOutcome::Restored { proposal, .. } => {
            let entity = require_loaded(connection, &caller.policy, kind, &entity_id)?;
            Ok(json!({
                "ok": true,
                "entity": decorate(connection, &caller.policy, &entity)?,
                "proposal": proposal_view(connection, &proposal)?,
            }))
        }
        RestoreOutcome::NotFound => Err(ApiError::not_found("revision")),
        RestoreOutcome::NotVersion => Err(ApiError::conflict(
            "only an applied direct write can be restored",
        )),
        RestoreOutcome::Forbidden => Err(ApiError::forbidden(
            "only an administrator can restore a revision",
        )),
        RestoreOutcome::Rejected { errors } => Err(ApiError::validation(errors)),
    }
}

fn comment_visible(
    connection: &Connection,
    policy: &AccessPolicy,
    kind: &str,
    id: &str,
) -> ApiResult<Loaded> {
    let loaded = require_loaded(connection, policy, kind, id)?;
    if loaded.visibility != Visibility::Public {
        return Err(ApiError::not_found(kind));
    }
    Ok(loaded)
}

fn comment_json(connection: &Connection, comment: &Comment) -> ApiResult<Value> {
    let mut value = serde_json::to_value(comment)?;
    let display_name = match reinforce_core::auth::user_by_id(connection, &comment.author_user_id)?
    {
        Some(user) => user.display_name,
        None => comment.author_user_id.as_str().to_owned(),
    };
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "author".to_owned(),
            json!({
                "id": comment.author_user_id,
                "display_name": display_name,
            }),
        );
    }
    Ok(value)
}

pub fn list_comments(
    connection: &Connection,
    caller: &Caller,
    kind: &str,
    id: &str,
) -> ApiResult<Vec<Value>> {
    let _loaded = comment_visible(connection, &caller.policy, kind, id)?;
    let comments = comments_store::list_comments(connection, kind, id)?;
    comments
        .iter()
        .map(|comment| comment_json(connection, comment))
        .collect()
}

pub fn create_comment(
    connection: &Connection,
    caller: &Caller,
    kind: &str,
    id: &str,
    body: &str,
    parent_id: Option<CommentId>,
    anchor: Option<reinforce_core::TextQuoteSelector>,
) -> ApiResult<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("body", "cannot be empty"));
    }
    if trimmed.chars().count() > 10_000 {
        return Err(ApiError::bad_request("body", "is too long"));
    }
    let loaded = comment_visible(connection, &caller.policy, kind, id)?;
    if !caller.policy.can_comment(&loaded.owner, loaded.visibility) {
        return Err(ApiError::forbidden("you cannot comment on this record"));
    }
    let now = Timestamp::now();
    let comment = Comment {
        id: CommentId::generate(),
        entity_kind: kind.to_owned(),
        entity_id: id.to_owned(),
        parent_id,
        author_user_id: caller.user_id.clone(),
        author_token_id: caller.token.as_ref().map(|token| token.token_id.clone()),
        body: trimmed.to_owned(),
        anchor,
        resolved_at: None,
        resolved_by_user_id: None,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    };
    comments_store::insert_comment(connection, &comment)?;
    comment_json(connection, &comment)
}

fn load_comment_for_authoring(
    connection: &Connection,
    caller: &Caller,
    id: &CommentId,
) -> ApiResult<Comment> {
    let Some(comment) = comments_store::get_comment(connection, id)? else {
        return Err(ApiError::not_found("comment"));
    };
    if comment.is_deleted() {
        return Err(ApiError::not_found("comment"));
    }
    let _loaded = comment_visible(
        connection,
        &caller.policy,
        &comment.entity_kind,
        &comment.entity_id,
    )?;
    Ok(comment)
}

pub fn update_comment(
    connection: &Connection,
    caller: &Caller,
    id: &CommentId,
    body: &str,
) -> ApiResult<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("body", "cannot be empty"));
    }
    let comment = load_comment_for_authoring(connection, caller, id)?;
    if comment.author_user_id != caller.user_id {
        return Err(ApiError::forbidden("you can only edit your own comment"));
    }
    let now = Timestamp::now();
    let changed = connection.execute(
        "UPDATE comments SET body = ?2, updated_at = ?3 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![id, trimmed, now],
    )?;
    if changed == 0 {
        return Err(ApiError::not_found("comment"));
    }
    let stored = comments_store::get_comment(connection, id)?
        .ok_or_else(|| ApiError::not_found("comment"))?;
    comment_json(connection, &stored)
}

pub fn delete_comment(
    connection: &Connection,
    caller: &Caller,
    id: &CommentId,
) -> ApiResult<Value> {
    let comment = load_comment_for_authoring(connection, caller, id)?;
    if comment.author_user_id != caller.user_id {
        return Err(ApiError::forbidden("you can only delete your own comment"));
    }
    let now = Timestamp::now();
    if !comments_store::soft_delete_comment(connection, id, now)? {
        return Err(ApiError::not_found("comment"));
    }
    Ok(json!({ "ok": true }))
}

pub fn resolve_comment(
    connection: &Connection,
    caller: &Caller,
    id: &CommentId,
    reopen: bool,
) -> ApiResult<Value> {
    let comment = load_comment_for_authoring(connection, caller, id)?;
    if !caller.policy.has(Capability::ResolveCommentAny) {
        return Err(ApiError::forbidden(
            "resolving a comment requires contributor access",
        ));
    }
    let now = Timestamp::now();
    let changed = if reopen {
        comments_store::reopen_comment(connection, id, now)?
    } else {
        comments_store::resolve_comment(connection, id, &caller.user_id, now)?
    };
    if !changed {
        return Err(ApiError::not_found("comment"));
    }
    let _ = comment;
    let stored = comments_store::get_comment(connection, id)?
        .ok_or_else(|| ApiError::not_found("comment"))?;
    comment_json(connection, &stored)
}

/// Fields a `schema_get` document should grow so agents see the new tools
/// and the personal/public rule without a second source of truth in core.
pub fn attach_schema_guidance(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    object.insert(
        "write_tools".to_owned(),
        json!([
            "entity_create",
            "entity_update",
            "entity_patch",
            "entity_delete",
            "entity_publish",
            "proposal_submit_batch",
            "proposal_withdraw",
            "proposal_approve",
            "proposal_reject",
            "revision_list",
            "revision_get",
            "comment_list",
            "comment_create",
            "comment_resolve"
        ]),
    );
    object.insert(
        "permissions".to_owned(),
        json!({
            "personal": "New content is private and owned by the caller. Only that account can read or edit it; every other account gets the same answer as a missing record.",
            "public": "Publishing a private record opens a review request (or applies immediately when review is off and the caller may edit anyone's public content). The owner, a contributor or an admin can then edit the public record directly. Comments attach only to public content. An account cannot approve its own request, including through its own tokens. Only an administrator can delete public content or restore a revision."
        }),
    );
    if let Some(rules) = object.get_mut("rules").and_then(Value::as_array_mut) {
        rules.push(json!(
            "Personal records stay private until entity_publish. A direct edit uses entity_update or entity_patch with the record's updated_at; a conflict means someone saved first."
        ));
        rules.push(json!(
            "Public records are the shared library. Comments, review and restore follow the public rules in permissions; a token's write tools are refused unless the token's checked permissions include that write."
        ));
    }
}
