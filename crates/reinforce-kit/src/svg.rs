//! Rewriting a converter's SVG so a figure inherits the page's ink colour.
//!
//! A rendered PDF paints black ink as `#000000`, which is unreadable on a dark
//! page. Every pure black fill or stroke is therefore replaced with
//! `currentColor`; any other colour is factual content and is left exactly as
//! the converter wrote it. The same pass proves the figure is self-contained: an
//! SVG that still carries text, a font reference or an external link is refused
//! instead of written, because it would depend on the fonts installed on the
//! machine that displays it.
//!
//! The writer works on the tag text of the converter's own output rather than on
//! a DOM: the output is machine-generated, so a full XML parser would add a
//! dependency without adding a guarantee. Quoted attribute values are honoured,
//! so a `>` inside a path or a style attribute never ends a tag early.

use crate::error::{Error, Result};

/// What the rewrite did.
#[derive(Debug, Clone)]
pub struct Normalised {
    pub svg: String,
    /// How many fill or stroke values became `currentColor`.
    pub ink_colours: usize,
}

/// Elements and attributes that would make a figure depend on fonts, images or
/// another document. None of them can come out of a TikZ page.
const FORBIDDEN: [&str; 8] = [
    "<text",
    "<tspan",
    "<foreignobject",
    "<image",
    "font-family",
    "@font-face",
    "<script",
    "<style",
];

/// Rewrites `input` and refuses anything that is not a self-contained,
/// font-free drawing.
pub fn normalise(input: &str) -> Result<Normalised> {
    if input.trim().is_empty() {
        return Err(Error::Environment(
            "the converter produced an empty SVG".to_owned(),
        ));
    }
    let lowered = input.to_ascii_lowercase();
    for forbidden in FORBIDDEN {
        if lowered.contains(forbidden) {
            return Err(Error::Environment(format!(
                "the converted figure contains `{forbidden}`; a TikZ figure must be a \
                 self-contained drawing and may not depend on installed fonts, images or scripts"
            )));
        }
    }
    if lowered.contains("url(http") {
        return Err(Error::Environment(
            "the converted figure references an external paint server".to_owned(),
        ));
    }

    let mut output = String::with_capacity(input.len());
    let mut ink_colours = 0usize;
    let mut first_element = true;
    let mut rest = input;
    while let Some(offset) = rest.find('<') {
        output.push_str(&rest[..offset]);
        rest = &rest[offset..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |index| index + 3);
            output.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let Some(end) = tag_end(rest) else {
            return Err(Error::Environment(
                "the converted figure has an unterminated element".to_owned(),
            ));
        };
        let tag = &rest[..end];
        let is_root = first_element && tag.starts_with("<svg");
        if !tag.starts_with("</") {
            first_element = false;
        }
        output.push_str(&rewrite_tag(tag, is_root, &mut ink_colours));
        rest = &rest[end..];
    }
    output.push_str(rest);

    if !output.contains("viewBox=") {
        return Err(Error::Environment(
            "the converted figure has no viewBox, so it has no intrinsic size".to_owned(),
        ));
    }
    for value in link_values(&output) {
        if !value.starts_with('#') {
            return Err(Error::Environment(format!(
                "the converted figure links to `{value}`; only references inside the same \
                 file are allowed"
            )));
        }
    }
    Ok(Normalised {
        svg: output,
        ink_colours,
    })
}

/// Index just past the `>` that closes the element starting at `tag[0]`.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (index, character) in tag.char_indices().skip(1) {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '>' => return Some(index + 1),
                _ => {}
            },
        }
    }
    None
}

/// One attribute of an element, with the whitespace that introduced it.
struct Attribute<'a> {
    leading: &'a str,
    name: &'a str,
    /// As written, quotes included.
    value: Option<&'a str>,
}

/// Rewrites the attributes of one element. An attribute that becomes empty is
/// dropped together with the whitespace in front of it.
fn rewrite_tag(tag: &str, is_root: bool, ink_colours: &mut usize) -> String {
    let (name, attributes, suffix) = split_tag(tag);
    let mut rewritten = String::with_capacity(tag.len());
    rewritten.push_str(name);
    for attribute in parse_attributes(attributes) {
        let lowercase = attribute.name.to_ascii_lowercase();
        let replacement = match (lowercase.as_str(), attribute.value) {
            ("fill" | "stroke", Some(value)) if is_pure_black(&unquote(value)) => {
                *ink_colours += 1;
                Some("currentColor".to_owned())
            }
            ("style", Some(value)) => {
                let style = rewrite_style(&unquote(value), is_root, ink_colours);
                if style.is_empty() { None } else { Some(style) }
            }
            _ => {
                rewritten.push_str(attribute.leading);
                rewritten.push_str(attribute.name);
                if let Some(value) = attribute.value {
                    rewritten.push('=');
                    rewritten.push_str(value);
                }
                continue;
            }
        };
        if let Some(value) = replacement {
            rewritten.push_str(attribute.leading);
            rewritten.push_str(attribute.name);
            rewritten.push_str("=\"");
            rewritten.push_str(&value);
            rewritten.push('"');
        }
    }
    rewritten.push_str(suffix);
    rewritten
}

/// Splits `<name attributes/>` into `<name`, the attribute text and the tail.
fn split_tag(tag: &str) -> (&str, &str, &str) {
    let name_end = tag
        .find(|character: char| character.is_whitespace() || character == '/' || character == '>')
        .unwrap_or(tag.len());
    let suffix_start = if tag.ends_with("/>") {
        tag.len() - 2
    } else {
        tag.len().saturating_sub(1)
    }
    .max(name_end);
    let suffix_start = suffix_start.max(name_end);
    (
        &tag[..name_end],
        &tag[name_end..suffix_start],
        &tag[suffix_start..],
    )
}

fn parse_attributes(text: &str) -> Vec<Attribute<'_>> {
    let mut attributes = Vec::new();
    let mut rest = text;
    loop {
        let leading_length = rest.len() - rest.trim_start().len();
        let (leading, body) = rest.split_at(leading_length);
        if body.is_empty() {
            if !leading.is_empty() {
                attributes.push(Attribute {
                    leading,
                    name: "",
                    value: None,
                });
            }
            break;
        }
        let name_end = body
            .find(|character: char| character.is_whitespace() || character == '=')
            .unwrap_or(body.len());
        let (name, after_name) = body.split_at(name_end);
        let spaces = after_name.len() - after_name.trim_start().len();
        let after_spaces = &after_name[spaces..];
        match after_spaces.strip_prefix('=') {
            Some(after_equals) => {
                let value_spaces = after_equals.len() - after_equals.trim_start().len();
                let value_body = &after_equals[value_spaces..];
                let (value, next) = split_value(value_body);
                attributes.push(Attribute {
                    leading,
                    name,
                    value: Some(value),
                });
                rest = next;
            }
            None => {
                attributes.push(Attribute {
                    leading,
                    name,
                    value: None,
                });
                rest = after_spaces;
            }
        }
    }
    attributes
}

/// Splits a quoted or bare attribute value from the text that follows it.
fn split_value(text: &str) -> (&str, &str) {
    match text.chars().next() {
        Some(open @ ('"' | '\'')) => {
            let body = &text[1..];
            match body.find(open) {
                Some(index) => text.split_at(index + 2),
                None => (text, ""),
            }
        }
        _ => {
            let end = text
                .find(char::is_whitespace)
                .unwrap_or(text.len())
                .min(text.len());
            text.split_at(end)
        }
    }
}

fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(trimmed);
    trimmed.to_owned()
}

/// Every `href` or `xlink:href` value in the document.
fn link_values(document: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = document;
    while let Some(offset) = rest.find('<') {
        rest = &rest[offset..];
        let Some(end) = tag_end(rest) else {
            break;
        };
        let tag = &rest[..end];
        let (_, attributes, _) = split_tag(tag);
        for attribute in parse_attributes(attributes) {
            let name = attribute.name.to_ascii_lowercase();
            if (name == "href" || name == "xlink:href")
                && let Some(value) = attribute.value
            {
                values.push(unquote(value));
            }
        }
        rest = &rest[end..];
    }
    values
}

/// True for the fully opaque black a converter writes for the default ink.
fn is_pure_black(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "black" | "#000" | "#000000" | "#000000ff" | "rgb(0,0,0)" | "rgb(0, 0, 0)"
    )
}

/// Rewrites a style attribute: fill and stroke values, and no background on the
/// root element.
fn rewrite_style(value: &str, is_root: bool, ink_colours: &mut usize) -> String {
    let mut declarations = Vec::new();
    for declaration in value.split(';') {
        let declaration = declaration.trim();
        if declaration.is_empty() {
            continue;
        }
        let Some((property, property_value)) = declaration.split_once(':') else {
            declarations.push(declaration.to_owned());
            continue;
        };
        let property = property.trim();
        let property_value = property_value.trim();
        if is_root && property.eq_ignore_ascii_case("background-color") {
            continue;
        }
        if matches!(property.to_ascii_lowercase().as_str(), "fill" | "stroke")
            && is_pure_black(property_value)
        {
            *ink_colours += 1;
            declarations.push(format!("{property}:currentColor"));
            continue;
        }
        declarations.push(format!("{property}:{property_value}"));
    }
    declarations.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg_with(body: &str) -> String {
        format!("<svg viewBox=\"0 0 10 10\" xmlns=\"http://www.w3.org/2000/svg\">{body}</svg>")
    }

    #[test]
    fn pure_black_becomes_the_inherited_colour() {
        let input = svg_with(
            "<path d=\"M0,0 L1,1\" fill=\"#000000\"/><path d=\"M1,0 L2,1\" stroke=\"#000\"/>",
        );
        let normalised = normalise(&input).expect("a plain drawing");
        assert!(normalised.svg.contains("fill=\"currentColor\""));
        assert!(normalised.svg.contains("stroke=\"currentColor\""));
        assert_eq!(normalised.ink_colours, 2);
    }

    #[test]
    fn other_colours_are_kept() {
        let input = svg_with("<path d=\"M0,0 L1,1\" fill=\"#ff0000\" stroke=\"#00ff0080\"/>");
        let normalised = normalise(&input).expect("a coloured drawing");
        assert!(normalised.svg.contains("fill=\"#ff0000\""));
        assert!(normalised.svg.contains("stroke=\"#00ff0080\""));
        assert_eq!(normalised.ink_colours, 0);
    }

    #[test]
    fn a_style_attribute_is_rewritten_too() {
        let input = svg_with("<g style=\"fill:#000000;stroke:black;stroke-width:0.5\"/>");
        let normalised = normalise(&input).expect("a styled group");
        assert!(
            normalised
                .svg
                .contains("style=\"fill:currentColor;stroke:currentColor;stroke-width:0.5\""),
            "{}",
            normalised.svg
        );
        assert_eq!(normalised.ink_colours, 2);
    }

    #[test]
    fn the_root_background_is_removed() {
        let input = "<svg viewBox=\"0 0 10 10\" style=\"background-color: rgba(255, 255, 255, 255);\"><path d=\"M0,0\"/></svg>";
        let normalised = normalise(input).expect("a drawing with a background");
        assert_eq!(
            normalised.svg,
            "<svg viewBox=\"0 0 10 10\"><path d=\"M0,0\"/></svg>"
        );
    }

    #[test]
    fn text_and_font_references_are_refused() {
        for body in [
            "<text x=\"0\" y=\"0\">hi</text>",
            "<g font-family=\"Helvetica\"/>",
            "<image href=\"#x\"/>",
            "<script/>",
        ] {
            let error = normalise(&svg_with(body)).expect_err("must be refused");
            assert!(error.to_string().contains("self-contained"), "{error}");
        }
    }

    #[test]
    fn an_external_link_is_refused() {
        let input = svg_with("<use href=\"https://example.test/x.svg#g\"/>");
        let error = normalise(&input).expect_err("must be refused");
        assert!(error.to_string().contains("only references"), "{error}");
    }

    #[test]
    fn an_internal_reference_is_kept() {
        let input = svg_with(
            "<use xlink:href=\"#g0\" fill=\"#000000\"/><defs><path id=\"g0\" d=\"M0,0 L1,1\"/></defs>",
        );
        let normalised = normalise(&input).expect("a drawing with a glyph");
        assert!(normalised.svg.contains("xlink:href=\"#g0\""));
        assert!(normalised.svg.contains("fill=\"currentColor\""));
    }

    #[test]
    fn a_missing_view_box_is_refused() {
        let error = normalise("<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M0,0\"/></svg>")
            .expect_err("must be refused");
        assert!(error.to_string().contains("viewBox"), "{error}");
    }

    #[test]
    fn a_greater_than_sign_inside_an_attribute_does_not_end_the_tag() {
        let input = svg_with("<path d=\"M0,0 L1,1\" data-note=\"a>b\" fill=\"#000000\"/>");
        let normalised = normalise(&input).expect("a drawing");
        assert!(normalised.svg.contains("data-note=\"a>b\""));
        assert!(normalised.svg.contains("fill=\"currentColor\""));
    }
}
