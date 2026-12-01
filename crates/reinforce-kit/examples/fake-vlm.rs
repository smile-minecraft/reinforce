//! A stand-in for the vision-language driver, built only for the integration
//! tests.
//!
//! The real `paddleocr-vl` and `glm-ocr` engines need a Python environment, a
//! 0.9B model and gigabytes of weights, which CI must never download. This
//! example is a real executable on every platform and speaks the same command
//! line the shared engine builds — the driver path first, then a whitelist of
//! flags — and writes the same report the engine reads, so the whole parse path
//! (argv, staging, report validation, block splitting) runs in CI.
//!
//! It never reads the PDF: the engine asks for a page range and the stand-in
//! answers for exactly that range. Control files next to the input keep the
//! failure modes testable without touching the process environment:
//!
//! * `<input>.fail-page-<n>` makes it exit 4 when page `n` is requested,
//! * `<input>.empty-page-<n>` reports page `n` with no text at all,
//! * `<input>.wrong-family` writes a report for the other engine,
//! * `<input>.silent` exits successfully without writing a report.
//!
//! It also refuses to run when a variable that could point the model at a hosted
//! service is in its own environment. The engine clears the environment for
//! every child, so a test that exports one and still sees a document has proved
//! the guarantee instead of assuming it.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use reinforce_kit::engine::vlm::CLOUD_ENV;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("fake vlm driver: {message}");
            ExitCode::from(code)
        }
    }
}

fn run() -> Result<(), (u8, String)> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let Some(driver) = arguments.first() else {
        return Err((2, "the driver path is missing".to_owned()));
    };
    if !driver.ends_with("vlm_driver.py") {
        return Err((2, format!("`{driver}` is not the pinned driver")));
    }
    if let Some(name) = CLOUD_ENV
        .iter()
        .find(|name| std::env::var_os(name).is_some())
    {
        return Err((
            5,
            format!("{name} would point the model at a hosted service; refusing to run"),
        ));
    }

    let mut family = String::new();
    let mut source: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut pages = String::new();
    let mut dpi = String::new();
    let mut max_tokens = String::new();
    let mut prompt = String::new();
    let mut index = 1;
    while index < arguments.len() {
        let value = arguments
            .get(index + 1)
            .cloned()
            .ok_or((2, format!("`{}` needs a value", arguments[index])))?;
        match arguments[index].as_str() {
            "--family" => family = value,
            "--models" => {}
            "--source" => source = Some(PathBuf::from(value)),
            "--output" => output = Some(PathBuf::from(value)),
            "--pages" => pages = value,
            "--dpi" => dpi = value,
            "--max-tokens" => max_tokens = value,
            "--prompt" => prompt = value,
            other => return Err((2, format!("unexpected option `{other}`"))),
        }
        index += 2;
    }
    if !matches!(family.as_str(), "paddleocr-vl" | "glm-ocr") {
        return Err((2, format!("unknown family `{family}`")));
    }
    if prompt.is_empty() {
        return Err((2, "the prompt is missing".to_owned()));
    }
    let source = source.ok_or((2, "missing --source".to_owned()))?;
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
    if control(".silent").is_file() {
        return Ok(());
    }

    let reported_family = if control(".wrong-family").is_file() {
        if family == "glm-ocr" {
            "paddleocr-vl"
        } else {
            "glm-ocr"
        }
    } else {
        &family
    };
    let mut entries = Vec::new();
    for page in first..=last {
        let empty = control(&format!(".empty-page-{page}")).is_file();
        let text = if empty {
            String::new()
        } else if page % 2 == 1 {
            format!(
                "第 {page} 頁題幹：靜脈注射藥物外滲時，最優先的處置為何？\nA.立即拔除針具\nB.加快滴速\n\n| 藥物 | 處置 |\n| --- | --- |\n| 氯化鈣 | 立即停止輸注 |"
            )
        } else {
            format!("第 {page} 頁表格頁\n\n$$\nx^2 + y^2 = z^2\n$$")
        };
        entries.push(format!(
            "{{\"page\":{page},\"width\":595.2,\"height\":841.44,\"text\":{text}}}",
            text = json_string(&text)
        ));
    }
    let report = format!(
        "{{\"format\":1,\"family\":{family},\"dpi\":{dpi},\"max_tokens\":{max_tokens},\"pages\":[{pages}]}}",
        family = json_string(reported_family),
        dpi = dpi,
        max_tokens = max_tokens,
        pages = entries.join(",")
    );
    write(&output, report.as_bytes())
}

/// A JSON string literal for `text`, escaped the way the report is read.
fn json_string(text: &str) -> String {
    serde_json::Value::String(text.to_owned()).to_string()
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

/// Parses the page range the engine passes: `1` or `2-6`.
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
    if first == 0 || last < first {
        return Err((2, format!("bad page range `{pages}`")));
    }
    Ok((first, last))
}
