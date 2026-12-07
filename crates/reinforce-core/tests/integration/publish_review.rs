use std::collections::BTreeSet;

use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::{
    AgentPermission, Role, create_user, insert_credential, update_account_role,
};
use reinforce_core::content::ContentBlock;
use reinforce_core::primitives::{
    CardStatus, ExportPolicy, KnowledgeCardId, ProposalStatus, ResourceKind, Sensitivity,
    Verification,
};
use reinforce_core::proposal::{
    AgentReviewDecision, AgentReviewOutcome, AgentReviewParams, AgentTokenIdentity,
    ApprovalOptions, ApprovalOutcome, AutoSubmitOutcome, BatchOperation, OperationKind,
    PublishProposalOutcome, StoredOperation, SubmitOutcome, approve_batch,
    publish_pending_proposal_for_user, review_proposal_as_agent, submit_batch_for_user,
    submit_batch_with_optional_publish,
};
use reinforce_core::validation::Actor;
use reinforce_core::{
    ContentHash, Database, KnowledgeCard, Resource, Timestamp, UserId, content_store,
    settings_store,
};
use rusqlite::params;
use serde_json::{Value, json};

struct Fixture {
    database: Database,
    owner: UserId,
    /// A contributor: review rights are site-wide in the v2 model.
    reviewer: UserId,
}

fn test_owner_id() -> UserId {
    "01900000-0000-7000-8000-000000000901"
        .parse()
        .expect("static test owner id")
}

const ANATOMY: &str = "anatomy";
const LAW: &str = "law";

fn tokens(permissions: &[AgentPermission]) -> BTreeSet<AgentPermission> {
    permissions.iter().copied().collect()
}

impl Fixture {
    fn new() -> Self {
        let database = Database::open_in_memory().expect("open database");
        let now = Timestamp::now();
        let owner = test_owner_id();
        reinforce_core::study_store::insert_user(
            database.connection(),
            &reinforce_core::User {
                id: owner.clone(),
                display_name: "owner".to_owned(),
                created_at: now,
            },
        )
        .expect("owner user");
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Admin,
            now,
        )
        .expect("owner credential");
        let reviewer = create_user(database.connection(), "reviewer", now).expect("reviewer user");
        insert_credential(
            database.connection(),
            &reviewer,
            "reviewer",
            "hash",
            Role::Contributor,
            now,
        )
        .expect("reviewer credential");
        Self {
            database,
            owner,
            reviewer,
        }
    }

    fn policy(&self, user: &UserId, permissions: &[AgentPermission]) -> AccessPolicy {
        AccessPolicy::resolve(self.database.connection(), user, Some(tokens(permissions)))
            .expect("resolve policy")
            .expect("policy exists")
    }

    /// The reviewing token.
    fn identity() -> AgentTokenIdentity {
        AgentTokenIdentity {
            token_id: "token-1".to_owned(),
            name: "reviewer-bot".to_owned(),
        }
    }

    /// The contributing token, distinct from the reviewer so a proposal is not
    /// blocked by the self-review rule unless a test asks for it.
    fn submitter_identity() -> AgentTokenIdentity {
        AgentTokenIdentity {
            token_id: "token-submit".to_owned(),
            name: "submitter-bot".to_owned(),
        }
    }

    fn submit_as_token(
        &mut self,
        user: UserId,
        permissions: &[AgentPermission],
        operations: Vec<BatchOperation>,
    ) -> AutoSubmitOutcome {
        self.submit_with(user, permissions, operations, Self::submitter_identity())
    }

    fn submit_with(
        &mut self,
        user: UserId,
        permissions: &[AgentPermission],
        operations: Vec<BatchOperation>,
        identity: AgentTokenIdentity,
    ) -> AutoSubmitOutcome {
        let policy = self.policy(&user, permissions);
        submit_batch_with_optional_publish(
            self.database.connection_mut(),
            Actor::Agent {
                name: identity.name.clone(),
            },
            Some(user),
            operations,
            Some(&policy),
            Some(&identity),
        )
        .expect("submit batch")
    }
}

fn card(subject: &str, title: &str, verification: Verification) -> KnowledgeCard {
    let now = Timestamp::now();
    KnowledgeCard {
        id: KnowledgeCardId::generate(),
        subject: subject.to_owned(),
        topics: vec![],
        title: title.to_owned(),
        blocks: vec![ContentBlock::Markdown {
            text: "body".to_owned(),
        }],
        anchor_ids: vec![],
        status: CardStatus::Draft,
        verification,
        unsure_count: 0,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

fn card_operation(entity: &KnowledgeCard) -> BatchOperation {
    BatchOperation::from_entity(OperationKind::KnowledgeCard, None, entity).expect("operation")
}

fn resource(tag: &str) -> Resource {
    Resource {
        id: reinforce_core::ResourceId::generate(),
        kind: ResourceKind::Image,
        title: tag.to_owned(),
        sha256: ContentHash::from_bytes(tag.as_bytes()),
        byte_size: 42,
        page_count: None,
        width: None,
        height: None,
        license: None,
        attribution_url: None,
        attribution_notice: None,
        sensitivity: Sensitivity::Restricted,
        export_policy: ExportPolicy::OwnerOnly,
        created_at: Timestamp::now(),
        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Private,
    }
}

fn stored(operations: &[BatchOperation]) -> Vec<StoredOperation> {
    operations
        .iter()
        .map(|operation| StoredOperation {
            op: operation.kind(),
            temp_ref: operation.temp_ref().map(str::to_owned),
            id: operation
                .data()
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            data: operation.data().clone(),
        })
        .collect()
}

fn review_params<'a>(
    decision: AgentReviewDecision,
    policy: &'a AccessPolicy,
    holder: &'a UserId,
    proposal_id: &'a reinforce_core::ProposalId,
    expected: Timestamp,
    note: Option<&'a str>,
) -> AgentReviewParams<'a> {
    AgentReviewParams {
        decision,
        proposal_id,
        token_id: "token-1",
        token_name: "reviewer-bot",
        holder_user_id: holder,
        policy,
        expected_updated_at: expected,
        note,
    }
}

#[test]
fn direct_publish_applies_when_review_is_off() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let entity = card(ANATOMY, "Published Straight Away", Verification::Verified);
    let id = entity.id.clone();
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Upload,
            AgentPermission::Publish,
        ],
        vec![card_operation(&entity)],
    );
    match outcome {
        AutoSubmitOutcome::Accepted {
            proposal,
            published,
            applied,
        } => {
            assert!(published, "review is off and the token may publish");
            assert_eq!(applied, 1);
            assert_eq!(proposal.status, ProposalStatus::Approved);
            assert_eq!(
                proposal.reviewed_by_token_id.as_deref(),
                Some("token-submit"),
                "the publishing token is recorded as the reviewer"
            );
            assert_eq!(proposal.reviewed_by_name.as_deref(), Some("submitter-bot"));
        }
        AutoSubmitOutcome::Rejected { errors } => panic!("unexpected rejection: {errors:?}"),
    }
    let stored = content_store::get_knowledge_card(fixture.database.connection(), &id)
        .expect("read card")
        .expect("card exists");
    assert_eq!(
        stored.verification,
        Verification::Unchecked,
        "a direct publish never arrives verified"
    );
}

#[test]
fn review_setting_off_is_required_for_a_direct_publish() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), true).expect("setting");
    let entity = card(ANATOMY, "Waits For A Human", Verification::Unchecked);
    let id = entity.id.clone();
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
        vec![card_operation(&entity)],
    );
    assert!(!outcome.is_published());
    assert!(matches!(
        outcome,
        AutoSubmitOutcome::Accepted {
            published: false,
            ..
        }
    ));
    assert!(
        content_store::get_knowledge_card(fixture.database.connection(), &id)
            .expect("read card")
            .is_none(),
        "a pending proposal must not write content"
    );
}

#[test]
fn a_token_without_publish_stays_pending_even_with_review_off() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let entity = card(ANATOMY, "No Publish Capability", Verification::Unchecked);
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Upload,
        ],
        vec![card_operation(&entity)],
    );
    assert!(!outcome.is_published());
}

#[test]
fn a_demoted_holder_loses_the_ability_to_publish() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    update_account_role(fixture.database.connection(), &fixture.reviewer, Role::User)
        .expect("demote");
    let entity = card(ANATOMY, "Demoted Holder", Verification::Unchecked);
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
        vec![card_operation(&entity)],
    );
    assert!(
        !outcome.is_published(),
        "reviewer rights are re-checked against the live account"
    );
}

#[test]
fn a_token_publishes_in_any_subject_within_its_role() {
    // Subject caps are gone: the reviewer's token publishes into law
    // exactly as into anatomy, bounded only by the live role.
    let fixture = Fixture::new();
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
    );
    let entity = card(LAW, "Any Subject", Verification::Unchecked);
    let operations = stored(&[card_operation(&entity)]);
    assert!(
        policy
            .can_publish_stored_operations_with_db(fixture.database.connection(), &operations)
            .expect("publish check")
    );
}

#[test]
fn overwriting_an_existing_card_is_publishable_by_a_reviewer() {
    // Roles are site-wide now: the contributor's publish-capable token may
    // overwrite a law card, where the old subject-scoped grant model
    // forbade it. Ownership of the row itself never transfers.
    let fixture = Fixture::new();
    let existing = card(LAW, "Existing Law Card", Verification::Unchecked);
    content_store::insert_knowledge_card(fixture.database.connection(), &existing).expect("insert");
    let mut hijack = existing.clone();
    hijack.title = "Hijacked".to_owned();
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
    );
    assert!(
        policy
            .can_publish_stored_operations_with_db(
                fixture.database.connection(),
                &stored(&[card_operation(&hijack)])
            )
            .expect("publish check"),
        "a site-wide contributor publishes overwrites in any subject"
    );
}

#[test]
fn changing_the_subject_of_an_existing_card_is_publishable_by_a_reviewer() {
    let fixture = Fixture::new();
    let existing = card(LAW, "Existing Law Card", Verification::Unchecked);
    content_store::insert_knowledge_card(fixture.database.connection(), &existing).expect("insert");
    let mut moved = existing.clone();
    moved.subject = ANATOMY.to_owned();
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
    );
    assert!(
        policy
            .can_publish_stored_operations_with_db(
                fixture.database.connection(),
                &stored(&[card_operation(&moved)])
            )
            .expect("publish check"),
        "the old subject gate is gone; the live role decides"
    );
}

#[test]
fn a_resource_matching_an_existing_sha256_is_never_publishable() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let existing = resource("paid-textbook");
    content_store::upsert_resource(fixture.database.connection(), &existing).expect("insert");
    // No id: `prepare` resolves it to the stored row through the hash, so the
    // eligibility check must not treat it as a brand new resource.
    let operation = BatchOperation::new(
        OperationKind::Resource,
        None,
        json!({
            "kind": "image",
            "title": "Different Title",
            "sha256": existing.sha256.as_str(),
            "byte_size": 42,
            "sensitivity": "normal",
            "export_policy": "allow",
            "created_at": "2026-01-01T00:00:00.000000Z"
        }),
    );
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
        vec![operation],
    );
    assert!(
        !outcome.is_published(),
        "an existing restricted resource must never be republished by hash"
    );
    let stored = content_store::get_resource(fixture.database.connection(), &existing.id)
        .expect("read resource")
        .expect("resource exists");
    assert_eq!(
        stored.export_policy,
        ExportPolicy::OwnerOnly,
        "sensitivity and export policy stay untouched"
    );
    assert_eq!(stored.sensitivity, Sensitivity::Restricted);
}

#[test]
fn publishing_a_pending_proposal_resets_verification_to_unchecked() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), true).expect("setting");
    let entity = card(ANATOMY, "Verified On Submit", Verification::Verified);
    let id = entity.id.clone();
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
        vec![card_operation(&entity)],
    );
    let proposal_id = match outcome {
        AutoSubmitOutcome::Accepted { proposal, .. } => proposal.id,
        AutoSubmitOutcome::Rejected { errors } => panic!("unexpected rejection: {errors:?}"),
    };

    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
    );
    let published = publish_pending_proposal_for_user(
        fixture.database.connection_mut(),
        &proposal_id,
        &fixture.reviewer,
        Some(&policy),
        Some(&Fixture::identity()),
    )
    .expect("publish");
    match published {
        PublishProposalOutcome::Published { proposal, applied } => {
            assert_eq!(applied, 1);
            assert_eq!(proposal.status, ProposalStatus::Approved);
            assert_eq!(proposal.reviewed_by_token_id.as_deref(), Some("token-1"));
        }
        other => panic!("expected a publish, got {other:?}"),
    }
    let stored = content_store::get_knowledge_card(fixture.database.connection(), &id)
        .expect("read card")
        .expect("card exists");
    assert_eq!(stored.verification, Verification::Unchecked);
}

#[test]
fn a_pending_proposal_from_another_user_is_left_alone() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let entity = card(ANATOMY, "Someone Else", Verification::Unchecked);
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[AgentPermission::Read, AgentPermission::Write],
        vec![card_operation(&entity)],
    );
    let proposal_id = match outcome {
        AutoSubmitOutcome::Accepted { proposal, .. } => proposal.id,
        AutoSubmitOutcome::Rejected { errors } => panic!("unexpected rejection: {errors:?}"),
    };
    let policy = fixture.policy(
        &fixture.owner,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
    );
    let outcome = publish_pending_proposal_for_user(
        fixture.database.connection_mut(),
        &proposal_id,
        &fixture.owner,
        Some(&policy),
        Some(&Fixture::identity()),
    )
    .expect("publish");
    assert!(matches!(outcome, PublishProposalOutcome::NotOwned { .. }));
}

fn pending_proposal(fixture: &mut Fixture, entity: &KnowledgeCard) -> reinforce_core::ProposalId {
    settings_store::set_review_required(fixture.database.connection(), true).expect("setting");
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[AgentPermission::Read, AgentPermission::Write],
        vec![card_operation(entity)],
    );
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    match outcome {
        AutoSubmitOutcome::Accepted { proposal, .. } => proposal.id,
        AutoSubmitOutcome::Rejected { errors } => panic!("unexpected rejection: {errors:?}"),
    }
}

#[test]
fn an_authorized_token_approves_and_the_result_stays_unchecked() {
    let mut fixture = Fixture::new();
    let entity = card(ANATOMY, "Reviewed By Token", Verification::Verified);
    let id = entity.id.clone();
    let proposal_id = pending_proposal(&mut fixture, &entity);
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.owner,
            &proposal_id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    match outcome {
        AgentReviewOutcome::Approved { proposal, applied } => {
            assert_eq!(applied, 1);
            assert_eq!(proposal.status, ProposalStatus::Approved);
            assert_eq!(proposal.reviewed_by_token_id.as_deref(), Some("token-1"));
        }
        other => panic!("expected approval, got {other:?}"),
    }
    let stored = content_store::get_knowledge_card(fixture.database.connection(), &id)
        .expect("read card")
        .expect("card exists");
    assert_eq!(
        stored.verification,
        Verification::Unchecked,
        "token approval never certifies content"
    );
}

#[test]
fn a_token_that_submitted_the_proposal_cannot_review_it() {
    let mut fixture = Fixture::new();
    let entity = card(ANATOMY, "Self Reviewed", Verification::Unchecked);
    settings_store::set_review_required(fixture.database.connection(), true).expect("setting");
    let outcome = fixture.submit_with(
        fixture.reviewer.clone(),
        &[AgentPermission::Read, AgentPermission::Write],
        vec![card_operation(&entity)],
        Fixture::identity(),
    );
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let proposal_id = match outcome {
        AutoSubmitOutcome::Accepted { proposal, .. } => proposal.id,
        AutoSubmitOutcome::Rejected { errors } => panic!("unexpected rejection: {errors:?}"),
    };
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    // The ban is by account now: the submitting reviewer's own token is
    // refused even though a different token id is presented.
    let policy = fixture.policy(
        &fixture.reviewer,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.reviewer,
            &proposal_id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    assert!(matches!(outcome, AgentReviewOutcome::Ineligible { .. }));
}

#[test]
fn a_stale_expected_version_is_a_conflict_and_says_nothing_to_outsiders() {
    let mut fixture = Fixture::new();
    let entity = card(ANATOMY, "Racing Reviewers", Verification::Unchecked);
    let proposal_id = pending_proposal(&mut fixture, &entity);
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    let stale = proposal.updated_at;
    content_store::update_proposal_payload(
        fixture.database.connection(),
        &proposal_id,
        &proposal.payload,
        Timestamp::now(),
    )
    .expect("touch proposal");

    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Write],
    );
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.owner,
            &proposal_id,
            stale,
            None,
        ),
    )
    .expect("review");
    assert!(
        matches!(outcome, AgentReviewOutcome::Ineligible { .. }),
        "eligibility is decided before the version check so a stale id cannot leak content"
    );

    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.owner,
            &proposal_id,
            stale,
            None,
        ),
    )
    .expect("review");
    match outcome {
        AgentReviewOutcome::Conflict { proposal } => {
            assert_eq!(proposal.id, proposal_id);
        }
        other => panic!("expected a conflict, got {other:?}"),
    }
}

#[test]
fn rejecting_requires_a_note_and_records_the_token() {
    let mut fixture = Fixture::new();
    let entity = card(ANATOMY, "Needs Work", Verification::Unchecked);
    let proposal_id = pending_proposal(&mut fixture, &entity);
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    let error = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Reject,
            &policy,
            &fixture.owner,
            &proposal_id,
            proposal.updated_at,
            Some("   "),
        ),
    )
    .expect_err("blank note");
    assert!(matches!(
        error,
        reinforce_core::Error::InvalidValue("note", _)
    ));

    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Reject,
            &policy,
            &fixture.owner,
            &proposal_id,
            proposal.updated_at,
            Some("cites the wrong page"),
        ),
    )
    .expect("review");
    match outcome {
        AgentReviewOutcome::Rejected { proposal } => {
            assert_eq!(proposal.status, ProposalStatus::Rejected);
            assert_eq!(
                proposal.review_note.as_deref(),
                Some("cites the wrong page")
            );
            assert_eq!(proposal.reviewed_by_token_id.as_deref(), Some("token-1"));
            assert_eq!(proposal.reviewed_by_user_id.as_ref(), Some(&fixture.owner));
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
}

#[test]
fn a_token_without_the_review_capability_cannot_review() {
    let mut fixture = Fixture::new();
    let entity = card(ANATOMY, "No Review Capability", Verification::Unchecked);
    let proposal_id = pending_proposal(&mut fixture, &entity);
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    let policy = fixture.policy(
        &fixture.owner,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Upload,
        ],
    );
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.owner,
            &proposal_id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    assert!(matches!(outcome, AgentReviewOutcome::Ineligible { .. }));
}

#[test]
fn a_reviewer_token_reviews_in_any_subject() {
    let mut fixture = Fixture::new();
    let entity = card(LAW, "Law Only", Verification::Unchecked);
    let proposal_id = pending_proposal(&mut fixture, &entity);
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    // The proposal was submitted by the reviewer, so an owner's token
    // (a different account) performs the approval.
    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.owner,
            &proposal_id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    assert!(matches!(outcome, AgentReviewOutcome::Approved { .. }));
}

#[test]
fn an_admin_token_is_not_an_admin_session() {
    let fixture = Fixture::new();
    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    assert!(
        !policy.is_admin_session(),
        "a bearer token is always restricted"
    );
    assert!(
        !policy.can_manage_system(),
        "no admin permission was checked"
    );
    let full_admin_token = fixture.policy(
        &fixture.owner,
        &[
            AgentPermission::Read,
            AgentPermission::Review,
            AgentPermission::Admin,
        ],
    );
    assert!(
        full_admin_token.can_manage_system(),
        "a fully checked admin token equals the admin"
    );
    let admin_session = AccessPolicy::owner(fixture.owner.clone());
    assert!(admin_session.is_admin_session());
    assert!(admin_session.can_manage_system());
}

/// A pending proposal whose card shows a file the reviewer cannot open.
fn proposal_with_restricted_image(
    fixture: &mut Fixture,
    submitter: &UserId,
) -> reinforce_core::Proposal {
    let file = resource("restricted-scan");
    content_store::upsert_resource(fixture.database.connection(), &file).expect("resource");
    let mut entity = card(ANATOMY, "Shows A Restricted File", Verification::Unchecked);
    entity.blocks = vec![ContentBlock::Image {
        resource_id: file.id,
        alt: String::new(),
        caption: None,
    }];
    let outcome = reinforce_core::submit_batch_for_user(
        fixture.database.connection_mut(),
        Actor::Agent {
            name: "submitter-bot".to_owned(),
        },
        Some(submitter.clone()),
        vec![card_operation(&entity)],
    )
    .expect("submit");
    match outcome {
        reinforce_core::SubmitOutcome::Accepted { proposal } => *proposal,
        reinforce_core::SubmitOutcome::Rejected { errors } => panic!("rejected: {errors:?}"),
    }
}

#[test]
fn a_review_token_only_opens_the_submitters_own_upload() {
    let mut fixture = Fixture::new();
    let submitter = fixture.owner.clone();
    let proposal = proposal_with_restricted_image(&mut fixture, &submitter);
    let permissions = [AgentPermission::Read, AgentPermission::Review];
    let policy = fixture.policy(&fixture.reviewer, &permissions);

    // A card re-pointed at a third account's private file is not reviewable:
    // the exception covers the submitter's own upload, so the reviewer cannot
    // open this one and nothing is written.
    let stranger =
        create_user(fixture.database.connection(), "stranger", Timestamp::now()).expect("stranger");
    insert_credential(
        fixture.database.connection(),
        &stranger,
        "stranger",
        "hash",
        Role::User,
        Timestamp::now(),
    )
    .expect("stranger credential");
    let foreign = resource("stranger-scan");
    content_store::upsert_resource(fixture.database.connection(), &foreign).expect("resource");
    fixture
        .database
        .connection()
        .execute(
            "UPDATE resources SET owner_user_id = ?1 WHERE id = ?2",
            params![stranger, foreign.id],
        )
        .expect("hand the file to the stranger");
    let mut tampered = proposal.payload.clone();
    repoint_image_resource(&mut tampered, &foreign.id);
    content_store::update_proposal_payload(
        fixture.database.connection(),
        &proposal.id,
        &tampered,
        proposal.updated_at,
    )
    .expect("re-point the staged card");
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.reviewer,
            &proposal.id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    assert!(
        matches!(outcome, AgentReviewOutcome::Ineligible { .. }),
        "a stranger's private file is not reviewable, got {outcome:?}"
    );
    let file = content_store::get_resource(fixture.database.connection(), &foreign.id)
        .expect("read resource")
        .expect("resource exists");
    assert_eq!(file.visibility, reinforce_core::Visibility::Private);

    // The submitter's own upload belongs to the pending request, so the
    // reviewer may inspect it and approval publishes the card and the file
    // together.
    content_store::update_proposal_payload(
        fixture.database.connection(),
        &proposal.id,
        &proposal.payload,
        proposal.updated_at,
    )
    .expect("restore the staged card");
    let file_id = image_resource_of(&proposal);
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.reviewer,
            &proposal.id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    assert!(
        matches!(outcome, AgentReviewOutcome::Approved { .. }),
        "the submitter's own upload rides along, got {outcome:?}"
    );
    let file = content_store::get_resource(fixture.database.connection(), &file_id)
        .expect("read resource")
        .expect("resource exists");
    assert_eq!(file.visibility, reinforce_core::Visibility::Public);
}

/// Re-points every image block at `resource_id`.
fn repoint_image_resource(value: &mut Value, resource_id: &reinforce_core::ResourceId) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("image") {
                map.insert("resource_id".to_owned(), json!(resource_id));
                return;
            }
            for child in map.values_mut() {
                repoint_image_resource(child, resource_id);
            }
        }
        Value::Array(items) => {
            for child in items {
                repoint_image_resource(child, resource_id);
            }
        }
        _ => {}
    }
}

fn image_resource_of(proposal: &reinforce_core::Proposal) -> reinforce_core::ResourceId {
    fn find(value: &Value) -> Option<&str> {
        match value {
            Value::Object(map) => {
                if map.get("type").and_then(Value::as_str) == Some("image") {
                    return map.get("resource_id").and_then(Value::as_str);
                }
                map.values().find_map(find)
            }
            Value::Array(items) => items.iter().find_map(find),
            _ => None,
        }
    }
    find(&proposal.payload)
        .expect("image block")
        .parse()
        .expect("resource id")
}

#[test]
fn applied_content_is_public_whatever_the_payload_claims() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let mut entity = card(ANATOMY, "Claims To Be Private", Verification::Unchecked);
    entity.visibility = reinforce_core::Visibility::Private;
    let id = entity.id.clone();
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
        vec![card_operation(&entity)],
    );
    assert!(outcome.is_published());
    let stored = content_store::get_knowledge_card(fixture.database.connection(), &id)
        .expect("read card")
        .expect("card exists");
    assert_eq!(
        stored.visibility,
        reinforce_core::Visibility::Public,
        "private writes are not open yet, so a payload cannot create a private row"
    );
}

#[test]
fn a_payload_staged_before_the_visibility_gate_still_writes_public() {
    let mut fixture = Fixture::new();
    let entity = card(ANATOMY, "Staged Before The Gate", Verification::Unchecked);
    let id = entity.id.clone();
    let outcome = submit_batch_for_user(
        fixture.database.connection_mut(),
        Actor::Agent {
            name: "submitter-bot".to_owned(),
        },
        Some(fixture.reviewer.clone()),
        vec![card_operation(&entity)],
    )
    .expect("submit batch");
    let SubmitOutcome::Accepted { proposal } = outcome else {
        panic!("a valid card is staged, got {outcome:?}");
    };

    // A proposal stored before the gate still claims `private`; approval is
    // then the last place that can stop a private row from being written.
    let mut payload = proposal.payload.clone();
    payload["operations"][0]["data"]["visibility"] = json!("private");
    content_store::update_proposal_payload(
        fixture.database.connection(),
        &proposal.id,
        &payload,
        proposal.updated_at,
    )
    .expect("rewrite the staged payload");

    let outcome = approve_batch(
        fixture.database.connection_mut(),
        &proposal.id,
        ApprovalOptions {
            reviewer: Actor::Owner,
            promote_verified: false,
        },
    )
    .expect("approve");
    assert!(
        matches!(outcome, ApprovalOutcome::Applied { .. }),
        "the staged card applies, got {outcome:?}"
    );

    let stored = content_store::get_knowledge_card(fixture.database.connection(), &id)
        .expect("read card")
        .expect("card exists");
    assert_eq!(
        stored.visibility,
        reinforce_core::Visibility::Public,
        "an approved row is public whatever the stored payload claims"
    );
}

#[test]
fn publishing_a_pending_proposal_rechecks_its_media() {
    let mut fixture = Fixture::new();
    settings_store::set_review_required(fixture.database.connection(), false).expect("setting");
    let submitter = fixture.reviewer.clone();
    let proposal = proposal_with_restricted_image(&mut fixture, &submitter);
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Write,
            AgentPermission::Publish,
        ],
    );
    let outcome = publish_pending_proposal_for_user(
        fixture.database.connection_mut(),
        &proposal.id,
        &fixture.reviewer,
        Some(&policy),
        Some(&Fixture::identity()),
    )
    .expect("publish");
    assert!(matches!(outcome, PublishProposalOutcome::Pending { .. }));
}
