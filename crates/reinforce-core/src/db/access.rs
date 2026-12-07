//! Centralized capability-based access policy.
//!
//! Every HTTP route, MCP tool, export job, and offline sync snapshot
//! evaluates permissions through `AccessPolicy` rather than scattering
//! role checks. Rights are a capability table: `role_caps` gives what an
//! account role may do site-wide, `token_caps` gives what an agent token
//! checked, and the effective set is the intersection (an interactive
//! session carries no token restriction). There is no per-subject scoping
//! and no owner shortcut: private content is readable only by its owner,
//! whoever asks — administrators included.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::content::{ContentBlock, EdgeEndpoint, Proposal};
use crate::db::auth::{AgentPermission, Role, credential_by_user_id};
use crate::db::content as content_store;
use crate::db::subject_groups::SubjectGroup;
use crate::primitives::ProposalKind;
use crate::primitives::{
    AnchorId, CardStatus, EdgeId, ExamSetId, ExportPolicy, KnowledgeCardId, NoteId, ProposalStatus,
    QuestionCardId, QuestionGroupId, ResourceId, Result, SubjectGroupId, UserId, Visibility,
};
use crate::proposal::{BatchOperation, OperationKind, StoredOperation, batch_from_proposal};

/// One site-wide capability from the permission contract. The
/// [`role_caps`] table maps each role to its set and [`token_caps`] maps a
/// token's checked permissions; neither is ever widened by the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    ReadPublic,
    ReadOwn,
    WriteOwn,
    Publish,
    Withdraw,
    EditPublicOwn,
    EditPublicAny,
    Review,
    Verify,
    Comment,
    ResolveCommentAny,
    DeletePublic,
    RevertRevision,
    Admin,
    Upload,
    Study,
}

impl Capability {
    pub const ALL: [Self; 16] = [
        Self::ReadPublic,
        Self::ReadOwn,
        Self::WriteOwn,
        Self::Publish,
        Self::Withdraw,
        Self::EditPublicOwn,
        Self::EditPublicAny,
        Self::Review,
        Self::Verify,
        Self::Comment,
        Self::ResolveCommentAny,
        Self::DeletePublic,
        Self::RevertRevision,
        Self::Admin,
        Self::Upload,
        Self::Study,
    ];
}

/// The capabilities one checked token permission carries; a token's
/// ceiling is the union over its checked permissions.
fn permission_caps(permission: AgentPermission) -> &'static [Capability] {
    match permission {
        AgentPermission::Read => &[Capability::ReadPublic, Capability::ReadOwn],
        AgentPermission::Write => &[
            Capability::WriteOwn,
            Capability::EditPublicOwn,
            Capability::EditPublicAny,
        ],
        AgentPermission::Upload => &[Capability::Upload],
        AgentPermission::Publish => &[Capability::Publish, Capability::Withdraw],
        AgentPermission::Comment => &[Capability::Comment, Capability::ResolveCommentAny],
        AgentPermission::Study => &[Capability::Study],
        AgentPermission::Review => &[Capability::Review, Capability::Verify],
        AgentPermission::Admin => &[
            Capability::Admin,
            Capability::DeletePublic,
            Capability::RevertRevision,
        ],
    }
}

/// What an account role may do site-wide, mirroring the contract table:
/// every role reads public content, manages its own private content,
/// pushes it for publication, edits its own public content, and comments;
/// contributors additionally edit any public content, review, verify, and
/// resolve anyone's comments; admins additionally delete public content,
/// revert revisions, and administer the site.
pub fn role_caps(role: Role) -> BTreeSet<Capability> {
    let mut caps: BTreeSet<Capability> = [
        Capability::ReadPublic,
        Capability::ReadOwn,
        Capability::WriteOwn,
        Capability::Publish,
        Capability::Withdraw,
        Capability::EditPublicOwn,
        Capability::Comment,
        Capability::Upload,
        Capability::Study,
    ]
    .into_iter()
    .collect();
    match role {
        Role::User => {}
        Role::Contributor => {
            caps.extend([
                Capability::EditPublicAny,
                Capability::Review,
                Capability::Verify,
                Capability::ResolveCommentAny,
            ]);
        }
        Role::Admin => {
            caps.extend([
                Capability::EditPublicAny,
                Capability::Review,
                Capability::Verify,
                Capability::ResolveCommentAny,
                Capability::DeletePublic,
                Capability::RevertRevision,
                Capability::Admin,
            ]);
        }
    }
    caps
}

/// The capability ceiling of a token's checked permissions. The effective
/// set for a request is this intersected with the live role's caps, so a
/// demoted account's tokens lose rights immediately.
pub fn token_caps(permissions: &BTreeSet<AgentPermission>) -> BTreeSet<Capability> {
    let mut caps = BTreeSet::new();
    for permission in permissions {
        caps.extend(permission_caps(*permission).iter().copied());
    }
    caps
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRestriction {
    pub permissions: BTreeSet<AgentPermission>,
    /// Identity of the token, when it was resolved from a stored one.
    pub token_id: Option<String>,
}

/// A SQL fragment matching every row of a content table this policy may
/// read. Bind `user_id` for the `?` placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibilityClause {
    /// `(<visibility> = 'public' OR <owner> = ?)`.
    pub sql: String,
    pub user_id: UserId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessPolicy {
    pub user_id: UserId,
    pub base_role: Role,
    pub token_restriction: Option<TokenRestriction>,
}

impl AccessPolicy {
    /// Full administrator policy used by single-user local mode and CLI
    /// commands, where there is no token restriction.
    pub fn owner(user_id: UserId) -> Self {
        Self {
            user_id,
            base_role: Role::Admin,
            token_restriction: None,
        }
    }

    /// Ties a token policy to the stored token it came from.
    pub fn with_token_id(mut self, token_id: &str) -> Self {
        if let Some(restriction) = &mut self.token_restriction {
            restriction.token_id = Some(token_id.to_owned());
        }
        self
    }

    /// Resolves the live policy for a user account (and optional agent
    /// token permission ceiling). Returns `Ok(None)` when the account does
    /// not exist or has been disabled.
    pub fn resolve(
        connection: &Connection,
        user_id: &UserId,
        token_permissions: Option<BTreeSet<AgentPermission>>,
    ) -> Result<Option<Self>> {
        let Some(credential) = credential_by_user_id(connection, user_id)? else {
            return Ok(None);
        };
        if credential.disabled_at.is_some() {
            return Ok(None);
        }
        Ok(Some(Self {
            user_id: user_id.clone(),
            base_role: credential.role,
            token_restriction: token_permissions.map(|permissions| TokenRestriction {
                permissions,
                token_id: None,
            }),
        }))
    }

    /// The live role's capabilities intersected with the token ceiling
    /// (identity for interactive sessions).
    pub fn caps(&self) -> BTreeSet<Capability> {
        let role = role_caps(self.base_role);
        match &self.token_restriction {
            None => role,
            Some(restriction) => role
                .intersection(&token_caps(&restriction.permissions))
                .copied()
                .collect(),
        }
    }

    /// Whether the effective capability set contains `capability`.
    pub fn has(&self, capability: Capability) -> bool {
        if !role_caps(self.base_role).contains(&capability) {
            return false;
        }
        match &self.token_restriction {
            None => true,
            Some(restriction) => token_caps(&restriction.permissions).contains(&capability),
        }
    }

    /// True only for an interactive administrator session (not a token).
    pub fn is_admin_session(&self) -> bool {
        self.base_role == Role::Admin && self.token_restriction.is_none()
    }

    /// System administration: managing users, invites and global settings.
    /// A token needs the `admin` permission on top of an admin account.
    pub fn can_manage_system(&self) -> bool {
        self.has(Capability::Admin)
    }

    /// Whether the caller can create or change their own agent tokens.
    /// Tokens cannot mint tokens; the grant itself is bounded by
    /// [`Self::can_grant_agent_permissions`].
    pub fn can_manage_own_agent_tokens(&self) -> bool {
        self.token_restriction.is_none()
    }

    /// SQL condition matching every row of a content table this policy may
    /// read: public rows plus the caller's own private rows. The column
    /// names are trusted internal literals (optionally table-qualified),
    /// never user input; bind the returned `user_id` for the placeholder.
    pub fn visibility_clause(
        &self,
        owner_column: &str,
        visibility_column: &str,
    ) -> VisibilityClause {
        VisibilityClause {
            sql: format!("({visibility_column} = 'public' OR {owner_column} = ?)"),
            user_id: self.user_id.clone(),
        }
    }

    /// Whether the caller may read an entity with this owner and
    /// visibility. Private content is the owner's alone — through any of
    /// the owner's tokens, but never through anyone else's, administrators
    /// included.
    pub fn can_read(&self, owner: &UserId, visibility: Visibility) -> bool {
        match visibility {
            Visibility::Public => self.has(Capability::ReadPublic),
            Visibility::Private => owner == &self.user_id && self.has(Capability::ReadOwn),
        }
    }

    /// Whether the caller may edit an entity: their own private content,
    /// their own public content, or (contributors and admins) any public
    /// content.
    pub fn can_edit(&self, owner: &UserId, visibility: Visibility) -> bool {
        match visibility {
            Visibility::Private => owner == &self.user_id && self.has(Capability::WriteOwn),
            Visibility::Public => {
                (owner == &self.user_id && self.has(Capability::EditPublicOwn))
                    || self.has(Capability::EditPublicAny)
            }
        }
    }

    /// Whether the caller may delete an entity: the owner for private
    /// content; administrators only for public content.
    pub fn can_delete(&self, owner: &UserId, visibility: Visibility) -> bool {
        match visibility {
            Visibility::Private => owner == &self.user_id && self.has(Capability::WriteOwn),
            Visibility::Public => self.has(Capability::DeletePublic),
        }
    }

    /// Whether the caller may push their own private entity to the public
    /// warehouse. Withdrawing a pending request is
    /// [`Self::can_withdraw_proposal`].
    pub fn can_publish(&self, owner: &UserId, visibility: Visibility) -> bool {
        visibility == Visibility::Private && owner == &self.user_id && self.has(Capability::Publish)
    }

    /// Whether the caller may comment on an entity. Comments attach to
    /// public content only.
    pub fn can_comment(&self, _owner: &UserId, visibility: Visibility) -> bool {
        visibility == Visibility::Public && self.has(Capability::Comment)
    }

    /// Whether the caller may review a proposal: the `Review` capability
    /// and not the submitting account. The ban is by account, so the
    /// submitter's own tokens are barred exactly like their session.
    pub fn can_review(&self, proposal: &Proposal) -> bool {
        self.has(Capability::Review)
            && proposal.submitted_by_user_id.as_ref() != Some(&self.user_id)
    }

    /// Whether the caller may withdraw a proposal they submitted.
    pub fn can_withdraw_proposal(&self, proposal: &Proposal) -> bool {
        self.has(Capability::Withdraw)
            && proposal.submitted_by_user_id.as_ref() == Some(&self.user_id)
    }

    /// Whether the caller can read content in a subject. Roles are
    /// site-wide, so this is simply the public-read capability.
    pub fn can_read_subject(&self, _subject: &str) -> bool {
        self.has(Capability::ReadPublic)
    }

    /// Legacy status gate for the pre-visibility read paths: published
    /// content is readable by every role; draft, staging, and archived
    /// rows need contributor standing. (Visibility-based reads supersede
    /// this as callers migrate.)
    pub fn can_read_card_status(&self, _subject: &str, status: CardStatus) -> bool {
        match status {
            CardStatus::Published => true,
            CardStatus::Draft | CardStatus::Staging | CardStatus::Archived => {
                self.base_role >= Role::Contributor
            }
        }
    }

    /// Whether the caller may see an exam set. A learner only sees a set
    /// that already holds at least one readable question; a contributor or
    /// admin sees every set.
    pub fn can_view_exam_set_with_db(
        &self,
        connection: &Connection,
        set: &crate::content::ExamSet,
    ) -> Result<bool> {
        if !self.can_read_subject(&set.subject) {
            return Ok(false);
        }
        if self.base_role >= Role::Contributor {
            return Ok(true);
        }
        let mut statement = connection
            .prepare("SELECT subject, status FROM question_cards WHERE exam_set_id = ?1")?;
        let rows = statement.query_map(params![set.id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, CardStatus>(1)?))
        })?;
        for row in rows {
            let (subject, status) = row?;
            if self.can_read_card_status(&subject, status) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the caller may see a question group: its owner always can,
    /// and everyone else needs at least one readable question inside it
    /// (the legacy status-based read path this helper serves).
    pub fn can_view_question_group_with_db(
        &self,
        connection: &Connection,
        id: &QuestionGroupId,
    ) -> Result<bool> {
        if let Some(group) = content_store::get_question_group(connection, id)?
            && group.owner_user_id == self.user_id
        {
            return Ok(true);
        }
        let mut statement = connection
            .prepare("SELECT subject, status FROM question_cards WHERE question_group_id = ?1")?;
        let rows = statement.query_map(params![id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, CardStatus>(1)?))
        })?;
        for row in rows {
            let (subject, status) = row?;
            if self.can_read_card_status(&subject, status) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn token_has_permission(&self, permission: AgentPermission) -> bool {
        self.token_restriction
            .as_ref()
            .is_some_and(|restriction| restriction.permissions.contains(&permission))
    }

    /// Explicit capability check used by the HTTP bearer-token allowlist.
    pub fn has_agent_permission(&self, permission: AgentPermission) -> bool {
        self.token_has_permission(permission)
    }

    /// True when the caller may read study reports. Human sessions keep
    /// their existing behavior; agent tokens need the explicit `study`
    /// permission.
    pub fn can_use_study(&self) -> bool {
        self.token_restriction
            .as_ref()
            .is_none_or(|restriction| restriction.permissions.contains(&AgentPermission::Study))
    }

    /// Resource uploads are a separate capability from proposal
    /// submission. Both legacy gates require contributor standing (the
    /// pre-v2 submit/upload threshold): writing into the shared store
    /// through the proposal engine is a contributor act, while the
    /// owner-only private write path is gated per entity instead.
    /// Tokens additionally need the matching checked permission.
    pub fn can_upload(&self) -> bool {
        if self.base_role < Role::Contributor {
            return false;
        }
        match &self.token_restriction {
            None => true,
            Some(restriction) => restriction.permissions.contains(&AgentPermission::Upload),
        }
    }

    /// Whether the caller may submit proposals through the legacy batch
    /// engine at all: contributor standing, plus the `write` permission
    /// when acting through a token.
    pub fn can_submit_any_proposal(&self) -> bool {
        if self.base_role < Role::Contributor {
            return false;
        }
        match &self.token_restriction {
            None => true,
            Some(restriction) => restriction.permissions.contains(&AgentPermission::Write),
        }
    }

    pub fn can_submit_proposal_for_subject(&self, _subject: &str) -> bool {
        self.can_submit_any_proposal()
    }

    /// Whether the caller holds the review capability for at least the
    /// subject in question. Roles are site-wide, so this is just `Review`.
    pub fn can_review_proposal_for_subject(&self, _subject: &str) -> bool {
        self.has(Capability::Review)
    }

    pub fn can_review_any_proposal(&self) -> bool {
        self.has(Capability::Review)
    }

    /// Note view settings are shared presentation state; editing them is
    /// a contributor-and-up moderation action for interactive sessions.
    pub fn can_edit_note_view_settings(&self, _subject: &str) -> bool {
        self.token_restriction.is_none() && self.base_role >= Role::Contributor
    }

    /// Whether the caller may edit the subject-folder tree. Interactive
    /// contributor-and-up sessions manage folders; tokens never do.
    pub fn can_edit_subject_group(&self, _group_id: Option<&SubjectGroupId>) -> bool {
        self.token_restriction.is_none() && self.base_role >= Role::Contributor
    }

    /// Whether a subject group should be shown in library listings: the
    /// public tree is visible to every authenticated caller, a private
    /// tree only to its owner.
    pub fn can_view_subject_group(
        &self,
        group: &SubjectGroup,
        _all_groups: &[SubjectGroup],
    ) -> bool {
        group
            .owner_user_id
            .as_ref()
            .is_none_or(|owner| owner == &self.user_id)
    }

    /// Whether a resource with the given `export_policy` may be included
    /// in PDF/Markdown exports or offline sync bundles. Restricted
    /// resources (`redact` / `owner_only`) require the site-admin
    /// capability.
    pub fn can_export_resource(&self, export_policy: ExportPolicy) -> bool {
        match export_policy {
            ExportPolicy::Allow => true,
            ExportPolicy::Redact | ExportPolicy::OwnerOnly => self.has(Capability::Admin),
        }
    }

    /// Whether the caller may inspect a proposal (HTTP or MCP): its
    /// submitter always may; reviewers may inspect the queue they triage.
    pub fn can_view_proposal_with_db(
        &self,
        _connection: &Connection,
        proposal: &Proposal,
    ) -> Result<bool> {
        if proposal
            .submitted_by_user_id
            .as_ref()
            .is_some_and(|id| id == &self.user_id)
        {
            return Ok(true);
        }
        Ok(self.has(Capability::Review))
    }

    fn can_reference_existing_media(
        &self,
        connection: &Connection,
        scope: &OperationScope,
        proposal: Option<&Proposal>,
    ) -> Result<bool> {
        for resource_id in &scope.existing_resource_refs {
            if !self.can_preview_resource_core(connection, resource_id, false)?
                && !proposal.is_some_and(|proposal| {
                    self.reviewer_can_inspect_submitted_media(connection, proposal, resource_id)
                        .unwrap_or(false)
                })
            {
                return Ok(false);
            }
        }
        for anchor_id in &scope.existing_anchor_refs {
            if let Some(anchor) = content_store::get_anchor(connection, anchor_id)?
                && !self.can_preview_resource_core(connection, &anchor.resource_id, false)?
                && !proposal.is_some_and(|proposal| {
                    self.reviewer_can_inspect_submitted_media(
                        connection,
                        proposal,
                        &anchor.resource_id,
                    )
                    .unwrap_or(false)
                })
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// A publish request is a snapshot of the submitter's own private work.
    /// Reviewers must be able to inspect its uploaded media even while the
    /// underlying `resource` row is still private, but only when the row
    /// belongs to the submitting account and the request actually references
    /// it. Another account's private row is never unlocked this way, and
    /// only a pending publish request does it: direct writes and settled
    /// requests get no such exception.
    fn reviewer_can_inspect_submitted_media(
        &self,
        connection: &Connection,
        proposal: &Proposal,
        resource_id: &ResourceId,
    ) -> Result<bool> {
        if proposal.status != ProposalStatus::Pending
            || proposal.kind != ProposalKind::PublishRequest
            || !self.has(Capability::Review)
        {
            return Ok(false);
        }
        let Some(submitter) = proposal.submitted_by_user_id.as_ref() else {
            return Ok(false);
        };
        let Some(resource) = content_store::get_resource(connection, resource_id)? else {
            return Ok(false);
        };
        if &resource.owner_user_id != submitter {
            return Ok(false);
        }
        let Ok(batch) = batch_from_proposal(proposal) else {
            return Ok(false);
        };
        let resource_anchors = {
            let mut statement =
                connection.prepare("SELECT id FROM anchors WHERE resource_id = ?1")?;
            let rows =
                statement.query_map(params![resource_id], |row| row.get::<_, AnchorId>(0))?;
            let mut ids = HashSet::new();
            for row in rows {
                ids.insert(row?);
            }
            ids
        };
        Ok(proposal_structurally_references_resource(
            &batch,
            resource_id,
            &resource_anchors,
        ))
    }

    /// Whether the caller may approve, reject, or calibrate a proposal:
    /// the review capability, never on their own submission, no mutation
    /// of existing resource rows, and preview access to every referenced
    /// existing resource or anchor.
    pub fn can_review_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
    ) -> Result<bool> {
        if !self.can_review(proposal) {
            return Ok(false);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if scope.mutates_existing_resource {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope, Some(proposal))
    }

    /// Whether the caller may write a revision record directly (the
    /// `publish_now` path): the any-public edit capability plus the same
    /// scope and media safety checks as review, but no self-review ban —
    /// a direct write is recorded by its writer by design, and the ban
    /// governs approval of other people's publish requests.
    pub fn can_direct_write_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
    ) -> Result<bool> {
        if !self.has(Capability::EditPublicAny) {
            return Ok(false);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if scope.mutates_existing_resource {
            return Ok(false);
        }
        // A direct write is applied immediately, so every media reference in it
        // becomes a public structural reference. While private rows have no
        // read filtering, a private upload would be handed to every reader that
        // way: publishing it is a publish request's job, never a side effect of
        // an edit. The reviewer exception belongs to pending publish requests,
        // so none is offered here either.
        if self.references_private_media(connection, &scope)? {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope, None)
    }

    /// Whether a batch names a private `Resource` row, either directly through
    /// an image block or through an anchor that points at it.
    fn references_private_media(
        &self,
        connection: &Connection,
        scope: &OperationScope,
    ) -> Result<bool> {
        for resource_id in &scope.existing_resource_refs {
            if let Some(resource) = content_store::get_resource(connection, resource_id)?
                && resource.visibility == Visibility::Private
            {
                return Ok(true);
            }
        }
        for anchor_id in &scope.existing_anchor_refs {
            if let Some(anchor) = content_store::get_anchor(connection, anchor_id)?
                && let Some(resource) =
                    content_store::get_resource(connection, &anchor.resource_id)?
                && resource.visibility == Visibility::Private
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the caller may submit a batch of operations as a proposal,
    /// checking that no existing `Resource` row is mutated and that every
    /// referenced existing resource or anchor is already previewable by
    /// the caller. Batches with no resolvable subject (standalone
    /// resources/anchors, unresolved edge endpoints) require contributor
    /// standing, as before.
    pub fn can_submit_operations_with_db(
        &self,
        connection: &Connection,
        operations: &[BatchOperation],
    ) -> Result<bool> {
        let stored: Vec<StoredOperation> = operations
            .iter()
            .map(|op| StoredOperation {
                op: op.kind(),
                temp_ref: op.temp_ref().map(str::to_owned),
                id: op
                    .data()
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                data: op.data().clone(),
            })
            .collect();
        self.can_submit_stored_operations_with_db(connection, &stored)
    }

    pub fn can_submit_stored_operations_with_db(
        &self,
        connection: &Connection,
        operations: &[StoredOperation],
    ) -> Result<bool> {
        if !self.can_submit_any_proposal() {
            return Ok(false);
        }
        let scope = resolve_stored_operations_scope(connection, operations)?;
        if scope.mutates_existing_resource {
            return Ok(false);
        }
        if (scope.subjects.is_empty() || scope.has_unscoped_entity || scope.has_unresolved_endpoint)
            && self.base_role < Role::Contributor
        {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope, None)
    }

    /// Whether the caller may grant each requested token permission right
    /// now. Every checked permission needs its primary capability in the
    /// caller's live role; the rest of a permission's suite is still
    /// bounded by the intersection at use time, so granting `write` to a
    /// plain user's token cannot exceed what a plain user may do.
    pub fn can_grant_agent_permissions(&self, permissions: &BTreeSet<AgentPermission>) -> bool {
        let role = role_caps(self.base_role);
        permissions.iter().all(|permission| {
            let primary = match permission {
                AgentPermission::Read => Capability::ReadPublic,
                AgentPermission::Write => Capability::WriteOwn,
                AgentPermission::Upload => Capability::Upload,
                AgentPermission::Publish => Capability::Publish,
                AgentPermission::Comment => Capability::Comment,
                AgentPermission::Study => Capability::Study,
                AgentPermission::Review => Capability::Review,
                AgentPermission::Admin => Capability::Admin,
            };
            role.contains(&primary)
        })
    }

    /// Whether a token may auto-publish a batch. Publishing is a direct
    /// write into the shared store, so it requires the token capability,
    /// submittability, the any-public edit capability, and no unscoped
    /// or unresolved operations. Callers must pass operations that
    /// `batch::prepare` has already normalised.
    pub fn can_publish_stored_operations_with_db(
        &self,
        connection: &Connection,
        operations: &[StoredOperation],
    ) -> Result<bool> {
        if !self.token_has_permission(AgentPermission::Publish)
            || !self.can_submit_stored_operations_with_db(connection, operations)?
        {
            return Ok(false);
        }
        let scope = resolve_stored_operations_scope(connection, operations)?;
        if scope.subjects.is_empty()
            || scope.has_unscoped_entity
            || scope.has_unresolved_endpoint
            || scope.mutates_existing_resource
        {
            return Ok(false);
        }
        Ok(self.has(Capability::EditPublicAny))
    }

    /// Same check as [`Self::can_publish_stored_operations_with_db`] for an
    /// already stored proposal, used by the second publish entry point.
    pub fn can_publish_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
    ) -> Result<bool> {
        if !self.token_has_permission(AgentPermission::Publish)
            || !self.can_view_proposal_with_db(connection, proposal)?
        {
            return Ok(false);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if scope.subjects.is_empty()
            || scope.has_unscoped_entity
            || scope.has_unresolved_endpoint
            || scope.mutates_existing_resource
        {
            return Ok(false);
        }
        if !self.has(Capability::EditPublicAny) {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope, None)
    }

    /// Agent-token review is the same review capability exercised through a
    /// token: the token must check `review`, the live role must hold it,
    /// and the account-wide self-review ban applies.
    pub fn can_agent_review_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
        _token_id: &str,
    ) -> Result<bool> {
        if self.token_restriction.is_none() || !self.can_review(proposal) {
            return Ok(false);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if scope.subjects.is_empty()
            || scope.has_unscoped_entity
            || scope.has_unresolved_endpoint
            || scope.mutates_existing_resource
        {
            return Ok(false);
        }
        // The reviewer preview exception is what lets a reviewer open the
        // submitter's private uploads while the request is still pending; it
        // is scoped to that case inside the helper.
        self.can_reference_existing_media(connection, &scope, Some(proposal))
    }

    /// Whether the caller may preview a resource online (metadata,
    /// anchors, and the inline blob viewer). A resource is previewable
    /// when the caller uploaded it, when the resource row itself is
    /// readable (public, or the caller's own), when a readable entity
    /// structurally references it, or — for reviewers — when a pending
    /// proposal they may review references it. Private references never
    /// leak: a resource used only by someone else's private content is
    /// invisible here, administrators included.
    pub fn can_preview_resource(
        &self,
        connection: &Connection,
        resource_id: &ResourceId,
    ) -> Result<bool> {
        self.can_preview_resource_core(connection, resource_id, true)
    }

    fn can_preview_resource_core(
        &self,
        connection: &Connection,
        resource_id: &ResourceId,
        include_reviewable_proposals: bool,
    ) -> Result<bool> {
        // 0. The caller uploaded this file and may still reference it from
        // their own work before any entity links to it. Sessions match any
        // of their uploads; a token matches only uploads made through
        // itself, and an unidentified token policy matches none.
        let uploader_token: Option<Option<&str>> = match &self.token_restriction {
            None => Some(None),
            Some(restriction) => restriction.token_id.as_deref().map(Some),
        };
        if let Some(token_id) = uploader_token
            && content_store::is_resource_uploader(
                connection,
                resource_id,
                &self.user_id,
                token_id,
            )?
        {
            return Ok(true);
        }

        // 1. The resource row itself is readable.
        if let Some(resource) = content_store::get_resource(connection, resource_id)?
            && self.can_read(&resource.owner_user_id, resource.visibility)
        {
            return Ok(true);
        }

        // 2. Referenced as an exam set source PDF by a readable set.
        {
            let mut statement = connection.prepare(
                "SELECT owner_user_id, visibility FROM exam_sets WHERE source_resource_id = ?1",
            )?;
            let rows = statement.query_map(params![resource_id], |row| {
                Ok((row.get::<_, UserId>(0)?, row.get::<_, Visibility>(1)?))
            })?;
            for row in rows {
                let (owner, visibility) = row?;
                if self.can_read(&owner, visibility) {
                    return Ok(true);
                }
            }
        }

        // Collect all anchors belonging to this resource.
        let mut resource_anchors: HashSet<AnchorId> = HashSet::new();
        {
            let mut statement =
                connection.prepare("SELECT id FROM anchors WHERE resource_id = ?1")?;
            let rows =
                statement.query_map(params![resource_id], |row| row.get::<_, AnchorId>(0))?;
            for row in rows {
                resource_anchors.insert(row?);
            }
        }

        // 3. Structurally referenced by a readable knowledge card.
        {
            let mut statement = connection.prepare(
                "SELECT owner_user_id, visibility, anchor_ids_json, blocks_json
                 FROM knowledge_cards",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, UserId>(0)?,
                    row.get::<_, Visibility>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (owner, visibility, anchors_json, blocks_json) = row?;
                if !self.can_read(&owner, visibility) {
                    continue;
                }
                if json_references_anchor(&anchors_json, &resource_anchors)
                    || blocks_json_references_resource(&blocks_json, resource_id)
                {
                    return Ok(true);
                }
            }
        }

        // 4. Structurally referenced by a readable question card.
        {
            let mut statement = connection.prepare(
                "SELECT owner_user_id, visibility, anchor_ids_json, stem_blocks_json,
                        explanation_blocks_json
                 FROM question_cards",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, UserId>(0)?,
                    row.get::<_, Visibility>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            for row in rows {
                let (owner, visibility, anchors_json, stem_json, explanation_json) = row?;
                if !self.can_read(&owner, visibility) {
                    continue;
                }
                if json_references_anchor(&anchors_json, &resource_anchors)
                    || blocks_json_references_resource(&stem_json, resource_id)
                    || blocks_json_references_resource(&explanation_json, resource_id)
                {
                    return Ok(true);
                }
            }
        }

        // 5. Structurally referenced by the shared stem of a readable
        // question group.
        {
            let mut statement = connection.prepare(
                "SELECT owner_user_id, visibility, shared_stem_blocks_json
                 FROM question_groups",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, UserId>(0)?,
                    row.get::<_, Visibility>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (owner, visibility, blocks_json) = row?;
                if self.can_read(&owner, visibility)
                    && blocks_json_references_resource(&blocks_json, resource_id)
                {
                    return Ok(true);
                }
            }
        }

        // 6. Structurally referenced by a pending proposal the caller may
        // REVIEW (never unlocked by a contributor's own unreviewed draft
        // referencing an unauthorized existing resource).
        if include_reviewable_proposals && self.has(Capability::Review) {
            for proposal in content_store::list_proposals(connection, ProposalStatus::Pending)? {
                if self.can_review_proposal_with_db(connection, &proposal)?
                    && batch_from_proposal(&proposal).is_ok_and(|batch| {
                        proposal_structurally_references_resource(
                            &batch,
                            resource_id,
                            &resource_anchors,
                        )
                    })
                {
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }
}

#[derive(Debug, Default)]
struct OperationScope {
    subjects: Vec<String>,
    has_unscoped_entity: bool,
    has_unresolved_endpoint: bool,
    mutates_existing_resource: bool,
    existing_resource_refs: HashSet<ResourceId>,
    existing_anchor_refs: HashSet<AnchorId>,
}

impl OperationScope {
    fn push_subject(&mut self, subject: &str) {
        if !self.subjects.iter().any(|existing| existing == subject) {
            self.subjects.push(subject.to_owned());
        }
    }
}

fn json_references_anchor(anchors_json: &str, target_anchors: &HashSet<AnchorId>) -> bool {
    if target_anchors.is_empty() {
        return false;
    }
    let Ok(ids) = serde_json::from_str::<Vec<AnchorId>>(anchors_json) else {
        return false;
    };
    ids.iter().any(|id| target_anchors.contains(id))
}

fn blocks_reference_resource(blocks: &[ContentBlock], target: &ResourceId) -> bool {
    blocks.iter().any(|block| match block {
        ContentBlock::ImageOcclusion { resource_id, .. } => resource_id == target,
        ContentBlock::Image { resource_id, .. } => resource_id == target,
        ContentBlock::InteractivePins {
            resource_id,
            overlay_resource_id,
            ..
        } => resource_id == target || overlay_resource_id.as_ref() == Some(target),
        _ => false,
    })
}

fn blocks_json_references_resource(blocks_json: &str, target: &ResourceId) -> bool {
    let Ok(blocks) = serde_json::from_str::<Vec<ContentBlock>>(blocks_json) else {
        return false;
    };
    blocks_reference_resource(&blocks, target)
}

pub(crate) fn collect_block_resource_refs(value: Option<&Value>, out: &mut Vec<String>) {
    let Some(blocks) = value.and_then(Value::as_array) else {
        return;
    };
    for block in blocks {
        let kind = block.get("type").and_then(Value::as_str);
        if matches!(kind, Some("image" | "image_occlusion" | "interactive_pins")) {
            if let Some(id) = block.get("resource_id").and_then(Value::as_str) {
                out.push(id.to_owned());
            }
            if let Some(id) = block.get("overlay_resource_id").and_then(Value::as_str) {
                out.push(id.to_owned());
            }
        }
    }
}

fn proposal_structurally_references_resource(
    batch: &crate::proposal::batch::BatchPayload,
    target_resource: &ResourceId,
    target_anchors: &HashSet<AnchorId>,
) -> bool {
    let target_str = target_resource.as_str();
    for operation in &batch.operations {
        match operation.op {
            OperationKind::Resource => {
                if operation.data.get("id").and_then(Value::as_str) == Some(target_str.as_str()) {
                    return true;
                }
            }
            OperationKind::Anchor => {
                if operation.data.get("resource_id").and_then(Value::as_str)
                    == Some(target_str.as_str())
                {
                    return true;
                }
            }
            OperationKind::ExamSet => {
                if operation
                    .data
                    .get("source_resource_id")
                    .and_then(Value::as_str)
                    == Some(target_str.as_str())
                {
                    return true;
                }
            }
            OperationKind::KnowledgeCard => {
                if let Some(anchors) = operation.data.get("anchor_ids").and_then(Value::as_array)
                    && anchors.iter().filter_map(Value::as_str).any(|id| {
                        id.parse::<AnchorId>()
                            .is_ok_and(|aid| target_anchors.contains(&aid))
                    })
                {
                    return true;
                }
                let mut refs = Vec::new();
                collect_block_resource_refs(operation.data.get("blocks"), &mut refs);
                if refs.iter().any(|id| id == &target_str) {
                    return true;
                }
            }
            OperationKind::QuestionCard => {
                if let Some(anchors) = operation.data.get("anchor_ids").and_then(Value::as_array)
                    && anchors.iter().filter_map(Value::as_str).any(|id| {
                        id.parse::<AnchorId>()
                            .is_ok_and(|aid| target_anchors.contains(&aid))
                    })
                {
                    return true;
                }
                let mut refs = Vec::new();
                collect_block_resource_refs(operation.data.get("stem_blocks"), &mut refs);
                collect_block_resource_refs(operation.data.get("explanation_blocks"), &mut refs);
                if refs.iter().any(|id| id == &target_str) {
                    return true;
                }
            }
            OperationKind::QuestionGroup => {
                let mut refs = Vec::new();
                collect_block_resource_refs(operation.data.get("shared_stem_blocks"), &mut refs);
                if refs.iter().any(|id| id == &target_str) {
                    return true;
                }
            }
            OperationKind::Note | OperationKind::Edge => {}
        }
    }
    false
}

fn resolve_proposal_scope(connection: &Connection, proposal: &Proposal) -> Result<OperationScope> {
    let Ok(batch) = batch_from_proposal(proposal) else {
        return Ok(OperationScope {
            has_unscoped_entity: true,
            ..OperationScope::default()
        });
    };
    resolve_stored_operations_scope(connection, &batch.operations)
}

fn resource_id_by_sha256(connection: &Connection, sha256: &str) -> Result<Option<ResourceId>> {
    connection
        .query_row(
            "SELECT id FROM resources WHERE sha256 = ?1",
            params![sha256],
            |row| row.get::<_, ResourceId>(0),
        )
        .optional()
        .map_err(Into::into)
}

fn subjects_referencing_anchor(
    connection: &Connection,
    anchor_id: &AnchorId,
) -> Result<Vec<String>> {
    let mut subjects = Vec::new();
    let target = HashSet::from([anchor_id.clone()]);
    {
        let mut stmt =
            connection.prepare("SELECT subject, anchor_ids_json FROM knowledge_cards")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (subject, anchors_json) = row?;
            if json_references_anchor(&anchors_json, &target)
                && !subjects.iter().any(|s| s == &subject)
            {
                subjects.push(subject);
            }
        }
    }
    {
        let mut stmt = connection.prepare("SELECT subject, anchor_ids_json FROM question_cards")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (subject, anchors_json) = row?;
            if json_references_anchor(&anchors_json, &target)
                && !subjects.iter().any(|s| s == &subject)
            {
                subjects.push(subject);
            }
        }
    }
    Ok(subjects)
}

fn subject_of_stored_endpoint(
    connection: &Connection,
    endpoint: &EdgeEndpoint,
) -> Result<Option<String>> {
    match endpoint {
        EdgeEndpoint::Card { id } => {
            Ok(content_store::get_knowledge_card(connection, id)?.map(|card| card.subject))
        }
        EdgeEndpoint::Question { id } | EdgeEndpoint::Option { id, .. } => {
            Ok(content_store::get_question_card(connection, id)?.map(|card| card.subject))
        }
    }
}

fn resolve_stored_operations_scope(
    connection: &Connection,
    operations: &[StoredOperation],
) -> Result<OperationScope> {
    let mut scope = OperationScope::default();

    // Pre-index newly created entities within the same batch so temp_ref links
    // resolve cleanly. Existing DB Resource/Anchor rows are NEVER added to
    // batch_resource_ids / batch_anchor_ids so callers cannot smuggle existing
    // restricted resources or anchors past preview checks.
    let mut batch_resource_ids: HashSet<String> = HashSet::new();
    let mut batch_anchor_ids: HashSet<String> = HashSet::new();
    let mut batch_exam_set_subjects: HashMap<String, String> = HashMap::new();
    let mut batch_question_group_exam_sets: HashMap<String, String> = HashMap::new();
    let mut batch_card_subjects: HashMap<String, String> = HashMap::new();
    let mut batch_question_subjects: HashMap<String, String> = HashMap::new();

    for op in operations {
        let data_id = op.data.get("id").and_then(Value::as_str);
        match op.op {
            OperationKind::Resource => {
                let exists_by_id = data_id
                    .and_then(|id| id.parse::<ResourceId>().ok())
                    .map(|id| content_store::get_resource(connection, &id))
                    .transpose()?
                    .flatten()
                    .is_some();
                let exists_by_sha = op
                    .data
                    .get("sha256")
                    .and_then(Value::as_str)
                    .map(|sha| resource_id_by_sha256(connection, sha))
                    .transpose()?
                    .flatten()
                    .is_some();
                if exists_by_id || exists_by_sha {
                    scope.mutates_existing_resource = true;
                } else {
                    if let Some(tr) = &op.temp_ref {
                        batch_resource_ids.insert(tr.clone());
                    }
                    if let Some(id) = data_id {
                        batch_resource_ids.insert(id.to_owned());
                    }
                }
            }
            OperationKind::Anchor => {
                let exists_by_id = data_id
                    .and_then(|id| id.parse::<AnchorId>().ok())
                    .map(|id| content_store::get_anchor(connection, &id))
                    .transpose()?
                    .flatten()
                    .is_some();
                if !exists_by_id {
                    if let Some(tr) = &op.temp_ref {
                        batch_anchor_ids.insert(tr.clone());
                    }
                    if let Some(id) = data_id {
                        batch_anchor_ids.insert(id.to_owned());
                    }
                }
            }
            OperationKind::ExamSet => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    if let Some(tr) = &op.temp_ref {
                        batch_exam_set_subjects.insert(tr.clone(), subject.to_owned());
                    }
                    if let Some(id) = data_id {
                        batch_exam_set_subjects.insert(id.to_owned(), subject.to_owned());
                    }
                }
            }
            OperationKind::QuestionGroup => {
                if let Some(set_ref) = op.data.get("exam_set_id").and_then(Value::as_str) {
                    if let Some(tr) = &op.temp_ref {
                        batch_question_group_exam_sets.insert(tr.clone(), set_ref.to_owned());
                    }
                    if let Some(id) = data_id {
                        batch_question_group_exam_sets.insert(id.to_owned(), set_ref.to_owned());
                    }
                }
            }
            OperationKind::KnowledgeCard => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    if let Some(tr) = &op.temp_ref {
                        batch_card_subjects.insert(tr.clone(), subject.to_owned());
                    }
                    if let Some(id) = data_id {
                        batch_card_subjects.insert(id.to_owned(), subject.to_owned());
                    }
                }
            }
            OperationKind::QuestionCard => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    if let Some(tr) = &op.temp_ref {
                        batch_question_subjects.insert(tr.clone(), subject.to_owned());
                    }
                    if let Some(id) = data_id {
                        batch_question_subjects.insert(id.to_owned(), subject.to_owned());
                    }
                }
            }
            OperationKind::Note | OperationKind::Edge => {}
        }
    }

    for op in operations {
        let data_id = op.data.get("id").and_then(Value::as_str);
        match op.op {
            OperationKind::KnowledgeCard => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    scope.push_subject(subject);
                } else {
                    scope.has_unscoped_entity = true;
                }
                if let Some(id_str) = data_id
                    && let Ok(id) = id_str.parse::<KnowledgeCardId>()
                    && let Some(existing) = content_store::get_knowledge_card(connection, &id)?
                {
                    scope.push_subject(&existing.subject);
                }
                record_existing_anchors(
                    op.data.get("anchor_ids"),
                    &batch_anchor_ids,
                    &mut scope.existing_anchor_refs,
                );
                let mut res_refs = Vec::new();
                collect_block_resource_refs(op.data.get("blocks"), &mut res_refs);
                record_existing_resources(
                    &res_refs,
                    &batch_resource_ids,
                    &mut scope.existing_resource_refs,
                );
            }
            OperationKind::Note => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    scope.push_subject(subject);
                } else {
                    scope.has_unscoped_entity = true;
                }
                if let Some(id_str) = data_id
                    && let Ok(id) = id_str.parse::<NoteId>()
                    && let Some(existing) = content_store::get_note(connection, &id)?
                {
                    scope.push_subject(&existing.subject);
                }
            }
            OperationKind::ExamSet => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    scope.push_subject(subject);
                } else {
                    scope.has_unscoped_entity = true;
                }
                if let Some(id_str) = data_id
                    && let Ok(id) = id_str.parse::<ExamSetId>()
                    && let Some(existing) = content_store::get_exam_set(connection, &id)?
                {
                    scope.push_subject(&existing.subject);
                }
                if let Some(res_str) = op.data.get("source_resource_id").and_then(Value::as_str) {
                    record_existing_resources(
                        &[res_str.to_owned()],
                        &batch_resource_ids,
                        &mut scope.existing_resource_refs,
                    );
                }
            }
            OperationKind::QuestionCard => {
                if let Some(subject) = op.data.get("subject").and_then(Value::as_str) {
                    scope.push_subject(subject);
                } else {
                    scope.has_unscoped_entity = true;
                }
                if let Some(id_str) = data_id
                    && let Ok(id) = id_str.parse::<QuestionCardId>()
                    && let Some(existing) = content_store::get_question_card(connection, &id)?
                {
                    scope.push_subject(&existing.subject);
                }
                // Resolve referenced exam_set_id to prevent attaching a card to
                // an unauthorized subject's exam set.
                if let Some(set_ref) = op.data.get("exam_set_id").and_then(Value::as_str) {
                    if let Some(subject) = batch_exam_set_subjects.get(set_ref) {
                        scope.push_subject(subject);
                    } else if let Ok(set_id) = set_ref.parse::<ExamSetId>()
                        && let Some(set) = content_store::get_exam_set(connection, &set_id)?
                    {
                        scope.push_subject(&set.subject);
                    }
                }
                // Resolve referenced question_group_id to prevent cross-subject
                // group stem disclosure via question_group_is_visible.
                if let Some(group_ref) = op.data.get("question_group_id").and_then(Value::as_str) {
                    if let Some(set_ref) = batch_question_group_exam_sets.get(group_ref) {
                        if let Some(subject) = batch_exam_set_subjects.get(set_ref) {
                            scope.push_subject(subject);
                        } else if let Ok(set_id) = set_ref.parse::<ExamSetId>()
                            && let Some(set) = content_store::get_exam_set(connection, &set_id)?
                        {
                            scope.push_subject(&set.subject);
                        }
                    } else if let Ok(group_id) = group_ref.parse::<QuestionGroupId>()
                        && let Some(existing_group) =
                            content_store::get_question_group(connection, &group_id)?
                    {
                        let mut resolved_group = false;
                        if let Some(set_id) = &existing_group.exam_set_id
                            && let Some(set) = content_store::get_exam_set(connection, set_id)?
                        {
                            scope.push_subject(&set.subject);
                            resolved_group = true;
                        }
                        let mut stmt = connection.prepare(
                            "SELECT DISTINCT subject FROM question_cards WHERE question_group_id = ?1",
                        )?;
                        let rows =
                            stmt.query_map(params![group_id], |row| row.get::<_, String>(0))?;
                        for row in rows {
                            scope.push_subject(&row?);
                            resolved_group = true;
                        }
                        if !resolved_group {
                            scope.has_unscoped_entity = true;
                        }
                    }
                }
                record_existing_anchors(
                    op.data.get("anchor_ids"),
                    &batch_anchor_ids,
                    &mut scope.existing_anchor_refs,
                );
                let mut res_refs = Vec::new();
                collect_block_resource_refs(op.data.get("stem_blocks"), &mut res_refs);
                collect_block_resource_refs(op.data.get("explanation_blocks"), &mut res_refs);
                record_existing_resources(
                    &res_refs,
                    &batch_resource_ids,
                    &mut scope.existing_resource_refs,
                );
            }
            OperationKind::QuestionGroup => {
                let mut resolved_any = false;
                if let Some(set_ref) = op.data.get("exam_set_id").and_then(Value::as_str) {
                    if let Some(subject) = batch_exam_set_subjects.get(set_ref) {
                        scope.push_subject(subject);
                        resolved_any = true;
                    } else if let Ok(set_id) = set_ref.parse::<ExamSetId>()
                        && let Some(set) = content_store::get_exam_set(connection, &set_id)?
                    {
                        scope.push_subject(&set.subject);
                        resolved_any = true;
                    }
                }
                if let Some(id_str) = data_id
                    && let Ok(group_id) = id_str.parse::<QuestionGroupId>()
                    && let Some(existing) =
                        content_store::get_question_group(connection, &group_id)?
                {
                    if let Some(set_id) = &existing.exam_set_id
                        && let Some(set) = content_store::get_exam_set(connection, set_id)?
                    {
                        scope.push_subject(&set.subject);
                        resolved_any = true;
                    }
                    let mut stmt = connection.prepare(
                        "SELECT DISTINCT subject FROM question_cards WHERE question_group_id = ?1",
                    )?;
                    let rows = stmt.query_map(params![group_id], |row| row.get::<_, String>(0))?;
                    for row in rows {
                        scope.push_subject(&row?);
                        resolved_any = true;
                    }
                }
                if !resolved_any {
                    scope.has_unscoped_entity = true;
                }
                let mut res_refs = Vec::new();
                collect_block_resource_refs(op.data.get("shared_stem_blocks"), &mut res_refs);
                record_existing_resources(
                    &res_refs,
                    &batch_resource_ids,
                    &mut scope.existing_resource_refs,
                );
            }
            OperationKind::Edge => {
                // Check existing DB edge endpoints first to prevent cross-subject
                // edge overwrite hijacking.
                if let Some(id_str) = data_id
                    && let Ok(edge_id) = id_str.parse::<EdgeId>()
                    && let Some(existing) = content_store::get_edge(connection, &edge_id)?
                {
                    match subject_of_stored_endpoint(connection, &existing.from)? {
                        Some(sub) => scope.push_subject(&sub),
                        None => scope.has_unresolved_endpoint = true,
                    }
                    match subject_of_stored_endpoint(connection, &existing.to)? {
                        Some(sub) => scope.push_subject(&sub),
                        None => scope.has_unresolved_endpoint = true,
                    }
                }
                let from_resolved = resolve_edge_endpoint_subject(
                    connection,
                    op.data.get("from"),
                    &batch_card_subjects,
                    &batch_question_subjects,
                )?;
                let to_resolved = resolve_edge_endpoint_subject(
                    connection,
                    op.data.get("to"),
                    &batch_card_subjects,
                    &batch_question_subjects,
                )?;
                match (from_resolved, to_resolved) {
                    (Some(from_sub), Some(to_sub)) => {
                        scope.push_subject(&from_sub);
                        scope.push_subject(&to_sub);
                    }
                    (Some(sub), None) | (None, Some(sub)) => {
                        scope.push_subject(&sub);
                        scope.has_unresolved_endpoint = true;
                    }
                    (None, None) => {
                        scope.has_unresolved_endpoint = true;
                    }
                }
            }
            OperationKind::Anchor => {
                if let Some(id_str) = data_id
                    && let Ok(anchor_id) = id_str.parse::<AnchorId>()
                    && let Some(existing) = content_store::get_anchor(connection, &anchor_id)?
                {
                    scope.existing_resource_refs.insert(existing.resource_id);
                    let ref_subjects = subjects_referencing_anchor(connection, &anchor_id)?;
                    if ref_subjects.is_empty() {
                        scope.has_unscoped_entity = true;
                    } else {
                        for subject in ref_subjects {
                            scope.push_subject(&subject);
                        }
                    }
                }
                if let Some(res_str) = op.data.get("resource_id").and_then(Value::as_str) {
                    record_existing_resources(
                        &[res_str.to_owned()],
                        &batch_resource_ids,
                        &mut scope.existing_resource_refs,
                    );
                }
                // An anchor on its own is only scoped when paired with subject
                // operations in the same batch; standalone anchors are unscoped.
                if operations.iter().all(|other| {
                    matches!(other.op, OperationKind::Resource | OperationKind::Anchor)
                }) {
                    scope.has_unscoped_entity = true;
                }
            }
            OperationKind::Resource => {
                if operations.iter().all(|other| {
                    matches!(other.op, OperationKind::Resource | OperationKind::Anchor)
                }) {
                    scope.has_unscoped_entity = true;
                }
            }
        }
    }

    Ok(scope)
}

fn record_existing_resources(
    refs: &[String],
    batch_resource_ids: &HashSet<String>,
    out: &mut HashSet<ResourceId>,
) {
    for raw in refs {
        if batch_resource_ids.contains(raw) {
            continue;
        }
        if let Ok(id) = raw.parse::<ResourceId>() {
            out.insert(id);
        }
    }
}

fn record_existing_anchors(
    value: Option<&Value>,
    batch_anchor_ids: &HashSet<String>,
    out: &mut HashSet<AnchorId>,
) {
    let Some(ids) = value.and_then(Value::as_array) else {
        return;
    };
    for raw in ids.iter().filter_map(Value::as_str) {
        if batch_anchor_ids.contains(raw) {
            continue;
        }
        if let Ok(id) = raw.parse::<AnchorId>() {
            out.insert(id);
        }
    }
}

fn resolve_edge_endpoint_subject(
    connection: &Connection,
    endpoint: Option<&Value>,
    batch_cards: &HashMap<String, String>,
    batch_questions: &HashMap<String, String>,
) -> Result<Option<String>> {
    let Some(endpoint) = endpoint else {
        return Ok(None);
    };
    let kind = endpoint.get("kind").and_then(Value::as_str);
    let Some(id_str) = endpoint.get("id").and_then(Value::as_str) else {
        return Ok(None);
    };
    match kind {
        Some("card") => {
            if let Some(subject) = batch_cards.get(id_str) {
                return Ok(Some(subject.clone()));
            }
            if let Ok(id) = id_str.parse::<KnowledgeCardId>()
                && let Some(card) = content_store::get_knowledge_card(connection, &id)?
            {
                return Ok(Some(card.subject));
            }
            Ok(None)
        }
        Some("question" | "option") => {
            if let Some(subject) = batch_questions.get(id_str) {
                return Ok(Some(subject.clone()));
            }
            if let Ok(id) = id_str.parse::<QuestionCardId>()
                && let Some(question) = content_store::get_question_card(connection, &id)?
            {
                return Ok(Some(question.subject));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// Extracts all distinct subjects directly declared inside a stored proposal payload.
pub fn proposal_subjects(proposal: &Proposal) -> Vec<String> {
    let Ok(batch) = batch_from_proposal(proposal) else {
        return Vec::new();
    };
    let mut subjects = Vec::new();
    for operation in &batch.operations {
        let subject = operation
            .data
            .get("subject")
            .and_then(serde_json::Value::as_str);
        if let Some(subject) = subject
            && !subjects.iter().any(|existing| existing == subject)
        {
            subjects.push(subject.to_owned());
        }
    }
    subjects
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProposalId;
    use crate::content::{Anchor, KnowledgeCard, Resource};
    use crate::db::auth::{
        AgentPermission, create_user, insert_credential, set_account_disabled, update_account_role,
    };
    use crate::db::content::{insert_anchor, insert_knowledge_card, upsert_resource};
    use crate::hash::ContentHash;
    use crate::primitives::{AnchorKind, KnowledgeCardId, ResourceKind, Sensitivity, Verification};
    use crate::{Database, Timestamp};
    use serde_json::json;

    fn policy(user_id: UserId, role: Role) -> AccessPolicy {
        AccessPolicy {
            user_id,
            base_role: role,
            token_restriction: None,
        }
    }

    fn token_policy(
        user_id: UserId,
        role: Role,
        permissions: BTreeSet<AgentPermission>,
    ) -> AccessPolicy {
        AccessPolicy {
            user_id,
            base_role: role,
            token_restriction: Some(TokenRestriction {
                permissions,
                token_id: Some("tok-test".to_owned()),
            }),
        }
    }

    fn full_token(user_id: UserId, role: Role) -> AccessPolicy {
        token_policy(user_id, role, AgentPermission::ALL.into_iter().collect())
    }

    fn make_user(connection: &Connection, name: &str, role: Role, now: Timestamp) -> UserId {
        let user_id = create_user(connection, name, now).unwrap();
        insert_credential(connection, &user_id, name, "hash", role, now).unwrap();
        user_id
    }

    fn proposal_by(submitted_by: Option<UserId>) -> Proposal {
        let now = Timestamp::now();
        Proposal {
            id: ProposalId::generate(),
            target: crate::content::ProposalTarget::Note(crate::NoteId::generate()),
            payload: json!({}),
            submitted_by: "test".to_owned(),
            submitted_by_user_id: submitted_by,
            submitted_by_token_id: None,
            status: ProposalStatus::Pending,
            kind: crate::ProposalKind::PublishRequest,
            base_payload: None,
            review_note: None,
            reviewed_by_user_id: None,
            reviewed_by_token_id: None,
            reviewed_by_name: None,
            reviewed_at: None,
            created_at: now,
            updated_at: now,
            sync_cursor: 0,
        }
    }

    /// Every row of the contract's capability table, for every role.
    #[test]
    fn role_capability_table_matches_contract() {
        use Capability as C;
        let shared = [
            C::ReadPublic,
            C::ReadOwn,
            C::WriteOwn,
            C::Publish,
            C::Withdraw,
            C::EditPublicOwn,
            C::Comment,
            C::Upload,
            C::Study,
        ];
        let contributor_extra = [C::EditPublicAny, C::Review, C::Verify, C::ResolveCommentAny];
        let admin_extra = [C::DeletePublic, C::RevertRevision, C::Admin];

        let expected = |role: Role| -> BTreeSet<Capability> {
            let mut caps: BTreeSet<Capability> = shared.into_iter().collect();
            match role {
                Role::User => {}
                Role::Contributor => caps.extend(contributor_extra),
                Role::Admin => {
                    caps.extend(contributor_extra);
                    caps.extend(admin_extra);
                }
            }
            caps
        };

        for role in [Role::User, Role::Contributor, Role::Admin] {
            assert_eq!(role_caps(role), expected(role), "role caps for {role:?}");
            assert_eq!(
                policy(UserId::generate(), role).caps(),
                expected(role),
                "session caps for {role:?}"
            );
        }

        // Spot-check the table's distinguishing rows.
        let user = policy(UserId::generate(), Role::User);
        assert!(user.has(C::ReadPublic));
        assert!(user.has(C::WriteOwn));
        assert!(user.has(C::Publish));
        assert!(user.has(C::EditPublicOwn));
        assert!(user.has(C::Comment));
        assert!(!user.has(C::EditPublicAny));
        assert!(!user.has(C::Review));
        assert!(!user.has(C::DeletePublic));
        assert!(!user.has(C::Admin));

        let contributor = policy(UserId::generate(), Role::Contributor);
        assert!(contributor.has(C::EditPublicAny));
        assert!(contributor.has(C::Review));
        assert!(contributor.has(C::Verify));
        assert!(contributor.has(C::ResolveCommentAny));
        assert!(!contributor.has(C::DeletePublic));
        assert!(!contributor.has(C::RevertRevision));
        assert!(!contributor.has(C::Admin));

        let admin = policy(UserId::generate(), Role::Admin);
        for capability in Capability::ALL {
            assert!(admin.has(capability), "admin holds {capability:?}");
        }
    }

    #[test]
    fn token_caps_map_each_checked_permission() {
        use Capability as C;
        let caps = |permissions: &[AgentPermission]| {
            token_caps(&permissions.iter().copied().collect::<BTreeSet<_>>())
        };
        assert_eq!(
            caps(&[AgentPermission::Read]),
            [C::ReadPublic, C::ReadOwn].into()
        );
        assert_eq!(
            caps(&[AgentPermission::Write]),
            [C::WriteOwn, C::EditPublicOwn, C::EditPublicAny].into()
        );
        assert_eq!(
            caps(&[AgentPermission::Publish]),
            [C::Publish, C::Withdraw].into()
        );
        assert_eq!(caps(&[AgentPermission::Upload]), [C::Upload].into());
        assert_eq!(
            caps(&[AgentPermission::Comment]),
            [C::Comment, C::ResolveCommentAny].into()
        );
        assert_eq!(caps(&[AgentPermission::Study]), [C::Study].into());
        assert_eq!(
            caps(&[AgentPermission::Review]),
            [C::Review, C::Verify].into()
        );
        assert_eq!(
            caps(&[AgentPermission::Admin]),
            [C::Admin, C::DeletePublic, C::RevertRevision].into()
        );
    }

    #[test]
    fn token_effective_caps_are_intersection_with_live_role() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();
        let carol = make_user(connection, "carol", Role::Contributor, now);

        // A full token on a contributor is exactly the contributor.
        let full = full_token(carol.clone(), Role::Contributor);
        assert_eq!(full.caps(), role_caps(Role::Contributor));
        assert!(full.has(Capability::Review));
        assert!(!full.has(Capability::Admin));

        // A read-only token on an admin is just a read-only token.
        let read_only = token_policy(
            carol.clone(),
            Role::Admin,
            [AgentPermission::Read, AgentPermission::Study]
                .into_iter()
                .collect(),
        );
        assert_eq!(
            read_only.caps(),
            [
                Capability::ReadPublic,
                Capability::ReadOwn,
                Capability::Study,
            ]
            .into()
        );
        assert!(!read_only.has(Capability::DeletePublic));

        // Demoting the live account strips the token immediately.
        let grants_review = full_token(carol.clone(), Role::Contributor).has(Capability::Review);
        assert!(grants_review);
        update_account_role(connection, &carol, Role::User).unwrap();
        let demoted = AccessPolicy::resolve(
            connection,
            &carol,
            Some(AgentPermission::ALL.into_iter().collect()),
        )
        .unwrap()
        .expect("policy after demotion");
        assert!(!demoted.has(Capability::Review));
        assert!(!demoted.has(Capability::EditPublicAny));
        assert!(demoted.has(Capability::ReadPublic));
    }

    #[test]
    fn private_entity_is_invisible_to_everyone_but_the_owner() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();
        let alice = make_user(connection, "alice", Role::User, now);
        let bob = make_user(connection, "bob", Role::User, now);
        let carol = make_user(connection, "carol", Role::Contributor, now);
        let root = make_user(connection, "root", Role::Admin, now);

        // Sessions and full tokens alike.
        let viewers = [
            policy(bob.clone(), Role::User),
            full_token(bob.clone(), Role::User),
            policy(carol.clone(), Role::Contributor),
            full_token(carol.clone(), Role::Contributor),
            policy(root.clone(), Role::Admin),
            full_token(root.clone(), Role::Admin),
        ];
        for viewer in &viewers {
            assert!(
                !viewer.can_read(&alice, Visibility::Private),
                "private read leaked to {:?}",
                viewer.base_role
            );
            assert!(!viewer.can_edit(&alice, Visibility::Private));
            assert!(!viewer.can_delete(&alice, Visibility::Private));
            assert!(!viewer.can_publish(&alice, Visibility::Private));
            assert!(!viewer.can_comment(&alice, Visibility::Private));
        }

        // The owner, session or token, keeps full private access.
        for viewer in [
            policy(alice.clone(), Role::User),
            full_token(alice.clone(), Role::User),
        ] {
            assert!(viewer.can_read(&alice, Visibility::Private));
            assert!(viewer.can_edit(&alice, Visibility::Private));
            assert!(viewer.can_delete(&alice, Visibility::Private));
            assert!(viewer.can_publish(&alice, Visibility::Private));
        }
    }

    #[test]
    fn public_entity_edit_delete_and_comment_matrix() {
        let alice = UserId::generate();
        let bob = UserId::generate();
        let owner_user = policy(alice.clone(), Role::User);
        let other_user = policy(bob.clone(), Role::User);
        let contributor = policy(UserId::generate(), Role::Contributor);
        let admin = policy(UserId::generate(), Role::Admin);

        // Read and comment: everyone on public content.
        for viewer in [&owner_user, &other_user, &contributor, &admin] {
            assert!(viewer.can_read(&alice, Visibility::Public));
            assert!(viewer.can_comment(&alice, Visibility::Public));
            assert!(!viewer.can_publish(&alice, Visibility::Public));
        }

        // Edit: owner, contributors, admins — not other plain users.
        assert!(owner_user.can_edit(&alice, Visibility::Public));
        assert!(!other_user.can_edit(&alice, Visibility::Public));
        assert!(contributor.can_edit(&alice, Visibility::Public));
        assert!(admin.can_edit(&alice, Visibility::Public));

        // Delete public content: administrators only.
        assert!(!owner_user.can_delete(&alice, Visibility::Public));
        assert!(!other_user.can_delete(&alice, Visibility::Public));
        assert!(!contributor.can_delete(&alice, Visibility::Public));
        assert!(admin.can_delete(&alice, Visibility::Public));

        // A read-only token of the owner cannot edit or publish.
        let read_only_owner = token_policy(
            alice.clone(),
            Role::User,
            [AgentPermission::Read].into_iter().collect(),
        );
        assert!(read_only_owner.can_read(&alice, Visibility::Public));
        assert!(!read_only_owner.can_edit(&alice, Visibility::Public));
        assert!(!read_only_owner.can_publish(&alice, Visibility::Private));
    }

    #[test]
    fn can_review_bans_the_submitter_account_including_its_tokens() {
        let submitter = UserId::generate();
        let reviewer = UserId::generate();
        let proposal = proposal_by(Some(submitter.clone()));

        // Even with the review capability, the submitter (session or token)
        // may not review their own request.
        assert!(!policy(submitter.clone(), Role::Contributor).can_review(&proposal));
        assert!(!policy(submitter.clone(), Role::Admin).can_review(&proposal));
        assert!(!full_token(submitter.clone(), Role::Admin).can_review(&proposal));
        assert!(!full_token(submitter.clone(), Role::Contributor).can_review(&proposal));

        // Other contributors/admins may, through session or review token.
        assert!(policy(reviewer.clone(), Role::Contributor).can_review(&proposal));
        assert!(policy(reviewer.clone(), Role::Admin).can_review(&proposal));
        assert!(full_token(reviewer.clone(), Role::Contributor).can_review(&proposal));

        // Plain users never hold the capability.
        assert!(!policy(reviewer.clone(), Role::User).can_review(&proposal));
        assert!(!full_token(reviewer.clone(), Role::User).can_review(&proposal));

        // Withdrawal is the submitter's own right.
        assert!(policy(submitter.clone(), Role::User).can_withdraw_proposal(&proposal));
        assert!(full_token(submitter.clone(), Role::User).can_withdraw_proposal(&proposal));
        assert!(!policy(reviewer.clone(), Role::Admin).can_withdraw_proposal(&proposal));
    }

    #[test]
    fn can_grant_agent_permissions_follows_the_role_ceiling() {
        let user = policy(UserId::generate(), Role::User);
        assert!(user.can_grant_agent_permissions(&[AgentPermission::Read].into_iter().collect()));
        assert!(
            !user.can_grant_agent_permissions(&[AgentPermission::Review].into_iter().collect())
        );
        assert!(!user.can_grant_agent_permissions(&[AgentPermission::Admin].into_iter().collect()));

        // No longer owner-only: a contributor may grant review (their token
        // still loses it the moment the account is demoted).
        let contributor = policy(UserId::generate(), Role::Contributor);
        assert!(
            contributor.can_grant_agent_permissions(
                &[AgentPermission::Read, AgentPermission::Review]
                    .into_iter()
                    .collect()
            )
        );
        assert!(
            !contributor
                .can_grant_agent_permissions(&[AgentPermission::Admin].into_iter().collect())
        );

        let admin = policy(UserId::generate(), Role::Admin);
        assert!(admin.can_grant_agent_permissions(&AgentPermission::ALL.into_iter().collect()));
    }

    #[test]
    fn legacy_status_gate_follows_the_merged_roles() {
        let user = policy(UserId::generate(), Role::User);
        assert!(user.can_read_card_status("anatomy", CardStatus::Published));
        assert!(!user.can_read_card_status("anatomy", CardStatus::Draft));
        assert!(!user.can_read_card_status("anatomy", CardStatus::Staging));
        assert!(!user.can_read_card_status("anatomy", CardStatus::Archived));

        let contributor = policy(UserId::generate(), Role::Contributor);
        assert!(contributor.can_read_card_status("anatomy", CardStatus::Draft));
        assert!(contributor.can_read_card_status("anatomy", CardStatus::Archived));
    }

    fn card(
        owner: &UserId,
        visibility: Visibility,
        title: &str,
        anchor_ids: Vec<AnchorId>,
        now: Timestamp,
    ) -> KnowledgeCard {
        KnowledgeCard {
            id: KnowledgeCardId::generate(),
            subject: "anatomy".into(),
            topics: vec![],
            title: title.into(),
            blocks: vec![],
            anchor_ids,
            status: CardStatus::Published,
            verification: Verification::Verified,
            unsure_count: 0,
            metadata: json!({}),
            created_at: now,
            updated_at: now,
            owner_user_id: owner.clone(),
            visibility,
        }
    }

    #[test]
    fn sql_visibility_clause_scopes_every_viewer() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();
        let alice = make_user(connection, "alice", Role::User, now);
        let bob = make_user(connection, "bob", Role::User, now);
        let root = make_user(connection, "root", Role::Admin, now);

        let alice_private = card(&alice, Visibility::Private, "alice diary", vec![], now);
        let bob_private = card(&bob, Visibility::Private, "bob diary", vec![], now);
        let alice_public = card(&alice, Visibility::Public, "alice shared", vec![], now);
        let bob_public = card(&bob, Visibility::Public, "bob shared", vec![], now);
        for stored in [&alice_private, &bob_private, &alice_public, &bob_public] {
            insert_knowledge_card(connection, stored).unwrap();
        }

        let titles_for = |viewer: &AccessPolicy| -> Vec<String> {
            let clause = viewer.visibility_clause("owner_user_id", "visibility");
            let sql = format!(
                "SELECT title FROM knowledge_cards WHERE {} ORDER BY title",
                clause.sql
            );
            let mut statement = connection.prepare(&sql).unwrap();
            statement
                .query_map(params![clause.user_id], |row| row.get::<_, String>(0))
                .unwrap()
                .map(|row| row.unwrap())
                .collect()
        };

        // Admin: every public card, nobody's private card.
        assert_eq!(
            titles_for(&policy(root.clone(), Role::Admin)),
            ["alice shared", "bob shared"]
        );
        // Alice: public cards plus her own private card.
        assert_eq!(
            titles_for(&policy(alice.clone(), Role::User)),
            ["alice diary", "alice shared", "bob shared"]
        );
        // Bob: public cards plus his own private card.
        assert_eq!(
            titles_for(&policy(bob.clone(), Role::User)),
            ["alice shared", "bob diary", "bob shared"]
        );
    }

    #[test]
    fn private_resource_references_do_not_leak_to_other_viewers() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();
        let alice = make_user(connection, "alice", Role::User, now);
        let bob = make_user(connection, "bob", Role::User, now);
        let root = make_user(connection, "root", Role::Admin, now);

        // A private resource referenced only by Alice's private card.
        let resource = Resource {
            id: ResourceId::generate(),
            kind: ResourceKind::Pdf,
            title: "Alice scan".into(),
            sha256: ContentHash::from_bytes(b"alice-scan"),
            byte_size: 9,
            page_count: Some(2),
            width: None,
            height: None,
            license: None,
            attribution_url: None,
            attribution_notice: None,
            sensitivity: Sensitivity::Normal,
            export_policy: ExportPolicy::Allow,
            created_at: now,
            owner_user_id: alice.clone(),
            visibility: Visibility::Private,
        };
        upsert_resource(connection, &resource).unwrap();
        let anchor = Anchor {
            id: AnchorId::generate(),
            resource_id: resource.id.clone(),
            anchor_kind: AnchorKind::PdfPage,
            pdf_page: Some(1),
            printed_page: Some(1),
            legend_pdf_page: None,
            rect: None,
            media_span: None,
        };
        insert_anchor(connection, &anchor).unwrap();
        insert_knowledge_card(
            connection,
            &card(
                &alice,
                Visibility::Private,
                "lucia",
                vec![anchor.id.clone()],
                now,
            ),
        )
        .unwrap();

        // Bob (and the admin) cannot preview it, by session or full token.
        let bob_policy = policy(bob.clone(), Role::User);
        assert!(
            !bob_policy
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );
        assert!(
            !full_token(bob.clone(), Role::User)
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );
        let admin_policy = policy(root.clone(), Role::Admin);
        assert!(
            !admin_policy
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );
        assert!(
            !full_token(root.clone(), Role::Admin)
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );

        // Alice herself can.
        assert!(
            policy(alice.clone(), Role::User)
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );
    }

    #[test]
    fn markdown_mention_and_anchor_smuggle_do_not_unlock_preview() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();
        let alice = make_user(connection, "alice", Role::User, now);
        let bob = make_user(connection, "bob", Role::User, now);

        // Alice's restricted resource and a published card anchoring it.
        let resource = Resource {
            id: ResourceId::generate(),
            kind: ResourceKind::Pdf,
            title: "Paid Textbook".into(),
            sha256: ContentHash::from_bytes(b"pdf-bytes"),
            byte_size: 9,
            page_count: Some(10),
            width: None,
            height: None,
            license: None,
            attribution_url: None,
            attribution_notice: None,
            sensitivity: Sensitivity::Restricted,
            export_policy: ExportPolicy::OwnerOnly,
            created_at: now,
            owner_user_id: alice.clone(),
            visibility: Visibility::Private,
        };
        upsert_resource(connection, &resource).unwrap();
        let anchor = Anchor {
            id: AnchorId::generate(),
            resource_id: resource.id.clone(),
            anchor_kind: AnchorKind::PdfPage,
            pdf_page: Some(1),
            printed_page: Some(1),
            legend_pdf_page: None,
            rect: None,
            media_span: None,
        };
        insert_anchor(connection, &anchor).unwrap();
        insert_knowledge_card(
            connection,
            &card(
                &alice,
                Visibility::Private,
                "Heart",
                vec![anchor.id.clone()],
                now,
            ),
        )
        .unwrap();

        // Bob's own card merely mentioning the ids in markdown must NOT
        // unlock preview access to Alice's private resource.
        let mut mention = card(&bob, Visibility::Public, "Citation", vec![], now);
        mention.subject = "law".into();
        mention.blocks = vec![ContentBlock::Markdown {
            text: format!("See {} and {}", resource.id.as_str(), anchor.id.as_str()),
        }];
        insert_knowledge_card(connection, &mention).unwrap();

        let bob_policy = policy(bob.clone(), Role::User);
        assert!(
            !bob_policy
                .can_preview_resource(connection, &resource.id)
                .unwrap(),
            "a markdown mention is not a structural reference"
        );

        // Submitting a batch that smuggles Alice's anchor into Bob's card is
        // rejected: the referenced media is not previewable by Bob.
        let anchor_smuggle = BatchOperation::KnowledgeCard {
            temp_ref: Some("$c1".into()),
            data: json!({
                "id": "$c1",
                "subject": "law",
                "title": "Smuggle",
                "anchor_ids": [anchor.id.as_str()]
            }),
        };
        assert!(
            !bob_policy
                .can_submit_operations_with_db(connection, &[anchor_smuggle])
                .unwrap()
        );
    }

    #[test]
    fn disabled_account_yields_no_policy_and_export_stays_admin_only() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();

        let member = make_user(connection, "alice", Role::User, now);
        let policy = AccessPolicy::resolve(connection, &member, None)
            .unwrap()
            .unwrap();
        assert!(!policy.can_export_resource(ExportPolicy::OwnerOnly));
        assert!(!policy.can_export_resource(ExportPolicy::Redact));
        assert!(policy.can_export_resource(ExportPolicy::Allow));

        set_account_disabled(connection, &member, Some(now)).unwrap();
        assert!(
            AccessPolicy::resolve(connection, &member, None)
                .unwrap()
                .is_none()
        );
    }
}
