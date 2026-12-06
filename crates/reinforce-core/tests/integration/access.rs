use reinforce_core::access;
use reinforce_core::auth::{Role, create_user, insert_credential};
use reinforce_core::content_store::{
    insert_knowledge_card, insert_question_card, insert_question_group, upsert_resource,
};
use reinforce_core::primitives::{
    AnswerSourceKind, CardStatus, ExportPolicy, GradingMode, QuestionCardId, QuestionGroupId,
    QuestionType, ResourceKind, Sensitivity, UserId, Verification, Visibility,
};
use reinforce_core::{
    ContentBlock, ContentHash, Database, KnowledgeCard, QuestionCard, QuestionGroup, Resource,
    ResourceId, Timestamp,
};
use serde_json::json;

fn user(connection: &rusqlite::Connection, name: &str, role: Role, now: Timestamp) -> UserId {
    let user_id = create_user(connection, name, now).unwrap();
    insert_credential(connection, &user_id, name, "hash", role, now).unwrap();
    user_id
}

fn image_resource(
    owner: &UserId,
    visibility: Visibility,
    tag: &[u8],
    now: Timestamp,
) -> Resource {
    Resource {
        id: ResourceId::generate(),
        kind: ResourceKind::Image,
        title: "specimen".to_owned(),
        sha256: ContentHash::from_bytes(tag),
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
        owner_user_id: owner.clone(),
        visibility,
    }
}

#[test]
fn image_block_grants_preview_through_a_readable_card() {
    let database = Database::open_in_memory().unwrap();
    let connection = database.connection();
    let now = Timestamp::now();
    let owner = user(connection, "owner", Role::Admin, now);
    let viewer = user(connection, "viewer", Role::User, now);

    // The resource itself is private to its owner...
    let resource = image_resource(&owner, Visibility::Private, b"specimen", now);
    upsert_resource(connection, &resource).unwrap();
    // ...but a public card anchors it with an image block, and readable
    // references are exactly what preview follows.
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
        owner_user_id: owner.clone(),
        visibility: Visibility::Public,
    };
    insert_knowledge_card(connection, &card).unwrap();

    let policy = access::AccessPolicy::resolve(connection, &viewer, None)
        .unwrap()
        .unwrap();
    assert!(
        policy
            .can_preview_resource(connection, &resource.id)
            .unwrap(),
        "a structural reference from readable content grants preview"
    );
}

#[test]
fn shared_stem_image_follows_the_group_visibility() {
    let database = Database::open_in_memory().unwrap();
    let connection = database.connection();
    let now = Timestamp::now();
    let owner = user(connection, "owner", Role::Admin, now);
    let reader = user(connection, "reader", Role::User, now);
    let other = user(connection, "other", Role::User, now);

    for (visibility, expected) in [
        (Visibility::Public, true),
        (Visibility::Private, false),
    ] {
        let tag = format!("shared-{visibility}").into_bytes();
        let resource = image_resource(&owner, Visibility::Private, &tag, now);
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
            owner_user_id: owner.clone(),
            visibility,
        };
        insert_question_group(connection, &group).unwrap();
        let question = QuestionCard {
            id: QuestionCardId::generate(),
            exam_set_id: None,
            question_group_id: Some(group.id.clone()),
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
            owner_user_id: owner.clone(),
            visibility: Visibility::Public,
        };
        insert_question_card(connection, &question).unwrap();

        for viewer in [&reader, &other] {
            let policy = access::AccessPolicy::resolve(connection, viewer, None)
                .unwrap()
                .unwrap();
            assert_eq!(
                policy
                    .can_preview_resource(connection, &resource.id)
                    .unwrap(),
                expected,
                "group visibility {visibility}"
            );
        }
    }
}
