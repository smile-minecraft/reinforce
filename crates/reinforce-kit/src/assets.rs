//! Content hashing, image dimensions and bundle asset lookup.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use reinforce_core::ContentHash;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

#[derive(Debug, Clone)]
pub struct HashedFile {
    pub hash: ContentHash,
    pub byte_size: i64,
}

/// Streams a file through SHA-256; assets can be large PDFs.
pub fn hash_file(path: &Path) -> std::result::Result<HashedFile, String> {
    let file = File::open(path).map_err(|error| format!("cannot read file: {error}"))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut byte_size: i64 = 0;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| format!("cannot read file: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        byte_size += i64::try_from(read).unwrap_or(i64::MAX);
    }
    let digest = hasher.finalize();
    let mut text = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        write!(&mut text, "{byte:02x}").expect("writing to a String cannot fail");
    }
    let hash = text
        .parse::<ContentHash>()
        .map_err(|error| format!("cannot represent file hash: {error}"))?;
    Ok(HashedFile { hash, byte_size })
}

/// A resource file is expected to be a real image: decode it instead of only
/// sniffing the header so a truncated download or an HTML error page saved as
/// `.png` fails with a message that names the file.
pub fn image_dimensions(path: &Path, bytes: &[u8]) -> std::result::Result<(i64, i64), String> {
    let looks_like_svg = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
        || looks_like_svg_markup(bytes);
    if looks_like_svg {
        return svg_dimensions(bytes);
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("cannot read the image: {error}"))?;
    let decoded = reader
        .decode()
        .map_err(|error| format!("cannot decode the image: {error}"))?;
    Ok((
        i64::from(image::GenericImageView::width(&decoded)),
        i64::from(image::GenericImageView::height(&decoded)),
    ))
}

fn looks_like_svg_markup(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    lower.contains("<svg")
}

fn svg_dimensions(bytes: &[u8]) -> std::result::Result<(i64, i64), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "SVG file is not UTF-8".to_owned())?;
    let lower = text.to_ascii_lowercase();
    let start = lower
        .find("<svg")
        .ok_or_else(|| "SVG file has no <svg> element".to_owned())?;
    let tail = &text[start..];
    let end = tail.find('>').map_or(tail.len(), |offset| offset + 1);
    let tag = &tail[..end];
    if let (Some(width), Some(height)) = (attribute(tag, "width"), attribute(tag, "height")) {
        if let (Some(width), Some(height)) = (length(width), length(height)) {
            return Ok((width, height));
        }
    }
    if let Some(view_box) = attribute(tag, "viewBox") {
        let numbers: Vec<f64> = view_box
            .split(|character: char| character.is_whitespace() || character == ',')
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse::<f64>().ok())
            .collect();
        if numbers.len() == 4 && numbers[2] > 0.0 && numbers[3] > 0.0 {
            return Ok((numbers[2].round() as i64, numbers[3].round() as i64));
        }
    }
    Err("SVG file has no usable width and height or viewBox".to_owned())
}

/// Reads `name="value"` from the opening tag, ignoring case.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_alphabetic() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'-')
        {
            index += 1;
        }
        let attribute_name = &tag[start..index];
        let previous = tag[..start].chars().next_back();
        let boundary = previous.is_none_or(|character| character.is_whitespace());
        if !boundary || !attribute_name.eq_ignore_ascii_case(name) {
            continue;
        }
        let mut cursor = index;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            continue;
        }
        cursor += 1;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        let quote = *bytes.get(cursor)?;
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        cursor += 1;
        let value_start = cursor;
        while bytes.get(cursor).is_some_and(|byte| *byte != quote) {
            cursor += 1;
        }
        return tag.get(value_start..cursor);
    }
    None
}

fn length(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let number: String = trimmed
        .chars()
        .take_while(|character| character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
        .collect();
    let value = number.parse::<f64>().ok()?;
    if value <= 0.0 {
        return None;
    }
    Some(value.round() as i64)
}

/// Files in a bundle's `assets/` directory.
///
/// This mirrors `reinforce import`: every regular file below `assets/` is
/// hashed, at any depth, and matched by content. Symbolic links are never
/// followed, for files or directories, so a bundle cannot publish bytes that
/// live outside its own tree and a symlinked asset is treated as missing.
#[derive(Debug, Default)]
pub struct BundleAssets {
    files: BTreeMap<String, BundleAsset>,
}

#[derive(Debug)]
pub struct BundleAsset {
    pub path: PathBuf,
    pub byte_size: i64,
}

impl BundleAssets {
    pub fn discover(directory: Option<&Path>) -> Result<Self> {
        let mut assets = Self::default();
        let Some(directory) = directory else {
            return Ok(assets);
        };
        let mut files = Vec::new();
        collect_regular_files(directory, &mut files)?;
        for path in files {
            let hashed = hash_file(&path).map_err(|message| Error::io(path.display(), message))?;
            assets
                .files
                .entry(hashed.hash.as_str().to_owned())
                .or_insert(BundleAsset {
                    path,
                    byte_size: hashed.byte_size,
                });
        }
        Ok(assets)
    }

    pub fn find(&self, sha256: &str) -> Option<&BundleAsset> {
        self.files.get(sha256)
    }
}

/// Collects regular files in a deterministic order, never following symlinks.
fn collect_regular_files(directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    let mut paths = std::fs::read_dir(directory)
        .map_err(|error| Error::io(directory.display(), error))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| Error::io(directory.display(), error))
        })
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    for path in paths {
        let file_type = std::fs::symlink_metadata(&path)
            .map_err(|error| Error::io(path.display(), error))?
            .file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            collect_regular_files(&path, files)?;
        } else if file_type.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_svg_width_height_and_viewbox() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"></svg>"#;
        assert_eq!(svg_dimensions(svg), Ok((120, 80)));
        let view_box = br#"<svg viewBox="0 0 40.4 20"></svg>"#;
        assert_eq!(svg_dimensions(view_box), Ok((40, 20)));
        assert!(svg_dimensions(b"<html></html>").is_err());
    }

    #[test]
    fn attributes_must_be_whole_names() {
        let tag = r#"<svg data-width="9" width="12" height="7">"#;
        assert_eq!(attribute(tag, "width"), Some("12"));
        assert_eq!(attribute(tag, "height"), Some("7"));
    }
}
