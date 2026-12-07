//! Pure domain layer for Reinforce.
//!
//! This crate stays free of HTTP, async runtimes and UI dependencies so the
//! server, the native desktop client and the mobile bindings can all reuse it.

pub mod content;
pub mod db;
pub mod fsrs;
pub mod hash;
pub mod markdown_blocks;
pub mod primitives;
pub mod proposal;
pub mod quiz;
pub mod schema_doc;
pub mod study;
pub mod timestamp;
pub mod validation;
pub mod weakness;

pub use content::{
    Anchor, Comment, ContentBlock, Edge, EdgeEndpoint, ExamSet, GraphNode, KnowledgeCard, Note,
    Proposal, ProposalTarget, QuestionCard, QuestionGroup, Resource, TextQuoteSelector,
};
pub use hash::ContentHash;
pub use markdown_blocks::{
    CalloutFold, EditableMarkdownBlock, parse_editable_blocks, serialize_editable_blocks,
};
pub use primitives::{
    AnchorId, CardId, CardStatus, CommentId, Confidence, EdgeId, Error, ExamSetId, KnowledgeCardId,
    NoteId, ProposalId, ProposalKind, QuestionCardId, QuestionGroupId, ResourceId, Result,
    SubjectGroupId, UserId, Verification, Visibility,
};
pub use proposal::{
    AgentReviewDecision, AgentReviewOutcome, AgentReviewParams, AgentTokenIdentity,
    ApprovalOptions, ApprovalOutcome, AutoSubmitOutcome, BatchCheck, BatchOperation, BatchPayload,
    DeleteOutcome, EditOptions, ExpectedUpdatedAtIssue, IMPORT_NOTE, ImportOptions, ImportOutcome,
    OperationKind, PublishProposalOutcome, PublishedEntityKind, PublishedEntityRef, RestoreOutcome,
    ReviewOptions, ReviewOutcome, ReviseEntityOptions, ReviseEntityOutcome, ReviseOutcome,
    SubmitOptions, SubmitOutcome, WithdrawOutcome, WriteKind, WriteOptions, WriteOutcome,
    approve_batch, approve_request, batch_from_proposal, check_batch, delete_entity,
    import_snapshot, list_versions, publish_pending_proposal_for_user, reject_batch,
    reject_request, rejected_batches, restore_version, review_proposal_as_agent,
    revise_pending_proposal, revise_published_entity, submit_batch, submit_batch_for_user,
    submit_batch_with_optional_publish, submit_batch_with_options, submit_write,
    withdraw_pending_proposal,
};
pub use timestamp::Timestamp;
pub use validation::{
    Actor, Snapshot, Staged, StoreView, ValidationError, ValidationReport, ValidationRule,
    validate_snapshot,
};

pub use db::Database;
pub use db::access;
pub use db::auth;
pub use db::catalog as catalog_store;
pub use db::comments as comments_store;
pub use db::content as content_store;
pub use db::oauth as oauth_store;
pub use db::quiz as quiz_store;
pub use db::search;
pub use db::settings as settings_store;
pub use db::study as study_store;
pub use db::subject_groups as subject_groups_store;
pub use db::subject_groups::SubjectGroup;
pub use db::sync as sync_store;
pub use db::sync::{MergeOutcome, SyncState};
pub use db::uploads as upload_store;
pub use quiz::{QuizSession, SessionState};
pub use study::{AttemptLog, CardScheduling, User, UserCardMeta};
pub use weakness::WeaknessReport;

/// The Reinforce release version, taken from the workspace `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_follows_workspace() {
        assert_eq!(VERSION, "0.2.0");
    }
}
