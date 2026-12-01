//! A stand-in for `marker_single`, built only for the integration tests.
//!
//! The real Marker needs Python, about 383 MB of wheels and 123 MB of model
//! files, which CI must never download. This example is a real executable on
//! every platform and speaks the same command line the Marker engine builds,
//! writing the same JSON the engine reads: a `children` array of pages keyed
//! `/page/<n>/Page/<id>`, each with a page `bbox` in PDF points and nested blocks
//! whose `html` carries the text and whose `images` map carries a base64 crop.
//!
//! It never reads the PDF: the engine asks for a page range and the stand-in
//! answers for exactly that range. Control files next to the input keep the
//! failure modes testable without touching the process environment:
//!
//! * `<input>.fail-page-<n>` makes it exit 4 when page `n` is requested,
//! * `<input>.deep-page-<n>` nests page `n`'s blocks deeper than the engine reads.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The PNG signature in base64, so a decoded image carries its real format.
const IMAGE: &str = "iVBORw0KGgo=";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("fake marker_single: {message}");
            ExitCode::from(code)
        }
    }
}

fn run() -> Result<(), (u8, String)> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut source: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut pages = String::new();
    let mut mode = String::new();
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--output_dir" | "-o" => {
                output = arguments.get(index + 1).map(PathBuf::from);
                index += 2;
            }
            "--page_range" => {
                pages = arguments
                    .get(index + 1)
                    .cloned()
                    .ok_or((2, "--page_range needs a value".to_owned()))?;
                index += 2;
            }
            "--mode" => {
                mode = arguments.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            "--output_format"
            | "--lowres_image_dpi"
            | "--highres_image_dpi"
            | "--config_json"
            | "--processors"
            | "--converter_cls" => index += 2,
            "--force_ocr" | "--disable_multiprocessing" | "--debug" => index += 1,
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
    let output = output.ok_or((2, "missing --output_dir".to_owned()))?;
    if !source.is_file() {
        return Err((3, format!("{} is not a file", source.display())));
    }
    if !matches!(mode.as_str(), "fast" | "no_ocr") {
        return Err((2, format!("unsupported mode `{mode}`")));
    }
    let (first, last) = parse_range(&pages)?;
    let control = |suffix: &str| PathBuf::from(format!("{}{suffix}", source.display()));
    for page in first..=last {
        if control(&format!(".fail-page-{page}")).is_file() {
            return Err((4, format!("asked to fail on page {page}")));
        }
    }

    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "source".to_owned());
    let directory = output.join(&stem);
    fs::create_dir_all(&directory).map_err(|error| (3, error.to_string()))?;

    let mut page_entries = Vec::new();
    for page in first..=last {
        let deep = control(&format!(".deep-page-{page}")).is_file();
        // Marker counts pages from zero in its ids and its page_range argument.
        let mut blocks = vec![format!(
            "{{\"id\":\"/page/{}/SectionHeader/0\",\"block_type\":\"SectionHeader\",\"bbox\":[50.0,60.0,420.0,90.0],\"html\":\"<h2>第 {page} 頁題幹 A.甲 B.乙</h2>\"}}",
            page - 1
        )];
        if mode == "no_ocr" {
            // Without OCR the stand-in reports the page but reads nothing.
            page_entries.push(format!(
                "{{\"id\":\"/page/{}/Page/{}\",\"block_type\":\"Page\",\"bbox\":[0.0,0.0,595.2,841.44],\"html\":\"\",\"children\":[]}}",
                page - 1,
                page + 10
            ));
            continue;
        }
        let mut nested = format!(
            "{{\"id\":\"/page/{}/Text/9\",\"block_type\":\"Text\",\"bbox\":[60.0,120.0,540.0,140.0],\"html\":\"<p>靜脈注射藥物外滲時，最優先的處置為何？</p>\"}}",
            page - 1
        );
        if deep {
            for level in 0..12 {
                nested = format!(
                    "{{\"id\":\"/page/{}/Group/{level}\",\"block_type\":\"Group\",\"bbox\":[60.0,120.0,540.0,600.0],\"html\":\"\",\"children\":[{nested}]}}",
                    page - 1
                );
            }
        }
        blocks.push(nested);
        if page % 2 == 1 {
            blocks.push(format!(
                "{{\"id\":\"/page/{}/Figure/1\",\"block_type\":\"Figure\",\"bbox\":[60.0,420.0,540.0,600.0],\"html\":\"<p>圖 {page}</p>\",\"images\":{{\"figure\":\"{IMAGE}\"}}}}",
                page - 1
            ));
        }
        let page_index = page - 1;
        page_entries.push(format!(
            "{{\"id\":\"/page/{page_index}/Page/{}\",\"block_type\":\"Page\",\"bbox\":[0.0,0.0,595.2,841.44],\"html\":\"\",\"children\":[{}]}}",
            page + 10,
            blocks.join(",")
        ));
    }
    let report = format!(
        "{{\"block_type\":\"Document\",\"children\":[{}]}}",
        page_entries.join(",")
    );
    let path = directory.join(format!("{stem}.json"));
    write(&path, report.as_bytes())?;
    write(
        &directory.join(format!("{stem}_meta.json")),
        br#"{"page_stats":[]}"#,
    )?;
    println!("Saved json to {}", directory.display());
    Ok(())
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), (u8, String)> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| (3, error.to_string()))?;
    }
    let mut file = fs::File::create(path).map_err(|error| (3, error.to_string()))?;
    file.write_all(bytes)
        .map_err(|error| (3, error.to_string()))?;
    Ok(())
}

/// Parses Marker's zero-based page range syntax: `0` or `2-6`.
fn parse_range(pages: &str) -> Result<(u32, u32), (u8, String)> {
    let (first, last) = match pages.split_once('-') {
        Some((first, last)) => (first, last),
        None => (pages, pages),
    };
    let first = first
        .parse::<u32>()
        .map_err(|_| (2, format!("bad page range `{pages}`")))?;
    let last = last
        .parse::<u32>()
        .map_err(|_| (2, format!("bad page range `{pages}`")))?;
    if last < first {
        return Err((2, format!("bad page range `{pages}`")));
    }
    Ok((first + 1, last + 1))
}
