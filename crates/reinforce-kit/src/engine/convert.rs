//! The pieces two JSON engines have in common.
//!
//! `docling` and `marker` report their own JSON shapes, but three conversions
//! are the same for both and live here so the two readers cannot drift:
//!
//! * a size-bounded JSON read, so a runaway engine cannot make this process
//!   parse a multi-gigabyte file,
//! * HTML to plain text, because `marker` reports its blocks as HTML and our
//!   intermediate format carries text,
//! * a table grid rendered as tab-separated rows, so a table keeps its cells
//!   in reading order instead of being dropped or invented.
//!
//! Nothing here fills in a value the engine did not report: an empty fragment
//! returns `None`, not an empty string.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::error::{Error, Result};

/// Reads a JSON document, refusing it above `limit` bytes before parsing.
pub fn read_json(path: &Path, limit: u64, engine: &str) -> Result<Value> {
    let metadata = fs::symlink_metadata(path).map_err(|error| Error::io(path.display(), error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "{engine} wrote {} but it is not a regular file",
            path.display()
        )));
    }
    if metadata.len() > limit {
        return Err(Error::Environment(format!(
            "{engine} wrote {} ({} bytes), above the {limit}-byte limit",
            path.display(),
            metadata.len()
        )));
    }
    let bytes = fs::read(path).map_err(|error| Error::io(path.display(), error))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        Error::Environment(format!(
            "{engine} wrote invalid JSON to {}: {error}",
            path.display()
        ))
    })
}

/// Turns an engine's block label into the lowercase token the document format
/// requires. `SectionHeader` becomes `section_header` and `ListGroup` becomes
/// `list_group`, so the same concept has the same kind in every engine.
pub fn kind_token(label: &str) -> String {
    let mut token = String::with_capacity(label.len() + 4);
    let mut previous_lower = false;
    for character in label.chars() {
        if character.is_ascii_alphanumeric() {
            if character.is_ascii_uppercase() && previous_lower {
                token.push('_');
            }
            token.push(character.to_ascii_lowercase());
            previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
        } else if !token.ends_with('_') && !token.is_empty() {
            token.push('_');
            previous_lower = false;
        }
    }
    let trimmed = token.trim_matches('_').to_owned();
    if trimmed.is_empty() {
        "text".to_owned()
    } else {
        trimmed
    }
}

/// Plain text of an HTML fragment.
///
/// `marker` reports every block as HTML. `<br>` and the end of a block element
/// become a line break, tags are removed, entities are decoded and each line is
/// trimmed; empty lines are dropped. A fragment with no text returns `None`
/// instead of an empty string, so a block without content stays `null`.
pub fn html_text(html: &str) -> Option<String> {
    let mut text = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'<' => {
                let Some(end) = html[index..].find('>').map(|offset| index + offset) else {
                    // A stray `<` is content, not a tag.
                    text.push('<');
                    index += 1;
                    continue;
                };
                let tag = &html[index + 1..end];
                let name = tag
                    .trim_start_matches('/')
                    .split(|character: char| character.is_whitespace() || character == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    name.as_str(),
                    "br" | "p"
                        | "div"
                        | "li"
                        | "ul"
                        | "ol"
                        | "tr"
                        | "td"
                        | "th"
                        | "table"
                        | "thead"
                        | "tbody"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "blockquote"
                        | "pre"
                        | "section"
                        | "figure"
                        | "figcaption"
                        | "caption"
                ) {
                    text.push('\n');
                }
                index = end + 1;
            }
            _ => {
                let next = html[index..]
                    .find('<')
                    .map(|offset| index + offset)
                    .unwrap_or(bytes.len());
                text.push_str(&html[index..next]);
                index = next;
            }
        }
    }
    let decoded = decode_entities(&text);
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// A table as tab-separated rows, in reading order.
///
/// Cells keep their own text; trailing empty cells are dropped and a row with
/// no text at all is skipped, so a bordered but empty row cannot turn into a
/// blank line. An empty grid returns `None`.
pub fn grid_text(rows: &[Vec<String>]) -> Option<String> {
    let mut lines = Vec::new();
    for row in rows {
        let mut cells: Vec<String> = Vec::with_capacity(row.len());
        for cell in row {
            let text = cell.split_whitespace().collect::<Vec<_>>().join(" ");
            cells.push(text);
        }
        while cells.last().is_some_and(String::is_empty) {
            cells.pop();
        }
        if cells.is_empty() {
            continue;
        }
        lines.push(cells.join("\t"));
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Decodes the entities an HTML renderer emits. Unknown entities are kept as
/// written: guessing them would change text the engine reported.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| {
                        entity
                            .strip_prefix('#')
                            .and_then(|decimal| decimal.parse::<u32>().ok())
                    });
                code.and_then(char::from_u32)
            }
        };
        match decoded {
            Some(character) => {
                out.push(character);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_become_document_kinds() {
        assert_eq!(kind_token("section_header"), "section_header");
        assert_eq!(kind_token("SectionHeader"), "section_header");
        assert_eq!(kind_token("ListGroup"), "list_group");
        assert_eq!(kind_token("Text"), "text");
        assert_eq!(kind_token("Figure"), "figure");
        assert_eq!(kind_token("picture-caption"), "picture_caption");
        assert_eq!(kind_token("  "), "text");
        assert_eq!(kind_token("表格"), "text");
    }

    #[test]
    fn html_keeps_lines_and_drops_tags() {
        assert_eq!(
            html_text("<p>第一行<br/>第二行</p>").as_deref(),
            Some("第一行\n第二行")
        );
        assert_eq!(
            html_text("<h2>臨床護理</h2><p>題幹</p>").as_deref(),
            Some("臨床護理\n題幹")
        );
        assert_eq!(
            html_text("<table><tr><td>A</td><td>B</td></tr></table>").as_deref(),
            Some("A\nB")
        );
        assert_eq!(
            html_text("<p>a &amp; b &lt;c&gt; &#20320;&#22909;</p>").as_deref(),
            Some("a & b <c> 你好")
        );
        // A `<` that starts no tag is text, and an empty fragment is None.
        assert_eq!(html_text("1 < 2").as_deref(), Some("1 < 2"));
        assert_eq!(html_text("<p>   </p>"), None);
        assert_eq!(html_text(""), None);
    }

    #[test]
    fn grids_render_with_tabs_and_drop_empty_rows() {
        let rows = vec![
            vec!["藥物".to_owned(), "處置".to_owned()],
            vec!["氯化鈣".to_owned(), "立即停止輸注".to_owned()],
            vec!["".to_owned(), "".to_owned()],
        ];
        assert_eq!(
            grid_text(&rows).as_deref(),
            Some("藥物\t處置\n氯化鈣\t立即停止輸注")
        );
        assert_eq!(grid_text(&[]), None);
        let padded = vec![vec!["a".to_owned(), "".to_owned(), "".to_owned()]];
        assert_eq!(grid_text(&padded).as_deref(), Some("a"));
    }

    #[test]
    fn unknown_entities_survive() {
        assert_eq!(decode_entities("a &bogus; b"), "a &bogus; b");
        assert_eq!(decode_entities("&amp;amp;"), "&amp;");
    }
}
