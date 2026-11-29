//! Validation of a workspace or an existing bundle.
//!
//! The hard gates always come from `reinforce-core`: the compiler produces the
//! same `BatchOperation` values the server imports, and this module feeds them
//! through `prepare` + `validate_snapshot` against an in-memory database. No
//! rule is re-implemented here; core errors are only mapped back to the user's
//! file and field.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use reinforce_core::proposal::{Preparation, prepare};
use reinforce_core::validation::{Actor, ValidationError, validate_snapshot};
use reinforce_core::{BatchOperation, Database, OperationKind};
use serde_json::Value;

use crate::assets::{BundleAssets, hash_file};
use crate::bundle::{self, ParsedBundle};
use crate::compile::{self, Compiled};
use crate::error::{Error, Result};
use crate::manifest::Workspace;
use crate::report::{CheckReport, Diagnostic, Stats};

pub struct WorkspaceCheck {
    pub report: CheckReport,
    pub compiled: Option<Compiled>,
    pub root: PathBuf,
}

/// Where a validation error came from: a workspace entity file, or a line in an
/// existing bundle.
struct Origin {
    file: Option<String>,
    prefix: Option<String>,
}

pub fn check_workspace(workspace: &Workspace) -> Result<WorkspaceCheck> {
    let result = compile::compile(workspace)?;
    let mut report = result.report;
    let compiled = result.compiled;
    if let Some(compiled) = &compiled {
        if compiled.operations.is_empty() {
            report.warnings.push(Diagnostic::warning(
                None,
                "",
                "workspace has no entity files yet; nothing to validate",
            ));
        } else {
            let origins: Vec<Origin> = compiled
                .origins
                .iter()
                .map(|file| Origin {
                    file: Some(file.clone()),
                    prefix: None,
                })
                .collect();
            report
                .errors
                .extend(validate_operations(&compiled.operations, &origins)?);
        }
    }
    Ok(WorkspaceCheck {
        report,
        compiled,
        root: workspace.root.clone(),
    })
}

/// Validates an existing bundle, flat or sharded. Missing image assets are
/// errors; missing non-image blobs are warnings because a bundle may publish
/// metadata only.
pub fn check_bundle(path: &Path) -> Result<CheckReport> {
    let mut report = CheckReport::default();
    let Some(parsed) = bundle::read_operations(path, &mut report.errors)? else {
        return Ok(report);
    };
    let display = parsed.file.display().to_string();
    let origins: Vec<Origin> = parsed
        .operations
        .iter()
        .enumerate()
        .map(|(index, _)| Origin {
            file: Some(display.clone()),
            prefix: Some(format!("line {}", index + 1)),
        })
        .collect();
    if parsed.operations.is_empty() {
        report.warnings.push(Diagnostic::warning(
            Some(display.clone()),
            "",
            "bundle has no operations",
        ));
        return Ok(report);
    }
    report
        .errors
        .extend(validate_operations(&parsed.operations, &origins)?);
    report.stats = bundle_stats(path, &parsed, &mut report.errors, &mut report.warnings)?;
    Ok(report)
}

fn bundle_stats(
    path: &Path,
    parsed: &ParsedBundle,
    errors: &mut Vec<Diagnostic>,
    warnings: &mut Vec<Diagnostic>,
) -> Result<Stats> {
    let mut stats = Stats {
        operations: parsed.operations.len(),
        entities: bundle::operation_counts(&parsed.operations),
        ..Stats::default()
    };

    let assets_directory = bundle::assets_dir(path);
    let assets_display = assets_directory
        .as_ref()
        .map(|directory| directory.display().to_string())
        .unwrap_or_else(|| bundle::ASSETS_DIR.to_owned());
    let assets = BundleAssets::discover(assets_directory.as_deref())?;

    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (index, operation) in parsed.operations.iter().enumerate() {
        if operation.kind() != OperationKind::Resource {
            continue;
        }
        let data = operation.data();
        let Some(sha256) = data.get("sha256").and_then(Value::as_str) else {
            continue;
        };
        if !seen.insert(sha256.to_owned()) {
            continue;
        }
        let kind = data.get("kind").and_then(Value::as_str).unwrap_or_default();
        let field = format!("line {}: sha256", index + 1);
        match assets.find(sha256) {
            Some(found) => match hash_file(found) {
                Ok(hashed) if hashed.hash.as_str() != sha256 => {
                    errors.push(Diagnostic::error(
                        Some(assets_display.clone()),
                        field,
                        format!(
                            "asset `{}` hashes to {} but the bundle declares {sha256}",
                            found.display(),
                            hashed.hash
                        ),
                    ));
                }
                Ok(hashed) => {
                    if let Some(declared) = data.get("byte_size").and_then(Value::as_i64) {
                        if declared != hashed.byte_size {
                            errors.push(Diagnostic::error(
                                Some(assets_display.clone()),
                                field,
                                format!(
                                    "asset `{}` is {} bytes but the bundle declares {declared}",
                                    found.display(),
                                    hashed.byte_size
                                ),
                            ));
                        }
                    }
                    stats.assets.uploaded += 1;
                }
                Err(message) => errors.push(Diagnostic::error(
                    Some(assets_display.clone()),
                    field,
                    format!("cannot read asset `{}`: {message}", found.display()),
                )),
            },
            None => {
                let message = format!(
                    "resource asset `{sha256}` is missing from assets/ (expected assets/{}/{} or a flat file)",
                    sha256.get(..2).unwrap_or("xx"),
                    sha256
                );
                stats.assets.missing.push(sha256.to_owned());
                stats.assets.metadata_only += 1;
                if kind == "image" {
                    errors.push(Diagnostic::error(
                        Some(assets_display.clone()),
                        field,
                        message,
                    ));
                } else {
                    warnings.push(Diagnostic::warning(
                        Some(assets_display.clone()),
                        field,
                        message,
                    ));
                }
            }
        }
    }
    Ok(stats)
}

fn validate_operations(
    operations: &[BatchOperation],
    origins: &[Origin],
) -> Result<Vec<Diagnostic>> {
    let database = Database::open_in_memory().map_err(|error| {
        Error::Environment(format!("cannot open the in-memory database: {error}"))
    })?;
    let actor = Actor::Owner;
    match prepare(database.connection(), actor, operations.to_vec()).map_err(prepare_error)? {
        Preparation::Invalid(report) => Ok(map_errors(report.errors, origins)),
        Preparation::Ready(batch) => {
            let report =
                validate_snapshot(&batch.snapshot, database.connection()).map_err(prepare_error)?;
            Ok(map_errors(report.errors, origins))
        }
    }
}

fn prepare_error(error: reinforce_core::Error) -> Error {
    Error::Environment(format!("cannot validate operations: {error}"))
}

fn map_errors(errors: Vec<ValidationError>, origins: &[Origin]) -> Vec<Diagnostic> {
    errors
        .into_iter()
        .map(|error| {
            let ValidationError {
                op_index,
                field_path,
                rule,
                message,
                ..
            } = error;
            let origin = op_index.and_then(|index| origins.get(index));
            let file = origin.and_then(|origin| origin.file.clone());
            let field = match (
                origin.and_then(|origin| origin.prefix.as_deref()),
                field_path.as_str(),
            ) {
                (Some(prefix), "") => prefix.to_owned(),
                (Some(prefix), path) => format!("{prefix}: {path}"),
                (None, path) => path.to_owned(),
            };
            let mut diagnostic = Diagnostic::error(file, field, message);
            if let Some(rule) = serde_json::to_value(rule)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
            {
                diagnostic = diagnostic.with_rule(rule);
            }
            diagnostic
        })
        .collect()
}
