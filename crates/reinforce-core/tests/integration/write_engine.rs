//! Permissions v2 write engine.
//!
//! Each test drives [reinforce_core::proposal::submit_write] (or one of the
//! review decisions built on it) and asserts against the database, so the
//! coverage is the stored outcome rather than the returned value.

use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::{Role, create_user, insert_credential};
use reinforce_core::content::{ContentBlock, ExamSet, KnowledgeCard, ProposalTarget, Resource};
use reinforce_core::primitives::{
    CardStatus, ExamSetId, ExportPolicy, KnowledgeCardId, ProposalKind, ProposalStatus, ResourceId,
    ResourceKind, Sensitivity, SourceKind, UserId, Verification, Visibility,
};
use reinforce_core::proposal::{
    AgentTokenIdentity, BatchOperation, DeleteOutcome, OperationKind, RestoreOutcome,
    ReviewOptions, ReviewOutcome, WriteOptions, WriteOutcome, approve_request, delete_entity,
    list_versions, restore_version, submit_write,
};
use reinforce_core::validation::Actor;
use reinforce_core::{ContentHash, Database, Timestamp, content_store, settings_store};
use serde_json::json;

const ANATOMY: &str = "anatomy";
const LAW: &str = "law";

struct Fixture {
    database: Database,
    admin: UserId,
    author: UserId,
    other: UserId,
}

impl Fixture {
    fn new() -> Self {
        let database = Database::open_in_memory().expect("open database");
        let now = Timestamp::now();
        let admin = user(&database, "Admin", "admin", Role::Admin, now);
        let author = user(&database, "Author", "author", Role::User, now);
        let other = user(&database, "Other", "other", Role::User, now);
        Self {
            database,
            admin,
            author,
            other,
        }
    }

    fn policy(&self, user: &UserId) -> AccessPolicy {
        AccessPolicy::resolve(self.database.connection(), user, None)
            .expect("resolve policy")
            .expect("policy exists")
    }

    fn actor(&self, user: &UserId) -> Actor {
        if *user == self.admin {
            Actor::Owner
        } else {
            Actor::Member {
                user_id: user.clone(),
            }
        }
    }

    /// Submits a batch as a plain account (no token).
    fn write(&mut self, user: &UserId, operations: Vec<BatchOperation>) -> WriteOutcome {
        let policy = self.policy(user);
        let actor = self.actor(user);
        submit_write(
            self.database.connection_mut(),
            WriteOptions {
                actor: &actor,
                user_id: Some(user),
                policy: Some(&policy),
                token: None,
                blobs_root: None,
            },
            operations,
        )
        .expect("submit write")
    }

    /// Submits a batch as an agent token held by that account.
    fn write_as_token(&mut self, user: &UserId, operations: Vec<BatchOperation>) -> WriteOutcome {
        let policy = self.policy(user);
        let actor = self.actor(user);
        let token = AgentTokenIdentity {
            token_id: "token-1".to_owned(),
            name: "agent".to_owned(),
        };
        submit_write(
            self.database.connection_mut(),
            WriteOptions {
                actor: &actor,
                user_id: Some(user),
                policy: Some(&policy),
                token: Some(&token),
                blobs_root: None,
            },
            operations,
        )
        .expect("submit write")
    }

    fn approve(
        &mut self,
        reviewer: &UserId,
        proposal_id: &reinforce_core::ProposalId,
        expected_updated_at: Option<Timestamp>,
    ) -> ReviewOutcome {
        let policy = self.policy(reviewer);
        let actor = self.actor(reviewer);
        approve_request(
            self.database.connection_mut(),
            proposal_id,
            ReviewOptions {
                reviewer: &actor,
                reviewer_user_id: Some(reviewer),
                policy: Some(&policy),
                expected_updated_at,
                promote_verified: false,
            },
        )
        .expect("approve request")
    }

    fn card(&self, id: &KnowledgeCardId) -> KnowledgeCard {
        content_store::get_knowledge_card(self.database.connection(), id)
            .expect("read card")
            .expect("card exists")
    }

    fn seed_card(&self, owner: &UserId, visibility: Visibility) -> KnowledgeCard {
        let card = knowledge_card(ANATOMY, "Cells", owner, visibility);
        content_store::insert_knowledge_card(self.database.connection(), &card).expect("seed card");
        card
    }

    fn seed_resource(&self, owner: &UserId, visibility: Visibility) -> ResourceId {
        let resource = Resource {
            id: ResourceId::generate(),
            kind: ResourceKind::Pdf,
            title: "Handout".to_owned(),
            sha256: ContentHash::from_bytes(b"handout"),
            byte_size: 12,
            page_count: Some(1),
            width: None,
            height: None,
            license: None,
            attribution_url: None,
            attribution_notice: None,
            sensitivity: Sensitivity::Normal,
            export_policy: ExportPolicy::Allow,
            created_at: seeded_at(),
            owner_user_id: owner.clone(),
            visibility,
        };
        content_store::upsert_resource(self.database.connection(), &resource)
            .expect("seed resource");
        resource.id
    }

    fn resource_visibility(&self, id: &ResourceId) -> Visibility {
        content_store::get_resource(self.database.connection(), id)
            .expect("read resource")
            .expect("resource exists")
            .visibility
    }
}

fn user(
    database: &Database,
    display_name: &str,
    username: &str,
    role: Role,
    now: Timestamp,
) -> UserId {
    let id = create_user(database.connection(), display_name, now).expect("user");
    insert_credential(database.connection(), &id, username, "hash", role, now).expect("credential");
    id
}

fn seeded_at() -> Timestamp {
    "2024-01-01T00:00:00.000000Z"
        .parse()
        .expect("fixed timestamp")
}

fn knowledge_card(
    subject: &str,
    title: &str,
    owner: &UserId,
    visibility: Visibility,
) -> KnowledgeCard {
    KnowledgeCard {
        id: KnowledgeCardId::generate(),
        subject: subject.to_owned(),
        topics: vec!["cells".to_owned()],
        title: title.to_owned(),
        blocks: vec![ContentBlock::Markdown {
            text: "body".to_owned(),
        }],
        anchor_ids: Vec::new(),
        status: CardStatus::Draft,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: seeded_at(),
        updated_at: seeded_at(),
        owner_user_id: owner.clone(),
        visibility,
    }
}

fn exam_set(owner: &UserId, source: &ResourceId, visibility: Visibility) -> ExamSet {
    ExamSet {
        id: ExamSetId::generate(),
        subject: LAW.to_owned(),
        title: "Midterm".to_owned(),
        source_kind: SourceKind::PastExam,
        exam_year: Some(2020),
        source_resource_id: Some(source.clone()),
        expected_questions: None,
        metadata: json!({}),
        is_complete: false,
        owner_user_id: owner.clone(),
        visibility,
    }
}

fn card_operation(card: &KnowledgeCard) -> BatchOperation {
    BatchOperation::new(
        OperationKind::KnowledgeCard,
        None,
        serde_json::to_value(card).expect("card json"),
    )
}

fn exam_set_operation(set: &ExamSet) -> BatchOperation {
    BatchOperation::new(
        OperationKind::ExamSet,
        None,
        serde_json::to_value(set).expect("exam set json"),
    )
}

#[test]
fn direct_write_applies_immediately_and_keeps_new_rows_private() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let card = knowledge_card(ANATOMY, "Cells", &author, Visibility::Private);

    let outcome = fixture.write(&author, vec![card_operation(&card)]);
    let WriteOutcome::Applied { proposal, applied } = &outcome else {
        panic!("expected a direct write, got {outcome:?}");
    };
    assert_eq!(*applied, 1);
    assert_eq!(proposal.kind, ProposalKind::Direct);
    assert_eq!(proposal.status, ProposalStatus::Approved);
    let base = proposal.base_payload.clone().expect("version record");
    assert_eq!(base["operations"].as_array().expect("operations").len(), 0);

    let stored = fixture.card(&card.id);
    assert_eq!(stored.owner_user_id, author);
    assert_eq!(stored.visibility, Visibility::Private);
}

#[test]
fn direct_write_records_the_pre_write_state_as_a_version() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let seeded = fixture.seed_card(&author, Visibility::Private);

    let mut edited = seeded.clone();
    edited.title = "Cells, revised".to_owned();
    edited.updated_at = Timestamp::now();
    let outcome = fixture.write(&author, vec![card_operation(&edited)]);
    assert!(outcome.is_applied(), "expected a direct write: {outcome:?}");

    let stored = fixture.card(&seeded.id);
    assert_eq!(stored.title, "Cells, revised");

    let versions = list_versions(
        fixture.database.connection(),
        &ProposalTarget::KnowledgeCard(seeded.id.clone()),
    )
    .expect("list versions");
    let latest = versions.first().expect("a version");
    let base = latest.base_payload.clone().expect("pre-write state");
    let operations = base["operations"].as_array().expect("operations");
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0]["data"]["title"], json!("Cells"));
}

#[test]
fn token_writes_are_stored_unchecked() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let mut card = knowledge_card(ANATOMY, "Cells", &author, Visibility::Private);
    card.verification = Verification::Verified;

    let outcome = fixture.write_as_token(&author, vec![card_operation(&card)]);
    assert!(outcome.is_applied(), "expected a direct write: {outcome:?}");
    assert_eq!(fixture.card(&card.id).verification, Verification::Unchecked);
}

#[test]
fn publishing_a_private_card_stages_a_request_with_a_public_snapshot() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let seeded = fixture.seed_card(&author, Visibility::Private);

    let mut requested = seeded.clone();
    requested.visibility = Visibility::Public;
    let outcome = fixture.write(&author, vec![card_operation(&requested)]);
    let WriteOutcome::Staged { proposal } = &outcome else {
        panic!("expected a staged publish request, got {outcome:?}");
    };
    assert_eq!(proposal.kind, ProposalKind::PublishRequest);
    assert_eq!(proposal.status, ProposalStatus::Pending);
    assert_eq!(
        proposal.payload["operations"][0]["data"]["visibility"],
        json!("public")
    );
    // Nothing was applied: the live row is still private.
    assert_eq!(fixture.card(&seeded.id).visibility, Visibility::Private);
}

#[test]
fn a_publish_request_carries_the_same_owners_private_resource() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let resource = fixture.seed_resource(&author, Visibility::Private);
    let set = exam_set(&author, &resource, Visibility::Public);

    let outcome = fixture.write(&author, vec![exam_set_operation(&set)]);
    let WriteOutcome::Staged { proposal } = &outcome else {
        panic!("expected a staged publish request, got {outcome:?}");
    };
    let operations = proposal.payload["operations"]
        .as_array()
        .expect("operations");
    let carried = operations
        .iter()
        .find(|operation| operation["op"] == json!("resource"))
        .expect("the referenced resource travels with the request");
    assert_eq!(carried["data"]["visibility"], json!("public"));

    let approved = fixture.approve(
        &fixture.admin.clone(),
        &proposal.id,
        Some(proposal.updated_at),
    );
    // The exam set and the resource it references both land in one apply.
    assert_eq!(approved.applied(), 2, "expected an apply: {approved:?}");
    assert_eq!(fixture.resource_visibility(&resource), Visibility::Public);
}

#[test]
fn a_public_write_may_not_reference_another_accounts_private_resource() {
    let mut fixture = Fixture::new();
    let other = fixture.other.clone();
    let private = fixture.seed_resource(&other, Visibility::Private);
    let author = fixture.author.clone();
    let set = exam_set(&author, &private, Visibility::Public);

    let policy = fixture.policy(&author);
    let actor = fixture.actor(&author);
    let error = submit_write(
        fixture.database.connection_mut(),
        WriteOptions {
            actor: &actor,
            user_id: Some(&author),
            policy: Some(&policy),
            token: None,
            blobs_root: None,
        },
        vec![exam_set_operation(&set)],
    )
    .expect_err("another account's private resource is invisible");
    assert!(
        error.to_string().contains("does not exist"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_private_write_may_not_reference_another_accounts_private_resource() {
    let mut fixture = Fixture::new();
    let other = fixture.other.clone();
    let private = fixture.seed_resource(&other, Visibility::Private);
    let author = fixture.author.clone();
    let set = exam_set(&author, &private, Visibility::Private);

    let policy = fixture.policy(&author);
    let actor = fixture.actor(&author);
    let error = submit_write(
        fixture.database.connection_mut(),
        WriteOptions {
            actor: &actor,
            user_id: Some(&author),
            policy: Some(&policy),
            token: None,
            blobs_root: None,
        },
        vec![exam_set_operation(&set)],
    )
    .expect_err("another account's private resource is invisible");
    assert!(
        error.to_string().contains("does not exist"),
        "unexpected error: {error}"
    );
}

#[test]
fn approving_requires_the_updated_at_the_reviewer_read() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let seeded = fixture.seed_card(&author, Visibility::Private);
    let mut requested = seeded.clone();
    requested.visibility = Visibility::Public;
    let WriteOutcome::Staged { proposal } =
        fixture.write(&author, vec![card_operation(&requested)])
    else {
        panic!("expected a staged request");
    };
    let stale: Timestamp = "2024-06-01T00:00:00.000000Z".parse().expect("timestamp");
    let admin = fixture.admin.clone();
    let outcome = fixture.approve(&admin, &proposal.id, Some(stale));
    assert!(
        matches!(outcome, ReviewOutcome::Conflict { .. }),
        "expected a conflict, got {outcome:?}"
    );
    assert_eq!(fixture.card(&seeded.id).visibility, Visibility::Private);
}

#[test]
fn the_submitting_account_cannot_review_its_own_request() {
    let mut fixture = Fixture::new();
    let admin = fixture.admin.clone();
    let seeded = fixture.seed_card(&admin, Visibility::Private);
    let mut requested = seeded.clone();
    requested.visibility = Visibility::Public;
    let WriteOutcome::Staged { proposal } = fixture.write(&admin, vec![card_operation(&requested)])
    else {
        panic!("expected a staged request");
    };
    let outcome = fixture.approve(&admin, &proposal.id, Some(proposal.updated_at));
    assert!(
        matches!(outcome, ReviewOutcome::SelfReview { .. }),
        "expected a self-review refusal, got {outcome:?}"
    );
    assert_eq!(fixture.card(&seeded.id).visibility, Visibility::Private);
}

#[test]
fn a_request_is_outdated_once_the_owner_edits_the_original() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let seeded = fixture.seed_card(&author, Visibility::Private);
    let mut requested = seeded.clone();
    requested.visibility = Visibility::Public;
    let WriteOutcome::Staged { proposal } =
        fixture.write(&author, vec![card_operation(&requested)])
    else {
        panic!("expected a staged request");
    };

    let mut edited = seeded.clone();
    edited.title = "Edited after the request".to_owned();
    edited.updated_at = Timestamp::now();
    assert!(
        fixture
            .write(&author, vec![card_operation(&edited)])
            .is_applied()
    );

    let admin = fixture.admin.clone();
    let outcome = fixture.approve(&admin, &proposal.id, Some(proposal.updated_at));
    assert!(
        matches!(outcome, ReviewOutcome::Outdated { .. }),
        "expected an outdated request, got {outcome:?}"
    );
    assert_eq!(fixture.card(&seeded.id).visibility, Visibility::Private);
    assert_eq!(fixture.card(&seeded.id).title, "Edited after the request");
}

#[test]
fn approval_publishes_the_snapshot_and_keeps_the_owner() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let seeded = fixture.seed_card(&author, Visibility::Private);
    let mut requested = seeded.clone();
    requested.visibility = Visibility::Public;
    let WriteOutcome::Staged { proposal } =
        fixture.write(&author, vec![card_operation(&requested)])
    else {
        panic!("expected a staged request");
    };
    let admin = fixture.admin.clone();
    let outcome = fixture.approve(&admin, &proposal.id, Some(proposal.updated_at));
    assert_eq!(outcome.applied(), 1, "expected an apply: {outcome:?}");

    let stored = fixture.card(&seeded.id);
    assert_eq!(stored.visibility, Visibility::Public);
    assert_eq!(stored.owner_user_id, author);
}

#[test]
fn review_disabled_publishes_a_contributor_directly_but_still_stages_a_user() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");

    let contributor = user(
        &fixture.database,
        "Contributor",
        "contributor",
        Role::Contributor,
        Timestamp::now(),
    );
    let seeded = fixture.seed_card(&contributor, Visibility::Private);
    let mut requested = seeded.clone();
    requested.visibility = Visibility::Public;
    let outcome = fixture.write(&contributor, vec![card_operation(&requested)]);
    assert!(
        outcome.is_applied(),
        "a contributor publishes without review: {outcome:?}"
    );
    assert_eq!(fixture.card(&seeded.id).visibility, Visibility::Public);

    let author = fixture.author.clone();
    let second = fixture.seed_card(&author, Visibility::Private);
    let mut requested = second.clone();
    requested.visibility = Visibility::Public;
    let outcome = fixture.write(&author, vec![card_operation(&requested)]);
    assert!(
        matches!(outcome, WriteOutcome::Staged { .. }),
        "a plain user still needs review: {outcome:?}"
    );
}

#[test]
fn private_content_is_deleted_by_its_owner_only_and_public_content_by_an_admin() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let other = fixture.other.clone();
    let private = fixture.seed_card(&author, Visibility::Private);
    let target = ProposalTarget::KnowledgeCard(private.id.clone());

    let other_policy = fixture.policy(&other);
    let refused =
        delete_entity(fixture.database.connection_mut(), &other_policy, &target).expect("delete");
    assert_eq!(refused, DeleteOutcome::Forbidden);
    assert!(
        content_store::get_knowledge_card(fixture.database.connection(), &private.id)
            .expect("read")
            .is_some()
    );

    let author_policy = fixture.policy(&author);
    let deleted =
        delete_entity(fixture.database.connection_mut(), &author_policy, &target).expect("delete");
    assert_eq!(deleted, DeleteOutcome::Deleted);
    assert!(
        content_store::get_knowledge_card(fixture.database.connection(), &private.id)
            .expect("read")
            .is_none()
    );

    let public = fixture.seed_card(&author, Visibility::Public);
    let public_target = ProposalTarget::KnowledgeCard(public.id.clone());
    let author_policy = fixture.policy(&author);
    let refused = delete_entity(
        fixture.database.connection_mut(),
        &author_policy,
        &public_target,
    )
    .expect("delete");
    assert_eq!(refused, DeleteOutcome::Forbidden);

    let admin_policy = fixture.policy(&fixture.admin.clone());
    let deleted = delete_entity(
        fixture.database.connection_mut(),
        &admin_policy,
        &public_target,
    )
    .expect("delete");
    assert_eq!(deleted, DeleteOutcome::Deleted);
}

#[test]
fn only_an_admin_rewinds_a_version_and_the_rewind_is_a_new_direct_write() {
    let mut fixture = Fixture::new();
    let author = fixture.author.clone();
    let seeded = fixture.seed_card(&author, Visibility::Private);
    let mut edited = seeded.clone();
    edited.title = "Cells, revised".to_owned();
    edited.updated_at = Timestamp::now();
    assert!(
        fixture
            .write(&author, vec![card_operation(&edited)])
            .is_applied()
    );

    let versions = list_versions(
        fixture.database.connection(),
        &ProposalTarget::KnowledgeCard(seeded.id.clone()),
    )
    .expect("list versions");
    let version = versions.first().expect("a version").id.clone();

    let author_policy = fixture.policy(&author);
    let refused = restore_version(fixture.database.connection_mut(), &author_policy, &version)
        .expect("rewind");
    assert!(matches!(refused, RestoreOutcome::Forbidden));

    let admin_policy = fixture.policy(&fixture.admin.clone());
    let restored = restore_version(fixture.database.connection_mut(), &admin_policy, &version)
        .expect("rewind");
    let RestoreOutcome::Restored { proposal, applied } = &restored else {
        panic!("expected a rewind, got {restored:?}");
    };
    assert_eq!(*applied, 1);
    assert_eq!(proposal.kind, ProposalKind::Direct);
    assert_eq!(fixture.card(&seeded.id).title, "Cells");

    let versions = list_versions(
        fixture.database.connection(),
        &ProposalTarget::KnowledgeCard(seeded.id.clone()),
    )
    .expect("list versions");
    assert_eq!(versions.len(), 2, "the rewind records its own version");
    assert_eq!(
        versions[0].review_note.as_deref(),
        Some(reinforce_core::proposal::RESTORE_NOTE)
    );
}
