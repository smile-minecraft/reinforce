//! Reading and writing the public bundle format.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};

use reinforce_core::BatchOperation;
use serde_json::{Map, Value};

use crate::compile::Compiled;
use crate::error::{Error, Result};
use crate::report::Diagnostic;

pub const BUNDLE_FILE: &str = "bundle.jsonl";
pub const ASSETS_DIR: &str = "assets";

pub struct ParsedOperation {
    /// 1-based line number in `bundle.jsonl`, counting blank lines so the
    /// number matches what an editor shows.
    pub line: usize,
    pub operation: BatchOperation,
}

pub struct ParsedBundle {
    pub file: PathBuf,
    pub operations: Vec<ParsedOperation>,
}

/// Locates `bundle.jsonl` for both accepted input shapes: a directory that
/// contains it, or the file itself.
pub fn bundle_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join(BUNDLE_FILE)
    } else {
        path.to_path_buf()
    }
}

/// Assets live beside `bundle.jsonl`. A missing directory means the bundle
/// carries resource metadata only.
pub fn assets_dir(path: &Path) -> Option<PathBuf> {
    let root = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    let directory = root.join(ASSETS_DIR);
    directory.is_dir().then_some(directory)
}

/// Parses every non-empty line. Parse failures are collected with their line
/// number so a caller sees all broken lines in one run; any failure means no
/// operation list is returned.
pub fn read_operations(
    path: &Path,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Option<ParsedBundle>> {
    let file = bundle_file(path);
    let text = fs::read_to_string(&file).map_err(|error| Error::io(file.display(), error))?;
    let display = file.display().to_string();
    let mut operations = Vec::new();
    let mut failed = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<BatchOperation>(line) {
            Ok(operation) => operations.push(ParsedOperation {
                line: index + 1,
                operation,
            }),
            Err(error) => {
                failed = true;
                diagnostics.push(Diagnostic::error(
                    Some(display.clone()),
                    format!("line {}", index + 1),
                    format!("cannot parse bundle line: {error}"),
                ));
            }
        }
    }
    if failed {
        return Ok(None);
    }
    Ok(Some(ParsedBundle { file, operations }))
}

/// One bundle line. Keys are emitted in sorted order for byte-stable output.
pub fn operation_line(operation: &BatchOperation) -> String {
    let mut line = Map::new();
    line.insert(
        "op".to_owned(),
        Value::String(operation.kind().as_str().to_owned()),
    );
    if let Some(reference) = operation.temp_ref() {
        line.insert("temp_ref".to_owned(), Value::String(reference.to_owned()));
    }
    line.insert("data".to_owned(), operation.data().clone());
    serde_json::to_string(&Value::Object(line)).expect("a bundle line is always serializable")
}

pub struct Written {
    pub out: PathBuf,
    pub operations: usize,
    pub assets: usize,
}

/// Writes `bundle.jsonl` and the content-addressed assets. The caller has
/// already validated the operations and checked the output directory.
pub fn write_bundle(out: &Path, compiled: &Compiled) -> Result<Written> {
    fs::create_dir_all(out).map_err(|error| Error::io(out.display(), error))?;
    let bundle_path = out.join(BUNDLE_FILE);
    let handle =
        fs::File::create(&bundle_path).map_err(|error| Error::io(bundle_path.display(), error))?;
    let mut writer = BufWriter::new(handle);
    for operation in &compiled.operations {
        writeln!(writer, "{}", operation_line(operation))
            .map_err(|error| Error::io(bundle_path.display(), error))?;
    }
    writer
        .flush()
        .map_err(|error| Error::io(bundle_path.display(), error))?;

    let mut assets = 0;
    for resource in &compiled.resources {
        if !resource.upload {
            continue;
        }
        let digest = resource.sha256.as_str();
        let prefix = digest.get(..2).unwrap_or("xx");
        let directory = out.join(ASSETS_DIR).join(prefix);
        fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
        let target = directory.join(digest);
        fs::copy(&resource.source, &target).map_err(|error| Error::io(target.display(), error))?;
        assets += 1;
    }

    Ok(Written {
        out: out.to_path_buf(),
        operations: compiled.operations.len(),
        assets,
    })
}

/// Normalizes `.` and `..` without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            other => output.push(other.as_os_str()),
        }
    }
    output
}

/// Resolves symlinks for the existing prefix of a path and keeps the missing
/// suffix, so containment can be checked before the directory exists.
fn canonicalize_lenient(path: &Path) -> Result<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(ToOwned::to_owned) else {
            break;
        };
        suffix.push(name);
        existing.pop();
    }
    let mut canonical = crate::platform::canonicalize(&existing)
        .map_err(|error| Error::io(existing.display(), error))?;
    for part in suffix.iter().rev() {
        canonical.push(part);
    }
    Ok(canonical)
}

/// Validates `build --out` before anything is written.
///
/// * the destination must not be inside the workspace (which would overwrite
///   sources or assets),
/// * an existing destination must be an empty directory,
/// * the resolved destination must not be the workspace itself.
pub fn prepare_out_dir(workspace_root: &Path, out: &Path) -> Result<PathBuf> {
    let absolute = if out.is_absolute() {
        out.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| Error::io(".", error))?
            .join(out)
    };
    let absolute = normalize(&absolute);
    let resolved = canonicalize_lenient(&absolute)?;
    if crate::workspace::is_inside(workspace_root, &resolved) {
        return Err(Error::Environment(format!(
            "refusing to write inside the workspace: {}",
            absolute.display()
        )));
    }
    if absolute.exists() {
        let metadata =
            fs::metadata(&absolute).map_err(|error| Error::io(absolute.display(), error))?;
        if !metadata.is_dir() {
            return Err(Error::Environment(format!(
                "{} exists and is not a directory",
                absolute.display()
            )));
        }
        let mut entries =
            fs::read_dir(&absolute).map_err(|error| Error::io(absolute.display(), error))?;
        if entries.next().is_some() {
            return Err(Error::Environment(format!(
                "{} is not empty; choose a new or empty directory",
                absolute.display()
            )));
        }
    }
    Ok(absolute)
}

/// Counts operations by workspace kind token for bundle reports.
pub fn operation_counts(
    operations: &[BatchOperation],
) -> std::collections::BTreeMap<String, usize> {
    let mut counts: std::collections::BTreeMap<String, usize> = crate::workspace::Kind::ALL
        .into_iter()
        .map(|kind| (kind.token().to_owned(), 0))
        .collect();
    for operation in operations {
        let token = crate::workspace::Kind::ALL
            .into_iter()
            .find(|kind| kind.operation() == operation.kind())
            .map(crate::workspace::Kind::token)
            .unwrap_or_else(|| operation.kind().as_str());
        *counts.entry(token.to_owned()).or_insert(0) += 1;
    }
    counts
}
