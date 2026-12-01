//! Tool input schemas rewritten for strict client validators.
//!
//! `schemars` emits draft 2020-12 JSON Schema, which the MCP specification
//! allows but several agent clients cannot ingest: Gemini and OpenAI build
//! their function declarations from the schema and reject a `type` array, a
//! `format` such as `uint32`, and a `$ref` into `$defs`. Arguments are still
//! deserialized by serde when a tool is called, so rewriting the advertised
//! schema changes only what clients are told about a tool, never how a call is
//! parsed or validated.

use serde_json::{Map, Value};

/// Keyword holding the reusable definitions. Every reference into it is inlined
/// before a schema leaves the server.
const DEFS: &str = "$defs";

/// Prefix of a reference into [`DEFS`].
const DEFS_REF: &str = "#/$defs/";

/// `format` values that Rust number types give a schema. JSON Schema defines no
/// numeric format, and the clients that read these schemas accept only their own
/// closed set, so the constraint is dropped in favour of `minimum`/`maximum`.
pub(super) const NON_STANDARD_FORMATS: &[&str] = &[
    "uint", "uint8", "uint16", "uint32", "uint64", "int8", "int16", "int32", "int64", "usize",
    "isize", "float", "double", "decimal",
];

/// Keywords whose value is a single subschema.
const SUBSCHEMA_KEYWORDS: &[&str] = &["items", "not"];

/// Keywords whose value is a list of subschemas.
const SUBSCHEMA_LIST_KEYWORDS: &[&str] = &["anyOf", "oneOf", "allOf"];

/// Keywords that make a schema meaningful without a `type` of its own.
const TYPELESS_KEYWORDS: &[&str] = &["$ref", "anyOf", "oneOf", "allOf", "enum", "const", "not"];

/// Rewrites one tool input schema into a single self-contained object schema.
///
/// The result keeps `type: "object"` at the root, no `$schema`, no `$defs`, and
/// leaves every property with one plain `type` string.
pub(super) fn normalize(root: Map<String, Value>) -> Map<String, Value> {
    let definitions = match root.get(DEFS) {
        Some(Value::Object(definitions)) => definitions.clone(),
        _ => Map::new(),
    };
    let mut node = Value::Object(root);
    rewrite(&mut node, &definitions, &mut Vec::new());
    match node {
        Value::Object(root) => root,
        _ => Map::new(),
    }
}

/// Rewrites `node` in place, replacing a definition reference with the
/// definition itself so no `$ref` survives.
fn rewrite(node: &mut Value, definitions: &Map<String, Value>, inlining: &mut Vec<String>) {
    if let Some(name) = definition_name(node) {
        if let Some(definition) = definitions.get(name)
            && !inlining.iter().any(|seen| seen == name)
        {
            let mut replacement = definition.clone();
            inherit_description(node, &mut replacement);
            inlining.push(name.to_owned());
            rewrite(&mut replacement, definitions, inlining);
            inlining.pop();
            *node = replacement;
            return;
        }
    }
    let Some(fields) = node.as_object_mut() else {
        return;
    };
    fields.remove(DEFS);
    fields.remove("$schema");
    // Object payloads such as an entity snapshot are free-form, so a closed
    // property set would reject every real call.
    fields.remove("additionalProperties");
    flatten_nullable_type(fields);
    drop_non_standard_format(fields);
    if let Some(properties) = fields.get_mut("properties").and_then(Value::as_object_mut) {
        for property in properties.values_mut() {
            rewrite(property, definitions, inlining);
        }
    }
    for keyword in SUBSCHEMA_KEYWORDS {
        if let Some(subschema) = fields.get_mut(*keyword) {
            rewrite(subschema, definitions, inlining);
        }
    }
    for keyword in SUBSCHEMA_LIST_KEYWORDS {
        if let Some(subschemas) = fields.get_mut(*keyword).and_then(Value::as_array_mut) {
            for subschema in subschemas {
                rewrite(subschema, definitions, inlining);
            }
        }
    }
    declare_object_type(fields);
}

/// The definition a `{"$ref": "#/$defs/Name"}` node points at.
fn definition_name(node: &Value) -> Option<&str> {
    node.get("$ref")?.as_str()?.strip_prefix(DEFS_REF)
}

/// Carries the prose of a reference onto the definition it inlined, so a
/// description written on the reference itself is not lost.
fn inherit_description(source: &Value, target: &mut Value) {
    let Some(description) = source.get("description").cloned() else {
        return;
    };
    if let Some(fields) = target.as_object_mut() {
        fields
            .entry("description".to_owned())
            .or_insert(description);
    }
}

/// Collapses `["string", "null"]` into `"string"`.
///
/// A nullable field is the only reason `schemars` ever emits a type array here;
/// neither Gemini nor OpenAI accepts one, and both treat every field as optional
/// unless it is listed in `required`.
fn flatten_nullable_type(fields: &mut Map<String, Value>) {
    let Some(Value::Array(kinds)) = fields.get("type").cloned() else {
        return;
    };
    let mut concrete = kinds
        .iter()
        .filter_map(Value::as_str)
        .filter(|kind| *kind != "null");
    let Some(kind) = concrete.next() else {
        return;
    };
    // Two concrete types cannot be expressed as one string, so a genuine union
    // keeps its array rather than losing a branch.
    if concrete.next().is_some() {
        return;
    }
    let kind = kind.to_owned();
    fields.insert("type".to_owned(), Value::String(kind));
}

/// Drops a `format` that names a Rust number type.
fn drop_non_standard_format(fields: &mut Map<String, Value>) {
    let Some(format) = fields
        .get("format")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    if NON_STANDARD_FORMATS.contains(&format.as_str()) {
        fields.remove("format");
    }
}

/// Gives a field that carries only prose an explicit type.
///
/// A `serde_json::Value` parameter generates no type at all, which leaves
/// clients to guess; every such field in this server holds a JSON object.
fn declare_object_type(fields: &mut Map<String, Value>) {
    if fields.contains_key("type")
        || TYPELESS_KEYWORDS
            .iter()
            .any(|key| fields.contains_key(*key))
    {
        return;
    }
    fields.insert("type".to_owned(), Value::String("object".to_owned()));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn normalized(schema: Value) -> Value {
        let Value::Object(root) = schema else {
            panic!("a tool input schema is a JSON object");
        };
        Value::Object(normalize(root))
    }

    #[test]
    fn inlines_definition_references_and_drops_the_definition_block() {
        let schema = normalized(json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": {
                "BatchLine": {
                    "type": "object",
                    "properties": {
                        "op": {"type": "string"},
                        "data": {"description": "Complete entity snapshot."}
                    },
                    "required": ["op", "data"]
                }
            },
            "type": "object",
            "properties": {
                "operations": {
                    "description": "Ordered batch lines.",
                    "type": "array",
                    "items": {"$ref": "#/$defs/BatchLine"}
                }
            },
            "required": ["operations"]
        }));
        assert!(schema.get("$defs").is_none());
        assert!(schema.get("$schema").is_none());
        let line = &schema["properties"]["operations"]["items"];
        assert_eq!(line["type"], "object");
        assert_eq!(line["properties"]["op"]["type"], "string");
        // A field with only prose is an object snapshot, not an unknown type.
        assert_eq!(line["properties"]["data"]["type"], "object");
        assert_eq!(
            line["properties"]["data"]["description"],
            "Complete entity snapshot."
        );
        assert!(!schema.to_string().contains("$ref"));
    }

    #[test]
    fn flattens_nullable_types_and_drops_number_formats() {
        let schema = normalized(json!({
            "type": "object",
            "properties": {
                "limit": {
                    "description": "Maximum number of hits.",
                    "type": ["integer", "null"],
                    "format": "uint",
                    "minimum": 0,
                    "maximum": 200,
                    "default": 50
                },
                "expected_updated_at": {"type": ["string", "null"]}
            }
        }));
        let limit = &schema["properties"]["limit"];
        assert_eq!(limit["type"], "integer");
        assert!(limit.get("format").is_none());
        assert_eq!(limit["minimum"], 0);
        assert_eq!(limit["maximum"], 200);
        assert_eq!(limit["default"], 50);
        assert_eq!(limit["description"], "Maximum number of hits.");
        assert_eq!(
            schema["properties"]["expected_updated_at"]["type"],
            "string"
        );
    }

    #[test]
    fn keeps_a_standard_string_format_and_a_real_union() {
        let schema = normalized(json!({
            "type": "object",
            "properties": {
                "since": {"type": ["string", "null"], "format": "date-time"},
                "scalar": {"type": ["integer", "string"], "format": "int64"}
            }
        }));
        assert_eq!(schema["properties"]["since"]["format"], "date-time");
        // A union of two concrete types cannot become one string, so it stays.
        assert_eq!(
            schema["properties"]["scalar"]["type"],
            json!(["integer", "string"])
        );
    }

    #[test]
    fn drops_additional_properties_from_nested_objects() {
        let schema = normalized(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "snapshot": {
                    "type": "object",
                    "additionalProperties": {"type": "string"}
                }
            }
        }));
        assert!(schema.get("additionalProperties").is_none());
        assert!(
            schema["properties"]["snapshot"]
                .get("additionalProperties")
                .is_none()
        );
    }
}
