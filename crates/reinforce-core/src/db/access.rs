//! Centralized role and subject-scope access policy engine.
//!
//! Every HTTP route, MCP tool, export job, and offline sync snapshot evaluates
//! permissions through `AccessPolicy` rather than scattering `is_owner()`
//! checks. Permissions combine a user's global base role with additive grants
//! on `subject_groups` (inherited down the folder tree) and individual
//! `subject` names, then intersect with any MCP agent token restrictions.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::content::{ContentBlock, EdgeEndpoint, Proposal};
use crate::db::auth::{AgentPermission, Role, ScopeKind, credential_by_user_id, list_user_grants};
use crate::db::content as content_store;
use crate::db::subject_groups::{SubjectGroup, list_subject_groups};
use crate::primitives::{
    AnchorId, CardStatus, EdgeId, ExamSetId, ExportPolicy, KnowledgeCardId, NoteId, ProposalStatus,
    QuestionCardId, QuestionGroupId, ResourceId, Result, SubjectGroupId, UserId,
};
use crate::proposal::{BatchOperation, OperationKind, StoredOperation, batch_from_proposal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRestriction {
    pub permissions: BTreeSet<AgentPermission>,
    pub subject_group_id: Option<SubjectGroupId>,
    /// Identity of the token, when it was resolved from a stored one.
    pub token_id: Option<String>,
    /// When `Some`, every subject outside this set resolves to `Role::None`.
    pub allowed_subjects: Option<HashSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessPolicy {
    pub user_id: UserId,
    pub base_role: Role,
    pub subject_roles: HashMap<String, Role>,
    pub group_roles: HashMap<SubjectGroupId, Role>,
    pub token_restriction: Option<TokenRestriction>,
}

impl AccessPolicy {
    /// Full owner policy used by single-user local mode and CLI commands.
    pub fn owner(user_id: UserId) -> Self {
        Self {
            user_id,
            base_role: Role::Owner,
            subject_roles: HashMap::new(),
            group_roles: HashMap::new(),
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

    /// Resolves the live policy for a user account (and optional MCP agent
    /// token restrictions). Returns `Ok(None)` when the account does not exist
    /// or has been disabled.
    pub fn resolve(
        connection: &Connection,
        user_id: &UserId,
        token_permissions: Option<BTreeSet<AgentPermission>>,
        token_subject_group_id: Option<&SubjectGroupId>,
    ) -> Result<Option<Self>> {
        let Some(credential) = credential_by_user_id(connection, user_id)? else {
            return Ok(None);
        };
        if credential.disabled_at.is_some() {
            return Ok(None);
        }

        let groups = list_subject_groups(connection)?;
        let grants = list_user_grants(connection, user_id)?;
        let tree = GroupTree::from_groups(&groups);

        let mut subject_roles: HashMap<String, Role> = HashMap::new();
        let mut group_roles: HashMap<SubjectGroupId, Role> = HashMap::new();

        for grant in grants {
            let role = grant.role.into_role();
            match grant.scope_kind {
                ScopeKind::Subject => {
                    bump_role(&mut subject_roles, grant.scope_id, role);
                }
                ScopeKind::SubjectGroup => {
                    if let Ok(group_id) = grant.scope_id.parse::<SubjectGroupId>() {
                        for descendant_id in tree.descendants_inclusive(&group_id) {
                            bump_group_role(&mut group_roles, descendant_id.clone(), role);
                            for subject in tree.subjects_of(&descendant_id) {
                                bump_role(&mut subject_roles, subject.to_owned(), role);
                            }
                        }
                    }
                }
            }
        }

        let token_restriction = token_permissions.map(|permissions| {
            let allowed_subjects = token_subject_group_id.map(|group_id| {
                let mut set = HashSet::new();
                for descendant_id in tree.descendants_inclusive(group_id) {
                    for subject in tree.subjects_of(&descendant_id) {
                        set.insert(subject.to_owned());
                    }
                }
                set
            });
            TokenRestriction {
                permissions,
                subject_group_id: token_subject_group_id.cloned(),
                token_id: None,
                allowed_subjects,
            }
        });

        Ok(Some(Self {
            user_id: user_id.clone(),
            base_role: credential.role,
            subject_roles,
            group_roles,
            token_restriction,
        }))
    }

    /// True only for an interactive owner session (not an MCP agent token).
    pub fn is_owner(&self) -> bool {
        self.base_role == Role::Owner && self.token_restriction.is_none()
    }

    /// True if the underlying user account has the `owner` role, even when
    /// calling via an agent token.
    pub fn is_owner_account(&self) -> bool {
        self.base_role == Role::Owner
    }

    /// System administration: managing users, invites, plugins, and global
    /// settings.
    pub fn can_manage_system(&self) -> bool {
        self.is_owner()
    }

    /// Whether the caller can create new MCP agent tokens.
    pub fn can_manage_own_agent_tokens(&self) -> bool {
        if self.token_restriction.is_some() {
            return false;
        }
        self.base_role >= Role::Contributor
            || self
                .subject_roles
                .values()
                .any(|role| *role >= Role::Contributor)
    }

    /// Returns the effective role on a specific subject after applying base
    /// role, inherited group grants, direct subject grants, and any token
    /// subject-group cap.
    pub fn effective_role_for_subject(&self, subject: &str) -> Role {
        if let Some(restriction) = &self.token_restriction
            && let Some(allowed) = &restriction.allowed_subjects
            && !allowed.contains(subject)
        {
            return Role::None;
        }
        let granted = self
            .subject_roles
            .get(subject)
            .copied()
            .unwrap_or(Role::None);
        self.base_role.max(granted)
    }

    pub fn can_read_subject(&self, subject: &str) -> bool {
        self.effective_role_for_subject(subject) >= Role::Member
    }

    /// Whether the caller may read a card or note of the given status in the
    /// given subject.
    pub fn can_read_card_status(&self, subject: &str, status: CardStatus) -> bool {
        let role = self.effective_role_for_subject(subject);
        match status {
            CardStatus::Published => role >= Role::Member,
            CardStatus::Draft | CardStatus::Staging => role >= Role::Contributor,
            CardStatus::Archived => role >= Role::Reviewer,
        }
    }

    /// Whether the caller may see an exam set. A learner only sees a set that
    /// already holds at least one readable question; a contributor or reviewer
    /// on the subject sees every set of that subject.
    pub fn can_view_exam_set_with_db(
        &self,
        connection: &Connection,
        set: &crate::content::ExamSet,
    ) -> Result<bool> {
        if !self.can_read_subject(&set.subject) {
            return Ok(false);
        }
        if self.effective_role_for_subject(&set.subject) >= Role::Contributor {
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

    /// Whether the caller may see a question group: the owner always can, and
    /// everyone else needs at least one readable question inside the group.
    pub fn can_view_question_group_with_db(
        &self,
        connection: &Connection,
        id: &QuestionGroupId,
    ) -> Result<bool> {
        if self.is_owner() {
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

    /// Whether the caller has read access to every subject without filtering
    /// (true for `base_role >= Member` when not narrowed by a token group cap).
    pub fn has_unrestricted_subject_read(&self) -> bool {
        if self.has_token_subject_cap() {
            return false;
        }
        self.base_role >= Role::Member
    }

    fn has_token_subject_cap(&self) -> bool {
        self.token_restriction
            .as_ref()
            .is_some_and(|restriction| restriction.allowed_subjects.is_some())
    }

    fn token_allows_scope(&self, scope: &OperationScope) -> bool {
        let Some(allowed) = self
            .token_restriction
            .as_ref()
            .and_then(|restriction| restriction.allowed_subjects.as_ref())
        else {
            return true;
        };
        if scope.subjects.is_empty() || scope.has_unscoped_entity || scope.has_unresolved_endpoint {
            return false;
        }
        scope
            .subjects
            .iter()
            .all(|subject| allowed.contains(subject))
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

    /// True when the caller may read study reports. Human sessions keep their
    /// existing behavior; agent tokens need the explicit `study` permission.
    pub fn can_use_study(&self) -> bool {
        self.token_restriction
            .as_ref()
            .is_none_or(|restriction| restriction.permissions.contains(&AgentPermission::Study))
    }

    /// Resource uploads are a separate capability from proposal submission.
    pub fn can_upload(&self) -> bool {
        if self.token_restriction.is_none() {
            return self.can_submit_any_proposal();
        }
        if !self.token_has_permission(AgentPermission::Upload) {
            return false;
        }
        if let Some(allowed) = self
            .token_restriction
            .as_ref()
            .and_then(|restriction| restriction.allowed_subjects.as_ref())
        {
            return allowed
                .iter()
                .any(|subject| self.effective_role_for_subject(subject) >= Role::Contributor);
        }
        self.base_role >= Role::Contributor
            || self
                .subject_roles
                .values()
                .any(|role| *role >= Role::Contributor)
    }

    pub fn can_submit_proposal_for_subject(&self, subject: &str) -> bool {
        if self.token_restriction.is_some() && !self.token_has_permission(AgentPermission::Propose)
        {
            return false;
        }
        self.effective_role_for_subject(subject) >= Role::Contributor
    }

    /// Whether the caller can submit proposals at all (for at least one scope).
    pub fn can_submit_any_proposal(&self) -> bool {
        if self.token_restriction.is_some() && !self.token_has_permission(AgentPermission::Propose)
        {
            return false;
        }
        if let Some(allowed) = self
            .token_restriction
            .as_ref()
            .and_then(|restriction| restriction.allowed_subjects.as_ref())
        {
            return allowed
                .iter()
                .any(|subject| self.effective_role_for_subject(subject) >= Role::Contributor);
        }
        self.base_role >= Role::Contributor
            || self
                .subject_roles
                .values()
                .any(|role| *role >= Role::Contributor)
    }

    /// Human triage (approve, reject, calibrate). Agent tokens never review
    /// proposals directly.
    pub fn can_review_proposal_for_subject(&self, subject: &str) -> bool {
        if self.token_restriction.is_some() {
            return false;
        }
        self.effective_role_for_subject(subject) >= Role::Reviewer
    }

    pub fn can_review_any_proposal(&self) -> bool {
        if self.token_restriction.is_some() {
            return false;
        }
        self.base_role >= Role::Reviewer
            || self
                .subject_roles
                .values()
                .any(|role| *role >= Role::Reviewer)
    }

    pub fn can_edit_note_view_settings(&self, subject: &str) -> bool {
        if self.token_restriction.is_some() {
            return false;
        }
        self.effective_role_for_subject(subject) >= Role::Reviewer
    }

    pub fn can_edit_subject_group(&self, group_id: Option<&SubjectGroupId>) -> bool {
        if self.token_restriction.is_some() {
            return false;
        }
        if self.base_role >= Role::Reviewer {
            return true;
        }
        group_id
            .and_then(|id| self.group_roles.get(id).copied())
            .is_some_and(|role| role >= Role::Reviewer)
    }

    /// Whether a subject group should be shown in library/group listings.
    pub fn can_view_subject_group(
        &self,
        group: &SubjectGroup,
        all_groups: &[SubjectGroup],
    ) -> bool {
        if self.has_unrestricted_subject_read() {
            return true;
        }
        let tree = GroupTree::from_groups(all_groups);
        for descendant_id in tree.descendants_inclusive(&group.id) {
            if tree
                .subjects_of(&descendant_id)
                .iter()
                .any(|subject| self.can_read_subject(subject))
            {
                return true;
            }
            if self.token_restriction.is_none()
                && self
                    .group_roles
                    .get(&descendant_id)
                    .is_some_and(|role| *role >= Role::Member)
            {
                return true;
            }
        }
        false
    }

    /// Whether a resource with the given `export_policy` may be included in
    /// PDF/Markdown exports or offline sync bundles.
    ///
    /// Restricted resources (`redact` / `owner_only`) are strictly forbidden
    /// from export for non-owners.
    pub fn can_export_resource(&self, export_policy: ExportPolicy) -> bool {
        match export_policy {
            ExportPolicy::Allow => true,
            ExportPolicy::Redact | ExportPolicy::OwnerOnly => self.is_owner(),
        }
    }

    /// Whether the caller may inspect a proposal (HTTP or MCP), resolving
    /// existing entity subjects and enforcing any MCP token subject-group cap.
    pub fn can_view_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
    ) -> Result<bool> {
        if self.is_owner() {
            return Ok(true);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if !self.token_allows_scope(&scope) {
            return Ok(false);
        }
        if proposal
            .submitted_by_user_id
            .as_ref()
            .is_some_and(|id| id == &self.user_id)
        {
            return Ok(true);
        }
        if self.is_owner_account() {
            return Ok(true);
        }
        if scope.subjects.is_empty() || scope.has_unscoped_entity || scope.has_unresolved_endpoint {
            return Ok(self.base_role >= Role::Reviewer && !self.has_token_subject_cap());
        }
        Ok(scope
            .subjects
            .iter()
            .all(|subject| self.effective_role_for_subject(subject) >= Role::Reviewer))
    }

    fn can_reference_existing_media(
        &self,
        connection: &Connection,
        scope: &OperationScope,
    ) -> Result<bool> {
        for resource_id in &scope.existing_resource_refs {
            if !self.can_preview_resource_core(connection, resource_id, false)? {
                return Ok(false);
            }
        }
        for anchor_id in &scope.existing_anchor_refs {
            if let Some(anchor) = content_store::get_anchor(connection, anchor_id)?
                && !self.can_preview_resource_core(connection, &anchor.resource_id, false)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether the caller may approve, reject, or calibrate a proposal,
    /// verifying both the proposal's target subjects, any existing entities'
    /// original subjects in the database, and preview access to any referenced
    /// existing resources/anchors (excluding pending proposals to prevent
    /// self-bootstrapping).
    pub fn can_review_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
    ) -> Result<bool> {
        if self.is_owner() {
            return Ok(true);
        }
        if self.token_restriction.is_some() {
            return Ok(false);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if scope.mutates_existing_resource {
            return Ok(false);
        }
        if (scope.subjects.is_empty() || scope.has_unscoped_entity || scope.has_unresolved_endpoint)
            && self.base_role < Role::Reviewer
        {
            return Ok(false);
        }
        if !scope
            .subjects
            .iter()
            .all(|subject| self.can_review_proposal_for_subject(subject))
        {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope)
    }

    /// Whether the caller may submit a batch of operations as a proposal,
    /// checking:
    /// - both new and existing (DB) subjects for every entity to prevent
    ///   cross-subject overwrite hijacking,
    /// - resolved subjects of `QuestionGroup` and `Edge` endpoints,
    /// - token subject-group cap (never bypassed by unscoped operations),
    /// - no mutation of existing `Resource` rows by non-owners, and
    /// - that all referenced existing resources/anchors are already previewable
    ///   by the caller.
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
        if self.is_owner() {
            return Ok(true);
        }
        let scope = resolve_stored_operations_scope(connection, operations)?;
        if scope.mutates_existing_resource {
            return Ok(false);
        }
        if !self.token_allows_scope(&scope) {
            return Ok(false);
        }
        if (scope.subjects.is_empty() || scope.has_unscoped_entity || scope.has_unresolved_endpoint)
            && (self.has_token_subject_cap() || self.base_role < Role::Contributor)
        {
            return Ok(false);
        }
        if !scope
            .subjects
            .iter()
            .all(|subject| self.can_submit_proposal_for_subject(subject))
        {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope)
    }

    /// Highest role the caller holds globally or on any subject, used when
    /// deciding which agent permissions they may grant.
    fn highest_role(&self) -> Role {
        self.subject_roles
            .values()
            .copied()
            .max()
            .unwrap_or(Role::None)
            .max(self.base_role)
    }

    /// Whether the caller may grant each requested agent permission right now.
    pub fn can_grant_agent_permissions(&self, permissions: &BTreeSet<AgentPermission>) -> bool {
        if permissions.contains(&AgentPermission::Review) && !self.is_owner() {
            return false;
        }
        let highest = self.highest_role();
        if (permissions.contains(&AgentPermission::Propose)
            || permissions.contains(&AgentPermission::Upload))
            && highest < Role::Contributor
        {
            return false;
        }
        if permissions.contains(&AgentPermission::Publish) && highest < Role::Reviewer {
            return false;
        }
        true
    }

    /// Whether a token may auto-publish a batch. Publishing requires the token
    /// capability and reviewer rights on every affected subject, including
    /// subjects of entities the batch overwrites. Callers must pass operations
    /// that `batch::prepare` has already normalised, otherwise ids replaced by
    /// `prepare` (sha256 matches, `$alias` ids) still look like new rows.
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
        Ok(scope
            .subjects
            .iter()
            .all(|subject| self.effective_role_for_subject(subject) >= Role::Reviewer))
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
        if !scope
            .subjects
            .iter()
            .all(|subject| self.effective_role_for_subject(subject) >= Role::Reviewer)
        {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope)
    }

    /// Agent-token review is a separate capability from human review. It never
    /// widens the existing human `can_review_*` methods.
    pub fn can_agent_review_proposal_with_db(
        &self,
        connection: &Connection,
        proposal: &Proposal,
        token_id: &str,
    ) -> Result<bool> {
        let Some(restriction) = &self.token_restriction else {
            return Ok(false);
        };
        if !restriction.permissions.contains(&AgentPermission::Review) {
            return Ok(false);
        }
        if proposal.submitted_by_token_id.as_deref() == Some(token_id) {
            return Ok(false);
        }
        if proposal.submitted_by_token_id.is_none()
            && proposal.submitted_by_user_id.as_ref() == Some(&self.user_id)
        {
            return Ok(false);
        }
        let scope = resolve_proposal_scope(connection, proposal)?;
        if scope.subjects.is_empty()
            || scope.has_unscoped_entity
            || scope.has_unresolved_endpoint
            || scope.mutates_existing_resource
            || !self.token_allows_scope(&scope)
        {
            return Ok(false);
        }
        if !scope
            .subjects
            .iter()
            .all(|subject| self.effective_role_for_subject(subject) >= Role::Reviewer)
        {
            return Ok(false);
        }
        self.can_reference_existing_media(connection, &scope)
    }

    /// Whether the caller may preview a resource online (metadata, anchors,
    /// and inline blob viewer).
    ///
    /// Owners (without a narrowed token group) can preview every resource.
    /// Other users can preview a resource—even when its `export_policy` is
    /// `redact` or `owner_only`—only when it is structurally referenced by at
    /// least one readable card, question, exam set, or (for reviewers only) a
    /// pending proposal they have review permission for.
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
        if self.is_owner_account() && !self.has_token_subject_cap() {
            return Ok(true);
        }

        // 0. The caller uploaded this file and may still contribute, so a
        // proposal can use it before any card links to it. A token capped to a
        // subject group is limited to its own uploads: anything else could
        // move files from outside the cap into its subjects.
        if self.highest_role() >= Role::Contributor {
            let own_token = match &self.token_restriction {
                Some(restriction) if restriction.allowed_subjects.is_some() => {
                    Some(restriction.token_id.as_deref().unwrap_or_default())
                }
                _ => None,
            };
            if own_token != Some("")
                && content_store::is_resource_uploader(
                    connection,
                    resource_id,
                    &self.user_id,
                    own_token,
                )?
            {
                return Ok(true);
            }
        }

        // 1. Referenced as an exam set source PDF.
        {
            let mut statement = connection
                .prepare("SELECT subject FROM exam_sets WHERE source_resource_id = ?1")?;
            let rows = statement.query_map(params![resource_id], |row| row.get::<_, String>(0))?;
            for row in rows {
                let subject = row?;
                if self.can_read_subject(&subject) {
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

        // 2. Structurally referenced by a readable knowledge card.
        {
            let mut statement = connection.prepare(
                "SELECT subject, status, anchor_ids_json, blocks_json FROM knowledge_cards",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, CardStatus>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (subject, status, anchors_json, blocks_json) = row?;
                if !self.can_read_card_status(&subject, status) {
                    continue;
                }
                if json_references_anchor(&anchors_json, &resource_anchors)
                    || blocks_json_references_resource(&blocks_json, resource_id)
                {
                    return Ok(true);
                }
            }
        }

        // 3. Structurally referenced by a readable question card.
        {
            let mut statement = connection.prepare(
                "SELECT subject, status, anchor_ids_json, stem_blocks_json, explanation_blocks_json
                 FROM question_cards",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, CardStatus>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            for row in rows {
                let (subject, status, anchors_json, stem_json, explanation_json) = row?;
                if !self.can_read_card_status(&subject, status) {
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

        // 4. Structurally referenced by the shared stem of a question group
        // that holds a readable question.
        {
            let mut statement = connection.prepare(
                "SELECT q.subject, q.status, g.shared_stem_blocks_json
                 FROM question_groups g
                 JOIN question_cards q ON q.question_group_id = g.id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, CardStatus>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (subject, status, blocks_json) = row?;
                if self.can_read_card_status(&subject, status)
                    && blocks_json_references_resource(&blocks_json, resource_id)
                {
                    return Ok(true);
                }
            }
        }

        // 5. Structurally referenced by a pending proposal the caller has
        // REVIEW permission over (never unlocked by a contributor's own
        // unreviewed draft referencing an unauthorized existing resource).
        if include_reviewable_proposals && self.can_review_any_proposal() {
            for proposal in content_store::list_proposals(connection, ProposalStatus::Pending)? {
                if self.can_review_proposal_with_db(connection, &proposal)?
                    && proposal_structurally_references_resource(
                        &proposal,
                        resource_id,
                        &resource_anchors,
                    )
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

fn collect_block_resource_refs(value: Option<&Value>, out: &mut Vec<String>) {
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
    proposal: &Proposal,
    target_resource: &ResourceId,
    target_anchors: &HashSet<AnchorId>,
) -> bool {
    let Ok(batch) = batch_from_proposal(proposal) else {
        return false;
    };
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

fn bump_role(map: &mut HashMap<String, Role>, subject: String, role: Role) {
    map.entry(subject)
        .and_modify(|existing| {
            if role > *existing {
                *existing = role;
            }
        })
        .or_insert(role);
}

fn bump_group_role(map: &mut HashMap<SubjectGroupId, Role>, group_id: SubjectGroupId, role: Role) {
    map.entry(group_id)
        .and_modify(|existing| {
            if role > *existing {
                *existing = role;
            }
        })
        .or_insert(role);
}

struct GroupTree<'a> {
    by_id: HashMap<SubjectGroupId, &'a SubjectGroup>,
    children: HashMap<SubjectGroupId, Vec<SubjectGroupId>>,
}

impl<'a> GroupTree<'a> {
    fn from_groups(groups: &'a [SubjectGroup]) -> Self {
        let mut by_id = HashMap::with_capacity(groups.len());
        let mut children: HashMap<SubjectGroupId, Vec<SubjectGroupId>> = HashMap::new();
        for group in groups {
            by_id.insert(group.id.clone(), group);
            if let Some(parent_id) = &group.parent_id {
                children
                    .entry(parent_id.clone())
                    .or_default()
                    .push(group.id.clone());
            }
        }
        Self { by_id, children }
    }

    fn descendants_inclusive(&self, root: &SubjectGroupId) -> Vec<SubjectGroupId> {
        if !self.by_id.contains_key(root) {
            return Vec::new();
        }
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        let mut result = Vec::new();
        visited.insert(root.clone());
        queue.push_back(root.clone());
        while let Some(current) = queue.pop_front() {
            result.push(current.clone());
            if let Some(kids) = self.children.get(&current) {
                for kid in kids {
                    if visited.insert(kid.clone()) {
                        queue.push_back(kid.clone());
                    }
                }
            }
        }
        result
    }

    fn subjects_of(&self, group_id: &SubjectGroupId) -> &[String] {
        self.by_id
            .get(group_id)
            .map_or(&[], |group| group.subjects.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{Anchor, KnowledgeCard, Resource};
    use crate::db::auth::{
        AgentPermission, NewAgentToken, ScopeRole, create_user, insert_agent_token,
        insert_credential, resolve_agent_token_by_hash, set_account_disabled, upsert_user_grant,
    };
    use crate::db::content::{insert_anchor, insert_knowledge_card, upsert_resource};
    use crate::db::subject_groups::{create_subject_group, delete_subject_group};
    use crate::hash::ContentHash;
    use crate::primitives::{
        AnchorId, AnchorKind, KnowledgeCardId, ResourceKind, Sensitivity, Verification,
    };
    use crate::{Database, Timestamp};
    use serde_json::json;

    #[test]
    fn group_grants_inherit_down_tree_and_take_maximum_role() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();

        let parent =
            create_subject_group(connection, None, "Medicine", &["anatomy".into()], 0, now)
                .unwrap();
        let child = create_subject_group(
            connection,
            Some(&parent.id),
            "Clinical",
            &["cardiology".into()],
            0,
            now,
        )
        .unwrap();

        let user = create_user(connection, "alice", now).unwrap();
        insert_credential(connection, &user, "alice", "hash", Role::None, now).unwrap();
        upsert_user_grant(
            connection,
            &user,
            ScopeKind::SubjectGroup,
            &parent.id.as_str(),
            ScopeRole::Member,
            None,
            now,
        )
        .unwrap();
        upsert_user_grant(
            connection,
            &user,
            ScopeKind::SubjectGroup,
            &child.id.as_str(),
            ScopeRole::Reviewer,
            None,
            now,
        )
        .unwrap();

        let policy = AccessPolicy::resolve(connection, &user, None, None)
            .unwrap()
            .expect("policy");
        assert_eq!(policy.effective_role_for_subject("anatomy"), Role::Member);
        assert_eq!(
            policy.effective_role_for_subject("cardiology"),
            Role::Reviewer
        );
        assert_eq!(policy.effective_role_for_subject("law"), Role::None);
        assert!(!policy.can_read_subject("law"));
        assert!(policy.can_read_card_status("anatomy", CardStatus::Published));
        assert!(!policy.can_read_card_status("anatomy", CardStatus::Draft));
        assert!(policy.can_review_proposal_for_subject("cardiology"));
        assert!(!policy.can_review_proposal_for_subject("anatomy"));
        assert!(policy.can_edit_subject_group(Some(&child.id)));
        assert!(!policy.can_edit_subject_group(Some(&parent.id)));
    }

    #[test]
    fn deleting_subject_group_cascades_and_revokes_scoped_agent_tokens() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();

        let parent =
            create_subject_group(connection, None, "Medicine", &["anatomy".into()], 0, now)
                .unwrap();
        let child = create_subject_group(
            connection,
            Some(&parent.id),
            "Clinical",
            &["cardiology".into()],
            0,
            now,
        )
        .unwrap();
        let owner = create_user(connection, "owner", now).unwrap();
        insert_credential(connection, &owner, "owner", "hash", Role::Owner, now).unwrap();

        insert_agent_token(
            connection,
            &NewAgentToken {
                id: "tok-scoped",
                user_id: &owner,
                name: "clinical-only",
                token_hash: "hash-scoped",
                permissions: AgentPermission::default_set(),
                subject_group_id: Some(&child.id),
                created_at: now,
            },
        )
        .unwrap();
        assert!(
            resolve_agent_token_by_hash(connection, "hash-scoped")
                .unwrap()
                .is_some()
        );

        // Deleting an ancestor group cascades to child group and revokes the
        // scoped token instead of nulling subject_group_id (which would widen privilege).
        delete_subject_group(connection, &parent.id).unwrap();
        assert!(
            resolve_agent_token_by_hash(connection, "hash-scoped")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn cross_subject_hijack_and_markdown_resource_mention_are_blocked() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();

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

        let anatomy_card = KnowledgeCard {
            id: KnowledgeCardId::generate(),
            subject: "anatomy".into(),
            topics: vec![],
            title: "Heart".into(),
            blocks: vec![],
            anchor_ids: vec![anchor.id.clone()],
            status: CardStatus::Published,
            verification: Verification::Verified,
            unsure_count: 0,
            metadata: json!({}),
            created_at: now,
            updated_at: now,
        };
        insert_knowledge_card(connection, &anatomy_card).unwrap();

        // A law card merely mentioning the anatomy resource_id in plain markdown
        // must NOT unlock preview access to that resource.
        let law_card = KnowledgeCard {
            id: KnowledgeCardId::generate(),
            subject: "law".into(),
            topics: vec![],
            title: "Citation".into(),
            blocks: vec![ContentBlock::Markdown {
                text: format!("See {} and {}", resource.id.as_str(), anchor.id.as_str()),
            }],
            anchor_ids: vec![],
            status: CardStatus::Published,
            verification: Verification::Verified,
            unsure_count: 0,
            metadata: json!({}),
            created_at: now,
            updated_at: now,
        };
        insert_knowledge_card(connection, &law_card).unwrap();

        let law_contrib = create_user(connection, "bob", now).unwrap();
        insert_credential(connection, &law_contrib, "bob", "hash", Role::None, now).unwrap();
        upsert_user_grant(
            connection,
            &law_contrib,
            ScopeKind::Subject,
            "law",
            ScopeRole::Contributor,
            None,
            now,
        )
        .unwrap();

        let bob_policy = AccessPolicy::resolve(connection, &law_contrib, None, None)
            .unwrap()
            .unwrap();

        // Plaintext mention does not unlock preview.
        assert!(
            !bob_policy
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );

        // Attempting to overwrite anatomy_card by changing its subject to "law" is rejected.
        let hijack_op = BatchOperation::KnowledgeCard {
            temp_ref: None,
            data: json!({
                "id": anatomy_card.id.as_str(),
                "subject": "law",
                "title": "Hijacked"
            }),
        };
        assert!(
            !bob_policy
                .can_submit_operations_with_db(connection, &[hijack_op])
                .unwrap()
        );

        // Attempting to attach anatomy's anchor to a law card is rejected.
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
    fn disabled_account_yields_no_policy_and_export_stays_owner_only() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();

        let member = create_user(connection, "alice", now).unwrap();
        insert_credential(connection, &member, "alice", "hash", Role::Member, now).unwrap();
        let policy = AccessPolicy::resolve(connection, &member, None, None)
            .unwrap()
            .unwrap();
        assert!(!policy.can_export_resource(ExportPolicy::OwnerOnly));
        assert!(!policy.can_export_resource(ExportPolicy::Redact));
        assert!(policy.can_export_resource(ExportPolicy::Allow));

        set_account_disabled(connection, &member, Some(now)).unwrap();
        assert!(
            AccessPolicy::resolve(connection, &member, None, None)
                .unwrap()
                .is_none()
        );
    }
}
