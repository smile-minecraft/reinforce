use std::collections::BTreeSet;

use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::{
    AgentPermission, Role, ScopeKind, ScopeRole, create_user, insert_credential, upsert_user_grant,
};
use reinforce_core::content::ContentBlock;
use reinforce_core::primitives::{
    CardStatus, ExportPolicy, KnowledgeCardId, ProposalStatus, ResourceKind, Sensitivity,
    Verification,
};
use reinforce_core::proposal::{
    AgentReviewDecision, AgentReviewOutcome, AgentReviewParams, AgentTokenIdentity,
    AutoSubmitOutcome, BatchOperation, OperationKind, PublishProposalOutcome, StoredOperation,
    publish_pending_proposal_for_user, review_proposal_as_agent,
    submit_batch_with_optional_publish,
};
use reinforce_core::validation::Actor;
use reinforce_core::{
    ContentHash, Database, KnowledgeCard, Resource, Timestamp, UserId, content_store,
    settings_store, subject_groups_store,
};
use rusqlite::params;
use serde_json::{Value, json};

struct Fixture {
    database: Database,
    owner: UserId,
    /// A reviewer whose only reviewer grant is on the Medicine group, so law
    /// stays out of reach.
    reviewer: UserId,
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
        let owner = create_user(database.connection(), "owner", now).expect("owner user");
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Owner,
            now,
        )
        .expect("owner credential");
        let medicine = subject_groups_store::create_subject_group(
            database.connection(),
            None,
            "Medicine",
            &[ANATOMY.to_owned()],
            0,
            now,
        )
        .expect("subject group");
        subject_groups_store::create_subject_group(
            database.connection(),
            None,
            "Law",
            &[LAW.to_owned()],
            0,
            now,
        )
        .expect("subject group");
        let reviewer = create_user(database.connection(), "reviewer", now).expect("reviewer user");
        insert_credential(
            database.connection(),
            &reviewer,
            "reviewer",
            "hash",
            Role::None,
            now,
        )
        .expect("reviewer credential");
        upsert_user_grant(
            database.connection(),
            &reviewer,
            ScopeKind::SubjectGroup,
            &medicine.id.as_str(),
            ScopeRole::Reviewer,
            None,
            now,
        )
        .expect("reviewer grant");
        Self {
            database,
            owner,
            reviewer,
        }
    }

    fn policy(&self, user: &UserId, permissions: &[AgentPermission]) -> AccessPolicy {
        AccessPolicy::resolve(
            self.database.connection(),
            user,
            Some(tokens(permissions)),
            None,
        )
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
            AgentPermission::Propose,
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
            AgentPermission::Propose,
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
            AgentPermission::Propose,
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
    fixture
        .database
        .connection()
        .execute(
            "DELETE FROM user_scope_grants WHERE user_id = ?1",
            params![fixture.reviewer],
        )
        .expect("demote");
    let entity = card(ANATOMY, "Demoted Holder", Verification::Unchecked);
    let outcome = fixture.submit_as_token(
        fixture.reviewer.clone(),
        &[
            AgentPermission::Read,
            AgentPermission::Propose,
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
fn a_subject_capped_token_cannot_publish_outside_its_cap() {
    let fixture = Fixture::new();
    let group = subject_groups_store::list_subject_groups(fixture.database.connection())
        .expect("groups")
        .into_iter()
        .find(|group| group.name == "Medicine")
        .expect("medicine group");
    let policy = AccessPolicy::resolve(
        fixture.database.connection(),
        &fixture.reviewer,
        Some(tokens(&[
            AgentPermission::Read,
            AgentPermission::Propose,
            AgentPermission::Publish,
        ])),
        Some(&group.id),
    )
    .expect("resolve")
    .expect("policy");
    let entity = card(LAW, "Outside The Cap", Verification::Unchecked);
    let operations = stored(&[card_operation(&entity)]);
    assert!(
        !policy
            .can_publish_stored_operations_with_db(fixture.database.connection(), &operations)
            .expect("publish check")
    );
}

#[test]
fn overwriting_another_subjects_card_is_never_publishable() {
    let fixture = Fixture::new();
    let existing = card(LAW, "Existing Law Card", Verification::Unchecked);
    content_store::insert_knowledge_card(fixture.database.connection(), &existing).expect("insert");
    let mut hijack = existing.clone();
    hijack.title = "Hijacked".to_owned();
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Propose,
            AgentPermission::Publish,
        ],
    );
    assert!(
        !policy
            .can_publish_stored_operations_with_db(
                fixture.database.connection(),
                &stored(&[card_operation(&hijack)])
            )
            .expect("publish check"),
        "a reviewer of anatomy cannot publish an overwrite of a law card"
    );
}

#[test]
fn changing_the_subject_of_an_existing_card_is_never_publishable() {
    let fixture = Fixture::new();
    let existing = card(LAW, "Existing Law Card", Verification::Unchecked);
    content_store::insert_knowledge_card(fixture.database.connection(), &existing).expect("insert");
    let mut moved = existing.clone();
    moved.subject = ANATOMY.to_owned();
    let policy = fixture.policy(
        &fixture.reviewer,
        &[
            AgentPermission::Read,
            AgentPermission::Propose,
            AgentPermission::Publish,
        ],
    );
    assert!(
        !policy
            .can_publish_stored_operations_with_db(
                fixture.database.connection(),
                &stored(&[card_operation(&moved)])
            )
            .expect("publish check"),
        "the original law subject keeps the overwrite out of reach"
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
            AgentPermission::Propose,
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
            AgentPermission::Propose,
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
            AgentPermission::Propose,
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
        &[AgentPermission::Read, AgentPermission::Propose],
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
            AgentPermission::Propose,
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
        &[AgentPermission::Read, AgentPermission::Propose],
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
        &[AgentPermission::Read, AgentPermission::Propose],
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
        &[AgentPermission::Read, AgentPermission::Propose],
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
            AgentPermission::Propose,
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
fn a_reviewer_capped_to_another_group_cannot_review() {
    let mut fixture = Fixture::new();
    let entity = card(LAW, "Law Only", Verification::Unchecked);
    let proposal_id = pending_proposal(&mut fixture, &entity);
    let proposal = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read")
        .expect("proposal");
    let group = subject_groups_store::list_subject_groups(fixture.database.connection())
        .expect("groups")
        .into_iter()
        .find(|group| group.name == "Medicine")
        .expect("medicine group");
    let policy = AccessPolicy::resolve(
        fixture.database.connection(),
        &fixture.owner,
        Some(tokens(&[AgentPermission::Read, AgentPermission::Review])),
        Some(&group.id),
    )
    .expect("resolve")
    .expect("policy");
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
fn an_owner_token_never_counts_as_the_interactive_owner() {
    let fixture = Fixture::new();
    let policy = fixture.policy(
        &fixture.owner,
        &[AgentPermission::Read, AgentPermission::Review],
    );
    assert!(!policy.is_owner(), "a bearer token is always restricted");
    assert!(policy.is_owner_account());
    let owner_session = AccessPolicy::owner(fixture.owner.clone());
    assert!(owner_session.is_owner());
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
fn a_review_token_cannot_release_media_its_holder_cannot_open() {
    let mut fixture = Fixture::new();
    let submitter = fixture.owner.clone();
    let proposal = proposal_with_restricted_image(&mut fixture, &submitter);
    let permissions = [AgentPermission::Read, AgentPermission::Review];

    let policy = fixture.policy(&fixture.reviewer, &permissions);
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
    assert!(matches!(outcome, AgentReviewOutcome::Ineligible { .. }));

    // Same proposal, now from someone other than the owner: an owner's token
    // can open the file and may approve.
    fixture
        .database
        .connection()
        .execute(
            "UPDATE proposals SET submitted_by_user_id = ?1 WHERE id = ?2",
            params![fixture.reviewer, proposal.id],
        )
        .expect("reassign");
    let policy = fixture.policy(&fixture.owner, &permissions);
    let outcome = review_proposal_as_agent(
        fixture.database.connection_mut(),
        review_params(
            AgentReviewDecision::Approve,
            &policy,
            &fixture.owner,
            &proposal.id,
            proposal.updated_at,
            None,
        ),
    )
    .expect("review");
    assert!(matches!(outcome, AgentReviewOutcome::Approved { .. }));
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
            AgentPermission::Propose,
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
