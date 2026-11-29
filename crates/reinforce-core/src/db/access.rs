//! Centralized role and subject-scope access policy engine.
//!
//! Every HTTP route, MCP tool, export job, and offline sync snapshot evaluates
//! permissions through `AccessPolicy` rather than scattering `is_owner()`
//! checks. Permissions combine a user's global base role with additive grants
//! on `subject_groups` (inherited down the folder tree) and individual
//! `subject` names, then intersect with any MCP agent token restrictions.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::{Connection, params};

use crate::content::Proposal;
use crate::db::auth::{AgentTokenScope, Role, ScopeKind, credential_by_user_id, list_user_grants};
use crate::db::subject_groups::{SubjectGroup, list_subject_groups};
use crate::primitives::{
    CardStatus, ExportPolicy, ProposalStatus, ResourceId, Result, SubjectGroupId, UserId,
};
use crate::proposal::{BatchOperation, batch_from_proposal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRestriction {
    pub scope: AgentTokenScope,
    pub subject_group_id: Option<SubjectGroupId>,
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

    /// Resolves the live policy for a user account (and optional MCP agent
    /// token restrictions). Returns `Ok(None)` when the account does not exist
    /// or has been disabled.
    pub fn resolve(
        connection: &Connection,
        user_id: &UserId,
        token_scope: Option<AgentTokenScope>,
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

        let token_restriction = token_scope.map(|scope| {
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
                scope,
                subject_group_id: token_subject_group_id.cloned(),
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

    /// Whether the caller can create and manage their own MCP agent tokens.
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

    /// Whether the caller has read access to every subject without filtering
    /// (true for `base_role >= Member` when not narrowed by a token group cap).
    pub fn has_unrestricted_subject_read(&self) -> bool {
        if self
            .token_restriction
            .as_ref()
            .is_some_and(|restriction| restriction.allowed_subjects.is_some())
        {
            return false;
        }
        self.base_role >= Role::Member
    }

    pub fn can_submit_proposal_for_subject(&self, subject: &str) -> bool {
        if self
            .token_restriction
            .as_ref()
            .is_some_and(|restriction| restriction.scope == AgentTokenScope::ReadOnly)
        {
            return false;
        }
        self.effective_role_for_subject(subject) >= Role::Contributor
    }

    /// Whether the caller can submit proposals at all (for at least one scope).
    pub fn can_submit_any_proposal(&self) -> bool {
        if self
            .token_restriction
            .as_ref()
            .is_some_and(|restriction| restriction.scope == AgentTokenScope::ReadOnly)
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

    /// Whether the caller may inspect/preview a proposal (either as a reviewer
    /// for its subjects, or as the submitter of their own proposal).
    pub fn can_view_proposal(&self, proposal: &Proposal) -> bool {
        if self.is_owner() {
            return true;
        }
        if proposal
            .submitted_by_user_id
            .as_ref()
            .is_some_and(|id| id == &self.user_id)
        {
            return true;
        }
        let subjects = proposal_subjects(proposal);
        if subjects.is_empty() {
            return self.base_role >= Role::Reviewer && self.token_restriction.is_none();
        }
        subjects
            .iter()
            .all(|subject| self.can_review_proposal_for_subject(subject))
    }

    /// Whether the caller may approve, reject, or calibrate a proposal.
    pub fn can_review_proposal(&self, proposal: &Proposal) -> bool {
        if self.is_owner() {
            return true;
        }
        if self.token_restriction.is_some() {
            return false;
        }
        let subjects = proposal_subjects(proposal);
        if subjects.is_empty() {
            return self.base_role >= Role::Reviewer;
        }
        subjects
            .iter()
            .all(|subject| self.can_review_proposal_for_subject(subject))
    }

    /// Whether the caller may submit a batch of operations as a proposal.
    pub fn can_submit_operations(&self, operations: &[BatchOperation]) -> bool {
        if !self.can_submit_any_proposal() {
            return false;
        }
        if self.is_owner() {
            return true;
        }
        let subjects = operations_subjects(operations);
        if subjects.is_empty() {
            // Resource/anchor/edge-only batches require contributor base role
            // unless scoped to a specific subject.
            return self.base_role >= Role::Contributor;
        }
        subjects
            .iter()
            .all(|subject| self.can_submit_proposal_for_subject(subject))
    }

    /// Whether the caller may preview a resource online (metadata, anchors,
    /// and inline blob viewer).
    ///
    /// Owners (without a narrowed token group) can preview every resource.
    /// Other users can preview a resource—even when its `export_policy` is
    /// `redact` or `owner_only`—as long as it is referenced by at least one
    /// card, question, exam set, or visible pending proposal in a subject they
    /// have permission to read.
    pub fn can_preview_resource(
        &self,
        connection: &Connection,
        resource_id: &ResourceId,
    ) -> Result<bool> {
        if self.is_owner_account()
            && self
                .token_restriction
                .as_ref()
                .is_none_or(|restriction| restriction.allowed_subjects.is_none())
        {
            return Ok(true);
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

        // Collect all needles that tie a card/question/proposal to this resource.
        let mut needles: Vec<String> = vec![resource_id.as_str()];
        {
            let mut statement =
                connection.prepare("SELECT id FROM anchors WHERE resource_id = ?1")?;
            let rows = statement.query_map(params![resource_id], |row| row.get::<_, String>(0))?;
            for row in rows {
                needles.push(row?);
            }
        }

        // 2. Referenced by a readable knowledge card (anchors or blocks).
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
                if self.can_read_card_status(&subject, status)
                    && needles
                        .iter()
                        .any(|needle| anchors_json.contains(needle) || blocks_json.contains(needle))
                {
                    return Ok(true);
                }
            }
        }

        // 3. Referenced by a readable question card (anchors, stem, or explanation).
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
                if self.can_read_card_status(&subject, status)
                    && needles.iter().any(|needle| {
                        anchors_json.contains(needle)
                            || stem_json.contains(needle)
                            || explanation_json.contains(needle)
                    })
                {
                    return Ok(true);
                }
            }
        }

        // 4. Referenced by a pending proposal the caller can view (contributor
        // checking their own draft or reviewer triaging a draft).
        if self.can_submit_any_proposal() || self.can_review_any_proposal() {
            for proposal in crate::db::content::list_proposals(connection, ProposalStatus::Pending)?
            {
                if self.can_view_proposal(&proposal) {
                    let payload_text = proposal.payload.to_string();
                    if needles.iter().any(|needle| payload_text.contains(needle)) {
                        return Ok(true);
                    }
                }
            }
        }

        Ok(false)
    }
}

/// Extracts all distinct subjects touched by a batch of proposal operations.
pub fn operations_subjects(operations: &[BatchOperation]) -> Vec<String> {
    let mut subjects = Vec::new();
    for operation in operations {
        let data = match operation {
            BatchOperation::KnowledgeCard { data, .. }
            | BatchOperation::Note { data, .. }
            | BatchOperation::ExamSet { data, .. }
            | BatchOperation::QuestionCard { data, .. } => Some(data),
            BatchOperation::Resource { .. }
            | BatchOperation::Anchor { .. }
            | BatchOperation::QuestionGroup { .. }
            | BatchOperation::Edge { .. } => None,
        };
        if let Some(subject) = data
            .and_then(|value| value.get("subject"))
            .and_then(serde_json::Value::as_str)
            && !subjects.iter().any(|existing| existing == subject)
        {
            subjects.push(subject.to_owned());
        }
    }
    subjects
}

/// Extracts all distinct subjects referenced inside a stored proposal payload.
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
        ScopeRole, create_user, insert_credential, set_account_disabled, upsert_user_grant,
    };
    use crate::db::content::{insert_anchor, insert_knowledge_card, upsert_resource};
    use crate::db::subject_groups::create_subject_group;
    use crate::hash::ContentHash;
    use crate::primitives::{
        AnchorId, AnchorKind, KnowledgeCardId, ResourceKind, Sensitivity, Verification,
    };
    use crate::{Database, Timestamp};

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
    fn agent_token_caps_scope_and_subject_group() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection();
        let now = Timestamp::now();

        let med = create_subject_group(connection, None, "Medicine", &["anatomy".into()], 0, now)
            .unwrap();
        let user = create_user(connection, "owner", now).unwrap();
        insert_credential(connection, &user, "owner", "hash", Role::Owner, now).unwrap();

        let read_only = AccessPolicy::resolve(
            connection,
            &user,
            Some(AgentTokenScope::ReadOnly),
            Some(&med.id),
        )
        .unwrap()
        .expect("policy");
        assert!(!read_only.is_owner());
        assert!(!read_only.can_manage_system());
        assert!(read_only.can_read_subject("anatomy"));
        assert!(!read_only.can_read_subject("physics"));
        assert!(!read_only.can_submit_proposal_for_subject("anatomy"));
        assert!(!read_only.can_review_proposal_for_subject("anatomy"));

        let proposer = AccessPolicy::resolve(
            connection,
            &user,
            Some(AgentTokenScope::Propose),
            Some(&med.id),
        )
        .unwrap()
        .expect("policy");
        assert!(proposer.can_submit_proposal_for_subject("anatomy"));
        assert!(!proposer.can_submit_proposal_for_subject("physics"));
        assert!(!proposer.can_review_proposal_for_subject("anatomy"));
    }

    #[test]
    fn restricted_resource_is_previewable_when_reachable_but_never_exportable_by_non_owner() {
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

        let card = KnowledgeCard {
            id: KnowledgeCardId::generate(),
            subject: "anatomy".into(),
            topics: vec![],
            title: "Heart".into(),
            blocks: vec![],
            anchor_ids: vec![anchor.id.clone()],
            status: CardStatus::Published,
            verification: Verification::Verified,
            unsure_count: 0,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
        };
        insert_knowledge_card(connection, &card).unwrap();

        let anatomy_member = create_user(connection, "alice", now).unwrap();
        insert_credential(
            connection,
            &anatomy_member,
            "alice",
            "hash",
            Role::None,
            now,
        )
        .unwrap();
        upsert_user_grant(
            connection,
            &anatomy_member,
            ScopeKind::Subject,
            "anatomy",
            ScopeRole::Member,
            None,
            now,
        )
        .unwrap();

        let law_member = create_user(connection, "bob", now).unwrap();
        insert_credential(connection, &law_member, "bob", "hash", Role::None, now).unwrap();
        upsert_user_grant(
            connection,
            &law_member,
            ScopeKind::Subject,
            "law",
            ScopeRole::Member,
            None,
            now,
        )
        .unwrap();

        let alice_policy = AccessPolicy::resolve(connection, &anatomy_member, None, None)
            .unwrap()
            .unwrap();
        let bob_policy = AccessPolicy::resolve(connection, &law_member, None, None)
            .unwrap()
            .unwrap();

        // Alice can read anatomy -> can preview the OwnerOnly resource, but cannot export it.
        assert!(
            alice_policy
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );
        assert!(!alice_policy.can_export_resource(ExportPolicy::OwnerOnly));
        assert!(!alice_policy.can_export_resource(ExportPolicy::Redact));
        assert!(alice_policy.can_export_resource(ExportPolicy::Allow));

        // Bob has no access to anatomy -> cannot preview the resource at all.
        assert!(
            !bob_policy
                .can_preview_resource(connection, &resource.id)
                .unwrap()
        );

        // Disabled account yields no policy.
        set_account_disabled(connection, &anatomy_member, Some(now)).unwrap();
        assert!(
            AccessPolicy::resolve(connection, &anatomy_member, None, None)
                .unwrap()
                .is_none()
        );
    }
}
