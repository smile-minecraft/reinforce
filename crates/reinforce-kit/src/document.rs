//! The intermediate document format written to `parsed/<source>/document.json`.
//!
//! One document describes one source file parsed by one engine. Everything the
//! engine produced is recorded as it was given: a field the engine did not
//! report stays `null`, and coordinates that are not already normalised are
//! either converted with the page size or dropped with a warning; nothing is
//! guessed.
//!
//! ```text
//! parsed/<source>/document.json
//! parsed/<source>/images/page-0001-00.png
//! ```
//!
//! The format is versioned (`format = 1`). Pages are numbered from 1, blocks
//! carry a normalised bounding box and a list of images, and images are separate
//! files whose names are generated here, never taken from the engine.

use std::collections::{BTreeMap, BTreeSet};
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

/// A box that is outside `0..1` by at most this much is treated as a rounding
/// error and clamped; anything else is dropped with a warning.
pub const BBOX_TOLERANCE: f64 = 0.005;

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
    /// Everything a reader should know about values that were changed or
    /// dropped. Empty when the engine's output was used as-is.
    #[serde(default)]
    pub warnings: Vec<Warning>,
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

/// One value an engine reported that could not be recorded unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Warning {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub block: Option<usize>,
    /// `bbox`, `image`, `text`, ...
    pub field: String,
    /// The value the engine reported, when it can be shown.
    #[serde(default)]
    pub value: Option<String>,
    pub reason: String,
}

impl Warning {
    pub fn new(
        page: Option<u32>,
        block: Option<usize>,
        field: &str,
        value: Option<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            page,
            block,
            field: field.to_owned(),
            value,
            reason: reason.into(),
        }
    }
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
    /// Every document-relative image this block references, in engine order,
    /// such as `images/page-0001-00.png`. Empty when the block has no image.
    #[serde(default)]
    pub images: Vec<String>,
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
        for warning in &self.warnings {
            if warning.field.trim().is_empty() || warning.reason.trim().is_empty() {
                return Err(Error::Environment(
                    "document warnings must carry a field and a reason".to_owned(),
                ));
            }
            if let Some(page) = warning.page {
                if page == 0 || page > self.page_count {
                    return Err(Error::Environment(format!(
                        "document warning names page {page}, outside 1-{}",
                        self.page_count
                    )));
                }
            }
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

    /// Every image path a block references, with duplicates removed.
    pub fn referenced_images(&self) -> BTreeSet<String> {
        self.pages
            .iter()
            .flat_map(|page| page.blocks.iter())
            .flat_map(|block| block.images.iter().cloned())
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
        let mut seen = BTreeSet::new();
        for image in &self.images {
            validate_image_path(image).map_err(|reason| {
                Error::Environment(format!("page {page}: image path `{image}`: {reason}"))
            })?;
            if !seen.insert(image) {
                return Err(Error::Environment(format!(
                    "page {page}: block references `{image}` twice"
                )));
            }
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

fn clamp_box(bbox: [f64; 4]) -> [f64; 4] {
    [
        bbox[0].clamp(0.0, 1.0),
        bbox[1].clamp(0.0, 1.0),
        bbox[2].clamp(0.0, 1.0),
        bbox[3].clamp(0.0, 1.0),
    ]
}

fn box_is_usable(bbox: [f64; 4]) -> bool {
    bbox.iter().all(|value| value.is_finite()) && bbox[2] > bbox[0] && bbox[3] > bbox[1]
}

/// Turns an engine bounding box into normalised coordinates, or drops it with a
/// warning.
///
/// A box that is already normalised is returned unchanged. A box within the
/// rounding tolerance of the page edge is clamped; a box in page units is
/// divided by the page size. Anything else, and every degenerate box, becomes
/// `None` with a reason instead of failing the whole chunk or inventing a value.
pub fn normalize_bbox(
    raw: [f64; 4],
    page_size: Option<(f64, f64)>,
    context: &str,
) -> (Option<[f64; 4]>, Option<String>) {
    if !raw.iter().all(|value| value.is_finite()) {
        return (
            None,
            Some(format!(
                "{context}: bounding box {raw:?} contains a non-finite value; dropped"
            )),
        );
    }
    if raw[2] <= raw[0] || raw[3] <= raw[1] {
        return (
            None,
            Some(format!(
                "{context}: bounding box {raw:?} is empty or inverted; dropped"
            )),
        );
    }
    if raw.iter().all(|value| (0.0..=1.0).contains(value)) {
        return (Some(raw), None);
    }
    if raw
        .iter()
        .all(|value| (-BBOX_TOLERANCE..=1.0 + BBOX_TOLERANCE).contains(value))
    {
        let clamped = clamp_box(raw);
        if !box_is_usable(clamped) {
            return (
                None,
                Some(format!(
                    "{context}: bounding box {raw:?} is degenerate after clamping; dropped"
                )),
            );
        }
        return (
            Some(clamped),
            Some(format!(
                "{context}: bounding box {raw:?} exceeded 0..1 by less than the {BBOX_TOLERANCE} tolerance; clamped to {clamped:?}"
            )),
        );
    }
    if let Some((width, height)) = page_size {
        if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
            let tolerance_x = BBOX_TOLERANCE * width;
            let tolerance_y = BBOX_TOLERANCE * height;
            let inside = raw[0] >= -tolerance_x
                && raw[1] >= -tolerance_y
                && raw[2] <= width + tolerance_x
                && raw[3] <= height + tolerance_y;
            if inside {
                let normalized = [
                    raw[0] / width,
                    raw[1] / height,
                    raw[2] / width,
                    raw[3] / height,
                ];
                let clamped = clamp_box(normalized);
                if !box_is_usable(clamped) {
                    return (
                        None,
                        Some(format!(
                            "{context}: bounding box {raw:?} is degenerate after normalising against {width}x{height}; dropped"
                        )),
                    );
                }
                return (
                    Some(clamped),
                    Some(format!(
                        "{context}: bounding box {raw:?} was in page units; normalised against {width}x{height} to {clamped:?}"
                    )),
                );
            }
        }
    }
    (
        None,
        Some(format!(
            "{context}: bounding box {raw:?} is neither normalised nor inside the page; dropped"
        )),
    )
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
    pub warnings: Vec<Warning>,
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
        let referenced = self.document.referenced_images();
        let mut provided = BTreeSet::new();
        for (relative, source) in &self.images {
            validate_image_path(relative).map_err(|reason| {
                Error::Environment(format!("document image `{relative}`: {reason}"))
            })?;
            if !provided.insert(relative.clone()) {
                return Err(Error::Environment(format!(
                    "document image `{relative}` is provided twice"
                )));
            }
            if !referenced.contains(relative) {
                return Err(Error::Environment(format!(
                    "document image `{relative}` is not referenced by any block"
                )));
            }
            let name = Path::new(relative)
                .file_name()
                .expect("validated image path has a file name")
                .to_owned();
            let images = staging.join(IMAGE_DIR);
            fs::create_dir_all(&images).map_err(|error| Error::io(images.display(), error))?;
            copy_file(source, &images.join(name))?;
        }
        for relative in &referenced {
            if !provided.contains(relative) {
                return Err(Error::Environment(format!(
                    "block references `{relative}`, but no image was produced for it"
                )));
            }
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

/// A path that must not be a link and, when it exists, must be a directory.
pub fn require_real_directory(path: &Path, what: &str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if crate::platform::is_link_like(&metadata) => {
            Err(Error::Environment(format!(
                "{what} {} is a symbolic link or junction; refusing to write through it",
                path.display()
            )))
        }
        Ok(metadata) if !metadata.is_dir() => Err(Error::Environment(format!(
            "{what} {} is not a directory",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::io(path.display(), error)),
    }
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
            images: Vec::new(),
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
            warnings: Vec::new(),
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
            images: Vec::new(),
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
    fn bounding_boxes_are_normalised_clamped_or_dropped() {
        let (bbox, warning) = normalize_bbox([0.1, 0.2, 0.9, 0.8], None, "test");
        assert_eq!(bbox, Some([0.1, 0.2, 0.9, 0.8]));
        assert_eq!(warning, None);

        // Rounding errors of at most 0.005 are clamped with a warning.
        let (bbox, warning) = normalize_bbox([-0.002, 0.2, 1.004, 0.8], None, "test");
        assert_eq!(bbox, Some([0.0, 0.2, 1.0, 0.8]));
        assert!(warning.expect("clamped warning").contains("clamped"));

        // Page units are divided by the page size, with a warning.
        let (bbox, warning) = normalize_bbox([10.0, 20.0, 90.0, 80.0], Some((100.0, 100.0)), "t");
        let bbox = bbox.expect("converted");
        assert!((bbox[0] - 0.1).abs() < 1e-9);
        assert!(warning.expect("conversion warning").contains("page units"));

        // Anything else is dropped, never guessed.
        for (raw, size) in [
            ([0.5, 0.5, 0.5, 0.6], None),
            ([-1.0, 0.0, 0.5, 0.5], Some((100.0, 100.0))),
            ([0.0, 0.0, f64::NAN, 1.0], None),
            ([0.2, 0.2, 0.1, 0.4], None),
        ] {
            let (bbox, warning) = normalize_bbox(raw, size, "test");
            assert_eq!(bbox, None, "{raw:?}");
            assert!(warning.is_some(), "{raw:?}");
        }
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
        let mut doc = document();
        doc.pages[0].blocks[0].images = vec!["images/page-0001-00.png".to_owned()];
        let product = Product {
            document: doc,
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
        let read: Document = serde_json::from_str(&text).expect("round trip");
        assert_eq!(read, product.document);
    }

    #[test]
    fn a_product_refuses_missing_orphan_or_unsafe_images() {
        let directory = tempfile::tempdir().expect("temp dir");
        let source = directory.path().join("image.png");
        fs::write(&source, b"png").expect("write image");
        let staging = directory.path().join("staging");
        fs::create_dir(&staging).expect("staging");

        let mut doc = document();
        doc.pages[0].blocks[0].images = vec!["images/page-0001-00.png".to_owned()];
        let missing = Product {
            document: doc.clone(),
            images: Vec::new(),
        };
        assert!(missing.write(&staging).is_err());

        let orphan = Product {
            document: document(),
            images: vec![("images/page-0001-00.png".to_owned(), source.clone())],
        };
        assert!(orphan.write(&staging).is_err());

        let unsafe_path = Product {
            document: doc,
            images: vec![("../escape.png".to_owned(), source)],
        };
        assert!(unsafe_path.write(&staging).is_err());
    }
}
