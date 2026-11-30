//! Converting one page of a PDF into SVG outlines.
//!
//! This is the second half of `tikz render` and runs as its own child process
//! (`internal-pdf-svg`), because the PDF it reads is a direct product of
//! author-supplied TeX: a parser crash must not take the CLI down with it, and
//! the child inherits the same sandbox as the typesetting step.
//!
//! The converter draws glyphs as filled paths, so a finished figure contains no
//! `<text>` element and no font reference of any kind. That is what makes a
//! rendered figure independent of the fonts installed on whatever machine
//! displays it, and it is why the fonts only have to exist while TeX runs.

use std::fs;
use std::path::Path;

use hayro_svg::hayro_interpret::InterpreterSettings;
use hayro_svg::hayro_interpret::hayro_syntax::Pdf;
use hayro_svg::{RenderCache, SvgRenderSettings, convert};

use crate::error::{Error, Result};

/// Converts the single page of `input` into `output`.
///
/// A figure is one page by construction: `tikz render` wraps the body in the
/// `standalone` class. A body that forces a page break produces more than one,
/// which is reported instead of silently writing only the first page.
pub fn convert_to_svg(input: &Path, output: &Path) -> Result<()> {
    let bytes = fs::read(input).map_err(|error| Error::io(input.display(), error))?;
    let pdf = Pdf::new(bytes).map_err(|error| {
        Error::Environment(format!(
            "cannot read the typeset PDF {}: {error:?}",
            input.display()
        ))
    })?;
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err(Error::Environment(format!(
            "the typeset PDF {} has no pages",
            input.display()
        )));
    }
    if pages.len() != 1 {
        return Err(Error::Environment(format!(
            "the figure produced {} pages; a TikZ figure must fit on one page (a page break in \
             the body would leave the rest out of the SVG)",
            pages.len()
        )));
    }
    let cache = RenderCache::new();
    // A transparent root: the figure takes its background from the page that
    // shows it, so the same SVG is readable on a light and on a dark page.
    let svg = convert(
        &pages[0],
        &cache,
        &InterpreterSettings::default(),
        &SvgRenderSettings {
            bg_color: [0, 0, 0, 0],
        },
    );
    fs::write(output, svg).map_err(|error| Error::io(output.display(), error))
}
