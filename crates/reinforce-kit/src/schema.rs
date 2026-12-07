//! Data-driven shape tables for entity TOML files.
//!
//! The workspace format mirrors the core entity JSON field for field. Rather
//! than mirroring the Rust types (which would drift the moment core adds a
//! field), this module only records *field names*, the shape of nested
//! structures, and the defaults `reinforce-kit` supplies. Types, enum values
//! and cross-entity rules stay with `reinforce-core`: the compiled JSON is
//! decoded by core itself, and a test compares every serialized core field with
//! these tables so a new core field is a failing test instead of silently
//! dropped input.

use serde_json::{Map, Value};

use crate::report::Diagnostic;
use crate::workspace::Kind;

#[derive(Debug, Clone, Copy)]
pub enum Default {
    /// Required: a missing field is an error.
    None,
    Null,
    EmptyArray,
    EmptyObject,
    False,
    Text(&'static str),
    Integer(i64),
}

impl Default {
    fn render(self) -> Option<Value> {
        match self {
            Self::None => None,
            Self::Null => Some(Value::Null),
            Self::EmptyArray => Some(Value::Array(Vec::new())),
            Self::EmptyObject => Some(Value::Object(Map::new())),
            Self::False => Some(Value::Bool(false)),
            Self::Text(text) => Some(Value::String(text.to_owned())),
            Self::Integer(number) => Some(Value::Number(number.into())),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Shape {
    /// Free-form JSON: no key or type checks (`metadata`, `view_settings`).
    Any,
    /// Leaf value whose type is checked by core when the entity is decoded.
    Value,
    Object(&'static [Field]),
    Array(&'static Shape),
    /// An object whose variant is selected by a string tag (`type`, `kind`).
    Tagged {
        tag: &'static str,
        variants: &'static [Variant],
    },
    /// A recursively nested outline tree. Handled by `apply_outline` because a
    /// `const` shape cannot reference itself.
    Outline,
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub shape: Shape,
    pub default: Default,
}

#[derive(Debug, Clone, Copy)]
pub struct Variant {
    pub tag: &'static str,
    pub fields: &'static [Field],
}

const fn required(name: &'static str, shape: Shape) -> Field {
    Field {
        name,
        shape,
        default: Default::None,
    }
}

const fn optional(name: &'static str, shape: Shape) -> Field {
    Field {
        name,
        shape,
        default: Default::Null,
    }
}

const fn with_default(name: &'static str, shape: Shape, default: Default) -> Field {
    Field {
        name,
        shape,
        default,
    }
}

const RECT: Shape = Shape::Object(&[
    required("x", Shape::Value),
    required("y", Shape::Value),
    required("w", Shape::Value),
    required("h", Shape::Value),
]);

const MEDIA_SPAN: Shape = Shape::Object(&[
    required("start_ms", Shape::Value),
    required("end_ms", Shape::Value),
]);

const NODE_BINDING: Shape = Shape::Object(&[
    required("node_id", Shape::Value),
    required("card_id", Shape::Value),
]);

const MASK: Shape = Shape::Object(&[required("group_id", Shape::Value), required("rect", RECT)]);

const PIN: Shape = Shape::Object(&[
    required("no", Shape::Value),
    required("x", Shape::Value),
    required("y", Shape::Value),
    required("label_x", Shape::Value),
    required("label_y", Shape::Value),
    required("term_primary", Shape::Value),
    optional("term_secondary", Shape::Value),
    optional("detail", Shape::Value),
    optional("hint", Shape::Value),
    optional("linked_card_id", Shape::Value),
]);

const BLOCK: Shape = Shape::Tagged {
    tag: "type",
    variants: &[
        Variant {
            tag: "markdown",
            fields: &[required("text", Shape::Value)],
        },
        Variant {
            tag: "math",
            fields: &[
                required("latex", Shape::Value),
                with_default("display", Shape::Value, Default::False),
            ],
        },
        Variant {
            tag: "diagram",
            fields: &[
                required("source", Shape::Value),
                required("syntax", Shape::Value),
                optional("svg_cache", Shape::Value),
                with_default(
                    "node_bindings",
                    Shape::Array(&NODE_BINDING),
                    Default::EmptyArray,
                ),
            ],
        },
        Variant {
            tag: "image_occlusion",
            fields: &[
                required("resource_id", Shape::Value),
                with_default("masks", Shape::Array(&MASK), Default::EmptyArray),
            ],
        },
        Variant {
            tag: "image",
            fields: &[
                required("resource_id", Shape::Value),
                with_default("alt", Shape::Value, Default::Text("")),
                optional("caption", Shape::Value),
            ],
        },
        Variant {
            tag: "interactive_pins",
            fields: &[
                required("resource_id", Shape::Value),
                optional("overlay_resource_id", Shape::Value),
                with_default("pins", Shape::Array(&PIN), Default::EmptyArray),
            ],
        },
    ],
};

const BLOCKS: Shape = Shape::Array(&BLOCK);

const NOTE: Shape = Shape::Object(&[
    required("subject", Shape::Value),
    required("title", Shape::Value),
    required("outline", Shape::Outline),
    with_default("view_settings", Shape::Any, Default::EmptyObject),
    with_default("status", Shape::Value, Default::Text("draft")),
]);

const ENDPOINT: Shape = Shape::Tagged {
    tag: "kind",
    variants: &[
        Variant {
            tag: "card",
            fields: &[required("id", Shape::Value)],
        },
        Variant {
            tag: "question",
            fields: &[required("id", Shape::Value)],
        },
        Variant {
            tag: "option",
            fields: &[required("id", Shape::Value), required("key", Shape::Value)],
        },
    ],
};

const OPTION: Shape = Shape::Object(&[
    required("key", Shape::Value),
    required("content", Shape::Value),
    optional("explanation", Shape::Value),
    with_default(
        "linked_card_ids",
        Shape::Array(&Shape::Value),
        Default::EmptyArray,
    ),
]);

const RESOURCE: Shape = Shape::Object(&[
    required("kind", Shape::Value),
    // `title` falls back to the asset file stem before the shape is applied.
    required("title", Shape::Value),
    optional("page_count", Shape::Value),
    optional("license", Shape::Value),
    optional("attribution_url", Shape::Value),
    optional("attribution_notice", Shape::Value),
    with_default("sensitivity", Shape::Value, Default::Text("normal")),
    with_default("export_policy", Shape::Value, Default::Text("allow")),
]);

const ANCHOR: Shape = Shape::Object(&[
    required("resource_id", Shape::Value),
    required("anchor_kind", Shape::Value),
    optional("pdf_page", Shape::Value),
    optional("printed_page", Shape::Value),
    optional("legend_pdf_page", Shape::Value),
    optional("rect", RECT),
    optional("media_span", MEDIA_SPAN),
]);

const KNOWLEDGE_CARD: Shape = Shape::Object(&[
    // `subject` falls back to the workspace default before the shape is applied.
    required("subject", Shape::Value),
    with_default("topics", Shape::Array(&Shape::Value), Default::EmptyArray),
    required("title", Shape::Value),
    required("blocks", BLOCKS),
    with_default(
        "anchor_ids",
        Shape::Array(&Shape::Value),
        Default::EmptyArray,
    ),
    with_default("status", Shape::Value, Default::Text("draft")),
    with_default("unsure_count", Shape::Value, Default::Integer(0)),
    with_default("metadata", Shape::Any, Default::EmptyObject),
]);

const EXAM_SET: Shape = Shape::Object(&[
    required("subject", Shape::Value),
    required("title", Shape::Value),
    required("source_kind", Shape::Value),
    optional("exam_year", Shape::Value),
    optional("source_resource_id", Shape::Value),
    optional("expected_questions", Shape::Value),
    with_default("metadata", Shape::Any, Default::EmptyObject),
    with_default("is_complete", Shape::Value, Default::False),
]);

const QUESTION_GROUP: Shape = Shape::Object(&[
    optional("exam_set_id", Shape::Value),
    optional("title", Shape::Value),
    with_default("shared_stem_blocks", BLOCKS, Default::EmptyArray),
]);

const QUESTION_CARD: Shape = Shape::Object(&[
    optional("exam_set_id", Shape::Value),
    optional("question_group_id", Shape::Value),
    optional("question_no", Shape::Value),
    required("subject", Shape::Value),
    with_default("topics", Shape::Array(&Shape::Value), Default::EmptyArray),
    required("stem_blocks", BLOCKS),
    with_default("explanation_blocks", BLOCKS, Default::EmptyArray),
    with_default(
        "anchor_ids",
        Shape::Array(&Shape::Value),
        Default::EmptyArray,
    ),
    required("question_type", Shape::Value),
    required("grading_mode", Shape::Value),
    with_default("options", Shape::Array(&OPTION), Default::EmptyArray),
    with_default("answer", Shape::Array(&Shape::Value), Default::EmptyArray),
    with_default(
        "accepted_answers",
        Shape::Array(&Shape::Array(&Shape::Value)),
        Default::EmptyArray,
    ),
    required("answer_source_kind", Shape::Value),
    optional("answer_basis", Shape::Value),
    optional("duplicate_question_id", Shape::Value),
    with_default("status", Shape::Value, Default::Text("draft")),
    with_default("unsure_count", Shape::Value, Default::Integer(0)),
    with_default("metadata", Shape::Any, Default::EmptyObject),
]);

const EDGE: Shape = Shape::Object(&[
    required("edge_type", Shape::Value),
    required("from", ENDPOINT),
    required("to", ENDPOINT),
]);

/// Top-level shape for one entity kind. `id`, `created_at`, `updated_at` and
/// `verification` are managed by the toolkit and rejected before this table is
/// consulted.
pub fn shape_for(kind: Kind) -> &'static Shape {
    match kind {
        Kind::Resource => &RESOURCE,
        Kind::Anchor => &ANCHOR,
        Kind::KnowledgeCard => &KNOWLEDGE_CARD,
        Kind::Note => &NOTE,
        Kind::ExamSet => &EXAM_SET,
        Kind::QuestionGroup => &QUESTION_GROUP,
        Kind::QuestionCard => &QUESTION_CARD,
        Kind::Edge => &EDGE,
    }
}

/// Managed fields are written by `reinforce-kit` or stamped by the core
/// batch engine; a hand-written value would be either overwritten (hiding a
/// mistake) or collide on import.
pub const MANAGED_FIELDS: [&str; 6] = [
    "id",
    "created_at",
    "updated_at",
    "verification",
    "owner_user_id",
    "visibility",
];

fn join(parent: &str, child: &str) -> String {
    if parent.is_empty() {
        child.to_owned()
    } else {
        format!("{parent}.{child}")
    }
}

/// Validates unknown and missing fields, and fills documented defaults.
pub fn apply(
    shape: &Shape,
    value: &mut Value,
    file: &str,
    path: &str,
    errors: &mut Vec<Diagnostic>,
) {
    match shape {
        Shape::Any | Shape::Value => {}
        Shape::Outline => apply_outline(value, file, path, errors),
        Shape::Array(item) => match value {
            Value::Array(items) => {
                for (index, item_value) in items.iter_mut().enumerate() {
                    apply(item, item_value, file, &format!("{path}[{index}]"), errors);
                }
            }
            _ => errors.push(Diagnostic::error(
                Some(file.to_owned()),
                path,
                "expected a list",
            )),
        },
        Shape::Object(fields) => {
            let Value::Object(map) = value else {
                errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    path,
                    "expected a table",
                ));
                return;
            };
            apply_fields(fields, map, file, path, errors, None);
        }
        Shape::Tagged { tag, variants } => {
            let Value::Object(map) = value else {
                errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    path,
                    "expected a table",
                ));
                return;
            };
            let Some(tag_value) = map.get(*tag).and_then(Value::as_str) else {
                errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    join(path, tag),
                    format!("missing required discriminator `{tag}`"),
                ));
                return;
            };
            let Some(variant) = variants.iter().find(|variant| variant.tag == tag_value) else {
                let known: Vec<&str> = variants.iter().map(|variant| variant.tag).collect();
                errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    join(path, tag),
                    format!("unknown value `{tag_value}`; expected one of {known:?}"),
                ));
                return;
            };
            apply_fields(variant.fields, map, file, path, errors, Some(tag));
        }
    }
}

/// Validates and fills defaults for the recursively nested note outline.
fn apply_outline(value: &mut Value, file: &str, path: &str, errors: &mut Vec<Diagnostic>) {
    let Value::Array(nodes) = value else {
        errors.push(Diagnostic::error(
            Some(file.to_owned()),
            path,
            "expected a list of outline nodes",
        ));
        return;
    };
    for (index, node) in nodes.iter_mut().enumerate() {
        let node_path = format!("{path}[{index}]");
        let Value::Object(map) = node else {
            errors.push(Diagnostic::error(
                Some(file.to_owned()),
                node_path,
                "expected an outline node table",
            ));
            continue;
        };
        let Some(tag) = map.get("type").and_then(Value::as_str).map(str::to_owned) else {
            errors.push(Diagnostic::error(
                Some(file.to_owned()),
                format!("{node_path}.type"),
                "missing required discriminator `type`",
            ));
            continue;
        };
        match tag.as_str() {
            "section" => {
                if !map.contains_key("heading") {
                    errors.push(Diagnostic::error(
                        Some(file.to_owned()),
                        format!("{node_path}.heading"),
                        "missing required field `heading`",
                    ));
                }
                if !map.contains_key("intro_markdown") {
                    map.insert("intro_markdown".to_owned(), Value::Null);
                }
                if !map.contains_key("children") {
                    map.insert("children".to_owned(), Value::Array(Vec::new()));
                }
                if let Some(children) = map.get_mut("children") {
                    apply_outline(children, file, &format!("{node_path}.children"), errors);
                }
                for key in map.keys() {
                    if !matches!(
                        key.as_str(),
                        "type" | "heading" | "intro_markdown" | "children"
                    ) {
                        errors.push(Diagnostic::error(
                            Some(file.to_owned()),
                            format!("{node_path}.{key}"),
                            format!("unknown field `{key}`"),
                        ));
                    }
                }
            }
            "card_ref" => {
                if !map.contains_key("card_id") {
                    errors.push(Diagnostic::error(
                        Some(file.to_owned()),
                        format!("{node_path}.card_id"),
                        "missing required field `card_id`",
                    ));
                }
                for key in map.keys() {
                    if !matches!(key.as_str(), "type" | "card_id") {
                        errors.push(Diagnostic::error(
                            Some(file.to_owned()),
                            format!("{node_path}.{key}"),
                            format!("unknown field `{key}`"),
                        ));
                    }
                }
            }
            other => errors.push(Diagnostic::error(
                Some(file.to_owned()),
                format!("{node_path}.type"),
                format!("unknown outline node type `{other}`; expected `section` or `card_ref`"),
            )),
        }
    }
}

fn apply_fields(
    fields: &'static [Field],
    map: &mut Map<String, Value>,
    file: &str,
    path: &str,
    errors: &mut Vec<Diagnostic>,
    skip: Option<&'static str>,
) {
    for field in fields {
        match map.get_mut(field.name) {
            Some(child) => apply(&field.shape, child, file, &join(path, field.name), errors),
            None => match field.default.render() {
                Some(value) => {
                    map.insert(field.name.to_owned(), value);
                }
                None => errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    join(path, field.name),
                    format!("missing required field `{}`", field.name),
                )),
            },
        }
    }
    for key in map.keys() {
        if Some(key.as_str()) == skip {
            continue;
        }
        if !fields.iter().any(|field| field.name == key) {
            errors.push(Diagnostic::error(
                Some(file.to_owned()),
                join(path, key),
                format!("unknown field `{key}`"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use reinforce_core::{
        Anchor, ContentBlock, Edge, EdgeEndpoint, ExamSet, KnowledgeCard, Note, QuestionCard,
        QuestionGroup, Resource,
    };
    use serde::de::DeserializeOwned;

    fn object_names(shape: &Shape) -> BTreeSet<String> {
        match shape {
            Shape::Object(fields) => fields.iter().map(|field| field.name.to_owned()).collect(),
            other => panic!("expected an object shape, got {other:?}"),
        }
    }

    fn variant_names(tag: &str) -> BTreeSet<String> {
        let Shape::Tagged { variants, .. } = &BLOCK else {
            panic!("block shape must be tagged")
        };
        variants
            .iter()
            .find(|variant| variant.tag == tag)
            .unwrap_or_else(|| panic!("no block variant {tag}"))
            .fields
            .iter()
            .map(|field| field.name.to_owned())
            .collect()
    }

    fn serialized_names(value: &Value) -> BTreeSet<String> {
        value
            .as_object()
            .expect("serialized entity is an object")
            .keys()
            .cloned()
            .collect()
    }

    fn decode<T: DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).expect("sample decodes into the core type")
    }

    fn entity_shape_names(
        kind: crate::workspace::Kind,
        keys: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut expected = object_names(shape_for(kind));
        for managed in MANAGED_FIELDS {
            if keys.contains(managed) {
                expected.insert(managed.to_owned());
            }
        }
        if kind == crate::workspace::Kind::Resource {
            for computed in ["sha256", "byte_size", "width", "height", "created_at"] {
                if keys.contains(computed) {
                    expected.insert(computed.to_owned());
                }
            }
        }
        expected
    }

    /// Every field core serializes for an entity must be either managed by the
    /// toolkit or listed in the shape table. When core gains a field this test
    /// fails instead of the field being silently treated as unknown input.
    #[test]
    fn entity_shapes_cover_every_core_field() {
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let demo = manifest.join("../../fixtures/demo/bundle.jsonl");
        let text = std::fs::read_to_string(demo).expect("read demo bundle");
        let mut covered: BTreeSet<&str> = BTreeSet::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let parsed: reinforce_core::BatchOperation =
                serde_json::from_str(line).expect("demo line");
            let data = parsed.data().clone();
            let (_token, shape_kind, keys) = match parsed.kind() {
                reinforce_core::OperationKind::Resource => {
                    let entity: Resource = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("resource", crate::workspace::Kind::Resource, keys)
                }
                reinforce_core::OperationKind::Anchor => {
                    let entity: Anchor = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("anchor", crate::workspace::Kind::Anchor, keys)
                }
                reinforce_core::OperationKind::KnowledgeCard => {
                    let entity: KnowledgeCard = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("card", crate::workspace::Kind::KnowledgeCard, keys)
                }
                reinforce_core::OperationKind::Note => {
                    let entity: Note = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("note", crate::workspace::Kind::Note, keys)
                }
                reinforce_core::OperationKind::ExamSet => {
                    let entity: ExamSet = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("exam_set", crate::workspace::Kind::ExamSet, keys)
                }
                reinforce_core::OperationKind::QuestionCard => {
                    let entity: QuestionCard = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("question", crate::workspace::Kind::QuestionCard, keys)
                }
                reinforce_core::OperationKind::Edge => {
                    let entity: Edge = decode(data);
                    let keys = serialized_names(&serde_json::to_value(&entity).expect("json"));
                    ("edge", crate::workspace::Kind::Edge, keys)
                }
                reinforce_core::OperationKind::QuestionGroup => continue,
            };
            assert_eq!(
                keys,
                entity_shape_names(shape_kind, &keys),
                "shape drift for {shape_kind:?}"
            );
            covered.insert(shape_kind.token());
        }

        // The demo fixture has no question group; check it with a full snapshot.
        let group: QuestionGroup = decode(serde_json::json!({
            "id": "01a21714-c98d-7931-a48a-6a1d5cd348bd",
            "exam_set_id": null,
            "title": null,
            "shared_stem_blocks": []
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&group).expect("json")),
            entity_shape_names(
                crate::workspace::Kind::QuestionGroup,
                &serialized_names(&serde_json::to_value(&group).expect("json"))
            )
        );
        covered.insert("group");

        for kind in crate::workspace::Kind::ALL {
            assert!(covered.contains(kind.token()), "no sample for {kind:?}");
        }
    }

    #[test]
    fn block_shapes_cover_every_core_field() {
        let samples = [
            ("markdown", r#"{"type":"markdown","text":"text"}"#),
            ("math", r#"{"type":"math","latex":"x","display":true}"#),
            (
                "diagram",
                r#"{"type":"diagram","source":"a-->b","syntax":"mermaid","svg_cache":null,"node_bindings":[]}"#,
            ),
            (
                "image_occlusion",
                r#"{"type":"image_occlusion","resource_id":"01a21714-c98c-7bfe-8cf8-a60b84573f56","masks":[]}"#,
            ),
            (
                "image",
                r#"{"type":"image","resource_id":"01a21714-c98c-7bfe-8cf8-a60b84573f56","alt":"","caption":null}"#,
            ),
            (
                "interactive_pins",
                r#"{"type":"interactive_pins","resource_id":"01a21714-c98c-7bfe-8cf8-a60b84573f56","overlay_resource_id":null,"pins":[]}"#,
            ),
        ];
        for (tag, sample) in samples {
            let block: ContentBlock = serde_json::from_str(sample).expect("block sample decodes");
            let mut keys = serialized_names(&serde_json::to_value(&block).expect("json"));
            keys.remove("type");
            assert_eq!(keys, variant_names(tag), "shape drift for block {tag}");
        }
    }

    #[test]
    fn nested_shapes_cover_every_core_field() {
        use reinforce_core::content::{
            DiagramNodeBinding, MediaSpan, NormalizedRect, OcclusionMask, OutlineNode, Pin,
            QuestionOption,
        };

        let option: QuestionOption = decode(serde_json::json!({
            "key": "A", "content": "alpha", "explanation": null, "linked_card_ids": []
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&option).expect("json")),
            object_names(&OPTION)
        );

        let pin: Pin = decode(serde_json::json!({
            "no": 1, "x": 0.1, "y": 0.2, "label_x": 0.3, "label_y": 0.4,
            "term_primary": "term", "term_secondary": null, "detail": null,
            "hint": null, "linked_card_id": null
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&pin).expect("json")),
            object_names(&PIN)
        );

        let mask: OcclusionMask = decode(serde_json::json!({
            "group_id": "g",
            "rect": {"x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0}
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&mask).expect("json")),
            object_names(&MASK)
        );

        let binding: DiagramNodeBinding = decode(serde_json::json!({
            "node_id": "n", "card_id": "01a21714-c98d-716e-9b53-ead7c8ee810f"
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&binding).expect("json")),
            object_names(&NODE_BINDING)
        );

        let rect: NormalizedRect =
            decode(serde_json::json!({"x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0}));
        assert_eq!(
            serialized_names(&serde_json::to_value(rect).expect("json")),
            object_names(&RECT)
        );

        let span: MediaSpan = decode(serde_json::json!({"start_ms": 0, "end_ms": 1}));
        assert_eq!(
            serialized_names(&serde_json::to_value(span).expect("json")),
            object_names(&MEDIA_SPAN)
        );

        let endpoint_card: EdgeEndpoint = decode(serde_json::json!({
            "kind": "card", "id": "01a21714-c98d-716e-9b53-ead7c8ee810f"
        }));
        let endpoint_option: EdgeEndpoint = decode(serde_json::json!({
            "kind": "option", "id": "01a21714-c98d-70f7-90ba-1bced11dd072", "key": "A"
        }));
        let Shape::Tagged { variants, .. } = &ENDPOINT else {
            panic!("endpoint shape must be tagged")
        };
        let expected = |tag: &str| -> BTreeSet<String> {
            variants
                .iter()
                .find(|variant| variant.tag == tag)
                .expect("endpoint variant")
                .fields
                .iter()
                .map(|field| field.name.to_owned())
                .chain(std::iter::once("kind".to_owned()))
                .collect()
        };
        assert_eq!(
            serialized_names(&serde_json::to_value(&endpoint_card).expect("json")),
            expected("card")
        );
        assert_eq!(
            serialized_names(&serde_json::to_value(&endpoint_option).expect("json")),
            expected("option")
        );

        let section: OutlineNode = decode(serde_json::json!({
            "type": "section", "heading": "h", "intro_markdown": null, "children": []
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&section).expect("json")),
            ["heading", "intro_markdown", "children", "type"]
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<BTreeSet<_>>()
        );
        let card_ref: OutlineNode = decode(serde_json::json!({
            "type": "card_ref", "card_id": "01a21714-c98d-716e-9b53-ead7c8ee810f"
        }));
        assert_eq!(
            serialized_names(&serde_json::to_value(&card_ref).expect("json")),
            ["card_id", "type"]
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<BTreeSet<_>>()
        );
    }
}
