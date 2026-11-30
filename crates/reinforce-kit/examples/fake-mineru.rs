//! A stand-in for `mineru-kit parse`, built only for the integration tests.
//!
//! The real MinerU needs Python, wheels and about 900 MB of model files, which
//! CI must never download. This example is a real executable on every platform
//! and speaks the same command line the MinerU engine builds, writing the same
//! `docvortex.middle` 2.0 archive layout (a zip with `middle_json.json` and
//! `images/`). It never reads the PDF: the engine asks for a page range and the
//! stand-in answers for exactly that range.
//!
//! A control file next to the input keeps the failure mode testable without
//! touching the process environment: `<input>.fail-page-<n>` makes the stand-in
//! write no archive and exit 4 when page `n` is part of the request, which
//! interrupts an otherwise resumable parse.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

/// A real one-pixel PNG, so the image path exercises the archive extraction.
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
            eprintln!("fake mineru-kit: {message}");
            ExitCode::from(code)
        }
    }
}

fn run() -> Result<(), (u8, String)> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) != Some("parse") {
        return Err((2, "only `parse` is implemented".to_owned()));
    }
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut pages = String::from("all");
    let mut index = 1;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--output" | "-o" => {
                output = arguments.get(index + 1).map(PathBuf::from);
                index += 2;
            }
            "--pages" | "-p" => {
                pages = arguments
                    .get(index + 1)
                    .cloned()
                    .ok_or((2, "--pages needs a value".to_owned()))?;
                index += 2;
            }
            "--format" | "-f" | "--tier" | "--ocr-mode" => {
                index += 2;
            }
            other if other.starts_with('-') => {
                return Err((2, format!("unexpected option `{other}`")));
            }
            other => {
                input = Some(PathBuf::from(other));
                index += 1;
            }
        }
    }
    let input = input.ok_or((2, "missing input".to_owned()))?;
    let output = output.ok_or((2, "missing --output".to_owned()))?;
    if !input.is_file() {
        return Err((3, format!("{} is not a file", input.display())));
    }
    let (first, last) = parse_range(&pages)?;
    let control = |suffix: &str| PathBuf::from(format!("{}{suffix}", input.display()));
    for page in first..=last {
        if control(&format!(".fail-page-{page}")).is_file() {
            return Err((4, format!("asked to fail on page {page}")));
        }
    }

    let mut middle_pages = Vec::new();
    let mut images: Vec<(String, &[u8])> = Vec::new();
    let mut sizes = Vec::new();
    for page in first..=last {
        sizes.push(format!(
            "{{\"page_idx\":{},\"width_pt\":595.2,\"height_pt\":841.9}}",
            page - 1
        ));
        let mut blocks = vec![format!(
            "{{\"type\":\"text\",\"index\":0,\"bbox\":[0.1,0.1,0.9,0.3],\"content\":[{{\"type\":\"text\",\"content\":\"第 {page} 頁題幹 A.甲 B.乙 C.丙 D.丁\"}}]}}"
        )];
        if page % 2 == 1 {
            let image = format!("images/page_{page}_image_1.png");
            blocks.push(format!(
                "{{\"type\":\"image\",\"index\":1,\"bbox\":[0.1,0.5,0.9,0.8],\"content\":[{{\"type\":\"image_caption\",\"index\":0,\"bbox\":[0.1,0.45,0.5,0.5],\"content\":[{{\"type\":\"text\",\"content\":\"圖 {page}\"}}]}},{{\"type\":\"image_body\",\"index\":1,\"bbox\":[0.1,0.5,0.9,0.8],\"image_path\":\"{image}\",\"content\":\"\"}}]}}"
            ));
            images.push((image, &PNG));
        }
        middle_pages.push(format!(
            "{{\"page_idx\":{},\"blocks\":[{}]}}",
            page - 1,
            blocks.join(",")
        ));
    }
    let middle = format!(
        "{{\"metadata\":{{\"file_suffix\":\"pdf\",\"producer\":{{\"name\":\"mineru\",\"version\":\"4.0.10\"}}}},\"extensions\":{{\"mineru\":{{\"tier\":\"basic\",\"parse_mode\":\"ocr\"}},\"docvortex_layout\":{{\"version\":1,\"pages\":[{}]}}}},\"pages\":[{}],\"is_full_document\":false,\"schema\":\"docvortex.middle\",\"schema_version\":\"2.0\"}}",
        sizes.join(","),
        middle_pages.join(",")
    );

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|error| (3, error.to_string()))?;
    }
    let file = fs::File::create(&output).map_err(|error| (3, error.to_string()))?;
    let mut zip = zip::ZipWriter::new(file);
    zip.start_file("middle_json.json", zip::write::SimpleFileOptions::default())
        .map_err(|error| (3, error.to_string()))?;
    zip.write_all(middle.as_bytes())
        .map_err(|error| (3, error.to_string()))?;
    for (name, bytes) in images {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .map_err(|error| (3, error.to_string()))?;
        zip.write_all(bytes)
            .map_err(|error| (3, error.to_string()))?;
    }
    zip.finish().map_err(|error| (3, error.to_string()))?;
    println!("Parsed 1 input(s).");
    Ok(())
}

/// Parses the page range syntax the engine builds: `all`, `7` or `1-40`.
fn parse_range(pages: &str) -> Result<(u32, u32), (u8, String)> {
    if pages == "all" {
        return Ok((1, 1));
    }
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
