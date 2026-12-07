//! Revision of an already published entity.
//!
//! Every test seeds a live row, revises it through
//! [`revise_published_entity`] and asserts against the database rather than
//! against the returned value, so the coverage is the stored outcome.

use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::{Role, create_user, insert_credential};
use reinforce_core::content::{
    ContentBlock, Edge, EdgeEndpoint, ExamSet, KnowledgeCard, Note, QuestionCard, QuestionGroup,
    QuestionOption,
};
use reinforce_core::primitives::{
    AnswerSourceKind, CardStatus, EdgeId, EdgeType, ExamSetId, ExportPolicy, GradingMode,
    KnowledgeCardId, NoteId, ProposalStatus, QuestionCardId, QuestionGroupId, QuestionType,
    ResourceKind, Sensitivity, SourceKind, UserId, Verification, Visibility,
};
use reinforce_core::proposal::{
    ExpectedUpdatedAtIssue, PublishedEntityRef, ReviseEntityOptions, ReviseEntityOutcome,
    revise_published_entity,
};
use reinforce_core::validation::{Actor, ValidationRule};
use reinforce_core::{ContentHash, Database, Resource, ResourceId, Timestamp, content_store};
use serde_json::{Value, json};

const ANATOMY: &str = "anatomy";
const LAW: &str = "law";

struct Fixture {
    database: Database,
    owner: UserId,
    /// Contributor standing: may stage revisions and publish them.
    contributor: UserId,
    /// Also contributor standing (roles are site-wide in v2).
    reviewer: UserId,
    /// Plain user: the legacy engine gates staging behind contributor
    /// standing, so nothing can be submitted.
    member: UserId,
}

fn test_owner_id() -> UserId {
    "01900000-0000-7000-8000-000000000901"
        .parse()
        .expect("static test owner id")
}

impl Fixture {
    fn new() -> Self {
        let database = Database::open_in_memory().expect("open database");
        let now = Timestamp::now();
        // The seeded entity helpers stamp this fixed account as owner.
        let owner = test_owner_id();
        reinforce_core::study_store::insert_user(
            database.connection(),
            &reinforce_core::User {
                id: owner.clone(),
                display_name: "Owner".to_owned(),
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
        let contributor = user(
            &database,
            "Contributor",
            "contributor",
            Role::Contributor,
            now,
        );
        let reviewer = user(&database, "Reviewer", "reviewer", Role::Contributor, now);
        let member = user(&database, "Member", "member", Role::User, now);
        Self {
            database,
            owner,
            contributor,
            reviewer,
            member,
        }
    }

    fn policy(&self, user: &UserId) -> AccessPolicy {
        AccessPolicy::resolve(self.database.connection(), user, None)
            .expect("resolve policy")
            .expect("policy exists")
    }

    fn seed_card(&self, card: &KnowledgeCard) {
        content_store::insert_knowledge_card(self.database.connection(), card).expect("seed card");
    }

    fn card(&self, id: &KnowledgeCardId) -> KnowledgeCard {
        content_store::get_knowledge_card(self.database.connection(), id)
            .expect("read card")
            .expect("card exists")
    }

    /// Revises `target` as `user` and returns the outcome.
    fn revise(
        &mut self,
        user: UserId,
        publish_now: bool,
        expected_updated_at: Option<Timestamp>,
        target: &PublishedEntityRef,
        data: Value,
    ) -> ReviseEntityOutcome {
        let policy = self.policy(&user);
        let actor = if policy.is_admin_session() {
            Actor::Owner
        } else {
            Actor::Agent {
                name: format!("user:{user}"),
            }
        };
        let reviewer_name = format!("user:{user}");
        revise_published_entity(
            self.database.connection_mut(),
            ReviseEntityOptions {
                actor: &actor,
                user_id: &user,
                reviewer_name: &reviewer_name,
                policy: &policy,
                publish_now,
                expected_updated_at,
            },
            target,
            data,
        )
        .expect("revise entity")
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

/// A fixed past instant, so a revision always produces a strictly newer
/// `updated_at` and a stale expectation is unambiguous.
fn seeded_at() -> Timestamp {
    "2024-01-01T00:00:00.000000Z"
        .parse()
        .expect("fixed timestamp")
}

fn card(
    subject: &str,
    title: &str,
    status: CardStatus,
    verification: Verification,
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
        status,
        verification,
        unsure_count: 0,
        metadata: json!({}),
        created_at: seeded_at(),
        updated_at: seeded_at(),

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

fn question_card(
    subject: &str,
    exam_set_id: Option<&ExamSetId>,
    answer_source_kind: AnswerSourceKind,
) -> QuestionCard {
    QuestionCard {
        id: QuestionCardId::generate(),
        exam_set_id: exam_set_id.cloned(),
        question_group_id: None,
        question_no: None,
        subject: subject.to_owned(),
        topics: Vec::new(),
        stem_blocks: vec![ContentBlock::Markdown {
            text: "stem".to_owned(),
        }],
        explanation_blocks: Vec::new(),
        anchor_ids: Vec::new(),
        question_type: QuestionType::SingleChoice,
        grading_mode: GradingMode::Exact,
        options: vec![
            QuestionOption {
                key: "A".to_owned(),
                content: "first".to_owned(),
                explanation: None,
                linked_card_ids: Vec::new(),
            },
            QuestionOption {
                key: "B".to_owned(),
                content: "second".to_owned(),
                explanation: None,
                linked_card_ids: Vec::new(),
            },
        ],
        answer: Vec::new(),
        accepted_answers: Vec::new(),
        answer_source_kind,
        answer_basis: None,
        duplicate_question_id: None,
        status: CardStatus::Published,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: seeded_at(),
        updated_at: seeded_at(),

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

fn note(subject: &str) -> Note {
    Note {
        id: NoteId::generate(),
        subject: subject.to_owned(),
        title: "Lecture one".to_owned(),
        outline: Vec::new(),
        view_settings: json!({}),
        status: CardStatus::Published,
        created_at: seeded_at(),
        updated_at: seeded_at(),

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

fn exam_set(subject: &str, expected_questions: Option<u32>, is_complete: bool) -> ExamSet {
    ExamSet {
        id: ExamSetId::generate(),
        subject: subject.to_owned(),
        title: "Midterm".to_owned(),
        source_kind: SourceKind::PastExam,
        exam_year: Some(2020),
        source_resource_id: None,
        expected_questions,
        metadata: json!({}),
        is_complete,

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

fn question_group(exam_set_id: &ExamSetId) -> QuestionGroup {
    QuestionGroup {
        id: QuestionGroupId::generate(),
        exam_set_id: Some(exam_set_id.clone()),
        title: Some("Shared stem".to_owned()),
        shared_stem_blocks: vec![ContentBlock::Markdown {
            text: "shared".to_owned(),
        }],

        owner_user_id: test_owner_id(),
        visibility: reinforce_core::Visibility::Public,
    }
}

#[test]
fn a_staged_revision_leaves_the_row_and_its_timestamp_alone() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Original title",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    let outcome = fixture.revise(
        fixture.contributor.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Staged title" }),
    );

    let ReviseEntityOutcome::Revised {
        proposal,
        published,
        applied,
        entity,
    } = outcome
    else {
        panic!("a contributor with the right timestamp may stage a revision");
    };
    assert!(!published, "publish_now=false must not publish");
    assert_eq!(applied, 0, "a staged revision applies nothing");
    assert_eq!(proposal.status, ProposalStatus::Pending);
    assert_eq!(
        proposal.review_note, None,
        "a pending revision has not been reviewed"
    );
    assert_eq!(
        entity.get("title").and_then(Value::as_str),
        Some("Staged title"),
        "the returned entity is the merged row"
    );

    let stored = fixture.card(&id);
    assert_eq!(
        stored.title, "Original title",
        "a staged revision must not touch the live row"
    );
    assert_eq!(stored.updated_at, seeded_at());
}

#[test]
fn an_owner_publish_writes_through_and_advances_updated_at() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Before",
        CardStatus::Published,
        Verification::Verified,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    let outcome = fixture.revise(
        fixture.owner.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "After", "unsure_count": 0 }),
    );

    let ReviseEntityOutcome::Revised {
        proposal,
        published,
        applied,
        entity,
    } = outcome
    else {
        panic!("the owner may publish its own revision");
    };
    assert!(published);
    assert_eq!(applied, 1);
    assert_eq!(proposal.status, ProposalStatus::Approved);
    assert_eq!(entity.get("title").and_then(Value::as_str), Some("After"));

    let stored = fixture.card(&id);
    assert_eq!(stored.title, "After");
    assert_eq!(
        stored.verification,
        Verification::Verified,
        "the owner keeps verification"
    );
    assert!(
        stored.updated_at > seeded_at(),
        "a published revision must advance updated_at, got {}",
        stored.updated_at
    );
}

#[test]
fn echoing_the_whole_entity_cannot_rewrite_the_frozen_fields() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Keep identity",
        CardStatus::Published,
        Verification::Verified,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    // A client that loads the entity, edits one field and posts the whole thing
    // back must not be able to move the identity columns.
    let mut echoed = serde_json::to_value(&original).expect("serialize card");
    let fields = echoed.as_object_mut().expect("object");
    fields.insert("title".to_owned(), json!("Edited title"));
    fields.insert("id".to_owned(), json!(KnowledgeCardId::generate()));
    fields.insert(
        "created_at".to_owned(),
        json!("1999-09-09T00:00:00.000000Z"),
    );
    fields.insert("anchor_ids".to_owned(), json!([format!("anchor-{}", 1)]));
    fields.insert("verification".to_owned(), json!("unchecked"));
    fields.insert("unsure_count".to_owned(), json!(99));

    let outcome = fixture.revise(
        fixture.owner.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        echoed,
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Revised { .. }),
        "frozen fields are dropped, not rejected"
    );

    let stored = fixture.card(&id);
    assert_eq!(stored.title, "Edited title", "the editable field landed");
    assert_eq!(stored.id, id, "id comes from the database");
    assert_eq!(stored.created_at, seeded_at(), "created_at is frozen");
    assert!(
        stored.anchor_ids.is_empty(),
        "a client cannot attach anchors it never proved"
    );
    assert_eq!(
        stored.verification,
        Verification::Verified,
        "a client cannot change its own verification"
    );
    assert_eq!(stored.unsure_count, 0, "unsure_count is server-owned");
}

#[test]
fn a_non_owner_publish_drops_verification() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Verified by the owner",
        CardStatus::Published,
        Verification::Verified,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    let outcome = fixture.revise(
        fixture.reviewer.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Reviewed by a human" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Revised { applied: 1, .. }),
        "a reviewer may publish a revision"
    );

    let stored = fixture.card(&id);
    assert_eq!(stored.title, "Reviewed by a human");
    assert_eq!(
        stored.verification,
        Verification::Unchecked,
        "a non-owner write never keeps a verified row"
    );
}

#[test]
fn expected_updated_at_is_required_versioned_and_checked() {
    let mut fixture = Fixture::new();
    let knowledge = card(
        ANATOMY,
        "Versioned card",
        CardStatus::Published,
        Verification::Unchecked,
    );
    fixture.seed_card(&knowledge);
    let question = question_card(ANATOMY, None, AnswerSourceKind::Official);
    content_store::insert_question_card(fixture.database.connection(), &question)
        .expect("seed question");
    let note = note(ANATOMY);
    content_store::insert_note(fixture.database.connection(), &note).expect("seed note");
    let set = exam_set(ANATOMY, None, false);
    content_store::insert_exam_set(fixture.database.connection(), &set).expect("seed exam set");
    let group = question_group(&set.id);
    content_store::insert_question_group(fixture.database.connection(), &group)
        .expect("seed question group");

    for target in [
        PublishedEntityRef::KnowledgeCard(knowledge.id.clone()),
        PublishedEntityRef::QuestionCard(question.id.clone()),
        PublishedEntityRef::Note(note.id.clone()),
    ] {
        let outcome = fixture.revise(
            fixture.owner.clone(),
            true,
            None,
            &target,
            json!({ "metadata": { "touched": true } }),
        );
        assert!(
            matches!(
                outcome,
                ReviseEntityOutcome::InvalidExpectedUpdatedAt(ExpectedUpdatedAtIssue::Missing)
            ),
            "{} must require expected_updated_at, got {outcome:?}",
            target.as_str()
        );
    }

    let stale: Timestamp = "2020-05-05T00:00:00.000000Z"
        .parse()
        .expect("stale timestamp");
    let outcome = fixture.revise(
        fixture.owner.clone(),
        true,
        Some(stale),
        &PublishedEntityRef::KnowledgeCard(knowledge.id.clone()),
        json!({ "title": "Lost update" }),
    );
    match outcome {
        ReviseEntityOutcome::Conflict { current_updated_at } => {
            assert_eq!(
                current_updated_at,
                seeded_at(),
                "the conflict reports the row's current timestamp"
            );
        }
        other => panic!("a stale timestamp must conflict, got {other:?}"),
    }
    assert_eq!(
        fixture.card(&knowledge.id).title,
        "Versioned card",
        "a conflicted revision writes nothing"
    );

    for target in [
        PublishedEntityRef::ExamSet(set.id.clone()),
        PublishedEntityRef::QuestionGroup(group.id.clone()),
    ] {
        let outcome = fixture.revise(
            fixture.owner.clone(),
            true,
            Some(seeded_at()),
            &target,
            json!({ "metadata": { "touched": true } }),
        );
        assert!(
            matches!(
                outcome,
                ReviseEntityOutcome::InvalidExpectedUpdatedAt(ExpectedUpdatedAtIssue::Unsupported)
            ),
            "{} has no updated_at column, got {outcome:?}",
            target.as_str()
        );
    }
}

#[test]
fn staging_needs_contributor_and_publishing_needs_review() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Guarded",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    let outcome = fixture.revise(
        fixture.member.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Member edit" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Forbidden),
        "a member may not stage a revision, got {outcome:?}"
    );

    // Roles are site-wide now: the contributor tier also holds the
    // review capability, so publishing a revision succeeds where the
    // old scoped model forbade it.
    let outcome = fixture.revise(
        fixture.contributor.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Contributor publish" }),
    );
    assert!(
        matches!(
            outcome,
            ReviseEntityOutcome::Revised {
                published: true,
                ..
            }
        ),
        "a contributor may publish, got {outcome:?}"
    );

    assert_eq!(
        fixture.card(&id).title,
        "Contributor publish",
        "the published revision writes through"
    );
    assert!(
        content_store::list_proposals(fixture.database.connection(), ProposalStatus::Pending)
            .expect("list proposals")
            .is_empty(),
        "a published revision leaves no pending audit row"
    );
}

#[test]
fn a_direct_revision_cannot_attach_a_private_upload() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Published",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    // The contributor uploaded this file a moment ago: uploads start private,
    // and only a publish request releases them.
    let upload = Resource {
        id: ResourceId::generate(),
        kind: ResourceKind::Image,
        title: "specimen".to_owned(),
        sha256: ContentHash::from_bytes(b"specimen"),
        byte_size: 8,
        page_count: None,
        width: Some(100),
        height: Some(80),
        license: None,
        attribution_url: None,
        attribution_notice: None,
        sensitivity: Sensitivity::Restricted,
        export_policy: ExportPolicy::OwnerOnly,
        created_at: Timestamp::now(),
        owner_user_id: fixture.contributor.clone(),
        visibility: Visibility::Private,
    };
    content_store::upsert_resource(fixture.database.connection(), &upload).expect("upload");

    // A direct write is applied immediately, so this public card would hand
    // the private upload to every reader through its structural reference.
    let outcome = fixture.revise(
        fixture.contributor.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({
            "blocks": [{
                "type": "image",
                "resource_id": upload.id.clone(),
                "alt": "specimen",
                "caption": null
            }]
        }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Forbidden),
        "a direct revision may not reference a private upload, got {outcome:?}"
    );
    assert_eq!(
        fixture.card(&id).blocks,
        original.blocks,
        "the refused revision writes nothing"
    );
    let stored = content_store::get_resource(fixture.database.connection(), &upload.id)
        .expect("read resource")
        .expect("resource exists");
    assert_eq!(
        stored.visibility,
        Visibility::Private,
        "the upload stays private"
    );
}

#[test]
fn permission_is_checked_before_conflict_and_decode() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Guarded",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);
    let stale: Timestamp = "2020-05-05T00:00:00.000000Z"
        .parse()
        .expect("stale timestamp");

    let outcome = fixture.revise(
        fixture.member.clone(),
        false,
        Some(stale),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Member edit" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Forbidden),
        "a member with a stale timestamp must be forbidden first, got {outcome:?}"
    );

    let outcome = fixture.revise(
        fixture.member.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "blocks": "not an array" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Forbidden),
        "a member with an undecodable patch must be forbidden first, got {outcome:?}"
    );

    let outcome = fixture.revise(
        fixture.owner.clone(),
        false,
        Some(stale),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Owner edit" }),
    );
    assert!(
        matches!(
            outcome,
            ReviseEntityOutcome::Conflict {
                current_updated_at
            } if current_updated_at == seeded_at()
        ),
        "an allowed caller with a stale timestamp still conflicts, got {outcome:?}"
    );
    assert_eq!(fixture.card(&id).title, "Guarded");
}

#[test]
fn a_patch_may_move_an_entity_between_subjects_when_staged() {
    // Subject scoping is gone: a contributor may stage a patch moving the
    // card to another subject. The stored row keeps its subject until the
    // staged revision is reviewed and applied.
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Scoped",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);
    let now = Timestamp::now();
    let contributor = user(
        &fixture.database,
        "Scoped contributor",
        "scoped-contributor",
        Role::Contributor,
        now,
    );

    let outcome = fixture.revise(
        contributor,
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "subject": LAW, "title": "Moved" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Revised { .. }),
        "a staged cross-subject patch is allowed site-wide, got {outcome:?}"
    );
    assert_eq!(fixture.card(&id).subject, ANATOMY);
    assert_eq!(
        content_store::list_proposals(fixture.database.connection(), ProposalStatus::Pending)
            .expect("list proposals")
            .len(),
        1,
        "the staged move records one pending audit row"
    );
}

#[test]
fn an_unreadable_or_missing_entity_reports_not_found() {
    let mut fixture = Fixture::new();
    // A draft is invisible to a member, and a published card on a subject the
    // caller cannot read is invisible too; both must look like a missing row so
    // the endpoint never leaks existence.
    let draft = card(
        ANATOMY,
        "Hidden draft",
        CardStatus::Draft,
        Verification::Unchecked,
    );
    fixture.seed_card(&draft);
    let published = card(
        LAW,
        "Other subject",
        CardStatus::Published,
        Verification::Unchecked,
    );
    fixture.seed_card(&published);

    let outcome = fixture.revise(
        fixture.member.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(draft.id.clone()),
        json!({ "title": "Peek" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::NotFound),
        "a hidden draft reads as missing, got {outcome:?}"
    );

    let outcome = fixture.revise(
        fixture.member.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(KnowledgeCardId::generate()),
        json!({ "title": "Peek" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::NotFound),
        "an absent id reads as missing, got {outcome:?}"
    );

    let stated = fixture.revise(
        fixture.owner.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(published.id.clone()),
        json!({ "title": "Owner can see it" }),
    );
    assert!(
        matches!(stated, ReviseEntityOutcome::Revised { .. }),
        "the owner sees the law card, so readability is what hid the others"
    );
}

#[test]
fn a_failed_validation_rejects_without_writing() {
    let mut fixture = Fixture::new();
    let set = exam_set(ANATOMY, Some(2), false);
    content_store::insert_exam_set(fixture.database.connection(), &set).expect("seed exam set");
    let mut question = question_card(ANATOMY, Some(&set.id), AnswerSourceKind::Unanswered);
    question.question_no = Some(1);
    content_store::insert_question_card(fixture.database.connection(), &question)
        .expect("seed question");

    // An answer on a card that still claims to be unanswered breaks provenance.
    let outcome = fixture.revise(
        fixture.owner.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::QuestionCard(question.id.clone()),
        json!({ "answer": ["A"] }),
    );
    match outcome {
        ReviseEntityOutcome::Rejected { errors } => {
            assert!(
                errors
                    .errors
                    .iter()
                    .any(|error| error.rule == ValidationRule::AnswerProvenance),
                "expected an answer provenance error, got {errors:?}"
            );
        }
        other => panic!("a provenance violation must be rejected, got {other:?}"),
    }
    let stored = content_store::get_question_card(fixture.database.connection(), &question.id)
        .expect("read question")
        .expect("question exists");
    assert!(stored.answer.is_empty(), "the rejected answer never landed");

    // Marking a two-question set complete while it holds one question breaks
    // count conservation.
    let outcome = fixture.revise(
        fixture.owner.clone(),
        true,
        None,
        &PublishedEntityRef::ExamSet(set.id.clone()),
        json!({ "is_complete": true }),
    );
    match outcome {
        ReviseEntityOutcome::Rejected { errors } => {
            assert!(
                errors
                    .errors
                    .iter()
                    .any(|error| error.rule == ValidationRule::CountConservation),
                "expected a count conservation error, got {errors:?}"
            );
        }
        other => panic!("a count violation must be rejected, got {other:?}"),
    }
    let stored = content_store::get_exam_set(fixture.database.connection(), &set.id)
        .expect("read exam set")
        .expect("exam set exists");
    assert!(!stored.is_complete, "the rejected flag never landed");
    assert!(
        content_store::list_proposals(fixture.database.connection(), ProposalStatus::Approved)
            .expect("list approved")
            .is_empty(),
        "a rejected revision records no approved proposal"
    );
}

#[test]
fn an_existing_edge_survives_a_revision() {
    let mut fixture = Fixture::new();
    let source = card(
        ANATOMY,
        "Source card",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let target = card(
        ANATOMY,
        "Target card",
        CardStatus::Published,
        Verification::Unchecked,
    );
    fixture.seed_card(&source);
    fixture.seed_card(&target);
    let edge = Edge {
        id: EdgeId::generate(),
        edge_type: EdgeType::Prerequisite,
        from: EdgeEndpoint::Card {
            id: target.id.clone(),
        },
        to: EdgeEndpoint::Card {
            id: source.id.clone(),
        },
        created_at: seeded_at(),
    };
    content_store::insert_edge(fixture.database.connection(), &edge).expect("seed edge");

    let outcome = fixture.revise(
        fixture.owner.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(source.id.clone()),
        json!({ "title": "Source card, edited" }),
    );
    assert!(
        matches!(outcome, ReviseEntityOutcome::Revised { applied: 1, .. }),
        "the revision applies"
    );

    let stored = content_store::get_edge(fixture.database.connection(), &edge.id)
        .expect("read edge")
        .expect("the edge is still there");
    assert_eq!(stored, edge, "a revision never stages edges");
}

#[test]
fn every_revision_records_one_audit_row() {
    let mut fixture = Fixture::new();
    let original = card(
        ANATOMY,
        "Audited",
        CardStatus::Published,
        Verification::Unchecked,
    );
    let id = original.id.clone();
    fixture.seed_card(&original);

    let ReviseEntityOutcome::Revised { proposal, .. } = fixture.revise(
        fixture.contributor.clone(),
        false,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Staged under audit" }),
    ) else {
        panic!("the contributor may stage");
    };
    assert_eq!(
        proposal.submitted_by,
        format!("agent:user:{}", fixture.contributor),
        "the actor name is recorded on the audit row"
    );
    assert_eq!(
        proposal.submitted_by_user_id.as_ref(),
        Some(&fixture.contributor)
    );
    assert_eq!(
        proposal.reviewed_by_name, None,
        "staging does not name a reviewer"
    );
    assert_eq!(proposal.target.id(), id.as_str());
    let staged_id = proposal.id.clone();

    let operations = proposal
        .payload
        .get("operations")
        .and_then(Value::as_array)
        .expect("payload carries operations");
    assert_eq!(operations.len(), 1, "one revision is one operation");
    assert_eq!(
        operations[0].get("op").and_then(Value::as_str),
        Some("knowledge_card")
    );

    let ReviseEntityOutcome::Revised { proposal, .. } = fixture.revise(
        fixture.owner.clone(),
        true,
        Some(seeded_at()),
        &PublishedEntityRef::KnowledgeCard(id.clone()),
        json!({ "title": "Published under audit" }),
    ) else {
        panic!("the owner may publish");
    };
    assert_eq!(proposal.submitted_by, "owner");
    assert_eq!(
        proposal.reviewed_by_name.as_deref(),
        Some(format!("user:{}", fixture.owner).as_str()),
        "an immediate publish names its reviewer"
    );
    assert_eq!(proposal.reviewed_by_user_id.as_ref(), Some(&fixture.owner));
    assert!(proposal.reviewed_at.is_some());

    let approved =
        content_store::list_proposals(fixture.database.connection(), ProposalStatus::Approved)
            .expect("list approved");
    let pending =
        content_store::list_proposals(fixture.database.connection(), ProposalStatus::Pending)
            .expect("list pending");
    assert_eq!(approved.len(), 1);
    assert_eq!(pending.len(), 1);
    assert_eq!(
        approved[0].id, proposal.id,
        "the approved row is the publish we just made"
    );
    assert_eq!(
        pending[0].id, staged_id,
        "the pending row is the staged revision"
    );
}
