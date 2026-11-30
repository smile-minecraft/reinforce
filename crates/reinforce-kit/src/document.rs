//! The intermediate document format written to `parsed/<source>/document.json`.
//!
//! One document describes one source file parsed by one engine. Everything the
//! engine produced is recorded as it was given: a field the engine did not
//! report stays `null`, and coordinates that are not already normalised are
//! either converted with the page size or refused; nothing is guessed.
//!
//! ```text
//! parsed/<source>/document.json
//! parsed/<source>/images/page-0001-00.png
//! ```
//!
//! The format is versioned (`format = 1`). Pages are numbered from 1, blocks
//! carry a normalised bounding box, and images are separate files whose names
//! are generated here, never taken from the engine.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::sandbox::Isolation;

/// The only document format this build reads or writes.
pub const FORMAT: u32 = 1;
/// Directory for block images inside a document directory.
pub const IMAGE_DIR: &str = "images";
pub const DOCUMENT_FILE: &str = "document.json";

/// Image extensions an engine may hand over. The extension is kept, but the
/// file name always comes from [`image_file_name`].
pub const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp", "gif"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub format: u32,
    pub source: Source,
    pub engine: EngineInfo,
    pub created_at: String,
    /// Physical pages in the source, independent of the pages parsed.
    pub page_count: u32,
    /// False when at least one page has no text and still needs OCR.
    pub complete: bool,
    pub pages: Vec<Page>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Workspace-relative path with forward slashes, always inside `sources/`.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    /// Accepted engine parameters, exactly as they determined the output.
    pub parameters: BTreeMap<String, String>,
    /// How strongly the engine was isolated while it produced these pages.
    pub isolation: Isolation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// 1-based physical page number.
    pub page: u32,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// True when the engine reported that the page has no usable text and OCR
    /// is needed. It is never set to make an empty page look successful.
    pub needs_ocr: bool,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    /// Engine block category, lowercase (`text`, `paragraph_title`, `image`,
    /// `table`, ...). `text-layer` always uses `text`.
    pub kind: String,
    pub text: Option<String>,
    /// `[x0, y0, x1, y1]`, each in `0..=1`, with `x1 > x0` and `y1 > y0`.
    pub bbox: Option<[f64; 4]>,
    /// Document-relative image path such as `images/page-0001-00.png`.
    pub image: Option<String>,
    pub confidence: Option<f64>,
}

impl Document {
    /// Checks everything a reader relies on: one contiguous page sequence from
    /// 1, normalised boxes, safe image paths and a consistent `complete` flag.
    pub fn validate(&self) -> Result<()> {
        if self.format != FORMAT {
            return Err(Error::Environment(format!(
                "document format {} is not supported; this build writes {FORMAT}",
                self.format
            )));
        }
        if self.source.sha256.len() != 64
            || !self
                .source
                .sha256
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err(Error::Environment(format!(
                "document source sha256 `{}` is not a SHA-256 digest",
                self.source.sha256
            )));
        }
        if self.page_count != self.pages.len() as u32 {
            return Err(Error::Environment(format!(
                "document says {} page(s) but carries {}",
                self.page_count,
                self.pages.len()
            )));
        }
        for (index, page) in self.pages.iter().enumerate() {
            let expected = index as u32 + 1;
            if page.page != expected {
                return Err(Error::Environment(format!(
                    "document page list is not contiguous: position {expected} carries page {}",
                    page.page
                )));
            }
            page.validate()?;
        }
        let complete = !self.pages.iter().any(|page| page.needs_ocr);
        if self.complete != complete {
            return Err(Error::Environment(format!(
                "document complete={} contradicts its pages ({} page(s) need OCR)",
                self.complete,
                self.pages.iter().filter(|page| page.needs_ocr).count()
            )));
        }
        Ok(())
    }

    pub fn needs_ocr_pages(&self) -> Vec<u32> {
        self.pages
            .iter()
            .filter(|page| page.needs_ocr)
            .map(|page| page.page)
            .collect()
    }
}

impl Page {
    pub fn validate(&self) -> Result<()> {
        if self.page == 0 {
            return Err(Error::Environment(
                "page numbers are 1-based; found 0".to_owned(),
            ));
        }
        for (name, value) in [("width", self.width), ("height", self.height)] {
            if let Some(value) = value {
                if !value.is_finite() || value <= 0.0 {
                    return Err(Error::Environment(format!(
                        "page {} has an invalid {name} {value}",
                        self.page
                    )));
                }
            }
        }
        for block in &self.blocks {
            block.validate(self.page)?;
        }
        Ok(())
    }
}

impl Block {
    fn validate(&self, page: u32) -> Result<()> {
        if self.kind.trim().is_empty()
            || !self.kind.chars().all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
            })
        {
            return Err(Error::Environment(format!(
                "page {page}: block kind `{}` is not a lowercase ASCII token",
                self.kind
            )));
        }
        if let Some(bbox) = self.bbox {
            check_bbox(bbox, page)?;
        }
        if let Some(image) = &self.image {
            validate_image_path(image).map_err(|reason| {
                Error::Environment(format!("page {page}: image path `{image}`: {reason}"))
            })?;
        }
        if let Some(confidence) = self.confidence {
            if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
                return Err(Error::Environment(format!(
                    "page {page}: confidence {confidence} is outside 0..=1"
                )));
            }
        }
        Ok(())
    }
}

fn check_bbox(bbox: [f64; 4], page: u32) -> Result<()> {
    if !bbox.iter().all(|value| value.is_finite()) {
        return Err(Error::Environment(format!(
            "page {page}: bounding box {bbox:?} contains a non-finite value"
        )));
    }
    if !bbox.iter().all(|value| (0.0..=1.0).contains(value)) {
        return Err(Error::Environment(format!(
            "page {page}: bounding box {bbox:?} is not normalised to 0..=1"
        )));
    }
    if bbox[2] <= bbox[0] || bbox[3] <= bbox[1] {
        return Err(Error::Environment(format!(
            "page {page}: bounding box {bbox:?} is empty or inverted"
        )));
    }
    Ok(())
}

/// Turns an engine bounding box into normalised coordinates.
///
/// A box that is already normalised is returned unchanged. A box in page units
/// is divided by the page size. Anything else is an error: silently clamping or
/// scaling an unknown coordinate system would invent data.
pub fn normalize_bbox(
    raw: [f64; 4],
    page_size: Option<(f64, f64)>,
    context: &str,
) -> Result<[f64; 4]> {
    if !raw.iter().all(|value| value.is_finite()) {
        return Err(Error::Environment(format!(
            "{context}: bounding box {raw:?} contains a non-finite value"
        )));
    }
    if raw.iter().all(|value| (0.0..=1.0).contains(value)) {
        check_bbox(raw, 0).map_err(|_| {
            Error::Environment(format!(
                "{context}: bounding box {raw:?} is normalised but empty or inverted"
            ))
        })?;
        return Ok(raw);
    }
    let Some((width, height)) = page_size else {
        return Err(Error::Environment(format!(
            "{context}: bounding box {raw:?} is outside 0..=1 and the page size is unknown"
        )));
    };
    if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
        return Err(Error::Environment(format!(
            "{context}: page size {width}x{height} cannot normalise bounding box {raw:?}"
        )));
    }
    let inside = raw[0] >= 0.0
        && raw[1] >= 0.0
        && raw[2] <= width
        && raw[3] <= height
        && raw[2] > raw[0]
        && raw[3] > raw[1];
    if !inside {
        return Err(Error::Environment(format!(
            "{context}: bounding box {raw:?} is neither normalised nor inside the {width}x{height} page"
        )));
    }
    let normalized = [
        raw[0] / width,
        raw[1] / height,
        raw[2] / width,
        raw[3] / height,
    ];
    check_bbox(normalized, 0).map_err(|_| {
        Error::Environment(format!(
            "{context}: bounding box {raw:?} normalises to an empty box"
        ))
    })?;
    Ok(normalized)
}

/// A document-relative image path: `images/` plus a safe file name.
pub fn validate_image_path(path: &str) -> std::result::Result<(), String> {
    if path.contains('\\') {
        return Err("must use `/` as its separator".to_owned());
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() || candidate.has_root() {
        return Err("must be relative to the document".to_owned());
    }
    let mut components = candidate.components();
    match components.next() {
        Some(Component::Normal(part)) if part == IMAGE_DIR => {}
        _ => return Err(format!("must live under `{IMAGE_DIR}/`")),
    }
    let name = match components.next() {
        Some(Component::Normal(name)) => name,
        _ => return Err("must name a file".to_owned()),
    };
    if components.next().is_some() {
        return Err("must not contain further directories".to_owned());
    }
    let name = name.to_string_lossy();
    validate_image_name(&name)
}

/// A single image file name, without a directory.
pub fn validate_image_name(name: &str) -> std::result::Result<(), String> {
    if name.is_empty() || name == "." || name == ".." {
        return Err("file name is empty or relative".to_owned());
    }
    if name.starts_with('.') {
        return Err("file name must not start with a dot".to_owned());
    }
    if name.contains('/') || name.contains('\\') {
        return Err("file name must not contain a path separator".to_owned());
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "file name has no extension".to_owned())?;
    if !IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        return Err(format!(
            "extension `{extension}` is not one of {}",
            IMAGE_EXTENSIONS.join(", ")
        ));
    }
    Ok(())
}

/// The generated name for the `index`-th image of `page`. The engine's own file
/// name is never reused, so a hostile path cannot escape the document directory.
pub fn image_file_name(page: u32, index: usize, extension: &str) -> Result<String> {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    if !IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        return Err(Error::Environment(format!(
            "engine returned an image with unsupported extension `{extension}`"
        )));
    }
    Ok(format!("page-{page:04}-{index:02}.{extension}"))
}

/// One image a chunk produced, kept in memory until the caller records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFile {
    /// Safe file name, no directory.
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The result of parsing one page range.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub pages: Vec<Page>,
    pub images: Vec<ImageFile>,
    pub isolation: Isolation,
}

/// A document plus the images it references, ready to be written.
#[derive(Debug, Clone)]
pub struct Product {
    pub document: Document,
    /// `(document-relative path, source file)` pairs.
    pub images: Vec<(String, PathBuf)>,
}

impl Product {
    /// Writes a complete document directory. `staging` must be new or empty and
    /// inside the same directory as the final destination.
    pub fn write(&self, staging: &Path) -> Result<()> {
        self.document.validate()?;
        let images = staging.join(IMAGE_DIR);
        fs::create_dir_all(&images).map_err(|error| Error::io(images.display(), error))?;
        for (relative, source) in &self.images {
            validate_image_path(relative).map_err(|reason| {
                Error::Environment(format!("document image `{relative}`: {reason}"))
            })?;
            let name = Path::new(relative)
                .file_name()
                .expect("validated image path has a file name")
                .to_owned();
            let destination = images.join(name);
            copy_file(source, &destination)?;
        }
        let json = serde_json::to_vec_pretty(&self.document).map_err(|error| {
            Error::Environment(format!("cannot serialize the document: {error}"))
        })?;
        let path = staging.join(DOCUMENT_FILE);
        crate::config::write_atomic(&path, &json)
    }
}

fn copy_file(source: &Path, destination: &Path) -> Result<()> {
    let metadata =
        fs::symlink_metadata(source).map_err(|error| Error::io(source.display(), error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "{} is not a regular file; refusing to copy it into the document",
            source.display()
        )));
    }
    fs::copy(source, destination).map_err(|error| Error::io(destination.display(), error))?;
    Ok(())
}

/// Replaces `destination` with `staging` so a reader never sees a partial
/// document: the old directory is moved aside, the new one renamed into place,
/// and only then is the old directory removed. A failed rename restores it.
///
/// The previous directory is one this function renamed itself, so it is removed
/// with `remove_dir_all`, which never follows symbolic links.
pub fn replace_directory(destination: &Path, staging: &Path) -> Result<()> {
    let parent = destination.parent().ok_or_else(|| {
        Error::Environment(format!("{} has no parent directory", destination.display()))
    })?;
    fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
    if !destination.exists() {
        return fs::rename(staging, destination).map_err(|error| {
            Error::Environment(format!(
                "cannot move the parsed document into {}: {error}",
                destination.display()
            ))
        });
    }
    let previous = parent.join(format!(
        ".{}.old-{}-{}",
        destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "document".to_owned()),
        std::process::id(),
        unique_nanos()
    ));
    fs::rename(destination, &previous).map_err(|error| {
        Error::Environment(format!(
            "cannot move the previous document at {} aside: {error}",
            destination.display()
        ))
    })?;
    match fs::rename(staging, destination) {
        Ok(()) => {
            fs::remove_dir_all(&previous).map_err(|error| Error::io(previous.display(), error))?;
            Ok(())
        }
        Err(error) => {
            let restored = fs::rename(&previous, destination);
            Err(Error::Environment(match restored {
                Ok(()) => format!(
                    "cannot move the parsed document into {}: {error}; the previous document was restored",
                    destination.display()
                ),
                Err(restore) => format!(
                    "cannot move the parsed document into {}: {error}; the previous document is at {} and could not be restored: {restore}",
                    destination.display(),
                    previous.display()
                ),
            }))
        }
    }
}

pub fn unique_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default()
}

/// A staging directory inside `parent` that is removed unless it was renamed
/// into place.
pub struct Staging {
    pub path: PathBuf,
    keep: bool,
}

impl Staging {
    pub fn create(parent: &Path, label: &str) -> Result<Self> {
        let path = parent.join(format!(
            ".staging-{label}-{}-{}",
            std::process::id(),
            unique_nanos()
        ));
        fs::create_dir_all(&path).map_err(|error| Error::io(path.display(), error))?;
        Ok(Self { path, keep: false })
    }

    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Formats a duration for human output.
pub fn describe_duration(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.1} s", duration.as_secs_f64())
    }
}

/// Milliseconds since `started`, for JSON reports.
pub fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::Isolation;

    fn block() -> Block {
        Block {
            kind: "text".to_owned(),
            text: Some("hello".to_owned()),
            bbox: Some([0.1, 0.2, 0.3, 0.4]),
            image: None,
            confidence: None,
        }
    }

    fn document() -> Document {
        Document {
            format: FORMAT,
            source: Source {
                path: "sources/exam.pdf".to_owned(),
                sha256: "00".repeat(32),
                bytes: 10,
            },
            engine: EngineInfo {
                name: "text-layer".to_owned(),
                version: "1".to_owned(),
                parameters: BTreeMap::new(),
                isolation: Isolation::Sandboxed,
            },
            created_at: "2026-11-30T00:00:00Z".to_owned(),
            page_count: 1,
            complete: true,
            pages: vec![Page {
                page: 1,
                width: Some(595.0),
                height: Some(842.0),
                needs_ocr: false,
                blocks: vec![block()],
            }],
        }
    }

    #[test]
    fn a_well_formed_document_validates() {
        document().validate().expect("valid document");
    }

    #[test]
    fn page_numbers_start_at_one_and_are_contiguous() {
        let mut doc = document();
        doc.pages[0].page = 0;
        assert!(doc.validate().is_err());
        let mut doc = document();
        doc.page_count = 2;
        doc.pages[0].page = 2;
        assert!(doc.validate().is_err());
    }

    #[test]
    fn complete_must_match_the_pages() {
        let mut doc = document();
        doc.pages[0].needs_ocr = true;
        assert!(doc.validate().is_err());
        doc.complete = false;
        doc.validate().expect("flagged document");
        assert_eq!(doc.needs_ocr_pages(), vec![1]);
    }

    #[test]
    fn blocks_are_checked_and_missing_fields_stay_null() {
        let mut doc = document();
        doc.pages[0].blocks = vec![Block {
            kind: "text".to_owned(),
            text: None,
            bbox: None,
            image: None,
            confidence: None,
        }];
        doc.validate().expect("null block fields are allowed");

        doc.pages[0].blocks[0].kind = "Text".to_owned();
        assert!(doc.validate().is_err());
        doc.pages[0].blocks[0].kind = "text".to_owned();
        doc.pages[0].blocks[0].confidence = Some(1.5);
        assert!(doc.validate().is_err());
    }

    #[test]
    fn bounding_boxes_are_normalised_or_refused() {
        let normalised = normalize_bbox([0.1, 0.2, 0.9, 0.8], None, "test").expect("normalised");
        assert_eq!(normalised, [0.1, 0.2, 0.9, 0.8]);
        let converted = normalize_bbox([10.0, 20.0, 90.0, 80.0], Some((100.0, 100.0)), "test")
            .expect("page units");
        assert!((converted[0] - 0.1).abs() < 1e-9);
        assert!((converted[3] - 0.8).abs() < 1e-9);
        assert!(normalize_bbox([10.0, 20.0, 90.0, 80.0], None, "test").is_err());
        assert!(normalize_bbox([-1.0, 0.0, 0.5, 0.5], Some((100.0, 100.0)), "test").is_err());
        assert!(normalize_bbox([0.5, 0.5, 0.5, 0.6], None, "test").is_err());
        assert!(normalize_bbox([0.0, 0.0, f64::NAN, 1.0], None, "test").is_err());
    }

    #[test]
    fn image_paths_stay_inside_the_document() {
        assert!(validate_image_path("images/page-0001-00.png").is_ok());
        for bad in [
            "../escape.png",
            "/etc/passwd",
            "images/../x.png",
            "images/a/b.png",
            "images/.hidden.png",
            "images/x.png.exe",
            "images/x\\y.png",
            "other/x.png",
            "images/x",
        ] {
            assert!(validate_image_path(bad).is_err(), "{bad}");
        }
        assert_eq!(
            image_file_name(7, 2, ".PNG").expect("name"),
            "page-0007-02.png"
        );
        assert!(image_file_name(1, 0, "svg").is_err());
    }

    #[test]
    fn a_product_writes_images_and_document_json() {
        let directory = tempfile::tempdir().expect("temp dir");
        let source = directory.path().join("image.png");
        fs::write(&source, b"png").expect("write image");
        let product = Product {
            document: document(),
            images: vec![("images/page-0001-00.png".to_owned(), source)],
        };
        let staging = directory.path().join("staging");
        fs::create_dir(&staging).expect("staging");
        product.write(&staging).expect("write product");
        assert!(staging.join(DOCUMENT_FILE).is_file());
        assert_eq!(
            fs::read(staging.join("images/page-0001-00.png")).expect("image"),
            b"png"
        );
        let text = fs::read_to_string(staging.join(DOCUMENT_FILE)).expect("json");
        assert!(!text.contains("\"confidence\": 0"), "{text}");
        let read: Document = serde_json::from_str(&text).expect("round trip");
        assert_eq!(read, product.document);
    }

    #[test]
    fn a_product_refuses_an_image_outside_the_document() {
        let directory = tempfile::tempdir().expect("temp dir");
        let source = directory.path().join("image.png");
        fs::write(&source, b"png").expect("write image");
        let product = Product {
            document: document(),
            images: vec![("../escape.png".to_owned(), source)],
        };
        let staging = directory.path().join("staging");
        fs::create_dir(&staging).expect("staging");
        assert!(product.write(&staging).is_err());
    }
}
