//! Authoring helpers: page crops, review sheets, interactive pins and rewrite guards.
//!
//! Crop geometry is expressed in *displayed page coordinates*: the top-left
//! origin a reader sees after the PDF `/Rotate` value has been applied. The
//! page image itself is the unrotated render, so a rotated bbox has to be
//! mapped back into image pixels before the crop and the cropped pixels rotated
//! back into display order.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use reinforce_core::content::{ContentBlock, KnowledgeCard, Pin, Resource};
use reinforce_core::primitives::{
    CardStatus, KnowledgeCardId, ResourceId, ResourceKind, Verification,
};
use reinforce_core::validation::Snapshot;
use reinforce_core::validation::actor::Actor;
use reinforce_core::validation::{Staged, StoreView, ValidationError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::assets;
use crate::error::{Error, Result};
use crate::manifest::Workspace;
use crate::report::Diagnostic;
use crate::workspace::{self, Kind};

/// Relative aspect mismatch tolerated between a page and its render.
pub const ASPECT_TOLERANCE: f64 = 0.01;
/// Reserved rows at the top of a contact-sheet cell for its index label.
const LABEL_HEIGHT: u32 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    pub fn degrees(self) -> i64 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }

    /// Displayed page size after the PDF rotation has been applied.
    pub fn display_size(self, width: f64, height: f64) -> (f64, f64) {
        match self {
            Self::Deg0 | Self::Deg180 => (width, height),
            Self::Deg90 | Self::Deg270 => (height, width),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CropResult {
    pub page: u32,
    pub bbox: [f64; 4],
    pub units: &'static str,
    pub page_width: f64,
    pub page_height: f64,
    pub rotation: Rotation,
    pub displayed_width: f64,
    pub displayed_height: f64,
    pub image_width: u32,
    pub image_height: u32,
    pub source_box: PixelBox,
    pub output_width: u32,
    pub output_height: u32,
    pub sha256: String,
}

/// Reads a comma-separated bbox in displayed page coordinates. Values in
/// `0..=1` are normalised; larger values are page units.
pub fn parse_bbox(text: &str) -> Result<[f64; 4]> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(Error::Usage(format!(
            "--bbox needs four comma-separated values, got `{text}`"
        )));
    }
    let mut values = [0.0; 4];
    for (index, part) in parts.iter().enumerate() {
        values[index] = part
            .parse::<f64>()
            .map_err(|_| Error::Usage(format!("--bbox value `{part}` is not a number")))?;
    }
    Ok(values)
}

pub fn parse_page_size(text: &str) -> Result<(f64, f64)> {
    let (width, height) = text
        .split_once(['x', 'X'])
        .ok_or_else(|| Error::Usage(format!("--page-size must be WxH, got `{text}`")))?;
    let width = width.trim().parse::<f64>().map_err(|_| {
        Error::Usage(format!(
            "--page-size width `{}` is not a number",
            width.trim()
        ))
    })?;
    let height = height.trim().parse::<f64>().map_err(|_| {
        Error::Usage(format!(
            "--page-size height `{}` is not a number",
            height.trim()
        ))
    })?;
    if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
        return Err(Error::Usage(
            "--page-size needs two positive finite numbers".to_owned(),
        ));
    }
    Ok((width, height))
}

pub fn parse_rotation(degrees: u16) -> Result<Rotation> {
    match degrees {
        0 => Ok(Rotation::Deg0),
        90 => Ok(Rotation::Deg90),
        180 => Ok(Rotation::Deg180),
        270 => Ok(Rotation::Deg270),
        other => Err(Error::Usage(format!(
            "--rotate must be 0, 90, 180 or 270; got {other}"
        ))),
    }
}

/// Maps displayed coordinates into raw image pixels, undoing the page
/// rotation, then returns the pixels that must be rotated back for output.
pub fn crop_box(
    bbox: [f64; 4],
    page_width: f64,
    page_height: f64,
    rotation: Rotation,
    image_width: u32,
    image_height: u32,
) -> Result<(PixelBox, &'static str, (f64, f64))> {
    if !bbox.iter().all(|value| value.is_finite()) {
        return Err(Error::Usage(
            "--bbox contains a non-finite value".to_owned(),
        ));
    }
    let (display_width, display_height) = rotation.display_size(page_width, page_height);
    let (units, [x0, y0, x1, y1]) = if bbox.iter().all(|value| (0.0..=1.0).contains(value)) {
        ("normalized", bbox)
    } else {
        (
            "page_units",
            [
                bbox[0] / display_width,
                bbox[1] / display_height,
                bbox[2] / display_width,
                bbox[3] / display_height,
            ],
        )
    };
    if !(0.0..=1.0).contains(&x0)
        || !(0.0..=1.0).contains(&y0)
        || !(0.0..=1.0).contains(&x1)
        || !(0.0..=1.0).contains(&y1)
        || x1 <= x0
        || y1 <= y0
    {
        return Err(Error::Usage(format!(
            "--bbox {bbox:?} is empty, inverted or outside the {display_width}x{display_height} displayed page"
        )));
    }
    let raw_aspect = f64::from(image_width) / f64::from(image_height);
    let page_aspect = page_width / page_height;
    if (raw_aspect - page_aspect).abs() > page_aspect * ASPECT_TOLERANCE {
        return Err(Error::Usage(format!(
            "page image is {image_width}x{image_height} but the page is {page_width}x{page_height}; the render does not match the page geometry"
        )));
    }

    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let raw: Vec<(f64, f64)> = corners
        .into_iter()
        .map(|(u, v)| match rotation {
            Rotation::Deg0 => (u, v),
            Rotation::Deg90 => (v, 1.0 - u),
            Rotation::Deg180 => (1.0 - u, 1.0 - v),
            Rotation::Deg270 => (1.0 - v, u),
        })
        .collect();
    let min_u = raw
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    let max_u = raw
        .iter()
        .map(|point| point.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let min_v = raw
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let max_v = raw
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max);

    let px0 = (min_u * f64::from(image_width)).round() as u32;
    let py0 = (min_v * f64::from(image_height)).round() as u32;
    let px1 = (max_u * f64::from(image_width)).round() as u32;
    let py1 = (max_v * f64::from(image_height)).round() as u32;
    let x = px0.min(image_width.saturating_sub(1));
    let y = py0.min(image_height.saturating_sub(1));
    let right = px1.clamp(x.saturating_add(1), image_width);
    let bottom = py1.clamp(y.saturating_add(1), image_height);
    Ok((
        PixelBox {
            x,
            y,
            width: right - x,
            height: bottom - y,
        },
        units,
        (display_width, display_height),
    ))
}

fn rotate_back(image: DynamicImage, rotation: Rotation) -> DynamicImage {
    match rotation {
        Rotation::Deg0 => image,
        Rotation::Deg90 => DynamicImage::ImageRgba8(image::imageops::rotate90(&image.to_rgba8())),
        Rotation::Deg180 => DynamicImage::ImageRgba8(image::imageops::rotate180(&image.to_rgba8())),
        Rotation::Deg270 => DynamicImage::ImageRgba8(image::imageops::rotate270(&image.to_rgba8())),
    }
}

pub fn crop(
    page: u32,
    input: &Path,
    out: &Path,
    bbox: [f64; 4],
    page_width: f64,
    page_height: f64,
    rotation: Rotation,
) -> Result<CropResult> {
    if page == 0 {
        return Err(Error::Usage(
            "--page is 1-based; use 1 for the first page".to_owned(),
        ));
    }
    let reader = image::ImageReader::open(input)
        .map_err(|error| Error::io(input.display(), error))?
        .with_guessed_format()
        .map_err(|error| Error::io(input.display(), error))?;
    let decoded = reader
        .decode()
        .map_err(|error| Error::io(input.display(), error))?;
    let (image_width, image_height) = decoded.dimensions();
    let (source, units, (display_width, display_height)) = crop_box(
        bbox,
        page_width,
        page_height,
        rotation,
        image_width,
        image_height,
    )?;
    let cropped =
        image::imageops::crop_imm(&decoded, source.x, source.y, source.width, source.height)
            .to_image();
    let output = rotate_back(DynamicImage::ImageRgba8(cropped), rotation);
    let (output_width, output_height) = output.dimensions();
    output
        .save(out)
        .map_err(|error| Error::io(out.display(), error))?;
    let hashed = assets::hash_file(out).map_err(|message| Error::io(out.display(), message))?;
    Ok(CropResult {
        page,
        bbox,
        units,
        page_width,
        page_height,
        rotation,
        displayed_width: display_width,
        displayed_height: display_height,
        image_width,
        image_height,
        source_box: source,
        output_width,
        output_height,
        sha256: hashed.hash.as_str().to_owned(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetCell {
    pub index: usize,
    pub path: String,
    pub source_width: u32,
    pub source_height: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheetResult {
    pub out: String,
    pub columns: usize,
    pub rows: usize,
    pub width: u32,
    pub height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub cells: Vec<SheetCell>,
}

/// Draws a 3x5 digit without a font file, so the contact sheet stays portable.
fn draw_digit(canvas: &mut RgbaImage, digit: u32, x: u32, y: u32, scale: u32) {
    const GLYPHS: [[u8; 5]; 10] = [
        [0b111, 0b101, 0b101, 0b101, 0b111],
        [0b010, 0b110, 0b010, 0b010, 0b111],
        [0b111, 0b001, 0b111, 0b100, 0b111],
        [0b111, 0b001, 0b111, 0b001, 0b111],
        [0b101, 0b101, 0b111, 0b001, 0b001],
        [0b111, 0b100, 0b111, 0b001, 0b111],
        [0b111, 0b100, 0b111, 0b101, 0b111],
        [0b111, 0b001, 0b010, 0b010, 0b010],
        [0b111, 0b101, 0b111, 0b101, 0b111],
        [0b111, 0b101, 0b111, 0b001, 0b111],
    ];
    debug_assert!(digit < 10);
    let glyph = GLYPHS[digit as usize];
    for (row, bits) in glyph.iter().enumerate() {
        for column in 0..3 {
            if bits & (1 << (2 - column)) == 0 {
                continue;
            }
            for dy in 0..scale {
                for dx in 0..scale {
                    let px = x + u32::try_from(column).expect("three columns") * scale + dx;
                    let py = y + u32::try_from(row).expect("five rows") * scale + dy;
                    if px < canvas.width() && py < canvas.height() {
                        canvas.put_pixel(px, py, Rgba([20, 20, 20, 255]));
                    }
                }
            }
        }
    }
}

fn decimal_digits(mut value: u32) -> Vec<u32> {
    if value == 0 {
        return vec![0];
    }
    let mut digits = Vec::new();
    while value > 0 {
        digits.push(value % 10);
        value /= 10;
    }
    digits.reverse();
    digits
}

fn decimal_digit_count(mut value: u32) -> usize {
    let mut count = 1;
    while value >= 10 {
        value /= 10;
        count += 1;
    }
    count
}

fn number_width(number: u32, scale: u32) -> u32 {
    let count = decimal_digit_count(number) as u32;
    count
        .saturating_mul(3 * scale)
        .saturating_add(count.saturating_sub(1).saturating_mul(scale))
}

fn draw_number(canvas: &mut RgbaImage, number: u32, x: u32, y: u32, scale: u32) {
    let mut cursor = x;
    for digit in decimal_digits(number) {
        draw_digit(canvas, digit, cursor, y, scale);
        cursor += 4 * scale;
    }
}

pub fn sheet(
    inputs: &[PathBuf],
    out: &Path,
    columns: usize,
    cell_width: u32,
    cell_height: u32,
    padding: u32,
) -> Result<SheetResult> {
    if inputs.is_empty() {
        return Err(Error::Usage(
            "sheet needs at least one --input image".to_owned(),
        ));
    }
    if columns == 0 {
        return Err(Error::Usage("--columns must be at least one".to_owned()));
    }
    let usable_height = cell_height.saturating_sub(2 * padding + LABEL_HEIGHT);
    if cell_width <= 2 * padding || usable_height == 0 {
        return Err(Error::Usage(
            "--cell-width and --cell-height must leave room for padding and the index label"
                .to_owned(),
        ));
    }
    let label_width = cell_width - 2 * padding;
    let rows = inputs.len().div_ceil(columns);
    let width = u32::try_from(columns).unwrap_or(u32::MAX) * cell_width;
    let height = u32::try_from(rows).unwrap_or(u32::MAX) * cell_height;
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba([245, 245, 245, 255]));
    let mut cells = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let index_u32 = u32::try_from(index)
            .map_err(|_| Error::Usage("sheet has too many inputs to label".to_owned()))?;
        let label_scale = if number_width(index_u32, 2) <= label_width {
            2
        } else {
            1
        };
        if number_width(index_u32, label_scale) > label_width {
            return Err(Error::Usage(format!(
                "--cell-width {cell_width} cannot fit the label for crop {index}"
            )));
        }
        let reader = image::ImageReader::open(input)
            .map_err(|error| Error::io(input.display(), error))?
            .with_guessed_format()
            .map_err(|error| Error::io(input.display(), error))?;
        let decoded = reader
            .decode()
            .map_err(|error| Error::io(input.display(), error))?;
        let (source_width, source_height) = decoded.dimensions();
        let scale = (f64::from(label_width) / f64::from(source_width))
            .min(f64::from(usable_height) / f64::from(source_height));
        let target_width = (f64::from(source_width) * scale).round().max(1.0) as u32;
        let target_height = (f64::from(source_height) * scale).round().max(1.0) as u32;
        let resized = imageops_resize(&decoded, target_width, target_height);
        let column = index % columns;
        let row = index / columns;
        let x = u32::try_from(column).expect("column fits usize") * cell_width + padding;
        let y = u32::try_from(row).expect("row fits usize") * cell_height + padding;
        draw_number(&mut canvas, index_u32, x, y, label_scale);
        let image_y = y + LABEL_HEIGHT;
        for dy in 0..target_height {
            for dx in 0..target_width {
                let px = x + dx;
                let py = image_y + dy;
                if px < width && py < height {
                    canvas.put_pixel(px, py, *resized.get_pixel(dx, dy));
                }
            }
        }
        cells.push(SheetCell {
            index,
            path: input.display().to_string(),
            source_width,
            source_height,
            x,
            y: image_y,
            width: target_width,
            height: target_height,
        });
    }
    DynamicImage::ImageRgba8(canvas)
        .save(out)
        .map_err(|error| Error::io(out.display(), error))?;
    Ok(SheetResult {
        out: out.display().to_string(),
        columns,
        rows,
        width,
        height,
        cell_width,
        cell_height,
        cells,
    })
}

fn imageops_resize(image: &DynamicImage, width: u32, height: u32) -> RgbaImage {
    image::imageops::resize(image, width, height, FilterType::Lanczos3)
}

#[derive(Debug, Clone, Deserialize)]
struct MarkerFile {
    #[serde(default)]
    pins: Vec<Marker>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum MarkerInput {
    Object(MarkerFile),
    List(Vec<Marker>),
}

impl MarkerInput {
    fn into_pins(self) -> Vec<Marker> {
        match self {
            Self::Object(file) => file.pins,
            Self::List(pins) => pins,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct Marker {
    no: Option<u32>,
    x: Option<f64>,
    y: Option<f64>,
    /// `[x, y, w, h]`; the pin is placed at the rectangle's centre.
    rect: Option<[f64; 4]>,
    label_x: Option<f64>,
    label_y: Option<f64>,
    term_primary: String,
    #[serde(default)]
    term_secondary: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    hint: Option<String>,
    #[serde(default)]
    linked_card_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PinsReport {
    pub block: Option<Value>,
    pub base_size: Option<(u32, u32)>,
    pub overlay_size: Option<(u32, u32)>,
    pub pins: usize,
    pub validation_errors: usize,
    pub errors: Vec<Diagnostic>,
}

fn image_size(path: &Path) -> Result<(u32, u32)> {
    let reader = image::ImageReader::open(path)
        .map_err(|error| Error::io(path.display(), error))?
        .with_guessed_format()
        .map_err(|error| Error::io(path.display(), error))?;
    let decoded = reader
        .decode()
        .map_err(|error| Error::io(path.display(), error))?;
    Ok(decoded.dimensions())
}

fn normalized(value: f64, size: u32, field: &str) -> Result<f64> {
    let normalized = if (0.0..=1.0).contains(&value) {
        value
    } else {
        value / f64::from(size)
    };
    if !(0.0..=1.0).contains(&normalized) || !value.is_finite() {
        return Err(Error::Usage(format!(
            "{field} {value} is outside the image"
        )));
    }
    Ok(normalized)
}

pub fn pins(
    markers_path: &Path,
    base_image: &Path,
    overlay_image: &Path,
    base_id: &str,
    overlay_id: &str,
) -> Result<PinsReport> {
    let base_id: ResourceId =
        base_id
            .parse()
            .map_err(|error: reinforce_core::primitives::Error| {
                Error::Usage(format!("--base-id: {error}"))
            })?;
    let overlay_id: ResourceId =
        overlay_id
            .parse()
            .map_err(|error: reinforce_core::primitives::Error| {
                Error::Usage(format!("--overlay-id: {error}"))
            })?;
    let text = fs::read_to_string(markers_path)
        .map_err(|error| Error::io(markers_path.display(), error))?;
    let input: MarkerInput =
        serde_json::from_str(&text).map_err(|error| Error::Usage(format!("markers: {error}")))?;
    let markers = input.into_pins();
    if markers.is_empty() {
        return Err(Error::Usage("markers contain no pins".to_owned()));
    }
    let base_size = image_size(base_image)?;
    let overlay_size = image_size(overlay_image)?;
    if base_size != overlay_size {
        return Ok(PinsReport {
            block: None,
            base_size: Some(base_size),
            overlay_size: Some(overlay_size),
            pins: markers.len(),
            validation_errors: 0,
            errors: vec![Diagnostic::error(
                Some(overlay_image.display().to_string()),
                "overlay_resource_id",
                format!(
                    "overlay image is {}x{} but the base image is {}x{}; refusing to build pins",
                    overlay_size.0, overlay_size.1, base_size.0, base_size.1
                ),
            )
            .with_rule("referential_integrity")],
        });
    }

    let mut built = Vec::with_capacity(markers.len());
    let mut linked_ids = BTreeSet::new();
    for (index, marker) in markers.into_iter().enumerate() {
        let (x, y, rect_fallback) = match marker.rect {
            Some(rect) => {
                let values = rect.map(f64::from);
                let [rx, ry, rw, rh] = if values.iter().all(|v| (0.0..=1.0).contains(v)) {
                    values
                } else {
                    [
                        values[0] / f64::from(base_size.0),
                        values[1] / f64::from(base_size.1),
                        values[2] / f64::from(base_size.0),
                        values[3] / f64::from(base_size.1),
                    ]
                };
                (
                    Some(rx + rw / 2.0),
                    Some(ry + rh / 2.0),
                    Some((rx, ry, rw, rh)),
                )
            }
            None => (marker.x, marker.y, None),
        };
        let x = normalized(
            x.ok_or_else(|| Error::Usage(format!("pins[{index}] needs x or rect")))?,
            base_size.0,
            &format!("pins[{index}].x"),
        )?;
        let y = normalized(
            y.ok_or_else(|| Error::Usage(format!("pins[{index}] needs y or rect")))?,
            base_size.1,
            &format!("pins[{index}].y"),
        )?;
        let label_x = match marker.label_x {
            Some(value) => normalized(value, base_size.0, &format!("pins[{index}].label_x"))?,
            None => match rect_fallback {
                Some((rx, _, rw, _)) => (rx + rw + 0.05).min(1.0),
                None => x,
            },
        };
        let label_y = match marker.label_y {
            Some(value) => normalized(value, base_size.1, &format!("pins[{index}].label_y"))?,
            None => y,
        };
        let linked = marker
            .linked_card_id
            .map(|id| -> Result<KnowledgeCardId> {
                id.parse()
                    .map_err(|error: reinforce_core::primitives::Error| {
                        Error::Usage(format!("pins[{index}].linked_card_id: {error}"))
                    })
            })
            .transpose()?;
        if let Some(id) = &linked {
            linked_ids.insert(id.clone());
        }
        built.push(Pin {
            no: marker
                .no
                .unwrap_or(u32::try_from(index).expect("index") + 1),
            x,
            y,
            label_x,
            label_y,
            term_primary: marker.term_primary,
            term_secondary: marker.term_secondary,
            detail: marker.detail,
            hint: marker.hint,
            linked_card_id: linked,
        });
    }

    let block = ContentBlock::InteractivePins {
        resource_id: base_id.clone(),
        overlay_resource_id: Some(overlay_id.clone()),
        pins: built,
    };
    let block_value = serde_json::to_value(&block)
        .map_err(|error| Error::Environment(format!("cannot serialize the pins block: {error}")))?;

    let timestamp = reinforce_core::Timestamp::now();
    let mut snapshot = Snapshot::new(Actor::Owner);
    for (id, path) in [(base_id, base_image), (overlay_id, overlay_image)] {
        let hashed =
            assets::hash_file(path).map_err(|message| Error::io(path.display(), message))?;
        snapshot.push_resource(Staged {
            op_index: 0,
            temp_ref: None,
            value: Resource {
                id,
                kind: ResourceKind::Image,
                title: "authoring helper image".to_owned(),
                sha256: hashed.hash,
                byte_size: hashed.byte_size,
                page_count: None,
                width: Some(i64::from(base_size.0)),
                height: Some(i64::from(base_size.1)),
                license: None,
                attribution_url: None,
                attribution_notice: None,
                sensitivity: reinforce_core::primitives::Sensitivity::Normal,
                export_policy: reinforce_core::primitives::ExportPolicy::Allow,
                created_at: timestamp,
                owner_user_id: reinforce_core::UserId::nil(),
                visibility: reinforce_core::Visibility::Public,
            },
        });
    }
    let card_id = KnowledgeCardId::generate();
    for id in linked_ids {
        snapshot.push_knowledge_card(Staged {
            op_index: 0,
            temp_ref: None,
            value: KnowledgeCard {
                id,
                subject: "authoring".to_owned(),
                topics: Vec::new(),
                title: "Linked card stub".to_owned(),
                blocks: Vec::new(),
                anchor_ids: Vec::new(),
                status: CardStatus::Draft,
                verification: Verification::Unchecked,
                unsure_count: 0,
                metadata: Value::Null,
                created_at: timestamp,
                updated_at: timestamp,
                owner_user_id: reinforce_core::UserId::nil(),
                visibility: reinforce_core::Visibility::Public,
            },
        });
    }
    snapshot.push_knowledge_card(Staged {
        op_index: 0,
        temp_ref: None,
        value: KnowledgeCard {
            id: card_id,
            subject: "authoring".to_owned(),
            topics: Vec::new(),
            title: "Generated pins block".to_owned(),
            blocks: vec![block.clone()],
            anchor_ids: Vec::new(),
            status: CardStatus::Draft,
            verification: Verification::Unchecked,
            unsure_count: 0,
            metadata: Value::Null,
            created_at: timestamp,
            updated_at: timestamp,
            owner_user_id: reinforce_core::UserId::nil(),
            visibility: reinforce_core::Visibility::Public,
        },
    });
    let view = EmptyView;
    let core_errors = reinforce_core::validation::reference::validate(&snapshot, &view)
        .map_err(|error| Error::Environment(format!("core validation failed: {error}")))?;
    let errors = core_errors.iter().map(core_diagnostic).collect::<Vec<_>>();
    Ok(PinsReport {
        block: if errors.is_empty() {
            Some(block_value)
        } else {
            None
        },
        base_size: Some(base_size),
        overlay_size: Some(overlay_size),
        pins: snapshot
            .knowledge_cards
            .last()
            .map_or(0, |entry| match &entry.value.blocks[0] {
                ContentBlock::InteractivePins { pins, .. } => pins.len(),
                _ => 0,
            }),
        validation_errors: core_errors.len(),
        errors,
    })
}

fn core_diagnostic(error: &ValidationError) -> Diagnostic {
    let rule = serde_json::to_value(error.rule)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned));
    let mut diagnostic = Diagnostic::error(None, error.field_path.clone(), error.message.clone());
    diagnostic.rule = rule;
    diagnostic
}

struct EmptyView;

impl StoreView for EmptyView {
    fn resource(&self, _id: &ResourceId) -> reinforce_core::Result<Option<Resource>> {
        Ok(None)
    }
    fn anchor(
        &self,
        _id: &reinforce_core::AnchorId,
    ) -> reinforce_core::Result<Option<reinforce_core::content::Anchor>> {
        Ok(None)
    }
    fn knowledge_card(
        &self,
        _id: &KnowledgeCardId,
    ) -> reinforce_core::Result<Option<KnowledgeCard>> {
        Ok(None)
    }
    fn note(
        &self,
        _id: &reinforce_core::NoteId,
    ) -> reinforce_core::Result<Option<reinforce_core::content::Note>> {
        Ok(None)
    }
    fn exam_set(
        &self,
        _id: &reinforce_core::ExamSetId,
    ) -> reinforce_core::Result<Option<reinforce_core::content::ExamSet>> {
        Ok(None)
    }
    fn question_group(
        &self,
        _id: &reinforce_core::QuestionGroupId,
    ) -> reinforce_core::Result<Option<reinforce_core::content::QuestionGroup>> {
        Ok(None)
    }
    fn question_card(
        &self,
        _id: &reinforce_core::QuestionCardId,
    ) -> reinforce_core::Result<Option<reinforce_core::content::QuestionCard>> {
        Ok(None)
    }
    fn question_cards_for_exam_set(
        &self,
        _id: &reinforce_core::ExamSetId,
    ) -> reinforce_core::Result<Vec<reinforce_core::content::QuestionCard>> {
        Ok(Vec::new())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RewriteSnapshot {
    pub format: u32,
    pub workspace: String,
    pub files: BTreeMap<String, FileRecord>,
    pub locked: BTreeMap<String, BTreeMap<String, Value>>,
}

pub const SNAPSHOT_FORMAT: u32 = 1;

/// Fields a batch rewrite must not change without a separate reviewed step.
fn locked_fields(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::QuestionCard => &[
            "answer",
            "accepted_answers",
            "answer_source_kind",
            "answer_basis",
            "question_type",
            "grading_mode",
            "verification",
        ],
        Kind::KnowledgeCard => &["verification", "status"],
        Kind::ExamSet => &["source_kind", "source_resource_id", "is_complete"],
        Kind::QuestionGroup => &[],
        Kind::Resource => &["kind", "license", "attribution_notice"],
        Kind::Anchor => &["anchor_kind", "pdf_page"],
        Kind::Edge => &["edge_type"],
        Kind::Note => &[],
    }
}

fn collect_regular_files(directory: &Path, base: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(directory)
        .map_err(|error| Error::io(directory.display(), error))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| Error::io(directory.display(), error))?;
    for entry in entries {
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| Error::io(path.display(), error))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_regular_files(&path, base, out)?;
        } else if metadata.is_file() {
            out.push(
                path.strip_prefix(base)
                    .expect("file inside the base")
                    .to_path_buf(),
            );
        }
    }
    Ok(())
}

pub fn snapshot(workspace: &Workspace) -> Result<RewriteSnapshot> {
    let mut files = Vec::new();
    for directory in [
        workspace.root.join(workspace::CONTENTS_DIR),
        workspace.root.join(workspace::ASSETS_DIR),
    ] {
        if !directory.is_dir() {
            continue;
        }
        collect_regular_files(&directory, &workspace.root, &mut files)?;
    }
    files.sort();
    let mut records = BTreeMap::new();
    let mut locked = BTreeMap::new();
    for relative in files {
        let display = relative.to_string_lossy().replace('\\', "/");
        let path = workspace.root.join(&relative);
        let hashed =
            assets::hash_file(&path).map_err(|message| Error::io(path.display(), message))?;
        let bytes = u64::try_from(hashed.byte_size).unwrap_or(0);
        if relative.starts_with(workspace::CONTENTS_DIR)
            && relative.extension().and_then(|value| value.to_str()) == Some("toml")
        {
            let first = relative.components().nth(1);
            let kind = first
                .and_then(|component| component.as_os_str().to_str())
                .and_then(|name| Kind::ALL.into_iter().find(|kind| kind.dir() == name));
            if let Some(kind) = kind {
                let text =
                    fs::read_to_string(&path).map_err(|error| Error::io(path.display(), error))?;
                let value: toml::Value = toml::from_str(&text)
                    .map_err(|error| Error::Environment(format!("{}: {error}", path.display())))?;
                let value = serde_json::to_value(value).map_err(|error| {
                    Error::Environment(format!("cannot read {}: {error}", path.display()))
                })?;
                let mut fields = BTreeMap::new();
                for field in locked_fields(kind) {
                    if let Some(found) = value.get(field) {
                        fields.insert((*field).to_owned(), found.clone());
                    }
                }
                locked.insert(display.clone(), fields);
            }
        }
        records.insert(
            display,
            FileRecord {
                sha256: hashed.hash.as_str().to_owned(),
                bytes,
            },
        );
    }
    Ok(RewriteSnapshot {
        format: SNAPSHOT_FORMAT,
        workspace: workspace.root.file_name().map_or_else(
            || workspace.root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        files: records,
        locked,
    })
}

pub fn write_snapshot(path: &Path, value: &RewriteSnapshot) -> Result<()> {
    let json = serde_json::to_vec_pretty(value)
        .map_err(|error| Error::Environment(format!("cannot serialize the snapshot: {error}")))?;
    crate::config::write_atomic(path, &json)
}

pub fn read_snapshot(path: &Path) -> Result<RewriteSnapshot> {
    let text = fs::read_to_string(path).map_err(|error| Error::io(path.display(), error))?;
    let value: RewriteSnapshot = serde_json::from_str(&text).map_err(|error| {
        Error::Usage(format!(
            "{} is not a rewrite snapshot: {error}",
            path.display()
        ))
    })?;
    if value.format != SNAPSHOT_FORMAT {
        return Err(Error::Usage(format!(
            "{} uses snapshot format {}, this build supports {SNAPSHOT_FORMAT}",
            path.display(),
            value.format
        )));
    }
    Ok(value)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompareResult {
    pub changed_files: Vec<String>,
    pub added_files: Vec<String>,
    pub removed_files: Vec<String>,
    pub locked_changes: Vec<String>,
    pub errors: Vec<Diagnostic>,
}

pub fn compare(before: &RewriteSnapshot, after: &RewriteSnapshot) -> CompareResult {
    let mut changed_files = Vec::new();
    let mut added_files = Vec::new();
    let mut removed_files = Vec::new();
    let mut locked_changes = Vec::new();
    let mut errors = Vec::new();
    let paths = before
        .files
        .keys()
        .chain(after.files.keys())
        .collect::<BTreeSet<_>>();
    for path in paths {
        match (before.files.get(path), after.files.get(path)) {
            (Some(old), Some(new)) if old != new => {
                changed_files.push(path.clone());
                let old_locked = before.locked.get(path);
                let new_locked = after.locked.get(path);
                let fields = old_locked
                    .into_iter()
                    .flat_map(|fields| fields.keys())
                    .chain(new_locked.into_iter().flat_map(|fields| fields.keys()))
                    .collect::<BTreeSet<_>>();
                for field in fields {
                    let old_value = old_locked.and_then(|fields| fields.get(field));
                    let new_value = new_locked.and_then(|fields| fields.get(field));
                    if old_value == new_value {
                        continue;
                    }
                    let path_label = format!("{path}:{field}");
                    locked_changes.push(path_label.clone());
                    let message = match (old_value, new_value) {
                        (Some(old), Some(new)) => format!(
                            "locked field changed from {} to {}",
                            serde_json::to_string(old).unwrap_or_else(|_| "?".to_owned()),
                            serde_json::to_string(new).unwrap_or_else(|_| "?".to_owned())
                        ),
                        (Some(old), None) => format!(
                            "locked field was removed (was {})",
                            serde_json::to_string(old).unwrap_or_else(|_| "?".to_owned())
                        ),
                        (None, Some(new)) => format!(
                            "locked field was added ({})",
                            serde_json::to_string(new).unwrap_or_else(|_| "?".to_owned())
                        ),
                        (None, None) => unreachable!("a field came from one side"),
                    };
                    errors.push(
                        Diagnostic::error(Some(path.clone()), field.clone(), message)
                            .with_rule("locked_field"),
                    );
                }
            }
            (None, Some(_)) => added_files.push(path.clone()),
            (Some(_), None) => {
                removed_files.push(path.clone());
                errors.push(
                    Diagnostic::error(Some(path.clone()), "file", "file was removed")
                        .with_rule("locked_field"),
                );
            }
            _ => {}
        }
    }
    CompareResult {
        changed_files,
        added_files,
        removed_files,
        locked_changes,
        errors,
    }
}

pub fn compare_json(result: &CompareResult, snapshot_path: &Path, workspace: &Path) -> Value {
    let mut map = Map::new();
    map.insert("command".to_owned(), json!("compare"));
    map.insert("ok".to_owned(), json!(result.errors.is_empty()));
    map.insert(
        "snapshot".to_owned(),
        json!(snapshot_path.display().to_string()),
    );
    map.insert(
        "workspace".to_owned(),
        json!(workspace.display().to_string()),
    );
    map.insert("changed_files".to_owned(), json!(result.changed_files));
    map.insert("added_files".to_owned(), json!(result.added_files));
    map.insert("removed_files".to_owned(), json!(result.removed_files));
    map.insert("locked_changes".to_owned(), json!(result.locked_changes));
    map.insert("errors".to_owned(), json!(result.errors));
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_bbox_maps_back_into_raw_pixels() {
        // A 90-degree /Rotate makes a 60x40 page display as 40x60. The
        // displayed top-left quarter maps to the raw bottom-left quarter.
        let (box0, units, display) =
            crop_box([0.0, 0.0, 0.5, 0.5], 60.0, 40.0, Rotation::Deg90, 60, 40).expect("crop box");
        assert_eq!(units, "normalized");
        assert_eq!(display, (40.0, 60.0));
        assert_eq!(
            box0,
            PixelBox {
                x: 0,
                y: 20,
                width: 30,
                height: 20
            }
        );

        let (box180, _, _) =
            crop_box([0.0, 0.0, 0.5, 0.5], 60.0, 40.0, Rotation::Deg180, 60, 40).expect("crop box");
        assert_eq!(
            box180,
            PixelBox {
                x: 30,
                y: 20,
                width: 30,
                height: 20
            }
        );
    }

    #[test]
    fn page_units_use_the_displayed_page_size() {
        let (crop_box_value, units, display) =
            crop_box([10.0, 5.0, 30.0, 20.0], 40.0, 80.0, Rotation::Deg90, 40, 80)
                .expect("crop box");
        assert_eq!(units, "page_units");
        assert_eq!(display, (80.0, 40.0));
        assert_eq!(
            crop_box_value,
            PixelBox {
                x: 5,
                y: 50,
                width: 15,
                height: 20
            }
        );
    }

    #[test]
    fn render_must_match_the_page_aspect_ratio() {
        assert!(crop_box([0.1, 0.1, 0.5, 0.5], 60.0, 40.0, Rotation::Deg0, 60, 60).is_err());
        assert!(crop_box([0.6, 0.1, 0.5, 0.5], 60.0, 40.0, Rotation::Deg0, 60, 40).is_err());
    }
}
