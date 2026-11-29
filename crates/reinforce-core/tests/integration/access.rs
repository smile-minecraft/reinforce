use reinforce_core::access;
use reinforce_core::auth::{
    Role, ScopeKind, ScopeRole, create_user, insert_credential, upsert_user_grant,
};
use reinforce_core::content_store::{
    insert_knowledge_card, insert_question_card, insert_question_group, upsert_resource,
};
use reinforce_core::primitives::{
    AnswerSourceKind, CardStatus, ExportPolicy, GradingMode, QuestionCardId, QuestionGroupId,
    QuestionType, ResourceKind, Sensitivity, Verification,
};
use reinforce_core::{
    ContentBlock, ContentHash, Database, KnowledgeCard, QuestionCard, QuestionGroup, Resource,
    ResourceId, Timestamp,
};
use serde_json::json;

#[test]
fn image_block_grants_preview_to_a_readable_subject() {
    let database = Database::open_in_memory().unwrap();
    let connection = database.connection();
    let now = Timestamp::now();

    let resource = Resource {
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
        created_at: now,
    };
    upsert_resource(connection, &resource).unwrap();

    let card = KnowledgeCard {
        id: reinforce_core::KnowledgeCardId::generate(),
        subject: "anatomy".to_owned(),
        topics: Vec::new(),
        title: "Specimen".to_owned(),
        blocks: vec![ContentBlock::Image {
            resource_id: resource.id.clone(),
            alt: "specimen".to_owned(),
            caption: None,
        }],
        anchor_ids: Vec::new(),
        status: CardStatus::Published,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
    };
    insert_knowledge_card(connection, &card).unwrap();

    let member = create_user(connection, "viewer", now).unwrap();
    insert_credential(connection, &member, "viewer", "hash", Role::Member, now).unwrap();
    upsert_user_grant(
        connection,
        &member,
        ScopeKind::Subject,
        "anatomy",
        ScopeRole::Member,
        None,
        now,
    )
    .unwrap();

    let policy = access::AccessPolicy::resolve(connection, &member, None, None)
        .unwrap()
        .unwrap();
    assert!(
        policy
            .can_preview_resource(connection, &resource.id)
            .unwrap()
    );
}

#[test]
fn shared_stem_image_follows_the_questions_of_its_group() {
    let database = Database::open_in_memory().unwrap();
    let connection = database.connection();
    let now = Timestamp::now();
    let resource = Resource {
        id: ResourceId::generate(),
        kind: ResourceKind::Image,
        title: "shared".to_owned(),
        sha256: ContentHash::from_bytes(b"shared"),
        byte_size: 6,
        page_count: None,
        width: None,
        height: None,
        license: None,
        attribution_url: None,
        attribution_notice: None,
        sensitivity: Sensitivity::Normal,
        export_policy: ExportPolicy::Allow,
        created_at: now,
    };
    upsert_resource(connection, &resource).unwrap();
    let group = QuestionGroup {
        id: QuestionGroupId::generate(),
        exam_set_id: None,
        title: None,
        shared_stem_blocks: vec![ContentBlock::Image {
            resource_id: resource.id.clone(),
            alt: String::new(),
            caption: None,
        }],
    };
    insert_question_group(connection, &group).unwrap();
    let question = QuestionCard {
        id: QuestionCardId::generate(),
        exam_set_id: None,
        question_group_id: Some(group.id),
        question_no: None,
        subject: "anatomy".to_owned(),
        topics: vec![],
        stem_blocks: vec![],
        explanation_blocks: vec![],
        anchor_ids: vec![],
        question_type: QuestionType::ShortAnswer,
        grading_mode: GradingMode::Exact,
        options: vec![],
        answer: vec!["aorta".to_owned()],
        accepted_answers: vec![],
        answer_source_kind: AnswerSourceKind::Official,
        answer_basis: None,
        duplicate_question_id: None,
        status: CardStatus::Published,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
    };
    insert_question_card(connection, &question).unwrap();

    for (name, subject, expected) in [("reader", "anatomy", true), ("other", "law", false)] {
        let user = create_user(connection, name, now).unwrap();
        insert_credential(connection, &user, name, "hash", Role::None, now).unwrap();
        upsert_user_grant(
            connection,
            &user,
            ScopeKind::Subject,
            subject,
            ScopeRole::Member,
            None,
            now,
        )
        .unwrap();
        let policy = access::AccessPolicy::resolve(connection, &user, None, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            policy
                .can_preview_resource(connection, &resource.id)
                .unwrap(),
            expected,
            "{name}"
        );
    }
}
