use reinforce_core::access;
use reinforce_core::auth::{
    self, Role, ScopeKind, ScopeRole, create_user, insert_credential, upsert_user_grant,
};
use reinforce_core::content_store::{insert_knowledge_card, upsert_resource};
use reinforce_core::primitives::{
    CardStatus, ExportPolicy, ResourceKind, Sensitivity, Verification,
};
use reinforce_core::{
    ContentBlock, ContentHash, Database, KnowledgeCard, Resource, ResourceId, Timestamp,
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
