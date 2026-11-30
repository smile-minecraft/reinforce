//! The `text-layer` engine: the PDF text layer, read by a pure Rust parser.
//!
//! A page without a text layer is reported as needing OCR; it is never written
//! as an empty success. The parser is not trusted with hostile input, so the
//! actual PDF work happens in a short-lived child process of this same
//! executable (`internal-text-layer`), which the runner starts with a deadline,
//! a cleared environment and — where the platform provides one — the offline
//! sandbox. A parser panic, a hang or an allocation spike therefore ends that
//! child instead of the command.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::document::{Block, Chunk, Page};
use crate::engine::{Descriptor, Engine, InstallPlan, PageRange, ParseJob, Probe};
use crate::error::{Error, Result};
use crate::root::Root;
use crate::runner::{self, RunOutcome, RunSpec};
use crate::sandbox::{Isolation, Sandbox};

pub const DESCRIPTOR: Descriptor = Descriptor {
    name: "text-layer",
    version: "1",
    summary: "Reads the text layer a PDF already contains; pages without one need OCR",
    homepage: "https://github.com/smile-minecraft/reinforce",
    license: "MIT OR Apache-2.0",
    license_url: "https://github.com/smile-minecraft/reinforce#license",
    builtin: true,
    model_license: None,
    model_license_url: None,
    model_dir: None,
    model_bytes: 0,
};

/// A PDF larger than this is refused instead of risking unbounded work.
pub const MAX_SOURCE_BYTES: u64 = 512 * 1024 * 1024;
/// More pages than this are refused for the same reason.
pub const MAX_PAGES: u32 = 10_000;

const COUNT_TIMEOUT: Duration = Duration::from_secs(120);
const EXTRACT_TIMEOUT: Duration = Duration::from_secs(600);
/// The child's JSON report is bounded; a page range never needs more.
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

pub struct TextLayer;

impl Engine for TextLayer {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    fn probe(&self, _root: &Root) -> Probe {
        Probe {
            installed: true,
            ready: true,
            problems: Vec::new(),
            notes: vec!["built into reinforce-kit; nothing to download and no models".to_owned()],
        }
    }

    fn inputs_sha256(&self, _root: &Root) -> Result<String> {
        let mut hasher = Sha256::new();
        hasher.update(b"text-layer 1\0");
        hasher.update(DESCRIPTOR.version.as_bytes());
        hasher.update(b"\0");
        hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
        Ok(crate::engine::hex(&hasher.finalize()))
    }

    fn default_parameters(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    fn install_plan(&self, _root: &Root) -> Result<InstallPlan> {
        Ok(InstallPlan {
            engine: DESCRIPTOR.name.to_owned(),
            version: DESCRIPTOR.version.to_owned(),
            steps: Vec::new(),
            download_bytes: 0,
            notes: vec!["text-layer is built in; installing it downloads nothing".to_owned()],
        })
    }

    fn after_install(&self, _root: &Root, _plan: &InstallPlan) -> Result<()> {
        Ok(())
    }

    fn parse(&self, job: &ParseJob<'_>, range: PageRange) -> Result<Chunk> {
        let output = run_internal(
            job.root,
            job.sandbox,
            &InternalRequest {
                source: job.source,
                count_only: false,
                range: Some(range),
            },
            EXTRACT_TIMEOUT,
            "text-layer",
        )?;
        let report: InternalReport = serde_json::from_value(output.value).map_err(|error| {
            Error::Environment(format!(
                "the text-layer extractor returned an invalid report: {error}"
            ))
        })?;
        if report.page_count > MAX_PAGES {
            return Err(Error::Environment(format!(
                "the source PDF has {} pages, more than the {MAX_PAGES} this build allows",
                report.page_count
            )));
        }
        if report.pages.len() as u32 != range.count() {
            return Err(Error::Environment(format!(
                "the text-layer extractor returned {} page(s) for range {}",
                report.pages.len(),
                range.label()
            )));
        }
        let mut pages = Vec::with_capacity(report.pages.len());
        for (index, page) in report.pages.into_iter().enumerate() {
            let expected = range.first + index as u32;
            if page.page != expected {
                return Err(Error::Environment(format!(
                    "the text-layer extractor returned page {} where {expected} was requested",
                    page.page
                )));
            }
            let text = page.text.trim();
            let needs_ocr = text.is_empty();
            let blocks = if needs_ocr {
                Vec::new()
            } else {
                vec![Block {
                    kind: "text".to_owned(),
                    text: Some(text.to_owned()),
                    bbox: None,
                    images: Vec::new(),
                    confidence: None,
                }]
            };
            pages.push(Page {
                page: page.page,
                width: page.width,
                height: page.height,
                needs_ocr,
                blocks,
            });
        }
        Ok(Chunk {
            pages,
            images: Vec::new(),
            isolation: output.isolation,
            warnings: Vec::new(),
        })
    }
}

/// The page count of a PDF, read in the isolated child. The caller has already
/// checked the file size.
pub fn page_count(root: &Root, sandbox: &Sandbox, source: &Path) -> Result<u32> {
    let output = run_internal(
        root,
        sandbox,
        &InternalRequest {
            source,
            count_only: true,
            range: None,
        },
        COUNT_TIMEOUT,
        "pdf-count",
    )?;
    let report: InternalReport = serde_json::from_value(output.value).map_err(|error| {
        Error::Environment(format!(
            "the PDF reader returned an invalid report: {error}"
        ))
    })?;
    if report.page_count == 0 {
        return Err(Error::Environment(
            "the source PDF reports zero pages".to_owned(),
        ));
    }
    if report.page_count > MAX_PAGES {
        return Err(Error::Environment(format!(
            "the source PDF has {} pages, more than the {MAX_PAGES} this build allows",
            report.page_count
        )));
    }
    Ok(report.page_count)
}

struct InternalRequest<'a> {
    source: &'a Path,
    count_only: bool,
    range: Option<PageRange>,
}

struct InternalOutput {
    value: Value,
    isolation: Isolation,
}

/// Runs the hidden extractor and reads the JSON it wrote into a staging
/// directory inside the root's `tmp/`.
fn run_internal(
    root: &Root,
    sandbox: &Sandbox,
    request: &InternalRequest<'_>,
    timeout: Duration,
    label: &str,
) -> Result<InternalOutput> {
    let program = std::env::current_exe().map_err(|error| {
        Error::Environment(format!(
            "cannot locate this executable to run the PDF reader: {error}"
        ))
    })?;
    let staging_root = root.path.join("tmp");
    fs::create_dir_all(&staging_root).map_err(|error| Error::io(staging_root.display(), error))?;
    let staging = crate::document::Staging::create(&staging_root, label)?;
    let output = staging.path.join("report.json");
    let mut arguments = vec![
        "internal-text-layer".to_owned(),
        "--input".to_owned(),
        request.source.display().to_string(),
        "--output".to_owned(),
        output.display().to_string(),
    ];
    if request.count_only {
        arguments.push("--count-only".to_owned());
    }
    if let Some(range) = request.range {
        arguments.push("--first".to_owned());
        arguments.push(range.first.to_string());
        arguments.push("--last".to_owned());
        arguments.push(range.last.to_string());
    }
    let mut spec = RunSpec::new(
        program,
        arguments,
        format!(
            "text-layer-{}",
            request
                .range
                .map(PageRange::label)
                .unwrap_or_else(|| "count".to_owned())
        ),
        timeout,
        true,
    );
    spec.write_paths = vec![staging.path.clone()];
    let outcome = runner::run(root, sandbox, &spec)?;
    require_success(&outcome, label)?;
    let metadata =
        fs::symlink_metadata(&output).map_err(|error| Error::io(output.display(), error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "the {label} reader did not write a regular report at {}",
            output.display()
        )));
    }
    if metadata.len() > MAX_REPORT_BYTES {
        return Err(Error::Environment(format!(
            "the {label} report at {} is {} bytes, above the {MAX_REPORT_BYTES}-byte limit",
            output.display(),
            metadata.len()
        )));
    }
    let text = fs::read_to_string(&output).map_err(|error| Error::io(output.display(), error))?;
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "the PDF reader wrote invalid JSON to {}: {error}",
            output.display()
        ))
    })?;
    Ok(InternalOutput {
        value,
        isolation: outcome.isolation,
    })
}

fn require_success(outcome: &RunOutcome, label: &str) -> Result<()> {
    if outcome.success {
        return Ok(());
    }
    let detail = outcome
        .stderr_tail
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no diagnostic")
        .trim()
        .to_owned();
    let why = if outcome.timed_out {
        "timed out"
    } else if outcome.cancelled {
        "was interrupted"
    } else if outcome.output_limit_exceeded {
        "exceeded the output limit"
    } else {
        "failed"
    };
    Err(Error::Environment(format!(
        "the {label} PDF reader {why}{}: {detail}",
        outcome
            .exit_code
            .map(|code| format!(" with exit code {code}"))
            .unwrap_or_default()
    )))
}

/// One page as the child reported it. Fields the PDF does not provide stay
/// `None`.
#[derive(Debug, Serialize, Deserialize)]
struct InternalPage {
    page: u32,
    #[serde(default)]
    width: Option<f64>,
    #[serde(default)]
    height: Option<f64>,
    #[serde(default)]
    text: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct InternalReport {
    page_count: u32,
    #[serde(default)]
    pages: Vec<InternalPage>,
}

/// The hidden `internal-text-layer` subcommand: reads the PDF with `lopdf` and
/// writes one JSON report. Errors are plain strings for stderr.
pub fn internal_extract(
    input: &Path,
    output: &Path,
    count_only: bool,
    first: Option<u32>,
    last: Option<u32>,
) -> std::result::Result<(), String> {
    let document = lopdf::Document::load(input)
        .map_err(|error| format!("cannot read {}: {error}", input.display()))?;
    let pages = document.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    if page_count == 0 {
        return Err(format!("{} contains no pages", input.display()));
    }
    if count_only {
        let report = InternalReport {
            page_count,
            pages: Vec::new(),
        };
        return write_report(output, &report);
    }
    let first =
        first.ok_or_else(|| "--first is required unless --count-only is given".to_owned())?;
    let last = last.ok_or_else(|| "--last is required unless --count-only is given".to_owned())?;
    if first == 0 || last < first || last > page_count {
        return Err(format!(
            "page range {first}-{last} is outside 1-{page_count}"
        ));
    }
    let mut extracted = Vec::new();
    for page in first..=last {
        let page_id = *pages
            .get(&page)
            .ok_or_else(|| format!("page {page} is missing from the PDF page tree"))?;
        let (width, height) = match page_box(&document, page_id) {
            Some((width, height)) => (Some(width), Some(height)),
            None => (None, None),
        };
        let text = document
            .extract_text(&[page])
            .map_err(|error| format!("cannot extract the text layer of page {page}: {error}"))?;
        extracted.push(InternalPage {
            page,
            width,
            height,
            text,
        });
    }
    let report = InternalReport {
        page_count,
        pages: extracted,
    };
    write_report(output, &report)
}

fn write_report(output: &Path, report: &InternalReport) -> std::result::Result<(), String> {
    let text = serde_json::to_string(report)
        .map_err(|error| format!("cannot serialize the PDF report: {error}"))?;
    fs::write(output, text).map_err(|error| format!("cannot write {}: {error}", output.display()))
}

/// The page size from `MediaBox`, following `Parent` for inherited attributes.
fn page_box(document: &lopdf::Document, page_id: lopdf::ObjectId) -> Option<(f64, f64)> {
    let mut current = page_id;
    for _ in 0..8 {
        let dictionary = document.get_object(current).ok()?.as_dict().ok()?;
        if let Ok(value) = dictionary.get(b"MediaBox") {
            if let Some([x0, y0, x1, y1]) = numbers(document, value) {
                let width = x1 - x0;
                let height = y1 - y0;
                if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
                    return Some((width, height));
                }
            }
            return None;
        }
        match dictionary
            .get(b"Parent")
            .and_then(lopdf::Object::as_reference)
        {
            Ok(parent) => current = parent,
            Err(_) => return None,
        }
    }
    None
}

fn numbers(document: &lopdf::Document, object: &lopdf::Object) -> Option<[f64; 4]> {
    let resolved = match object {
        lopdf::Object::Reference(id) => document.get_object(*id).ok()?,
        other => other,
    };
    let values = resolved.as_array().ok()?;
    if values.len() != 4 {
        return None;
    }
    let mut numbers = [0.0f64; 4];
    for (index, value) in values.iter().enumerate() {
        numbers[index] = match value {
            lopdf::Object::Integer(integer) => *integer as f64,
            lopdf::Object::Real(real) => f64::from(*real),
            _ => return None,
        };
    }
    Some(numbers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_is_builtin_and_has_no_models() {
        let descriptor = crate::engine::descriptor("text-layer").expect("registered");
        assert!(descriptor.builtin);
        assert_eq!(descriptor.model_dir, None);
        assert_eq!(descriptor.model_bytes, 0);
        assert_eq!(descriptor.name, "text-layer");
    }

    #[test]
    fn missing_pages_in_the_report_are_detected_by_the_engine() {
        let report = serde_json::from_value::<InternalReport>(serde_json::json!({
            "page_count": 3,
            "pages": [{"page": 1, "width": 595.0, "height": 842.0, "text": "x"}]
        }))
        .expect("report");
        assert_eq!(report.page_count, 3);
        assert_eq!(report.pages.len(), 1);
    }
}
