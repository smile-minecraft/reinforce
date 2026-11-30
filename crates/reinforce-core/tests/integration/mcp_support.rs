//! Shared support added for the MCP toolset: documented schema examples, the
//! agent media gate, one-time upload tickets, and proposal revise/withdraw.

use std::collections::BTreeSet;

use reinforce_core::access::AccessPolicy;
use reinforce_core::auth::{
    AgentPermission, Role, ScopeKind, ScopeRole, create_user, insert_credential, upsert_user_grant,
};
use reinforce_core::content::ContentBlock;
use reinforce_core::primitives::{
    CardStatus, ExportPolicy, KnowledgeCardId, ProposalStatus, ResourceId, ResourceKind,
    Sensitivity, Verification,
};
use reinforce_core::proposal::{
    AgentTokenIdentity, BatchCheck, BatchOperation, EditOptions, OperationKind, ReviseOutcome,
    SubmitOptions, WithdrawOutcome, check_batch, revise_pending_proposal,
    submit_batch_with_optional_publish, withdraw_pending_proposal,
};
use reinforce_core::schema_doc;
use reinforce_core::validation::Actor;
use reinforce_core::{
    ContentHash, Database, KnowledgeCard, ProposalId, Resource, Timestamp, UserId, content_store,
    settings_store, subject_groups_store, upload_store,
};
use serde_json::json;

const IMAGE_BYTES: &[u8] = b"image-bytes";

fn permissions(items: &[AgentPermission]) -> BTreeSet<AgentPermission> {
    items.iter().copied().collect()
}

fn operation(kind: &str, temp_ref: Option<&str>, data: serde_json::Value) -> BatchOperation {
    let kind = serde_json::from_value::<OperationKind>(json!(kind)).expect("known operation kind");
    BatchOperation::new(kind, temp_ref.map(str::to_owned), data)
}

fn documented_operations() -> Vec<BatchOperation> {
    schema_doc::entity_examples()
        .iter()
        .map(|example| operation(example.op, Some(example.temp_ref), example.data.clone()))
        .collect()
}

fn card(subject: &str, title: &str, blocks: Vec<ContentBlock>) -> KnowledgeCard {
    let now = Timestamp::now();
    KnowledgeCard {
        id: KnowledgeCardId::generate(),
        subject: subject.to_owned(),
        topics: Vec::new(),
        title: title.to_owned(),
        blocks,
        anchor_ids: Vec::new(),
        status: CardStatus::Draft,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
    }
}

fn image_resource(tag: &str) -> Resource {
    Resource {
        id: ResourceId::generate(),
        kind: ResourceKind::Image,
        title: tag.to_owned(),
        sha256: ContentHash::from_bytes(tag.as_bytes()),
        byte_size: i64::try_from(tag.len()).expect("small"),
        page_count: None,
        width: Some(10),
        height: Some(10),
        license: None,
        attribution_url: None,
        attribution_notice: None,
        sensitivity: Sensitivity::Normal,
        export_policy: ExportPolicy::Allow,
        created_at: Timestamp::now(),
    }
}

fn write_blob(root: &std::path::Path, resource: &Resource) {
    let path = reinforce_core::proposal::media::blob_path(root, resource.sha256.as_str());
    std::fs::create_dir_all(path.parent().expect("blob parent")).expect("create blob dir");
    std::fs::write(&path, IMAGE_BYTES).expect("write blob");
}

#[test]
fn documented_entity_examples_validate_as_one_batch() {
    let database = Database::open_in_memory().expect("open database");
    let outcome = check_batch(
        database.connection(),
        Actor::Agent {
            name: "schema-agent".to_owned(),
        },
        documented_operations(),
        None,
    )
    .expect("check batch");
    match outcome {
        BatchCheck::Ready(prepared) => {
            assert_eq!(prepared.payload.operations.len(), 8);
        }
        BatchCheck::Invalid(report) => panic!("documented batch is invalid: {:?}", report.errors),
    }
}

#[test]
fn documented_question_type_examples_all_validate() {
    let database = Database::open_in_memory().expect("open database");
    let examples = schema_doc::question_type_examples();
    assert_eq!(examples.len(), 8, "one example per question type");
    for example in examples {
        let outcome = check_batch(
            database.connection(),
            Actor::Agent {
                name: "schema-agent".to_owned(),
            },
            vec![operation(example.op, Some(example.temp_ref), example.data)],
            None,
        )
        .expect("check batch");
        match outcome {
            BatchCheck::Ready(_) => {}
            BatchCheck::Invalid(report) => panic!(
                "documented {} example is invalid: {:?}",
                example.temp_ref, report.errors
            ),
        }
    }
}

#[test]
fn schema_document_lists_every_operation_and_block_type() {
    let document = schema_doc::document();
    let operations = document["operations"].as_object().expect("operations");
    for kind in [
        "resource",
        "anchor",
        "knowledge_card",
        "note",
        "exam_set",
        "question_group",
        "question_card",
        "edge",
    ] {
        assert!(operations.contains_key(kind), "missing {kind}");
    }
    let blocks = document["block_types"].as_array().expect("block types");
    assert_eq!(blocks.len(), 6);
    assert_eq!(document["question_types"].as_array().map(Vec::len), Some(8));
}

#[test]
fn schema_document_reports_real_types_and_allowed_enum_values() {
    use reinforce_core::primitives::{
        AnchorKind, AnswerSourceKind, CardStatus, EdgeType, ExportPolicy, GradingMode,
        QuestionType, ResourceKind, Sensitivity, SourceKind, Verification,
    };

    let document = schema_doc::document();
    let operations = document["operations"].as_object().expect("operations");
    for (name, entry) in operations {
        let fields = entry["fields"].as_object().expect("fields");
        let example = entry["example_data"].as_object().expect("example data");
        let field_names: std::collections::BTreeSet<&String> = fields.keys().collect();
        let example_names: std::collections::BTreeSet<&String> = example.keys().collect();
        assert_eq!(
            field_names, example_names,
            "{name} documents different fields"
        );
        for (field, spec) in fields {
            let kind = spec["type"].as_str().expect("type");
            assert_ne!(kind, "null", "{name}.{field} must declare a real type");
            let nullable = spec["nullable"].as_bool().expect("nullable");
            let value = &example[field];
            if value.is_null() {
                assert!(
                    nullable,
                    "{name}.{field} is null in the example but not documented nullable"
                );
                continue;
            }
            let matches = match kind {
                "string" => value.is_string(),
                "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
                "number" => value.is_number(),
                "boolean" => value.is_boolean(),
                "array" => value.is_array(),
                "object" => value.is_object(),
                other => panic!("unknown documented type {other} for {name}.{field}"),
            };
            assert!(matches, "{name}.{field} is not a {kind}: {value}");
            if let Some(allowed) = spec["allowed"].as_array() {
                let allowed: Vec<&str> = allowed.iter().filter_map(|item| item.as_str()).collect();
                assert!(
                    value.as_str().is_some_and(|text| allowed.contains(&text)),
                    "{name}.{field} value {value} is not in its allowed set"
                );
            }
        }
    }

    // Spot-check the fields the example-derived version got wrong.
    let resource = &operations["resource"]["fields"];
    assert_eq!(resource["page_count"]["type"], json!("integer"));
    assert_eq!(resource["page_count"]["nullable"], json!(true));
    assert_eq!(resource["kind"]["allowed"], json!(ResourceKind::ALL));
    assert_eq!(resource["sensitivity"]["allowed"], json!(Sensitivity::ALL));
    assert_eq!(
        resource["export_policy"]["allowed"],
        json!(ExportPolicy::ALL)
    );
    let anchor = &operations["anchor"]["fields"];
    assert_eq!(anchor["rect"]["type"], json!("object"));
    assert_eq!(anchor["rect"]["nullable"], json!(true));
    assert_eq!(anchor["anchor_kind"]["allowed"], json!(AnchorKind::ALL));
    let exam_set = &operations["exam_set"]["fields"];
    assert_eq!(exam_set["exam_year"]["type"], json!("integer"));
    assert_eq!(exam_set["exam_year"]["nullable"], json!(true));
    assert_eq!(exam_set["source_kind"]["allowed"], json!(SourceKind::ALL));
    let group = &operations["question_group"]["fields"];
    assert_eq!(group["title"]["type"], json!("string"));
    assert_eq!(group["title"]["nullable"], json!(true));
    let question = &operations["question_card"]["fields"];
    assert_eq!(
        question["question_type"]["allowed"],
        json!(QuestionType::ALL)
    );
    assert_eq!(question["grading_mode"]["allowed"], json!(GradingMode::ALL));
    assert_eq!(
        question["answer_source_kind"]["allowed"],
        json!(AnswerSourceKind::ALL)
    );
    assert_eq!(question["status"]["allowed"], json!(CardStatus::ALL));
    assert_eq!(
        question["verification"]["allowed"],
        json!(Verification::ALL)
    );
    assert_eq!(question["accepted_answers"]["type"], json!("array"));
    let edge = &operations["edge"]["fields"];
    assert_eq!(edge["edge_type"]["allowed"], json!(EdgeType::ALL));
    assert_eq!(edge["from"]["type"], json!("object"));
}

#[test]
fn agent_media_gate_rejects_image_references_without_a_blob() {
    let mut database = Database::open_in_memory().expect("open database");
    let directory =
        std::env::temp_dir().join(format!("reinforce-media-gate-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&directory).expect("create blobs root");
    let resource = image_resource("gate-image");
    let card = card(
        "physics",
        "Figure",
        vec![ContentBlock::Image {
            resource_id: resource.id.clone(),
            alt: "figure".to_owned(),
            caption: None,
        }],
    );
    let operations = vec![
        BatchOperation::from_entity(OperationKind::Resource, None, &resource).expect("resource op"),
        BatchOperation::from_entity(OperationKind::KnowledgeCard, None, &card).expect("card op"),
    ];

    let rejected = check_batch(
        database.connection(),
        Actor::Agent {
            name: "agent".to_owned(),
        },
        operations.clone(),
        Some(&directory),
    )
    .expect("check batch");
    match rejected {
        BatchCheck::Invalid(report) => assert!(
            report
                .errors
                .iter()
                .any(|error| error.rule == reinforce_core::ValidationRule::MediaBlob),
            "expected a media blob error, got {:?}",
            report.errors
        ),
        BatchCheck::Ready(_) => panic!("a missing blob must be rejected"),
    }

    // The human submission path keeps accepting the same batch: bundle imports
    // and browser uploads register their blobs by other means.
    let accepted = submit_batch_with_optional_publish(
        database.connection_mut(),
        Actor::Owner,
        None,
        operations.clone(),
        None,
        None,
    )
    .expect("submit batch");
    assert!(matches!(
        accepted,
        reinforce_core::AutoSubmitOutcome::Accepted { .. }
    ));

    write_blob(&directory, &resource);
    let accepted = check_batch(
        database.connection(),
        Actor::Agent {
            name: "agent".to_owned(),
        },
        operations,
        Some(&directory),
    )
    .expect("check batch");
    assert!(
        matches!(accepted, BatchCheck::Ready(_)),
        "a stored blob must pass"
    );
    std::fs::remove_dir_all(directory).expect("cleanup");
}

#[test]
fn agent_media_gate_rejects_a_new_image_resource_without_bytes() {
    let database = Database::open_in_memory().expect("open database");
    let directory =
        std::env::temp_dir().join(format!("reinforce-media-gate-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&directory).expect("create blobs root");
    let resource = image_resource("staged-only");
    let outcome = check_batch(
        database.connection(),
        Actor::Agent {
            name: "agent".to_owned(),
        },
        vec![
            BatchOperation::from_entity(OperationKind::Resource, None, &resource)
                .expect("resource op"),
        ],
        Some(&directory),
    )
    .expect("check batch");
    match outcome {
        BatchCheck::Invalid(report) => assert!(
            report
                .errors
                .iter()
                .any(|error| error.rule == reinforce_core::ValidationRule::MediaBlob)
        ),
        BatchCheck::Ready(_) => panic!("a staged image resource needs stored bytes"),
    }
    std::fs::remove_dir_all(directory).expect("cleanup");
}

fn ticket(user_id: &UserId, tag: &str, expires_at: Timestamp) -> upload_store::UploadTicket {
    upload_store::UploadTicket {
        ticket_hash: format!("hash-{tag}"),
        user_id: user_id.clone(),
        token_id: "token-1".to_owned(),
        kind: ResourceKind::Image,
        title: "Uploaded figure".to_owned(),
        mime: "image/png".to_owned(),
        max_bytes: 1024,
        page_count: None,
        width: Some(10),
        height: Some(10),
        license: None,
        attribution_url: None,
        attribution_notice: None,
        sensitivity: Sensitivity::Normal,
        export_policy: ExportPolicy::Allow,
        created_at: Timestamp::now(),
        expires_at,
    }
}

#[test]
fn upload_tickets_are_single_use_and_expire() {
    let database = Database::open_in_memory().expect("open database");
    let now = Timestamp::now();
    let user = create_user(database.connection(), "uploader", now).expect("user");
    let future = now.plus_days(0.01);
    let first = ticket(&user, "one", future);
    upload_store::insert_upload_ticket(database.connection(), &first).expect("insert ticket");

    let consumed = upload_store::consume_upload_ticket(database.connection(), "hash-one", now)
        .expect("consume")
        .expect("ticket exists");
    assert_eq!(consumed.title, "Uploaded figure");
    assert!(
        upload_store::consume_upload_ticket(database.connection(), "hash-one", now)
            .expect("consume again")
            .is_none(),
        "a consumed ticket cannot be replayed"
    );

    let expired = ticket(&user, "expired", now.plus_days(-0.01));
    upload_store::insert_upload_ticket(database.connection(), &expired).expect("insert expired");
    assert!(
        upload_store::consume_upload_ticket(database.connection(), "hash-expired", now)
            .expect("consume")
            .is_none(),
        "an expired ticket cannot be consumed"
    );

    let purge = ticket(&user, "purge", now.plus_days(-1.0));
    upload_store::insert_upload_ticket(database.connection(), &purge).expect("insert purge");
    // The rejected expired ticket is left for the sweep instead of being
    // deleted by a failed attempt.
    assert_eq!(
        upload_store::purge_expired_upload_tickets(database.connection(), now).expect("purge"),
        2
    );
    let remaining: i64 = database
        .connection()
        .query_row("SELECT COUNT(*) FROM upload_tickets", [], |row| row.get(0))
        .expect("count tickets");
    assert_eq!(remaining, 0);
}

struct Fixture {
    database: Database,
    contributor: UserId,
    outsider: UserId,
    group_id: reinforce_core::SubjectGroupId,
}

impl Fixture {
    fn new() -> Self {
        let database = Database::open_in_memory().expect("open database");
        let now = Timestamp::now();
        let owner = create_user(database.connection(), "owner", now).expect("owner");
        insert_credential(
            database.connection(),
            &owner,
            "owner",
            "hash",
            Role::Owner,
            now,
        )
        .expect("owner credential");
        let group = subject_groups_store::create_subject_group(
            database.connection(),
            None,
            "Science",
            &["physics".to_owned()],
            0,
            now,
        )
        .expect("subject group");
        let contributor = create_user(database.connection(), "contributor", now).expect("user");
        insert_credential(
            database.connection(),
            &contributor,
            "contributor",
            "hash",
            Role::None,
            now,
        )
        .expect("contributor credential");
        upsert_user_grant(
            database.connection(),
            &contributor,
            ScopeKind::Subject,
            "physics",
            ScopeRole::Contributor,
            None,
            now,
        )
        .expect("contributor grant");
        upsert_user_grant(
            database.connection(),
            &contributor,
            ScopeKind::Subject,
            "chemistry",
            ScopeRole::Contributor,
            None,
            now,
        )
        .expect("second grant");
        let outsider = create_user(database.connection(), "outsider", now).expect("user");
        insert_credential(
            database.connection(),
            &outsider,
            "outsider",
            "hash",
            Role::None,
            now,
        )
        .expect("outsider credential");
        Self {
            database,
            contributor,
            outsider,
            group_id: group.id,
        }
    }

    fn policy(&self, user: &UserId, scoped: bool) -> AccessPolicy {
        let permissions = permissions(&[AgentPermission::Propose, AgentPermission::Read]);
        let policy = AccessPolicy::resolve(
            self.database.connection(),
            user,
            Some(permissions),
            scoped.then_some(&self.group_id),
        )
        .expect("resolve policy")
        .expect("policy");
        policy.with_token_id("token-submit")
    }

    /// The same account with only the `read` capability.
    fn read_only_policy(&self, user: &UserId) -> AccessPolicy {
        let permissions = permissions(&[AgentPermission::Read]);
        let policy =
            AccessPolicy::resolve(self.database.connection(), user, Some(permissions), None)
                .expect("resolve policy")
                .expect("policy");
        policy.with_token_id("token-read")
    }

    fn submit(
        &mut self,
        subject: &str,
        title: &str,
        token_name: &str,
        token_id: &str,
    ) -> ProposalId {
        let policy = self.policy(&self.contributor, false);
        let identity = AgentTokenIdentity {
            token_id: token_id.to_owned(),
            name: token_name.to_owned(),
        };
        let card = card(subject, title, Vec::new());
        let outcome = submit_batch_with_optional_publish(
            self.database.connection_mut(),
            Actor::Agent {
                name: token_name.to_owned(),
            },
            Some(self.contributor.clone()),
            vec![
                BatchOperation::from_entity(OperationKind::KnowledgeCard, None, &card)
                    .expect("operation"),
            ],
            Some(&policy),
            Some(&identity),
        )
        .expect("submit");
        match outcome {
            reinforce_core::AutoSubmitOutcome::Accepted { proposal, .. } => proposal.id.clone(),
            reinforce_core::AutoSubmitOutcome::Rejected { errors } => {
                panic!("submission rejected: {:?}", errors.errors)
            }
        }
    }
}

fn revised_card_operation(subject: &str, title: &str) -> Vec<BatchOperation> {
    let card = card(subject, title, Vec::new());
    vec![BatchOperation::from_entity(OperationKind::KnowledgeCard, None, &card).expect("operation")]
}

#[test]
fn revise_requires_ownership_and_moves_the_review_timestamp() {
    let mut fixture = Fixture::new();
    let proposal_id = fixture.submit("physics", "First draft", "writer", "token-submit");
    let original = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read proposal")
        .expect("proposal");
    assert_eq!(original.submitted_by, "agent:writer");

    // Another account cannot revise it, and the refusal carries no payload.
    let stranger_policy = fixture.policy(&fixture.outsider, false);
    let outsider = AgentTokenIdentity {
        token_id: "token-outsider".to_owned(),
        name: "outsider".to_owned(),
    };
    let outcome = revise_pending_proposal(
        fixture.database.connection_mut(),
        SubmitOptions {
            actor: &Actor::Agent {
                name: "outsider".to_owned(),
            },
            submitted_by_user_id: Some(&fixture.outsider),
            policy: Some(&stranger_policy),
            token: Some(&outsider),
            blobs_root: None,
        },
        &proposal_id,
        original.updated_at,
        revised_card_operation("physics", "Hijacked"),
    )
    .expect("revise");
    // The outsider cannot see the proposal either, so the answer is the same
    // one a missing proposal gets.
    assert!(matches!(outcome, ReviseOutcome::NotFound));

    // A stale timestamp is a conflict.
    let policy = fixture.policy(&fixture.contributor, false);
    let identity = AgentTokenIdentity {
        token_id: "token-second".to_owned(),
        name: "writer-two".to_owned(),
    };
    let outcome = revise_pending_proposal(
        fixture.database.connection_mut(),
        SubmitOptions {
            actor: &Actor::Agent {
                name: "writer-two".to_owned(),
            },
            submitted_by_user_id: Some(&fixture.contributor),
            policy: Some(&policy),
            token: Some(&identity),
            blobs_root: None,
        },
        &proposal_id,
        Timestamp::unix_epoch(),
        revised_card_operation("physics", "Stale write"),
    )
    .expect("revise");
    assert!(matches!(outcome, ReviseOutcome::Conflict { .. }));

    // The owning account may revise; attribution moves to the current token.
    let outcome = revise_pending_proposal(
        fixture.database.connection_mut(),
        SubmitOptions {
            actor: &Actor::Agent {
                name: "writer-two".to_owned(),
            },
            submitted_by_user_id: Some(&fixture.contributor),
            policy: Some(&policy),
            token: Some(&identity),
            blobs_root: None,
        },
        &proposal_id,
        original.updated_at,
        revised_card_operation("physics", "Second draft"),
    )
    .expect("revise");
    let revised = match outcome {
        ReviseOutcome::Revised { proposal } => proposal,
        other => panic!("expected a revision, got {other:?}"),
    };
    assert_eq!(revised.submitted_by, "agent:writer-two");
    assert_eq!(
        revised.submitted_by_token_id.as_deref(),
        Some("token-second")
    );
    assert!(revised.updated_at > original.updated_at);
    assert_eq!(revised.status, ProposalStatus::Pending);
    assert!(revised.payload.to_string().contains("Second draft"));

    // The stored row must change too; a fresh read is the evidence.
    let stored = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read revised proposal")
        .expect("proposal");
    assert_eq!(stored.payload, revised.payload);
    assert_eq!(stored.target, revised.target);
    assert_eq!(stored.submitted_by, "agent:writer-two");
    assert_eq!(
        stored.submitted_by_token_id.as_deref(),
        Some("token-second")
    );
    assert_eq!(stored.updated_at, revised.updated_at);
    assert!(stored.payload.to_string().contains("Second draft"));
    assert!(!stored.payload.to_string().contains("First draft"));
    assert_ne!(stored.target.id(), original.target.id());
}

#[test]
fn revise_rechecks_the_token_subject_cap() {
    let mut fixture = Fixture::new();
    let proposal_id = fixture.submit("physics", "Physics draft", "writer", "token-submit");
    let original = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read proposal")
        .expect("proposal");
    let capped = fixture.policy(&fixture.contributor, true);
    let identity = AgentTokenIdentity {
        token_id: "token-capped".to_owned(),
        name: "capped".to_owned(),
    };
    let outcome = revise_pending_proposal(
        fixture.database.connection_mut(),
        SubmitOptions {
            actor: &Actor::Agent {
                name: "capped".to_owned(),
            },
            submitted_by_user_id: Some(&fixture.contributor),
            policy: Some(&capped),
            token: Some(&identity),
            blobs_root: None,
        },
        &proposal_id,
        original.updated_at,
        revised_card_operation("chemistry", "Outside the cap"),
    )
    .expect("revise");
    assert!(matches!(outcome, ReviseOutcome::NotEligible));
}

#[test]
fn withdraw_marks_an_owned_pending_proposal_and_hides_strangers() {
    let mut fixture = Fixture::new();
    let proposal_id = fixture.submit("physics", "Withdraw me", "writer", "token-submit");
    let identity = AgentTokenIdentity {
        token_id: "token-submit".to_owned(),
        name: "writer".to_owned(),
    };
    let stored = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read proposal")
        .expect("proposal");

    let outsider = AgentTokenIdentity {
        token_id: "token-outsider".to_owned(),
        name: "outsider".to_owned(),
    };
    let outsider_policy = fixture.policy(&fixture.outsider, false);
    let outcome = withdraw_pending_proposal(
        fixture.database.connection_mut(),
        &proposal_id,
        stored.updated_at,
        EditOptions {
            user_id: &fixture.outsider,
            policy: &outsider_policy,
            token: Some(&outsider),
            actor_name: "outsider",
        },
    )
    .expect("withdraw");
    // The outsider cannot see the proposal either, so the answer is the same
    // one a missing proposal gets.
    assert!(matches!(outcome, WithdrawOutcome::NotFound));

    // A read-only token of the same account gains nothing from owning the row.
    let read_only = fixture.read_only_policy(&fixture.contributor);
    let outcome = withdraw_pending_proposal(
        fixture.database.connection_mut(),
        &proposal_id,
        stored.updated_at,
        EditOptions {
            user_id: &fixture.contributor,
            policy: &read_only,
            token: Some(&identity),
            actor_name: "writer",
        },
    )
    .expect("withdraw");
    assert!(matches!(outcome, WithdrawOutcome::NotFound));

    let policy = fixture.policy(&fixture.contributor, false);
    let outcome = withdraw_pending_proposal(
        fixture.database.connection_mut(),
        &proposal_id,
        stored.updated_at,
        EditOptions {
            user_id: &fixture.contributor,
            policy: &policy,
            token: Some(&identity),
            actor_name: "writer",
        },
    )
    .expect("withdraw");
    let withdrawn = match outcome {
        WithdrawOutcome::Withdrawn { proposal } => proposal,
        other => panic!("expected a withdrawal, got {other:?}"),
    };
    assert_eq!(withdrawn.status, ProposalStatus::Rejected);
    assert_eq!(
        withdrawn.review_note.as_deref(),
        Some(reinforce_core::proposal::publish::WITHDRAWN_NOTE)
    );
    assert_eq!(
        withdrawn.reviewed_by_token_id.as_deref(),
        Some("token-submit")
    );
    // Re-read rather than trusting the returned value.
    let stored = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read withdrawn proposal")
        .expect("proposal");
    assert_eq!(stored.status, ProposalStatus::Rejected);
    assert_eq!(stored.review_note, withdrawn.review_note);
    assert_eq!(stored.updated_at, withdrawn.updated_at);

    let again = withdraw_pending_proposal(
        fixture.database.connection_mut(),
        &proposal_id,
        stored.updated_at,
        EditOptions {
            user_id: &fixture.contributor,
            policy: &policy,
            token: Some(&identity),
            actor_name: "writer",
        },
    )
    .expect("withdraw again");
    assert!(matches!(again, WithdrawOutcome::NotPending));
}

#[test]
fn edits_require_visibility_of_the_stored_proposal() {
    let mut fixture = Fixture::new();
    let proposal_id = fixture.submit("chemistry", "Outside the cap", "writer", "token-submit");
    let stored = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read proposal")
        .expect("proposal");
    let identity = AgentTokenIdentity {
        token_id: "token-capped".to_owned(),
        name: "capped".to_owned(),
    };
    let capped = fixture.policy(&fixture.contributor, true);

    // The cap hides the stored proposal even though the replacement content is
    // inside it, for both a withdrawal and a revision.
    let outcome = withdraw_pending_proposal(
        fixture.database.connection_mut(),
        &proposal_id,
        stored.updated_at,
        EditOptions {
            user_id: &fixture.contributor,
            policy: &capped,
            token: Some(&identity),
            actor_name: "capped",
        },
    )
    .expect("withdraw");
    assert!(matches!(outcome, WithdrawOutcome::NotFound));

    let outcome = revise_pending_proposal(
        fixture.database.connection_mut(),
        SubmitOptions {
            actor: &Actor::Agent {
                name: "capped".to_owned(),
            },
            submitted_by_user_id: Some(&fixture.contributor),
            policy: Some(&capped),
            token: Some(&identity),
            blobs_root: None,
        },
        &proposal_id,
        stored.updated_at,
        revised_card_operation("physics", "Inside the cap"),
    )
    .expect("revise");
    assert!(matches!(outcome, ReviseOutcome::NotFound));

    // Nothing changed.
    let unchanged = content_store::get_proposal(fixture.database.connection(), &proposal_id)
        .expect("read proposal")
        .expect("proposal");
    assert_eq!(unchanged.status, ProposalStatus::Pending);
    assert_eq!(unchanged.payload, stored.payload);
    assert!(unchanged.payload.to_string().contains("Outside the cap"));
}

#[test]
fn owner_settings_helpers_stay_untouched_by_the_new_tables() {
    // Guards the latest migration: an existing store keeps its review setting
    // and the tables added by later versions appear next to it.
    let database = Database::open_in_memory().expect("open database");
    settings_store::set_review_required(database.connection(), true).expect("set review");
    assert!(settings_store::review_required(database.connection()));
    let count: i64 = database
        .connection()
        .query_row("SELECT COUNT(*) FROM upload_tickets", [], |row| row.get(0))
        .expect("upload_tickets table exists");
    assert_eq!(count, 0);
    for table in [
        "oauth_clients",
        "oauth_auth_codes",
        "oauth_grants",
        "oauth_tokens",
    ] {
        let count: i64 = database
            .connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap_or_else(|error| panic!("{table} table exists: {error}"));
        assert_eq!(count, 0, "{table} starts empty");
    }
    assert_eq!(database.schema_version().expect("version"), 9);
}
