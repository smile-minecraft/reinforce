//! Machine-readable description of the batch format exposed by `schema_get`.
//!
//! Examples are built from the real domain structs and serialised, so a renamed
//! or added field shows up here automatically; the accompanying tests run every
//! example through `prepare` and `validate_snapshot`, so a documented example
//! that no longer validates fails CI instead of misleading an agent.

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::content::{
    Anchor, ContentBlock, Edge, EdgeEndpoint, ExamSet, KnowledgeCard, Note, OutlineNode,
    QuestionCard, QuestionGroup, QuestionOption, Resource,
};
use crate::hash::ContentHash;
use crate::primitives::{
    AnchorId, AnchorKind, AnswerSourceKind, CardStatus, DiagramSyntax, EdgeId, EdgeType, ExamSetId,
    ExportPolicy, GradingMode, KnowledgeCardId, NoteId, QuestionCardId, QuestionGroupId,
    QuestionType, ResourceId, ResourceKind, Sensitivity, SourceKind, UserId, Verification,
    Visibility,
};
use crate::proposal::BATCH_FORMAT;
use crate::timestamp::Timestamp;

/// One documented batch operation. `data` may use `$alias` ids; the alias is
/// also exposed as `temp_ref`.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityExample {
    pub op: &'static str,
    pub temp_ref: &'static str,
    pub data: Value,
}

fn sample_owner() -> UserId {
    "01900000-0000-7000-8000-000000000001"
        .parse()
        .expect("the documented sample owner is a valid UserId")
}

fn ts() -> Timestamp {
    "2026-01-01T00:00:00.000000Z"
        .parse()
        .expect("the documented timestamp is valid")
}

/// Declared shape of one documented field.
#[derive(Debug, Clone, Copy)]
struct FieldSpec {
    kind: &'static str,
    nullable: bool,
    /// Accepted wire values for an enumerated field.
    allowed: Option<&'static [&'static str]>,
}

const fn field(kind: &'static str) -> FieldSpec {
    FieldSpec {
        kind,
        nullable: false,
        allowed: None,
    }
}

const fn nullable(kind: &'static str) -> FieldSpec {
    FieldSpec {
        kind,
        nullable: true,
        allowed: None,
    }
}

const fn enum_field(allowed: &'static [&'static str]) -> FieldSpec {
    FieldSpec {
        kind: "string",
        nullable: false,
        allowed: Some(allowed),
    }
}

const RESOURCE_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("kind", enum_field(ResourceKind::ALL)),
    ("title", field("string")),
    ("sha256", field("string")),
    ("byte_size", field("integer")),
    ("page_count", nullable("integer")),
    ("width", nullable("integer")),
    ("height", nullable("integer")),
    ("license", nullable("string")),
    ("attribution_url", nullable("string")),
    ("attribution_notice", nullable("string")),
    ("sensitivity", enum_field(Sensitivity::ALL)),
    ("export_policy", enum_field(ExportPolicy::ALL)),
    ("created_at", field("string")),
    ("owner_user_id", field("string")),
    ("visibility", enum_field(Visibility::ALL)),
];

const ANCHOR_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("resource_id", field("string")),
    ("anchor_kind", enum_field(AnchorKind::ALL)),
    ("pdf_page", nullable("integer")),
    ("printed_page", nullable("integer")),
    ("legend_pdf_page", nullable("integer")),
    ("rect", nullable("object")),
    ("media_span", nullable("object")),
];

const EXAM_SET_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("subject", field("string")),
    ("title", field("string")),
    ("source_kind", enum_field(SourceKind::ALL)),
    ("exam_year", nullable("integer")),
    ("source_resource_id", nullable("string")),
    ("expected_questions", nullable("integer")),
    ("metadata", field("object")),
    ("is_complete", field("boolean")),
    ("owner_user_id", field("string")),
    ("visibility", enum_field(Visibility::ALL)),
];

const QUESTION_GROUP_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("exam_set_id", nullable("string")),
    ("title", nullable("string")),
    ("shared_stem_blocks", field("array")),
    ("owner_user_id", field("string")),
    ("visibility", enum_field(Visibility::ALL)),
];

const KNOWLEDGE_CARD_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("subject", field("string")),
    ("topics", field("array")),
    ("title", field("string")),
    ("blocks", field("array")),
    ("anchor_ids", field("array")),
    ("status", enum_field(CardStatus::ALL)),
    ("verification", enum_field(Verification::ALL)),
    ("unsure_count", field("integer")),
    ("metadata", field("object")),
    ("created_at", field("string")),
    ("updated_at", field("string")),
    ("owner_user_id", field("string")),
    ("visibility", enum_field(Visibility::ALL)),
];

const NOTE_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("subject", field("string")),
    ("title", field("string")),
    ("outline", field("array")),
    ("view_settings", field("object")),
    ("status", enum_field(CardStatus::ALL)),
    ("created_at", field("string")),
    ("updated_at", field("string")),
    ("owner_user_id", field("string")),
    ("visibility", enum_field(Visibility::ALL)),
];

const QUESTION_CARD_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("exam_set_id", nullable("string")),
    ("question_group_id", nullable("string")),
    ("question_no", nullable("integer")),
    ("subject", field("string")),
    ("topics", field("array")),
    ("stem_blocks", field("array")),
    ("explanation_blocks", field("array")),
    ("anchor_ids", field("array")),
    ("question_type", enum_field(QuestionType::ALL)),
    ("grading_mode", enum_field(GradingMode::ALL)),
    ("options", field("array")),
    ("answer", field("array")),
    ("accepted_answers", field("array")),
    ("answer_source_kind", enum_field(AnswerSourceKind::ALL)),
    ("answer_basis", nullable("string")),
    ("duplicate_question_id", nullable("string")),
    ("status", enum_field(CardStatus::ALL)),
    ("verification", enum_field(Verification::ALL)),
    ("unsure_count", field("integer")),
    ("metadata", field("object")),
    ("created_at", field("string")),
    ("updated_at", field("string")),
    ("owner_user_id", field("string")),
    ("visibility", enum_field(Visibility::ALL)),
];

const EDGE_FIELDS: &[(&str, FieldSpec)] = &[
    ("id", field("string")),
    ("edge_type", enum_field(EdgeType::ALL)),
    ("from", field("object")),
    ("to", field("object")),
    ("created_at", field("string")),
];

/// Declared types for one operation, kept alongside the real structs: a field
/// added to a domain struct without a spec is caught by the schema tests.
fn field_specs(op: &str) -> &'static [(&'static str, FieldSpec)] {
    match op {
        "resource" => RESOURCE_FIELDS,
        "anchor" => ANCHOR_FIELDS,
        "exam_set" => EXAM_SET_FIELDS,
        "question_group" => QUESTION_GROUP_FIELDS,
        "knowledge_card" => KNOWLEDGE_CARD_FIELDS,
        "note" => NOTE_FIELDS,
        "question_card" => QUESTION_CARD_FIELDS,
        "edge" => EDGE_FIELDS,
        _ => &[],
    }
}

fn replace_strings(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::String(text) => {
            if text == from {
                *text = to.to_owned();
            }
        }
        Value::Array(items) => {
            for item in items {
                replace_strings(item, from, to);
            }
        }
        Value::Object(map) => {
            for child in map.values_mut() {
                replace_strings(child, from, to);
            }
        }
        _ => {}
    }
}

fn example<T: Serialize>(
    op: &'static str,
    temp_ref: &'static str,
    entity: &T,
    replacements: &[(&str, &str)],
) -> EntityExample {
    let mut data = serde_json::to_value(entity).expect("documented entities serialise");
    for (from, to) in replacements {
        replace_strings(&mut data, from, to);
    }
    EntityExample { op, temp_ref, data }
}

/// Documented fields for one operation, with the real type of each field.
fn field_map(op: &str, data: &Value) -> Map<String, Value> {
    let mut fields = Map::new();
    for (name, spec) in field_specs(op) {
        let mut entry = Map::new();
        entry.insert("type".to_owned(), json!(spec.kind));
        entry.insert("nullable".to_owned(), json!(spec.nullable));
        if let Some(allowed) = spec.allowed {
            entry.insert("allowed".to_owned(), json!(allowed));
        }
        if let Some(value) = data.get(*name) {
            debug_assert!(
                spec.nullable || !value.is_null(),
                "documented field {op}.{name} is null but not nullable"
            );
        }
        fields.insert((*name).to_owned(), Value::Object(entry));
    }
    fields
}

fn option(key: &str) -> QuestionOption {
    QuestionOption {
        key: key.to_owned(),
        content: format!("option {key}"),
        explanation: None,
        linked_card_ids: Vec::new(),
    }
}

/// One minimal, valid batch covering every entity kind, in dependency order.
pub fn entity_examples() -> Vec<EntityExample> {
    let timestamp = ts();
    let resource = Resource {
        id: ResourceId::generate(),
        kind: ResourceKind::Pdf,
        title: "Mechanics Textbook".to_owned(),
        sha256: ContentHash::from_bytes(b"documented-resource-bytes"),
        byte_size: 24,
        page_count: Some(120),
        width: None,
        height: None,
        license: Some("CC0-1.0".to_owned()),
        attribution_url: Some("https://example.org/source".to_owned()),
        attribution_notice: None,
        sensitivity: Sensitivity::Normal,
        export_policy: ExportPolicy::Allow,
        created_at: timestamp,
            owner_user_id: sample_owner(),
            visibility: Visibility::Public,
    };
    let anchor = Anchor {
        id: AnchorId::generate(),
        resource_id: resource.id.clone(),
        anchor_kind: AnchorKind::PdfPage,
        pdf_page: Some(3),
        printed_page: Some(3),
        legend_pdf_page: None,
        rect: None,
        media_span: None,
    };
    let exam_set = ExamSet {
        id: ExamSetId::generate(),
        subject: "physics".to_owned(),
        title: "Midterm Practice".to_owned(),
        source_kind: SourceKind::Original,
        exam_year: None,
        source_resource_id: None,
        expected_questions: None,
        metadata: json!({}),
        is_complete: false,
            owner_user_id: sample_owner(),
            visibility: Visibility::Public,
    };
    let question_group = QuestionGroup {
        id: QuestionGroupId::generate(),
        exam_set_id: Some(exam_set.id.clone()),
        title: Some("Shared passage".to_owned()),
        shared_stem_blocks: vec![ContentBlock::Markdown {
            text: "A block slides down a frictionless ramp.".to_owned(),
        }],
            owner_user_id: sample_owner(),
            visibility: Visibility::Public,
    };
    let knowledge_card = KnowledgeCard {
        id: KnowledgeCardId::generate(),
        subject: "physics".to_owned(),
        topics: vec!["mechanics".to_owned()],
        title: "Newton Second Law".to_owned(),
        blocks: vec![ContentBlock::Markdown {
            text: "F = m a".to_owned(),
        }],
        anchor_ids: vec![anchor.id.clone()],
        status: CardStatus::Draft,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: timestamp,
        updated_at: timestamp,
            owner_user_id: sample_owner(),
            visibility: Visibility::Public,
    };
    let note = Note {
        id: NoteId::generate(),
        subject: "physics".to_owned(),
        title: "Classical Mechanics Notes".to_owned(),
        outline: vec![OutlineNode::Section {
            heading: "Dynamics".to_owned(),
            intro_markdown: None,
            children: vec![OutlineNode::CardRef {
                card_id: knowledge_card.id.clone(),
            }],
        }],
        view_settings: json!({}),
        status: CardStatus::Draft,
        created_at: timestamp,
        updated_at: timestamp,
            owner_user_id: sample_owner(),
            visibility: Visibility::Public,
    };
    let question_card = QuestionCard {
        id: QuestionCardId::generate(),
        exam_set_id: Some(exam_set.id.clone()),
        question_group_id: Some(question_group.id.clone()),
        question_no: Some(1),
        subject: "physics".to_owned(),
        topics: vec!["mechanics".to_owned()],
        stem_blocks: vec![ContentBlock::Markdown {
            text: "Which law states F = m a?".to_owned(),
        }],
        explanation_blocks: Vec::new(),
        anchor_ids: Vec::new(),
        question_type: QuestionType::SingleChoice,
        grading_mode: GradingMode::Exact,
        options: vec![option("A"), option("B")],
        answer: vec!["A".to_owned()],
        accepted_answers: Vec::new(),
        answer_source_kind: AnswerSourceKind::OriginalAuthored,
        answer_basis: Some("Standard definition of Newton's second law.".to_owned()),
        duplicate_question_id: None,
        status: CardStatus::Draft,
        verification: Verification::Unchecked,
        unsure_count: 0,
        metadata: json!({}),
        created_at: timestamp,
        updated_at: timestamp,
            owner_user_id: sample_owner(),
            visibility: Visibility::Public,
    };
    let edge = Edge {
        id: EdgeId::generate(),
        edge_type: EdgeType::Tests,
        from: EdgeEndpoint::Question {
            id: question_card.id.clone(),
        },
        to: EdgeEndpoint::Card {
            id: knowledge_card.id.clone(),
        },
        created_at: timestamp,
    };

    let resource_id = resource.id.as_str();
    let anchor_id = anchor.id.as_str();
    let exam_set_id = exam_set.id.as_str();
    let group_id = question_group.id.as_str();
    let card_id = knowledge_card.id.as_str();
    let note_id = note.id.as_str();
    let question_id = question_card.id.as_str();
    let edge_id = edge.id.as_str();

    vec![
        example("resource", "$res1", &resource, &[(&resource_id, "$res1")]),
        example(
            "anchor",
            "$anc1",
            &anchor,
            &[(&anchor_id, "$anc1"), (&resource_id, "$res1")],
        ),
        example("exam_set", "$exam1", &exam_set, &[(&exam_set_id, "$exam1")]),
        example(
            "question_group",
            "$group1",
            &question_group,
            &[(&group_id, "$group1"), (&exam_set_id, "$exam1")],
        ),
        example(
            "knowledge_card",
            "$card1",
            &knowledge_card,
            &[(&card_id, "$card1"), (&anchor_id, "$anc1")],
        ),
        example(
            "note",
            "$note1",
            &note,
            &[(&note_id, "$note1"), (&card_id, "$card1")],
        ),
        example(
            "question_card",
            "$q1",
            &question_card,
            &[
                (&question_id, "$q1"),
                (&exam_set_id, "$exam1"),
                (&group_id, "$group1"),
            ],
        ),
        example(
            "edge",
            "$edge1",
            &edge,
            &[
                (&edge_id, "$edge1"),
                (&question_id, "$q1"),
                (&card_id, "$card1"),
            ],
        ),
    ]
}

fn question_alias(question_type: QuestionType) -> &'static str {
    match question_type {
        QuestionType::SingleChoice => "$single_choice",
        QuestionType::MultipleChoice => "$multiple_choice",
        QuestionType::ShortAnswer => "$short_answer",
        QuestionType::Vocab => "$vocab",
        QuestionType::ImageQa => "$image_qa",
        QuestionType::ImageOcclusion => "$image_occlusion",
        QuestionType::PinIdentify => "$pin_identify",
        QuestionType::PinLocate => "$pin_locate",
    }
}

/// One valid, standalone question per question type. Each example carries the
/// smallest answer/option combination that satisfies the grading rules.
pub fn question_type_examples() -> Vec<EntityExample> {
    QuestionType::ALL
        .iter()
        .filter_map(|wire| wire.parse::<QuestionType>().ok())
        .map(|question_type| {
            let (options, answer) = match question_type {
                QuestionType::SingleChoice => {
                    (vec![option("A"), option("B")], vec!["A".to_owned()])
                }
                QuestionType::MultipleChoice => (
                    vec![option("A"), option("B"), option("C")],
                    vec!["A".to_owned(), "C".to_owned()],
                ),
                _ => (Vec::new(), vec!["reference answer".to_owned()]),
            };
            let card = QuestionCard {
                id: QuestionCardId::generate(),
                exam_set_id: None,
                question_group_id: None,
                question_no: None,
                subject: "physics".to_owned(),
                topics: Vec::new(),
                stem_blocks: vec![ContentBlock::Markdown {
                    text: format!("{} example stem", question_type.as_str()),
                }],
                explanation_blocks: Vec::new(),
                anchor_ids: Vec::new(),
                question_type,
                grading_mode: GradingMode::Exact,
                options,
                answer,
                accepted_answers: Vec::new(),
                answer_source_kind: AnswerSourceKind::OriginalAuthored,
                answer_basis: Some("documented example answer".to_owned()),
                duplicate_question_id: None,
                status: CardStatus::Draft,
                verification: Verification::Unchecked,
                unsure_count: 0,
                metadata: json!({}),
                created_at: ts(),
                updated_at: ts(),
                owner_user_id: sample_owner(),
                visibility: Visibility::Public,
            };
            let alias = question_alias(question_type);
            let id = card.id.as_str();
            example("question_card", alias, &card, &[(&id, alias)])
        })
        .collect()
}

fn block_examples() -> Value {
    let image = ContentBlock::Image {
        resource_id: ResourceId::generate(),
        alt: "A labelled diagram".to_owned(),
        caption: None,
    };
    let mut image_json = serde_json::to_value(&image).expect("image block serialises");
    if let ContentBlock::Image { resource_id, .. } = &image {
        replace_strings(&mut image_json, &resource_id.as_str(), "$image1");
    }

    Value::Array(vec![
        json!({
            "name": "markdown",
            "description": "Short prose, closing remarks or references.",
            "example": {"type": "markdown", "text": "A short paragraph."}
        }),
        json!({
            "name": "math",
            "description": "LaTeX rendered by the client; display toggles block layout.",
            "example": {"type": "math", "latex": "F = ma", "display": true}
        }),
        json!({
            "name": "diagram",
            "description": "Renderer source plus optional cached SVG and card bindings.",
            "example": serde_json::to_value(ContentBlock::Diagram {
                source: "graph TD; A-->B;".to_owned(),
                syntax: DiagramSyntax::Mermaid,
                svg_cache: None,
                node_bindings: Vec::new(),
            })
            .expect("diagram block serialises")
        }),
        json!({
            "name": "image",
            "description": "References an uploaded image resource; the blob must exist.",
            "example": image_json
        }),
        json!({
            "name": "image_occlusion",
            "description": "Image question with masked regions; each mask has a group id and a normalized rect.",
            "example": {
                "type": "image_occlusion",
                "resource_id": "$image1",
                "masks": [{"group_id": "g1", "rect": {"x": 0.1, "y": 0.1, "w": 0.2, "h": 0.2}}]
            }
        }),
        json!({
            "name": "interactive_pins",
            "description": "Pins over a resource image, optionally with an aspect-matched overlay.",
            "example": {
                "type": "interactive_pins",
                "resource_id": "$image1",
                "overlay_resource_id": null,
                "pins": [{
                    "no": 1,
                    "x": 0.2, "y": 0.3, "label_x": 0.4, "label_y": 0.3,
                    "term_primary": "mitochondrion",
                    "term_secondary": null,
                    "detail": null,
                    "hint": null,
                    "linked_card_id": null
                }]
            }
        }),
    ])
}

const RULES: &[&str] = &[
    "Every operation needs an `op` and a `data` object; `temp_ref` is an optional `$alias`.",
    "Omit `id` or use the same `$alias` as `temp_ref`; the server assigns permanent UUIDv7 ids.",
    "Ids and every field ending in `_id` or `_ids` resolve `$alias` references; other `$` text stays literal.",
    "Agents always get verification=unchecked; only the owner can submit verified content.",
    "A complete exam set (is_complete=true) must declare expected_questions and number every question from 1 without gaps.",
    "Answer provenance: inferred, original_authored and duplicate_question answers need a non-empty answer_basis.",
    "Choice questions must declare options and every answer key must exist in them; single_choice with exact grading takes exactly one key.",
    "Image blocks must reference an uploaded image resource; upload the bytes first with resource_upload or resource_upload_begin.",
    "Nothing is written by proposal_validate; a successful submission stores a proposal for review unless the token may publish directly.",
];

/// Full document returned by the `schema_get` tool.
pub fn document() -> Value {
    let entities = entity_examples();
    let mut operations = Map::new();
    for entity in &entities {
        operations.insert(
            entity.op.to_owned(),
            json!({
                "temp_ref_example": entity.temp_ref,
                "fields": field_map(entity.op, &entity.data),
                "example_data": entity.data,
            }),
        );
    }
    json!({
        "format": BATCH_FORMAT,
        "read_only_fields": [
            "id (server assigned when omitted or aliased)",
            "verification (forced unchecked for agents)",
            "created_at",
            "updated_at",
            "search_text",
            "sync_cursor"
        ],
        "operations": operations,
        "example_batch": entities
            .iter()
            .map(|entity| json!({"op": entity.op, "temp_ref": entity.temp_ref, "data": entity.data}))
            .collect::<Vec<_>>(),
        "block_types": block_examples(),
        "question_types": question_type_examples()
            .iter()
            .map(|entity| json!({
                "type": entity.data["question_type"],
                "example": {"op": entity.op, "temp_ref": entity.temp_ref, "data": entity.data},
            }))
            .collect::<Vec<_>>(),
        "question_type_notes": {
            "single_choice": "exact grading takes exactly one key; use any_accepted for multi-key items",
            "multiple_choice": "exact grading takes one or more keys from the declared options",
            "short_answer": "free text; any_accepted compares against accepted_answers",
            "vocab": "free text; typically forward/reverse drills",
            "image_qa": "attach the picture as an image block and reference the uploaded resource",
            "image_occlusion": "use an image_occlusion block; masks carry a group id and a rect",
            "pin_identify": "use an interactive_pins block over the uploaded image",
            "pin_locate": "use an interactive_pins block; the answer lists pin numbers"
        },
        "rules": RULES,
    })
}
