//! CLI glue for the authoring helpers. The `--json` contract is the same as
//! the rest of the crate: one object on stdout, all human text on stderr.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::authoring;
use crate::cli::{Outcome, data_outcome, error_outcome, report_outcome};
use crate::error::{Error, Result};
use crate::manifest::Workspace;
use crate::report::CheckReport;

pub(crate) fn crop_command(
    input: PathBuf,
    out: PathBuf,
    page: u32,
    bbox: &str,
    page_size: Option<&str>,
    rotate: u16,
) -> Outcome {
    let result = (|| -> Result<_> {
        let bbox = authoring::parse_bbox(bbox)?;
        let (width, height) = match page_size {
            Some(text) => authoring::parse_page_size(text)?,
            None => {
                return Err(Error::Usage(
                    "--page-size is required, e.g. 595x842".to_owned(),
                ));
            }
        };
        let rotation = authoring::parse_rotation(rotate)?;
        authoring::crop(page, &input, &out, bbox, width, height, rotation)
    })();
    match result {
        Ok(result) => data_outcome(
            "crop",
            json!({
                "input": input.display().to_string(),
                "out": out.display().to_string(),
                "result": result,
            }),
            vec![format!(
                "reinforce-kit crop: page {} bbox {:?} -> {} ({}x{})",
                result.page,
                result.bbox,
                out.display(),
                result.output_width,
                result.output_height
            )],
        ),
        Err(error) => error_outcome("crop", error),
    }
}

pub(crate) fn sheet_command(
    inputs: Vec<PathBuf>,
    out: PathBuf,
    columns: usize,
    cell_width: u32,
    cell_height: u32,
    padding: u32,
) -> Outcome {
    match authoring::sheet(&inputs, &out, columns, cell_width, cell_height, padding) {
        Ok(result) => data_outcome(
            "sheet",
            serde_json::to_value(&result).unwrap_or(json!({})),
            vec![format!(
                "reinforce-kit sheet: {} image(s) in {}x{} grid -> {}",
                result.cells.len(),
                result.columns,
                result.rows,
                out.display()
            )],
        ),
        Err(error) => error_outcome("sheet", error),
    }
}

pub(crate) fn pins_command(
    markers: PathBuf,
    base_image: PathBuf,
    overlay_image: PathBuf,
    base_id: &str,
    overlay_id: &str,
) -> Outcome {
    match authoring::pins(&markers, &base_image, &overlay_image, base_id, overlay_id) {
        Ok(report) if !report.errors.is_empty() => {
            let extra = json!({
                "base_size": report.base_size,
                "overlay_size": report.overlay_size,
                "pins": report.pins,
            });
            let check = CheckReport {
                errors: report.errors,
                ..CheckReport::default()
            };
            report_outcome("pins", &check, extra)
        }
        Ok(report) => {
            let block = report.block.expect("a validated pins report has a block");
            data_outcome(
                "pins",
                json!({
                    "block": block,
                    "base_size": report.base_size,
                    "overlay_size": report.overlay_size,
                    "pins": report.pins,
                    "validation_errors": report.validation_errors,
                }),
                vec![format!(
                    "reinforce-kit pins: built {} pin(s) validated by reinforce-core",
                    report.pins
                )],
            )
        }
        Err(error) => error_outcome("pins", error),
    }
}

pub(crate) fn snapshot_command(path: &Path, out: PathBuf) -> Outcome {
    let result = (|| -> Result<_> {
        let workspace = Workspace::open(path)?;
        let value = authoring::snapshot(&workspace)?;
        authoring::write_snapshot(&out, &value)?;
        Ok(value)
    })();
    match result {
        Ok(value) => data_outcome(
            "snapshot",
            json!({
                "out": out.display().to_string(),
                "files": value.files.len(),
                "entities_with_locked_fields": value.locked.len(),
            }),
            vec![format!(
                "reinforce-kit snapshot: recorded {} file(s) and {} locked entity/ies in {}",
                value.files.len(),
                value.locked.len(),
                out.display()
            )],
        ),
        Err(error) => error_outcome("snapshot", error),
    }
}

pub(crate) fn compare_command(path: &Path, snapshot: PathBuf) -> Outcome {
    let result = (|| -> Result<_> {
        let before = authoring::read_snapshot(&snapshot)?;
        let workspace = Workspace::open(path)?;
        let after = authoring::snapshot(&workspace)?;
        Ok(authoring::compare(&before, &after))
    })();
    match result {
        Ok(result) => {
            let errors = result.errors.len();
            let mut human = vec![format!(
                "reinforce-kit compare: {} locked change(s), {} changed file(s), {} error(s)",
                result.locked_changes.len(),
                result.changed_files.len(),
                errors
            )];
            for diagnostic in &result.errors {
                human.push(format!(
                    "error: {}:{}: {}",
                    diagnostic.file.as_deref().unwrap_or("-"),
                    diagnostic.field,
                    diagnostic.message
                ));
            }
            Outcome {
                exit: if errors == 0 { 0 } else { 1 },
                json: authoring::compare_json(&result, &snapshot, path),
                human,
            }
        }
        Err(error) => error_outcome("compare", error),
    }
}
