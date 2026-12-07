//! Local imports of a bundle or a server content snapshot.
//!
//! An import writes content another store produced, so it must keep the
//! ownership and audience that content already carries: a private card of
//! another account has to stay private to that account, and a public card has
//! to stay public. Both fields therefore travel with the payload and the
//! snapshot is applied with [`Stamp::Inherit`], which only fills an owner that
//! a legacy payload never carried.
//!
//! The legacy staging path ([`super::engine::submit_batch`]) forces every
//! staged row public, which turns a synced private row into public content on
//! the device; imports go through this module instead.

use std::path::Path;

use rusqlite::Connection;
use serde_json::json;

use crate::Timestamp;
use crate::content::Proposal;
use crate::db::{auth, content as store};
use crate::primitives::{ProposalKind, ProposalStatus, Result, Verification};
use crate::validation::{Actor, Snapshot, ValidationReport, validate_snapshot};

use super::batch::{self, BatchOperation, OperationKind};
use super::engine::{self, BatchCheck, Stamp};

/// Recorded on a proposal row that records a local import.
pub const IMPORT_NOTE: &str = "applied by a local import";

/// Everything an import needs besides the operations themselves.
#[derive(Debug, Clone, Copy)]
pub struct ImportOptions<'a> {
    pub actor: &'a Actor,
    /// Promotes every imported card to verified. A user importing their own
    /// bundle vouches for it; content pulled from a server keeps the state the
    /// server stored.
    pub promote_verified: bool,
    /// When set, image material in the batch must have a blob below this root.
    pub blobs_root: Option<&'a Path>,
}

#[derive(Debug, Clone)]
pub enum ImportOutcome {
    Applied {
        proposal: Box<Proposal>,
        applied: usize,
    },
    Rejected {
        errors: ValidationReport,
    },
}

impl ImportOutcome {
    pub fn applied(&self) -> usize {
        match self {
            Self::Applied { applied, .. } => *applied,
            Self::Rejected { .. } => 0,
        }
    }

    pub fn proposal(&self) -> Option<&Proposal> {
        match self {
            Self::Applied { proposal, .. } => Some(proposal),
            Self::Rejected { .. } => None,
        }
    }
}

/// The owners a snapshot attributes content to, skipped once they are known
/// locally.
fn missing_owners(snapshot: &Snapshot, connection: &Connection) -> Result<Vec<crate::UserId>> {
    let mut owners: Vec<crate::UserId> = Vec::new();
    let mut push = |owner: &crate::UserId| {
        if !owner.is_nil() && !owners.contains(owner) {
            owners.push(owner.clone());
        }
    };
    for entry in &snapshot.resources {
        push(&entry.value.owner_user_id);
    }
    for entry in &snapshot.knowledge_cards {
        push(&entry.value.owner_user_id);
    }
    for entry in &snapshot.notes {
        push(&entry.value.owner_user_id);
    }
    for entry in &snapshot.exam_sets {
        push(&entry.value.owner_user_id);
    }
    for entry in &snapshot.question_groups {
        push(&entry.value.owner_user_id);
    }
    for entry in &snapshot.question_cards {
        push(&entry.value.owner_user_id);
    }
    let mut missing = Vec::new();
    for owner in owners {
        if auth::user_by_id(connection, &owner)?.is_none() {
            missing.push(owner);
        }
    }
    Ok(missing)
}

/// Validates a bundle or snapshot and writes it with the ownership and
/// visibility it carries.
///
/// Rows a legacy payload left without an owner are attributed to the store's
/// owner account, exactly like the previous import path. Every other row keeps
/// its recorded owner, so a device that syncs two accounts keeps each account's
/// content apart.
pub fn import_snapshot(
    connection: &mut Connection,
    options: ImportOptions<'_>,
    operations: Vec<BatchOperation>,
) -> Result<ImportOutcome> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut prepared = match engine::check_batch_with(
        &transaction,
        options.actor.clone(),
        operations,
        options.blobs_root,
        // Imports keep the audience the payload describes instead of staging
        // every row public.
        true,
    )? {
        BatchCheck::Ready(prepared) => *prepared,
        BatchCheck::Invalid(errors) => return Ok(ImportOutcome::Rejected { errors }),
    };

    if options.promote_verified {
        for entry in &mut prepared.snapshot.knowledge_cards {
            entry.value.verification = Verification::Verified;
        }
        for entry in &mut prepared.snapshot.question_cards {
            entry.value.verification = Verification::Verified;
        }
        // The recorded operations are the audit trail of what was applied, so
        // the promotion has to show up there as well.
        for operation in &mut prepared.payload.operations {
            if matches!(
                operation.op,
                OperationKind::KnowledgeCard | OperationKind::QuestionCard
            ) {
                operation.data["verification"] = json!(Verification::Verified);
            }
        }
    }

    // A row keeps a foreign owner id, which the ownership foreign keys require
    // to exist locally.
    for owner in missing_owners(&prepared.snapshot, &transaction)? {
        auth::ensure_remote_owner(&transaction, &owner)?;
    }

    let report = validate_snapshot(&prepared.snapshot, &*transaction)?;
    if !report.is_ok() {
        return Ok(ImportOutcome::Rejected { errors: report });
    }

    let now = Timestamp::now();
    let proposal = Proposal {
        id: crate::ProposalId::generate(),
        target: batch::batch_target(&prepared.payload)?,
        payload: serde_json::to_value(&prepared.payload)?,
        submitted_by: batch::submitted_by(options.actor),
        submitted_by_user_id: None,
        submitted_by_token_id: None,
        status: ProposalStatus::Approved,
        kind: ProposalKind::Direct,
        base_payload: None,
        review_note: Some(IMPORT_NOTE.to_owned()),
        reviewed_by_user_id: None,
        reviewed_by_token_id: None,
        reviewed_by_name: None,
        reviewed_at: Some(now),
        created_at: now,
        updated_at: now,
        sync_cursor: engine::next_sync_cursor(&transaction)?,
    };
    let applied =
        engine::apply_snapshot_with(&transaction, &mut prepared.snapshot, None, Stamp::Inherit)?;
    store::insert_proposal(&transaction, &proposal)?;
    transaction.commit()?;
    Ok(ImportOutcome::Applied {
        proposal: Box::new(proposal),
        applied,
    })
}
