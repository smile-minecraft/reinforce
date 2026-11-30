//! Compiles a workspace into bundle operations.
//!
//! The compiler is the only place that knows the workspace layout: it reads
//! TOML, fills toolkit-managed fields, hashes assets, resolves `$kind/key`
//! references and derives deterministic ids. Everything semantic is left to
//! `reinforce-core` when the operations are validated.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use reinforce_core::{BatchOperation, ContentHash};
use serde_json::{Map, Value};

use crate::assets;
use crate::error::Result;
use crate::id::stable_id;
use crate::manifest::Workspace;
use crate::report::{AssetStats, CheckReport, Diagnostic, ExamSetStats, Stats};
use crate::schema;
use crate::workspace::{self, Kind};

#[derive(Debug, Clone)]
pub struct ResourceAsset {
    pub key: String,
    pub display: String,
    pub sha256: ContentHash,
    pub byte_size: i64,
    pub source: PathBuf,
    pub upload: bool,
    pub width: Option<i64>,
    pub height: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Compiled {
    pub operations: Vec<BatchOperation>,
    /// Workspace-relative file per operation, parallel to `operations`.
    pub origins: Vec<String>,
    /// Entity key per operation, parallel to `operations`.
    pub keys: Vec<String>,
    pub stats: Stats,
    pub resources: Vec<ResourceAsset>,
}

pub struct CompileResult {
    pub compiled: Option<Compiled>,
    pub report: CheckReport,
}

struct Draft {
    kind: Kind,
    key: String,
    file: String,
    data: Value,
    alias: Option<String>,
    resource: Option<ResourceAsset>,
}

pub fn compile(workspace: &Workspace) -> Result<CompileResult> {
    let root = &workspace.root;
    let mut report = CheckReport::default();
    let files = workspace::scan_entities(root, &mut report.errors);
    // References to a file that exists but failed to compile are not reported
    // again as "not found": that file already has its own diagnostic.
    let known: BTreeSet<(Kind, String)> = files
        .iter()
        .map(|file| (file.kind, file.key.clone()))
        .collect();
    let mut drafts = Vec::new();
    let mut seen_content: BTreeMap<String, String> = BTreeMap::new();
    for file in &files {
        if let Some(draft) = compile_file(workspace, file, &mut seen_content, &mut report) {
            drafts.push(draft);
        }
    }

    drafts.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.key.cmp(&right.key))
    });

    // Reference resolution still runs when other files have errors so every
    // broken reference is reported in the same pass.
    let mut lookup: BTreeMap<(Kind, String), String> = BTreeMap::new();
    for draft in &drafts {
        let target = match &draft.alias {
            Some(alias) => alias.clone(),
            None => draft
                .data
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        };
        lookup.insert((draft.kind, draft.key.clone()), target);
    }
    for draft in &mut drafts {
        resolve_references(
            &mut draft.data,
            "",
            &lookup,
            &known,
            &draft.file,
            &mut report.errors,
        );
    }
    if !report.errors.is_empty() {
        return Ok(CompileResult {
            compiled: None,
            report,
        });
    }

    report.stats = stats(workspace, &drafts, &mut report.errors, &mut report.warnings);
    if !report.errors.is_empty() {
        return Ok(CompileResult {
            compiled: None,
            report,
        });
    }

    let mut operations = Vec::with_capacity(drafts.len());
    let mut origins = Vec::with_capacity(drafts.len());
    let mut keys = Vec::with_capacity(drafts.len());
    let mut resources = Vec::new();
    for draft in &drafts {
        let mut data = draft.data.clone();
        if draft.kind == Kind::Resource {
            // A resource is content-addressed on the server: omit the id and
            // reference it by alias so re-imports reuse the existing row.
            data.as_object_mut()
                .expect("compiled data is an object")
                .remove("id");
        }
        operations.push(BatchOperation::new(
            draft.kind.operation(),
            draft.alias.clone(),
            data,
        ));
        origins.push(draft.file.clone());
        keys.push(draft.key.clone());
        if let Some(resource) = &draft.resource {
            resources.push(resource.clone());
        }
    }
    report.stats.operations = operations.len();
    Ok(CompileResult {
        compiled: Some(Compiled {
            operations,
            origins,
            keys,
            stats: report.stats.clone(),
            resources,
        }),
        report,
    })
}

fn compile_file(
    workspace: &Workspace,
    file: &workspace::EntityFile,
    seen_content: &mut BTreeMap<String, String>,
    report: &mut CheckReport,
) -> Option<Draft> {
    let text = match std::fs::read_to_string(&file.path) {
        Ok(text) => text,
        Err(error) => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "",
                format!("cannot read entity file: {error}"),
            ));
            return None;
        }
    };
    let toml_value = match text.parse::<toml::Value>() {
        Ok(value) => value,
        Err(error) => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "",
                format!("TOML syntax error: {error}"),
            ));
            return None;
        }
    };
    let mut data = toml_to_json(&toml_value, "", &file.display, &mut report.errors)?;

    let Value::Object(map) = &mut data else {
        report.errors.push(Diagnostic::error(
            Some(file.display.clone()),
            "",
            "an entity file must be a TOML table",
        ));
        return None;
    };
    for field in schema::MANAGED_FIELDS {
        if map.remove(field).is_some() {
            let message = if field == "verification" {
                "verification is set by the toolkit and must not be written by hand".to_owned()
            } else {
                format!("{field} is derived by reinforce-kit and must not be written by hand")
            };
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                field,
                message,
            ));
        }
    }

    let resource = if file.kind == Kind::Resource {
        Some(compile_resource(
            workspace,
            file,
            map,
            seen_content,
            report,
        )?)
    } else {
        None
    };

    if matches!(
        file.kind,
        Kind::KnowledgeCard | Kind::Note | Kind::ExamSet | Kind::QuestionCard
    ) && !map.contains_key("subject")
    {
        map.insert(
            "subject".to_owned(),
            Value::String(workspace.subject.clone()),
        );
    }

    schema::apply(
        schema::shape_for(file.kind),
        &mut data,
        &file.display,
        "",
        &mut report.errors,
    );

    let id = stable_id(
        &workspace.namespace,
        workspace.created_at_millis,
        file.kind.token(),
        &file.key,
    );
    match file.kind {
        Kind::Resource => {
            let compiled = resource.as_ref().expect("resource was compiled");
            let object = data.as_object_mut().expect("resource data is an object");
            object.insert(
                "sha256".to_owned(),
                Value::String(compiled.sha256.as_str().to_owned()),
            );
            object.insert(
                "byte_size".to_owned(),
                Value::Number(compiled.byte_size.into()),
            );
            if let (Some(width), Some(height)) = (compiled.width, compiled.height) {
                object.insert("width".to_owned(), Value::Number(width.into()));
                object.insert("height".to_owned(), Value::Number(height.into()));
            }
            object.insert(
                "created_at".to_owned(),
                Value::String(workspace.created_at.to_string()),
            );
        }
        _ => {
            let object = data.as_object_mut().expect("entity data is an object");
            object.insert("id".to_owned(), Value::String(id.to_string()));
            if matches!(file.kind, Kind::Edge) {
                object.insert(
                    "created_at".to_owned(),
                    Value::String(workspace.created_at.to_string()),
                );
            } else if matches!(
                file.kind,
                Kind::KnowledgeCard | Kind::Note | Kind::QuestionCard
            ) {
                object.insert(
                    "created_at".to_owned(),
                    Value::String(workspace.created_at.to_string()),
                );
                object.insert(
                    "updated_at".to_owned(),
                    Value::String(workspace.created_at.to_string()),
                );
            }
            if matches!(file.kind, Kind::KnowledgeCard | Kind::QuestionCard) {
                object.insert(
                    "verification".to_owned(),
                    Value::String("unchecked".to_owned()),
                );
            }
        }
    }

    Some(Draft {
        kind: file.kind,
        key: file.key.clone(),
        file: file.display.clone(),
        data,
        alias: resource
            .as_ref()
            .map(|resource| format!("$r_{}", resource.sha256.as_str())),
        resource,
    })
}

fn compile_resource(
    workspace: &Workspace,
    file: &workspace::EntityFile,
    map: &mut Map<String, Value>,
    seen_content: &mut BTreeMap<String, String>,
    report: &mut CheckReport,
) -> Option<ResourceAsset> {
    let file_value = match map.remove("file") {
        Some(Value::String(value)) => value,
        Some(_) => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "file",
                "file must be a string",
            ));
            return None;
        }
        None => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "file",
                "missing required field `file`",
            ));
            return None;
        }
    };
    let upload = match map.remove("upload") {
        Some(Value::Bool(value)) => value,
        Some(_) => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "upload",
                "upload must be a boolean",
            ));
            return None;
        }
        None => map
            .get("kind")
            .and_then(Value::as_str)
            .is_none_or(|kind| kind != "pdf"),
    };
    let source = match workspace::resolve_workspace_file(&workspace.root, &file_value) {
        Ok(source) => source,
        Err(message) => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "file",
                message,
            ));
            return None;
        }
    };
    let hashed = match assets::hash_file(&source) {
        Ok(hashed) => hashed,
        Err(message) => {
            report.errors.push(Diagnostic::error(
                Some(file.display.clone()),
                "file",
                format!("{file_value}: {message}"),
            ));
            return None;
        }
    };
    if let Some(previous) = seen_content.get(hashed.hash.as_str()) {
        report.errors.push(Diagnostic::error(
            Some(file.display.clone()),
            "file",
            format!(
                "resource content sha256 {} is already used by {previous}; every resource must point at distinct bytes",
                hashed.hash
            ),
        ));
        return None;
    }
    seen_content.insert(hashed.hash.as_str().to_owned(), file.display.clone());

    if !map.contains_key("title") {
        let stem = Path::new(&file_value)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or(&file.key)
            .to_owned();
        map.insert("title".to_owned(), Value::String(stem));
    }

    let mut width = None;
    let mut height = None;
    if map.get("kind").and_then(Value::as_str) == Some("image") {
        let bytes = match std::fs::read(&source) {
            Ok(bytes) => bytes,
            Err(error) => {
                report.errors.push(Diagnostic::error(
                    Some(file.display.clone()),
                    "file",
                    format!("{file_value}: cannot read file: {error}"),
                ));
                return None;
            }
        };
        match assets::image_dimensions(&source, &bytes) {
            Ok((parsed_width, parsed_height)) => {
                width = Some(parsed_width);
                height = Some(parsed_height);
            }
            Err(message) => {
                report.errors.push(Diagnostic::error(
                    Some(file.display.clone()),
                    "file",
                    format!("{file_value}: {message}"),
                ));
                return None;
            }
        }
    }

    Some(ResourceAsset {
        key: file.key.clone(),
        display: file.display.clone(),
        sha256: hashed.hash,
        byte_size: hashed.byte_size,
        source,
        upload,
        width,
        height,
    })
}

fn toml_to_json(
    value: &toml::Value,
    path: &str,
    file: &str,
    errors: &mut Vec<Diagnostic>,
) -> Option<Value> {
    match value {
        toml::Value::String(text) => Some(Value::String(text.clone())),
        toml::Value::Integer(number) => Some(Value::Number((*number).into())),
        toml::Value::Float(number) => {
            if !number.is_finite() {
                errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    path,
                    "non-finite floats cannot be represented in JSON",
                ));
                None
            } else {
                serde_json::Number::from_f64(*number).map(Value::Number)
            }
        }
        toml::Value::Boolean(value) => Some(Value::Bool(*value)),
        toml::Value::Datetime(value) => {
            errors.push(Diagnostic::error(
                Some(file.to_owned()),
                path,
                format!(
                    "TOML date/time value `{value}` is not supported; quote an RFC3339 string instead"
                ),
            ));
            None
        }
        toml::Value::Array(items) => {
            let mut output = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                if let Some(value) = toml_to_json(item, &format!("{path}[{index}]"), file, errors) {
                    output.push(value);
                }
            }
            Some(Value::Array(output))
        }
        toml::Value::Table(table) => {
            let mut output = Map::new();
            for (key, item) in table {
                if let Some(value) = toml_to_json(item, &child_path(path, key), file, errors) {
                    output.insert(key.clone(), value);
                }
            }
            Some(Value::Object(output))
        }
    }
}

fn child_path(parent: &str, child: &str) -> String {
    if parent.is_empty() {
        child.to_owned()
    } else {
        format!("{parent}.{child}")
    }
}

/// Matches only a complete `$<known kind>/<valid key>` reference. Every other
/// string keeps its literal text: inline math (`$x^2$`), display math
/// (`$$E=mc^2$$`), prices (`$100`) and unknown kind tokens are content, not
/// references. A reference whose target file exists but failed to compile is
/// left as-is; that file already carries the diagnostic.
fn parse_reference(text: &str) -> Option<(Kind, String)> {
    let body = text.strip_prefix('$')?;
    let (kind_token, key) = body.split_once('/')?;
    if key.contains('/') {
        return None;
    }
    let kind = Kind::from_token(kind_token)?;
    let key = workspace::canonical_key(key).ok()?;
    Some((kind, key))
}

fn resolve_references(
    value: &mut Value,
    path: &str,
    lookup: &BTreeMap<(Kind, String), String>,
    known: &BTreeSet<(Kind, String)>,
    file: &str,
    errors: &mut Vec<Diagnostic>,
) {
    match value {
        Value::String(text) => {
            let Some((kind, key)) = parse_reference(text) else {
                return;
            };
            match lookup.get(&(kind, key.clone())) {
                Some(target) => *text = target.clone(),
                None if known.contains(&(kind, key.clone())) => {}
                None => errors.push(Diagnostic::error(
                    Some(file.to_owned()),
                    path,
                    format!(
                        "reference `{text}` does not resolve: no {} entity with key `{key}`",
                        kind.token()
                    ),
                )),
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                resolve_references(
                    item,
                    &format!("{path}[{index}]"),
                    lookup,
                    known,
                    file,
                    errors,
                );
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                resolve_references(item, &child_path(path, key), lookup, known, file, errors);
            }
        }
        _ => {}
    }
}

fn stats(
    workspace: &Workspace,
    drafts: &[Draft],
    errors: &mut Vec<Diagnostic>,
    warnings: &mut Vec<Diagnostic>,
) -> Stats {
    let mut stats = Stats::default();
    for kind in Kind::ALL {
        stats.entities.insert(kind.token().to_owned(), 0);
    }
    for draft in drafts {
        *stats
            .entities
            .entry(draft.kind.token().to_owned())
            .or_insert(0) += 1;
        count_markers(&draft.data, &mut stats.unsure_markers);
        if draft.kind == Kind::QuestionCard {
            if let Some(source) = draft.data.get("answer_source_kind").and_then(Value::as_str) {
                *stats.answer_sources.entry(source.to_owned()).or_insert(0) += 1;
            }
        }
    }
    stats
        .unsure_markers
        .entry("〔待核對〕".to_owned())
        .or_insert(0);
    stats
        .unsure_markers
        .entry("[unsure]".to_owned())
        .or_insert(0);

    let mut per_set: BTreeMap<String, usize> = BTreeMap::new();
    for draft in drafts
        .iter()
        .filter(|draft| draft.kind == Kind::QuestionCard)
    {
        if let Some(set_id) = draft.data.get("exam_set_id").and_then(Value::as_str) {
            *per_set.entry(set_id.to_owned()).or_insert(0) += 1;
        }
    }
    for draft in drafts.iter().filter(|draft| draft.kind == Kind::ExamSet) {
        let id = draft
            .data
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let expected = draft
            .data
            .get("expected_questions")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());
        stats.exam_sets.push(ExamSetStats {
            key: draft.key.clone(),
            expected,
            actual: per_set.get(id).copied().unwrap_or(0),
        });
    }

    let mut asset_stats = AssetStats::default();
    let mut referenced: BTreeSet<PathBuf> = BTreeSet::new();
    for draft in drafts {
        if let Some(resource) = &draft.resource {
            referenced.insert(resource.source.clone());
            if resource.upload {
                asset_stats.uploaded += 1;
            } else {
                asset_stats.metadata_only += 1;
            }
        }
    }
    for asset in workspace::scan_assets(&workspace.root, errors) {
        if referenced.contains(&asset.path) {
            continue;
        }
        warnings.push(Diagnostic::warning(
            Some(asset.display.clone()),
            "",
            "asset is not referenced by any resource",
        ));
        asset_stats.unreferenced.push(asset.display);
    }
    stats.assets = asset_stats;
    stats
}

fn count_markers(value: &Value, counts: &mut BTreeMap<String, usize>) {
    match value {
        Value::String(text) => {
            for marker in ["〔待核對〕", "[unsure]"] {
                let occurrences = text.matches(marker).count();
                if occurrences > 0 {
                    *counts.entry(marker.to_owned()).or_insert(0) += occurrences;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                count_markers(item, counts);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                count_markers(item, counts);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_known_references_are_resolved() {
        assert_eq!(
            parse_reference("$card/basics"),
            Some((Kind::KnowledgeCard, "basics".to_owned()))
        );
        assert_eq!(
            parse_reference("$resource/fig-01").map(|(kind, _)| kind),
            Some(Kind::Resource)
        );
        assert_eq!(
            parse_reference("$card/細胞膜").map(|(kind, _)| kind),
            Some(Kind::KnowledgeCard)
        );
        for literal in [
            "$x^2$ is positive",
            "$$E=mc^2$$",
            "$100",
            "$",
            "$card/",
            "$card/a/b",
            "$foo/bar",
            "$card/..",
            "$card/a b",
            "price: $5",
        ] {
            assert_eq!(parse_reference(literal), None, "{literal} is content");
        }
    }
}
