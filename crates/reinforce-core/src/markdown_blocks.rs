//! Bidirectional conversion between Markdown text and an editable block list.
//!
//! The desktop editor, the web triage view and the iOS reader all edit the same
//! `markdown` content block. Splitting that text into typed blocks on the server
//! keeps the three clients from growing three incompatible parsers, and lets a
//! revision diff a heading, a callout or a table row instead of one opaque
//! string.
//!
//! Two rules shape the design:
//!
//! * Leaf text keeps its inline Markdown verbatim (`**bold**`, `*italic*`,
//!   `` `code` ``, `$math$`, `[text](url)`). The block list is a structural
//!   view, not a rendered one, so parsing never resolves inline markup into
//!   plain text and never loses it.
//! * Parsing and serialization are inverse for the constructs this model
//!   represents: [`serialize_editable_blocks`] returns the exact source that
//!   [`parse_editable_blocks`] was given for canonical Markdown. Constructs the
//!   model has no slot for (nested structures inside a quote, HTML blocks) are
//!   carried in the nearest block as text instead of being dropped.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};

/// Whether a callout body starts expanded (`> [!tip]+`) or collapsed
/// (`> [!warning]-`). A callout without a sign uses the reader's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalloutFold {
    Open,
    Closed,
}

impl CalloutFold {
    fn sign(self) -> char {
        match self {
            Self::Open => '+',
            Self::Closed => '-',
        }
    }
}

/// One editable Markdown block.
///
/// The tag names and field names are the wire contract shared with the clients,
/// so they stay stable even if the parser internals change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EditableMarkdownBlock {
    /// `## Heading`; `level` is always `1..=6`.
    Heading { level: u8, text: String },
    /// A run of text separated from its neighbours by a blank line.
    Paragraph { text: String },
    /// A bullet or numbered list. `start` is the first number of an ordered
    /// list and `1` for a bullet list.
    List {
        ordered: bool,
        start: u32,
        items: Vec<String>,
    },
    /// A GFM table. Every row has one cell per header.
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    /// An Obsidian/GitHub callout (`> [!kind]+ Title`).
    Callout {
        kind: String,
        fold: Option<CalloutFold>,
        title: String,
        body: String,
    },
    /// A fenced or indented code block.
    Code {
        language: Option<String>,
        code: String,
    },
    /// A plain blockquote that is not a callout.
    Quote { text: String },
    /// A thematic break.
    Rule,
}

/// Markdown extensions the editor round-trips. Tables and `$math$` are part of
/// the authored content; smart punctuation is deliberately off so authored
/// quotes and dashes survive unchanged.
fn options() -> Options {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_MATH);
    options
}

/// Splits Markdown into editable blocks. Empty input yields no blocks.
pub fn parse_editable_blocks(src: &str) -> Vec<EditableMarkdownBlock> {
    let mut blocks = Vec::new();
    let mut parser = Parser::new_ext(src, options()).into_offset_iter();
    while let Some((event, range)) = parser.next() {
        let tag = match event {
            Event::Rule => {
                blocks.push(EditableMarkdownBlock::Rule);
                continue;
            }
            Event::Start(tag) => tag,
            _ => continue,
        };
        let raw = src.get(range.clone()).unwrap_or_default();
        let block = match tag {
            Tag::Heading { level, .. } => Some(EditableMarkdownBlock::Heading {
                level: heading_level(level),
                text: heading_text(raw),
            }),
            Tag::Paragraph => Some(EditableMarkdownBlock::Paragraph {
                text: raw.trim_end().to_owned(),
            }),
            Tag::List(start) => Some(list_block(src, &mut parser, start)),
            Tag::Table(_) => Some(table_block(src, &mut parser)),
            Tag::BlockQuote(_) => {
                // A quote carries its own inline structure; the block keeps it
                // as text, so the nested events are consumed unread.
                skip_block(&mut parser);
                Some(quote_block(raw))
            }
            Tag::CodeBlock(kind) => Some(code_block(&mut parser, &kind)),
            Tag::HtmlBlock => {
                skip_block(&mut parser);
                // No HTML slot exists in the model; keeping the source as text
                // round-trips and never silently deletes authored content.
                Some(EditableMarkdownBlock::Paragraph {
                    text: raw.trim_end().to_owned(),
                })
            }
            other => {
                skip_block(&mut parser);
                if matches!(
                    other,
                    Tag::DefinitionList
                        | Tag::DefinitionListTitle
                        | Tag::DefinitionListDefinition
                        | Tag::FootnoteDefinition(_)
                        | Tag::MetadataBlock(_)
                ) {
                    Some(EditableMarkdownBlock::Paragraph {
                        text: raw.trim_end().to_owned(),
                    })
                } else {
                    None
                }
            }
        };
        if let Some(block) = block {
            blocks.push(block);
        }
    }
    blocks
}

/// Renders blocks back to Markdown. The output always ends with one newline so
/// it compares equal to hand-written source.
pub fn serialize_editable_blocks(blocks: &[EditableMarkdownBlock]) -> String {
    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            out.push_str("\n\n");
        }
        match block {
            EditableMarkdownBlock::Heading { level, text } => {
                let level = (*level).clamp(1, 6);
                out.push_str(&"#".repeat(usize::from(level)));
                if !text.is_empty() {
                    out.push(' ');
                    out.push_str(text);
                }
            }
            EditableMarkdownBlock::Paragraph { text } => out.push_str(text),
            EditableMarkdownBlock::List {
                ordered,
                start,
                items,
            } => {
                for (position, item) in items.iter().enumerate() {
                    if position > 0 {
                        out.push('\n');
                    }
                    let marker = if *ordered {
                        format!("{}. ", start.saturating_add(position as u32))
                    } else {
                        "- ".to_owned()
                    };
                    out.push_str(&marker);
                    out.push_str(&indent_continuation(item, marker.len()));
                }
            }
            EditableMarkdownBlock::Table { headers, rows } => {
                out.push_str(&table_row(headers));
                out.push('\n');
                out.push('|');
                for _ in headers {
                    out.push_str(" --- |");
                }
                for row in rows {
                    out.push('\n');
                    out.push_str(&table_row(row));
                }
            }
            EditableMarkdownBlock::Callout {
                kind,
                fold,
                title,
                body,
            } => {
                out.push_str("> [!");
                out.push_str(kind);
                out.push(']');
                if let Some(fold) = fold {
                    out.push(fold.sign());
                }
                if !title.is_empty() {
                    out.push(' ');
                    out.push_str(title);
                }
                if !body.is_empty() {
                    for line in body.split('\n') {
                        out.push('\n');
                        push_quote_line(&mut out, line);
                    }
                }
            }
            EditableMarkdownBlock::Code { language, code } => {
                let body = code.trim_end_matches('\n');
                let fence = "`".repeat(longest_backtick_run(body).saturating_add(1).max(3));
                out.push_str(&fence);
                if let Some(language) = language {
                    out.push_str(language);
                }
                out.push('\n');
                out.push_str(body);
                out.push('\n');
                out.push_str(&fence);
            }
            EditableMarkdownBlock::Quote { text } => {
                for (position, line) in text.split('\n').enumerate() {
                    if position > 0 {
                        out.push('\n');
                    }
                    push_quote_line(&mut out, line);
                }
            }
            EditableMarkdownBlock::Rule => out.push_str("---"),
        }
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Strips the opening `#`s and an optional closing sequence. `C#` keeps its
/// hash because a closing sequence must be preceded by whitespace.
fn heading_text(raw: &str) -> String {
    let line = raw.lines().next().unwrap_or_default().trim_end();
    let body = line.trim_start_matches('#').trim_start();
    let trimmed = body.trim_end();
    let without_closing = trimmed.trim_end_matches('#');
    if without_closing.len() == trimmed.len() {
        return trimmed.to_owned();
    }
    if without_closing.is_empty() || without_closing.ends_with([' ', '\t']) {
        return without_closing.trim_end().to_owned();
    }
    trimmed.to_owned()
}

/// Consumes the rest of the block that the caller just entered.
fn skip_block<'a>(parser: &mut pulldown_cmark::OffsetIter<'a>) {
    let mut depth = 0usize;
    for (event, _) in parser.by_ref() {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                if depth == 0 {
                    return;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
}

/// Walks a list, keeping one string per item. Nested content stays inside its
/// parent item's text so nothing is lost.
fn list_block(
    src: &str,
    parser: &mut pulldown_cmark::OffsetIter<'_>,
    start: Option<u64>,
) -> EditableMarkdownBlock {
    let ordered = start.is_some();
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut item: Option<std::ops::Range<usize>> = None;
    for (event, range) in parser.by_ref() {
        match event {
            Event::Start(Tag::Item) if depth == 0 => {
                depth = 1;
                item = Some(range);
            }
            Event::Start(_) => depth += 1,
            Event::End(TagEnd::Item) if depth == 1 => {
                if let Some(range) = item.take() {
                    items.push(list_item_text(src.get(range).unwrap_or_default()));
                }
                depth = 0;
            }
            Event::End(TagEnd::List(_)) if depth == 0 => break,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    EditableMarkdownBlock::List {
        ordered,
        start: u32::try_from(start.unwrap_or(1)).unwrap_or(u32::MAX),
        items,
    }
}

/// Removes the marker from the first line and the matching indent from the
/// continuation lines, so re-serializing restores the original indentation.
fn list_item_text(raw: &str) -> String {
    let mut lines = raw.trim_end().split('\n');
    let Some(first) = lines.next() else {
        return String::new();
    };
    let (head, marker_width) = strip_list_marker(first);
    let mut text = head;
    for line in lines {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        text.push('\n');
        text.push_str(&line[spaces.min(marker_width)..]);
    }
    text
}

fn strip_list_marker(line: &str) -> (String, usize) {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    for bullet in ["- ", "* ", "+ "] {
        if let Some(text) = rest.strip_prefix(bullet) {
            return (text.to_owned(), indent + bullet.len());
        }
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after_digits = &rest[digits..];
        for delimiter in [". ", ") "] {
            if let Some(text) = after_digits.strip_prefix(delimiter) {
                return (text.to_owned(), indent + digits + delimiter.len());
            }
        }
    }
    (rest.to_owned(), indent)
}

fn table_block(src: &str, parser: &mut pulldown_cmark::OffsetIter<'_>) -> EditableMarkdownBlock {
    let mut headers: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut in_head = false;
    for (event, range) in parser.by_ref() {
        match event {
            Event::Start(Tag::TableHead) => in_head = true,
            Event::End(TagEnd::TableHead) => in_head = false,
            Event::Start(Tag::TableRow) => rows.push(Vec::new()),
            Event::Start(Tag::TableCell) => {
                let cell = src.get(range).unwrap_or_default().trim().to_owned();
                match (in_head, rows.last_mut()) {
                    (true, _) => headers.push(cell),
                    (false, Some(row)) => row.push(cell),
                    (false, None) => headers.push(cell),
                }
            }
            Event::End(TagEnd::Table) => break,
            _ => {}
        }
    }
    EditableMarkdownBlock::Table { headers, rows }
}

/// Longest consecutive run of backticks, used to pick a fence that cannot
/// occur in the code body.
fn longest_backtick_run(code: &str) -> usize {
    code.split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
}

fn table_row(cells: &[String]) -> String {
    let mut out = String::from("|");
    for cell in cells {
        out.push(' ');
        let mut previous_was_backslash = false;
        for character in cell.chars() {
            if character == '|' && !previous_was_backslash {
                out.push('\\');
            }
            out.push(character);
            previous_was_backslash = character == '\\' && !previous_was_backslash;
        }
        out.push_str(" |");
    }
    out
}

fn quote_block(raw: &str) -> EditableMarkdownBlock {
    let lines: Vec<&str> = raw.trim_end().split('\n').map(strip_quote_prefix).collect();
    let Some((first, rest)) = lines.split_first() else {
        return EditableMarkdownBlock::Quote {
            text: String::new(),
        };
    };
    match callout_header(first) {
        Some((kind, fold, title)) => {
            let body = rest
                .iter()
                .map(|line| line.trim_end())
                .collect::<Vec<_>>()
                .join("\n");
            EditableMarkdownBlock::Callout {
                kind,
                fold,
                title,
                body: body.trim_matches('\n').to_owned(),
            }
        }
        None => EditableMarkdownBlock::Quote {
            text: lines.join("\n").trim_end().to_owned(),
        },
    }
}

fn strip_quote_prefix(line: &str) -> &str {
    let rest = line.strip_prefix('>').unwrap_or(line);
    rest.strip_prefix(' ').unwrap_or(rest)
}

/// Parses `[!kind](+|-) Title`. The sign and the title are both optional, but a
/// title must be separated by whitespace — the same rule the web renderer uses,
/// so a line either is a callout in both places or in neither.
fn callout_header(line: &str) -> Option<(String, Option<CalloutFold>, String)> {
    let rest = line.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let kind = &rest[..close];
    if kind.is_empty()
        || !kind.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
    {
        return None;
    }
    let after = &rest[close + 1..];
    let (fold, after) = match after.chars().next() {
        Some('+') => (Some(CalloutFold::Open), &after[1..]),
        Some('-') => (Some(CalloutFold::Closed), &after[1..]),
        _ => (None, after),
    };
    if after.is_empty() {
        return Some((kind.to_owned(), fold, String::new()));
    }
    let title = after.strip_prefix([' ', '\t'])?;
    Some((kind.to_owned(), fold, title.trim().to_owned()))
}

fn push_quote_line(out: &mut String, line: &str) {
    out.push('>');
    if !line.is_empty() {
        out.push(' ');
        out.push_str(line);
    }
}

/// Indents every line after the first by the marker width so a multi-line item
/// stays one item.
fn indent_continuation(item: &str, width: usize) -> String {
    let mut out = String::with_capacity(item.len() + width);
    let mut lines = item.split('\n');
    if let Some(first) = lines.next() {
        out.push_str(first);
    }
    let padding = " ".repeat(width);
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&padding);
            out.push_str(line);
        }
    }
    out
}

fn code_block(
    parser: &mut pulldown_cmark::OffsetIter<'_>,
    kind: &CodeBlockKind<'_>,
) -> EditableMarkdownBlock {
    let language = match kind {
        CodeBlockKind::Fenced(info) => info
            .split_whitespace()
            .next()
            .filter(|word| !word.is_empty())
            .map(str::to_owned),
        CodeBlockKind::Indented => None,
    };
    let mut code = String::new();
    for (event, _) in parser.by_ref() {
        match event {
            Event::Text(text) => code.push_str(&text),
            Event::End(TagEnd::CodeBlock) => break,
            _ => {}
        }
    }
    EditableMarkdownBlock::Code {
        language,
        code: code.trim_end_matches('\n').to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(src: &str) -> Vec<EditableMarkdownBlock> {
        let blocks = parse_editable_blocks(src);
        assert_eq!(
            serialize_editable_blocks(&blocks),
            src,
            "round trip changed the source"
        );
        let again = parse_editable_blocks(&serialize_editable_blocks(&blocks));
        assert_eq!(again, blocks, "re-parsing the serialized form drifted");
        blocks
    }

    #[test]
    fn empty_source_has_no_blocks() {
        assert!(parse_editable_blocks("").is_empty());
        assert_eq!(serialize_editable_blocks(&[]), "");
    }

    #[test]
    fn headings_keep_inline_markup_and_clamp_the_level() {
        let blocks = round_trip("# Title\n\n### **bold** `code` heading\n");
        assert_eq!(
            blocks,
            vec![
                EditableMarkdownBlock::Heading {
                    level: 1,
                    text: "Title".to_owned(),
                },
                EditableMarkdownBlock::Heading {
                    level: 3,
                    text: "**bold** `code` heading".to_owned(),
                },
            ]
        );

        // An ATX closing sequence is dropped, so the source normalizes.
        assert_eq!(
            serialize_editable_blocks(&parse_editable_blocks("## Closed heading ##\n")),
            "## Closed heading\n"
        );

        // A hash that is part of the word is not a closing sequence.
        let blocks = parse_editable_blocks("## C#\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Heading {
                level: 2,
                text: "C#".to_owned(),
            }]
        );

        let serialized = serialize_editable_blocks(&[EditableMarkdownBlock::Heading {
            level: 9,
            text: "capped".to_owned(),
        }]);
        assert_eq!(serialized, "###### capped\n");
    }

    #[test]
    fn paragraphs_keep_inline_markup_and_soft_breaks() {
        let blocks = round_trip(
            "A **bold**, *italic*, `code`, $x^2$ and [link](https://example.com) line.\n\nSecond paragraph.\n",
        );
        assert_eq!(
            blocks,
            vec![
                EditableMarkdownBlock::Paragraph {
                    text:
                        "A **bold**, *italic*, `code`, $x^2$ and [link](https://example.com) line."
                            .to_owned(),
                },
                EditableMarkdownBlock::Paragraph {
                    text: "Second paragraph.".to_owned(),
                },
            ]
        );

        let blocks = round_trip("soft\nbreak\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Paragraph {
                text: "soft\nbreak".to_owned(),
            }]
        );
    }

    #[test]
    fn bullet_lists_keep_items_and_nested_content() {
        let blocks = round_trip("- first **item**\n- second `item`\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::List {
                ordered: false,
                start: 1,
                items: vec!["first **item**".to_owned(), "second `item`".to_owned()],
            }]
        );

        let blocks = round_trip("- parent\n  - child\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::List {
                ordered: false,
                start: 1,
                items: vec!["parent\n- child".to_owned()],
            }]
        );
    }

    #[test]
    fn ordered_lists_keep_their_start_number() {
        let blocks = round_trip("3. third\n4. fourth\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::List {
                ordered: true,
                start: 3,
                items: vec!["third".to_owned(), "fourth".to_owned()],
            }]
        );

        let serialized = serialize_editable_blocks(&[EditableMarkdownBlock::List {
            ordered: true,
            start: 1,
            items: vec!["a".to_owned(), "b".to_owned()],
        }]);
        assert_eq!(serialized, "1. a\n2. b\n");
    }

    #[test]
    fn tables_round_trip_headers_and_rows() {
        let blocks =
            round_trip("| Term | **Meaning** |\n| --- | --- |\n| 粒線體 | ATP `synthase` |\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Table {
                headers: vec!["Term".to_owned(), "**Meaning**".to_owned()],
                rows: vec![vec!["粒線體".to_owned(), "ATP `synthase`".to_owned()]],
            }]
        );

        let serialized = serialize_editable_blocks(&[EditableMarkdownBlock::Table {
            headers: vec!["a".to_owned()],
            rows: Vec::new(),
        }]);
        assert_eq!(serialized, "| a |\n| --- |\n");
    }

    #[test]
    fn table_cells_only_escape_unescaped_pipes() {
        let blocks =
            round_trip("| Term | **Meaning** |\n| --- | --- |\n| a \\| b | ATP `synthase` |\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Table {
                headers: vec!["Term".to_owned(), "**Meaning**".to_owned()],
                rows: vec![vec!["a \\| b".to_owned(), "ATP `synthase`".to_owned(),]],
            }]
        );

        let serialized = serialize_editable_blocks(&[EditableMarkdownBlock::Table {
            headers: vec!["a | b".to_owned(), "c".to_owned()],
            rows: vec![vec!["x \\| y".to_owned(), "plain | pipe".to_owned()]],
        }]);
        assert_eq!(
            serialized,
            "| a \\| b | c |\n| --- | --- |\n| x \\| y | plain \\| pipe |\n"
        );
    }

    #[test]
    fn callouts_round_trip_every_fold_state() {
        let blocks = round_trip(
            "> [!tip]+ Remember\n> Mitochondria make ATP.\n\n> [!warning]- Careful\n> Do not confuse the two membranes.\n\n> [!note] Plain\n> No fold sign.\n\n> [!question]\n> Title is optional.\n",
        );
        assert_eq!(
            blocks,
            vec![
                EditableMarkdownBlock::Callout {
                    kind: "tip".to_owned(),
                    fold: Some(CalloutFold::Open),
                    title: "Remember".to_owned(),
                    body: "Mitochondria make ATP.".to_owned(),
                },
                EditableMarkdownBlock::Callout {
                    kind: "warning".to_owned(),
                    fold: Some(CalloutFold::Closed),
                    title: "Careful".to_owned(),
                    body: "Do not confuse the two membranes.".to_owned(),
                },
                EditableMarkdownBlock::Callout {
                    kind: "note".to_owned(),
                    fold: None,
                    title: "Plain".to_owned(),
                    body: "No fold sign.".to_owned(),
                },
                EditableMarkdownBlock::Callout {
                    kind: "question".to_owned(),
                    fold: None,
                    title: String::new(),
                    body: "Title is optional.".to_owned(),
                },
            ]
        );

        let fold_names = serde_json::to_value(CalloutFold::Closed).expect("serialize fold");
        assert_eq!(fold_names, serde_json::json!("closed"));
        let block = serde_json::to_value(EditableMarkdownBlock::Callout {
            kind: "tip".to_owned(),
            fold: Some(CalloutFold::Open),
            title: "T".to_owned(),
            body: "B".to_owned(),
        })
        .expect("serialize callout");
        assert_eq!(block["type"], "callout");
        assert_eq!(block["fold"], "open");
    }

    #[test]
    fn an_empty_callout_body_adds_no_extra_quote_line() {
        let blocks = round_trip("> [!note]\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Callout {
                kind: "note".to_owned(),
                fold: None,
                title: String::new(),
                body: String::new(),
            }]
        );

        let blocks = round_trip("> [!tip]+ Remember\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Callout {
                kind: "tip".to_owned(),
                fold: Some(CalloutFold::Open),
                title: "Remember".to_owned(),
                body: String::new(),
            }]
        );
    }

    #[test]
    fn a_quote_that_is_not_a_callout_stays_a_quote() {
        let blocks = round_trip("> first line\n> second **line**\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Quote {
                text: "first line\nsecond **line**".to_owned(),
            }]
        );

        // `[!tip]Title` without a space is prose, matching the renderer.
        let blocks = parse_editable_blocks("> [!tip]Title\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Quote {
                text: "[!tip]Title".to_owned(),
            }]
        );
    }

    #[test]
    fn code_blocks_keep_the_language_and_the_body() {
        let blocks = round_trip("```rust\nfn main() {\n    let x = 1;\n}\n```\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Code {
                language: Some("rust".to_owned()),
                code: "fn main() {\n    let x = 1;\n}".to_owned(),
            }]
        );

        let blocks = round_trip("```\nplain\n```\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Code {
                language: None,
                code: "plain".to_owned(),
            }]
        );

        // An indented block has no info string and serializes as a fence.
        let blocks = parse_editable_blocks("    indented code\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Code {
                language: None,
                code: "indented code".to_owned(),
            }]
        );
        assert_eq!(
            serialize_editable_blocks(&blocks),
            "```\nindented code\n```\n"
        );
    }

    #[test]
    fn a_code_fence_grows_past_backticks_inside_the_body() {
        let blocks = round_trip("````rust\nfn main() {\n    let s = \"```\";\n}\n````\n");
        assert_eq!(
            blocks,
            vec![EditableMarkdownBlock::Code {
                language: Some("rust".to_owned()),
                code: "fn main() {\n    let s = \"```\";\n}".to_owned(),
            }]
        );

        let serialized = serialize_editable_blocks(&[EditableMarkdownBlock::Code {
            language: None,
            code: "`` then ``` then ````".to_owned(),
        }]);
        assert_eq!(serialized, "`````\n`` then ``` then ````\n`````\n");
    }

    #[test]
    fn rules_round_trip() {
        assert_eq!(round_trip("---\n"), vec![EditableMarkdownBlock::Rule]);
        assert_eq!(
            serialize_editable_blocks(&[EditableMarkdownBlock::Rule]),
            "---\n"
        );
    }

    #[test]
    fn a_mixed_document_round_trips_without_loss() {
        let src = "# 細胞呼吸\n\n糖解作用在細胞質進行。\n\n> [!tip]+ 記憶點\n> 粒線體是**能量工廠**。\n\n- 糖解\n- 克氏循環\n- 氧化磷酸化\n\n| 階段 | 位置 |\n| --- | --- |\n| 糖解 | 細胞質 |\n\n```text\nC6H12O6 + 6O2\n```\n\n> 引用一段原文。\n\n---\n";
        let blocks = round_trip(src);
        assert_eq!(blocks.len(), 8);
        assert!(matches!(
            blocks.first(),
            Some(EditableMarkdownBlock::Heading { level: 1, .. })
        ));
        assert!(matches!(blocks.last(), Some(EditableMarkdownBlock::Rule)));
    }

    #[test]
    fn block_json_uses_the_shared_type_tag() {
        let encoded = serde_json::to_value(vec![
            EditableMarkdownBlock::Paragraph {
                text: "text".to_owned(),
            },
            EditableMarkdownBlock::List {
                ordered: true,
                start: 2,
                items: vec!["item".to_owned()],
            },
            EditableMarkdownBlock::Rule,
        ])
        .expect("serialize blocks");
        assert_eq!(
            encoded,
            serde_json::json!([
                { "type": "paragraph", "text": "text" },
                { "type": "list", "ordered": true, "start": 2, "items": ["item"] },
                { "type": "rule" },
            ])
        );
        let decoded: Vec<EditableMarkdownBlock> =
            serde_json::from_value(encoded).expect("deserialize blocks");
        assert_eq!(decoded.len(), 3);
    }
}
