//! A stand-in for `docling convert`, built only for the integration tests.
//!
//! The real Docling needs Python, about 1.2 GB of wheels and 397 MB of model
//! files, which CI must never download. This example is a real executable on
//! every platform and speaks the same command line the Docling engine builds,
//! writing the same `DoclingDocument` JSON layout the engine reads: a `pages`
//! object with page sizes, a `body.children` order, and `texts`/`tables`/
//! `pictures` arrays with `prov` boxes in PDF points (`BOTTOMLEFT` for the body
//! items, `TOPLEFT` for one text, so both origins are exercised).
//!
//! It never reads the PDF: the engine asks for a page range and the stand-in
//! answers for exactly that range. Control files next to the input keep the
//! failure modes testable without touching the process environment:
//!
//! * `<input>.fail-page-<n>` makes it exit 4 when page `n` is requested,
//! * `<input>.no-report` makes it exit 0 without writing anything, which is what
//!   the real Docling does when it cannot convert a document.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A real one-pixel PNG, so the picture path exercises the image copy.
const PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x64, 0x62, 0x66,
    0x01, 0x00, 0x00, 0x19, 0x00, 0x0b, 0xe7, 0x5a, 0x46, 0xa4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("fake docling: {message}");
            ExitCode::from(code)
        }
    }
}

fn run() -> Result<(), (u8, String)> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) != Some("convert") {
        return Err((2, "only `convert` is implemented".to_owned()));
    }
    let mut source: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut pages = String::new();
    let mut index = 1;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--output" | "-o" => {
                output = arguments.get(index + 1).map(PathBuf::from);
                index += 2;
            }
            "--page-range" => {
                pages = arguments
                    .get(index + 1)
                    .cloned()
                    .ok_or((2, "--page-range needs a value".to_owned()))?;
                index += 2;
            }
            "--to"
            | "--device"
            | "--num-threads"
            | "--table-structure-option"
            | "--image-export-mode"
            | "--ocr-engine"
            | "--ocr-mode"
            | "--artifacts-path"
            | "--output-file"
            | "--verbose" => index += 2,
            "--ocr" | "--no-ocr" | "--abort-on-error" | "--no-enable-remote-services" => index += 1,
            other if other.starts_with('-') => {
                return Err((2, format!("unexpected option `{other}`")));
            }
            other => {
                source = Some(PathBuf::from(other));
                index += 1;
            }
        }
    }
    let source = source.ok_or((2, "missing input".to_owned()))?;
    let output = output.ok_or((2, "missing --output".to_owned()))?;
    if !source.is_file() {
        return Err((3, format!("{} is not a file", source.display())));
    }
    let (first, last) = parse_range(&pages)?;
    let control = |suffix: &str| PathBuf::from(format!("{}{suffix}", source.display()));
    for page in first..=last {
        if control(&format!(".fail-page-{page}")).is_file() {
            return Err((4, format!("asked to fail on page {page}")));
        }
    }
    if control(".no-report").is_file() {
        println!("converted nothing, exiting 0 as the real Docling does");
        return Ok(());
    }

    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "source".to_owned());
    let artifacts = output.join(format!("{stem}_artifacts"));
    fs::create_dir_all(&artifacts).map_err(|error| (3, error.to_string()))?;

    let mut page_entries = Vec::new();
    let mut children = Vec::new();
    let mut texts = Vec::new();
    let mut tables = Vec::new();
    let mut pictures = Vec::new();
    for page in first..=last {
        page_entries.push(format!(
            "\"{page}\":{{\"page_no\":{page},\"size\":{{\"width\":595.2,\"height\":841.44}}}}"
        ));
        // Body text: bottom-left origin, like a real Docling body item.
        texts.push(format!(
            "{{\"self_ref\":\"#/texts/{}\",\"label\":\"section_header\",\"text\":\"第 {page} 頁題幹 A.甲 B.乙\",\"prov\":[{{\"page_no\":{page},\"bbox\":{{\"l\":42.0,\"t\":800.0,\"r\":540.0,\"b\":770.0,\"coord_origin\":\"BOTTOMLEFT\"}}}}]}}",
            texts.len()
        ));
        children.push(format!("{{\"$ref\":\"#/texts/{}\"}}", texts.len() - 1));
        if page % 2 == 1 {
            tables.push(format!(
                "{{\"self_ref\":\"#/tables/{}\",\"label\":\"table\",\"prov\":[{{\"page_no\":{page},\"bbox\":{{\"l\":50.0,\"t\":600.0,\"r\":540.0,\"b\":500.0,\"coord_origin\":\"BOTTOMLEFT\"}}}}],\"data\":{{\"table_cells\":[\
                 {{\"start_row_offset_idx\":0,\"start_col_offset_idx\":0,\"text\":\"藥物\"}},\
                 {{\"start_row_offset_idx\":0,\"start_col_offset_idx\":1,\"text\":\"處置\"}},\
                 {{\"start_row_offset_idx\":1,\"start_col_offset_idx\":0,\"text\":\"氯化鈣\"}},\
                 {{\"start_row_offset_idx\":1,\"start_col_offset_idx\":1,\"text\":\"立即停止輸注\"}}]}}}}",
                tables.len()
            ));
            children.push(format!("{{\"$ref\":\"#/tables/{}\"}}", tables.len() - 1));
            let image = artifacts.join(format!("page_{page:06}_picture.png"));
            fs::write(&image, PNG).map_err(|error| (3, error.to_string()))?;
            // Path separators are backslashes on Windows; let serde_json escape
            // them so the report stays valid JSON and keeps the absolute path.
            let uri = serde_json::to_string(&image.display().to_string())
                .map_err(|error| (3, error.to_string()))?;
            pictures.push(format!(
                "{{\"self_ref\":\"#/pictures/{}\",\"label\":\"picture\",\"prov\":[{{\"page_no\":{page},\"bbox\":{{\"l\":60.0,\"t\":400.0,\"r\":540.0,\"b\":250.0,\"coord_origin\":\"BOTTOMLEFT\"}}}}],\"image\":{{\"mimetype\":\"image/png\",\"uri\":{uri}}}}}",
                pictures.len()
            ));
            children.push(format!(
                "{{\"$ref\":\"#/pictures/{}\"}}",
                pictures.len() - 1
            ));
        }
    }
    let report = format!(
        "{{\"schema_name\":\"DoclingDocument\",\"version\":\"1.10.0\",\"pages\":{{{}}},\"body\":{{\"self_ref\":\"#/body\",\"children\":[{}]}},\"texts\":[{}],\"tables\":[{}],\"pictures\":[{}],\"groups\":[]}}",
        page_entries.join(","),
        children.join(","),
        texts.join(","),
        tables.join(","),
        pictures.join(",")
    );
    let path = output.join(format!("{stem}.json"));
    write_report(&path, report.as_bytes())?;
    println!("converted 1 document(s)");
    Ok(())
}

fn write_report(path: &Path, bytes: &[u8]) -> Result<(), (u8, String)> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| (3, error.to_string()))?;
    }
    let mut file = fs::File::create(path).map_err(|error| (3, error.to_string()))?;
    file.write_all(bytes)
        .map_err(|error| (3, error.to_string()))?;
    Ok(())
}

/// Parses the page range syntax the engine builds: `7` or `1-40`.
fn parse_range(pages: &str) -> Result<(u32, u32), (u8, String)> {
    match pages.split_once('-') {
        Some((first, last)) => {
            let first = first
                .parse::<u32>()
                .map_err(|_| (2, format!("bad page range `{pages}`")))?;
            let last = last
                .parse::<u32>()
                .map_err(|_| (2, format!("bad page range `{pages}`")))?;
            if first == 0 || last < first {
                return Err((2, format!("bad page range `{pages}`")));
            }
            Ok((first, last))
        }
        None => {
            let page = pages
                .parse::<u32>()
                .map_err(|_| (2, format!("bad page range `{pages}`")))?;
            Ok((page, page))
        }
    }
}
