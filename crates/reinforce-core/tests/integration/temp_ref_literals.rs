//! A batch payload may carry prose that starts with `$`, such as LaTeX source.
//!
//! Only strings that exactly match a declared alias, or unknown aliases that
//! sit in a reference position, are treated as temp_refs.

use reinforce_core::content::{ContentBlock, QuestionOption};
use reinforce_core::primitives::{
    AnswerSourceKind, CardStatus, GradingMode, QuestionType, SourceKind, Verification,
};
use reinforce_core::proposal::{
    ApprovalOptions, ApprovalOutcome, BatchOperation, OperationKind, SubmitOutcome, approve_batch,
    submit_batch,
};
use reinforce_core::validation::{Actor, ValidationRule};
use reinforce_core::{Database, ExamSet, KnowledgeCard, Note, QuestionCard, Timestamp, Visibility};
use serde_json::{Value, json};


fn test_owner_id() -> reinforce_core::UserId {
    "01900000-0000-7000-8000-000000000901"
        .parse()
        .expect("static test owner id")
}

/// Test databases carry one admin account so owner-stamped writes satisfy
/// the v10 ownership foreign keys.
fn test_database() -> Database {
    let database = Database::open_in_memory().unwrap();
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
    .unwrap();
    reinforce_core::auth::insert_credential(
        database.connection(),
        &owner,
        "owner",
        "hash",
        reinforce_core::auth::Role::Admin,
        now,
    )
    .unwrap();
    database
}

fn knowledge_card() -> KnowledgeCard {
    let now = Timestamp::now();
    KnowledgeCard {
        id: reinforce_core::KnowledgeCardId::generate(),
        subject: "mathematics".to_owned(),
        topics: vec![],
        title: "card".to_owned(),
        blocks: vec![],
        anchor_ids: vec![],
        status: CardStatus::Draft,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
        owner_user_id: test_owner_id(),
        visibility: Visibility::Public,
    }
}

fn question_card() -> QuestionCard {
    let now = Timestamp::now();
    QuestionCard {
        id: reinforce_core::QuestionCardId::generate(),
        exam_set_id: None,
        question_group_id: None,
        question_no: None,
        subject: "mathematics".to_owned(),
        topics: vec![],
        stem_blocks: vec![],
        explanation_blocks: vec![],
        anchor_ids: vec![],
        question_type: QuestionType::SingleChoice,
        grading_mode: GradingMode::Exact,
        options: vec![QuestionOption {
            key: "A".to_owned(),
            content: "yes".to_owned(),
            explanation: None,
            linked_card_ids: vec![],
        }],
        answer: vec!["A".to_owned()],
        accepted_answers: vec![],
        answer_source_kind: AnswerSourceKind::Official,
        answer_basis: None,
        duplicate_question_id: None,
        status: CardStatus::Draft,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
        owner_user_id: test_owner_id(),
        visibility: Visibility::Public,
    }
}

fn exam_set() -> ExamSet {
    ExamSet {
        id: reinforce_core::ExamSetId::generate(),
        subject: "mathematics".to_owned(),
        title: "exam".to_owned(),
        source_kind: SourceKind::Original,
        exam_year: None,
        source_resource_id: None,
        expected_questions: None,
        metadata: json!({}),
        is_complete: false,
        owner_user_id: test_owner_id(),
        visibility: Visibility::Public,
    }
}

fn entity<T: serde::Serialize>(kind: OperationKind, value: &T) -> BatchOperation {
    BatchOperation::from_entity(kind, None, value).unwrap()
}

fn operation(kind: OperationKind, value: Value) -> BatchOperation {
    BatchOperation::new(kind, None, value)
}

#[test]
fn dollar_prefixed_prose_is_stored_verbatim() {
    let mut database = test_database();

    let mut card = knowledge_card();
    card.title = "$100".to_owned();
    card.topics = vec!["$x^2$".to_owned(), "$$E=mc^2$$".to_owned(), "$".to_owned()];
    card.blocks = vec![
        ContentBlock::Markdown {
            text: "$x^2$ is positive".to_owned(),
        },
        ContentBlock::Math {
            latex: "$$E=mc^2$$".to_owned(),
            display: true,
        },
        ContentBlock::Markdown {
            text: "$".to_owned(),
        },
    ];

    let mut set = exam_set();
    set.title = "$x^2$ midterm".to_owned();

    let mut choice = question_card();
    choice.topics = vec!["$100".to_owned()];
    choice.stem_blocks = vec![ContentBlock::Markdown {
        text: "$100 is the price".to_owned(),
    }];
    choice.explanation_blocks = vec![ContentBlock::Math {
        latex: "$$E=mc^2$$".to_owned(),
        display: false,
    }];
    choice.options = vec![
        QuestionOption {
            key: "A".to_owned(),
            content: "$x^2$".to_owned(),
            explanation: Some("$$E=mc^2$$".to_owned()),
            linked_card_ids: vec![],
        },
        QuestionOption {
            key: "B".to_owned(),
            content: "$100".to_owned(),
            explanation: Some("$".to_owned()),
            linked_card_ids: vec![],
        },
    ];
    choice.answer = vec!["A".to_owned()];

    let mut short = question_card();
    short.question_type = QuestionType::ShortAnswer;
    short.grading_mode = GradingMode::AnyAccepted;
    short.stem_blocks = vec![ContentBlock::Markdown {
        text: "$".to_owned(),
    }];
    short.options = vec![];
    short.answer = vec!["$100".to_owned()];
    short.accepted_answers = vec![
        vec!["$x^2$".to_owned()],
        vec!["$$E=mc^2$$".to_owned()],
        vec!["$".to_owned()],
    ];

    let operations = vec![
        entity(OperationKind::KnowledgeCard, &card),
        entity(OperationKind::ExamSet, &set),
        entity(OperationKind::QuestionCard, &choice),
        entity(OperationKind::QuestionCard, &short),
    ];
    let SubmitOutcome::Accepted { proposal } =
        submit_batch(database.connection_mut(), Actor::Owner, operations).unwrap()
    else {
        panic!("literal $ text must not be rejected");
    };
    let ApprovalOutcome::Applied { .. } = approve_batch(
        database.connection_mut(),
        &proposal.id,
        ApprovalOptions {
            reviewer: Actor::Owner,
            promote_verified: false,
        },
    )
    .unwrap() else {
        panic!("approval must apply the batch");
    };

    let saved_card =
        reinforce_core::content_store::get_knowledge_card(database.connection(), &card.id)
            .unwrap()
            .expect("knowledge card is stored");
    assert_eq!(saved_card, card);
    let saved_set = reinforce_core::content_store::get_exam_set(database.connection(), &set.id)
        .unwrap()
        .expect("exam set is stored");
    assert_eq!(saved_set, set);
    let saved_choice =
        reinforce_core::content_store::get_question_card(database.connection(), &choice.id)
            .unwrap()
            .expect("choice question is stored");
    assert_eq!(saved_choice, choice);
    let saved_short =
        reinforce_core::content_store::get_question_card(database.connection(), &short.id)
            .unwrap()
            .expect("short answer question is stored");
    assert_eq!(saved_short, short);
}

#[test]
fn unknown_aliases_still_fail_in_reference_positions_only() {
    let mut database = test_database();

    let operations = vec![
        operation(
            OperationKind::KnowledgeCard,
            json!({
                "subject": "mathematics",
                "title": "$missing_title",
                "topics": ["$x^2$"],
                "blocks": [
                    {"type": "image_occlusion", "resource_id": "$missing_block_resource", "masks": []},
                    {"type": "markdown", "text": "$x^2$ is positive"},
                ],
                "anchor_ids": ["$missing_anchor"],
                "status": "draft",
                "verification": "unchecked",
                "metadata": {}
            }),
        ),
        operation(
            OperationKind::Anchor,
            json!({
                "resource_id": "$missing_resource",
                "anchor_kind": "rect",
                "rect": {"x": 0, "y": 0, "w": 1, "h": 1}
            }),
        ),
        operation(
            OperationKind::Note,
            json!({
                "subject": "mathematics",
                "title": "$100",
                "outline": [{"type": "section", "heading": "$x^2$", "children": [
                    {"type": "card_ref", "card_id": "$missing_card"}
                ]}],
                "view_settings": {},
                "status": "draft"
            }),
        ),
        operation(
            OperationKind::QuestionCard,
            json!({
                "exam_set_id": "$missing_exam",
                "subject": "mathematics",
                "stem_blocks": [{"type": "markdown", "text": "$x^2$ is positive"}],
                "explanation_blocks": [],
                "anchor_ids": [],
                "question_type": "single_choice",
                "grading_mode": "exact",
                "options": [{
                    "key": "A",
                    "content": "$100",
                    "explanation": "$$E=mc^2$$",
                    "linked_card_ids": ["$missing_linked"]
                }],
                "answer": ["A"],
                "accepted_answers": [],
                "answer_source_kind": "official",
                "status": "draft",
                "verification": "unchecked",
                "metadata": {}
            }),
        ),
        operation(
            OperationKind::Edge,
            json!({
                "edge_type": "confusable_with",
                "from": {"kind": "card", "id": "$missing_from"},
                "to": {"kind": "option", "id": "$missing_to", "key": "A"}
            }),
        ),
    ];
    let SubmitOutcome::Rejected { errors } =
        submit_batch(database.connection_mut(), Actor::Owner, operations).unwrap()
    else {
        panic!("unknown aliases in reference positions must be rejected");
    };

    let mut found: Vec<(usize, String)> = errors
        .errors
        .iter()
        .map(|error| {
            assert_eq!(error.rule, ValidationRule::TempRef, "{error:?}");
            assert!(
                error.message.contains("unknown temp_ref $missing"),
                "{error:?}"
            );
            (error.op_index.expect("op index"), error.field_path.clone())
        })
        .collect();
    found.sort();
    let mut expected = vec![
        (0, "data.anchor_ids[0]".to_owned()),
        (0, "data.blocks[0].resource_id".to_owned()),
        (1, "data.resource_id".to_owned()),
        (2, "data.outline[0].children[0].card_id".to_owned()),
        (3, "data.exam_set_id".to_owned()),
        (3, "data.options[0].linked_card_ids[0]".to_owned()),
        (4, "data.from.id".to_owned()),
        (4, "data.to.id".to_owned()),
    ];
    expected.sort();
    assert_eq!(found, expected);
}

#[test]
fn declared_aliases_are_replaced_in_any_field() {
    let mut database = test_database();

    let target = knowledge_card();
    let target_id = target.id.as_str().to_owned();

    let mut referring = knowledge_card();
    referring.title = "$target".to_owned();
    referring.blocks = vec![ContentBlock::Markdown {
        text: "$target".to_owned(),
    }];

    let note = Note {
        id: reinforce_core::NoteId::generate(),
        subject: "mathematics".to_owned(),
        title: "outline".to_owned(),
        outline: vec![],
        view_settings: json!({}),
        status: CardStatus::Draft,
        created_at: Timestamp::now(),
        updated_at: Timestamp::now(),
        owner_user_id: test_owner_id(),
        visibility: Visibility::Public,
    };
    let mut note_value = serde_json::to_value(&note).unwrap();
    note_value["outline"] = json!([{"type": "card_ref", "card_id": "$target"}]);

    let operations = vec![
        BatchOperation::from_entity(
            OperationKind::KnowledgeCard,
            Some("$target".to_owned()),
            &target,
        )
        .unwrap(),
        BatchOperation::from_entity(OperationKind::KnowledgeCard, None, &referring).unwrap(),
        operation(OperationKind::Note, note_value),
    ];
    let SubmitOutcome::Accepted { proposal } =
        submit_batch(database.connection_mut(), Actor::Owner, operations).unwrap()
    else {
        panic!("declared aliases must resolve");
    };
    let ApprovalOutcome::Applied { .. } = approve_batch(
        database.connection_mut(),
        &proposal.id,
        ApprovalOptions {
            reviewer: Actor::Owner,
            promote_verified: false,
        },
    )
    .unwrap() else {
        panic!("approval must apply the batch");
    };

    let saved =
        reinforce_core::content_store::get_knowledge_card(database.connection(), &referring.id)
            .unwrap()
            .expect("referring card is stored");
    assert_eq!(saved.title, target_id);
    assert_eq!(
        saved.blocks,
        vec![ContentBlock::Markdown {
            text: target_id.clone(),
        }]
    );
    let saved_note = reinforce_core::content_store::get_note(database.connection(), &note.id)
        .unwrap()
        .expect("note is stored");
    assert_eq!(
        saved_note.outline,
        vec![reinforce_core::content::OutlineNode::CardRef { card_id: target.id }]
    );
}
