//! `reinforce-kit tikz render`: a TikZ figure to SVG, offline and isolated.
//!
//! A figure is one TeX body — a `tikzpicture`, a `\chemfig` call, a formula, or
//! plain text — that the kit wraps in a fixed preamble. Authors never write the
//! preamble: the packages, the TikZ libraries, the border and the CJK font are
//! compiled in, and the body may not load a package, read a file, or write one.
//! Everything the wrapper produces is therefore reproducible from the body
//! alone, which is what makes the content-hash cache trustworthy.
//!
//! Rendering is a two-step pipeline, both steps in an isolated child process:
//!
//! 1. the pinned Tectonic build compiles the wrapped document with
//!    `--untrusted` (no shell escape) and `-C`/`--only-cached` (the bundle is a
//!    local cache primed by `tikz install`, so a render never reaches the
//!    network), and
//! 2. the kit converts the resulting PDF into SVG itself, in another child, so
//!    every glyph becomes a filled path and the figure never depends on a font
//!    installed on the machine that displays it.
//!
//! The result is rewritten by [`crate::svg`] (pure black becomes `currentColor`)
//! and stored under `cache/tikz/<key>/`, keyed by the source hash and by every
//! pinned input that shaped it. A second render of the same body — even with the
//! tool removed — is served from that cache without starting TeX at all.
//!
//! The isolation is layered and its limits are stated rather than implied: the
//! sandbox refuses writes outside the run directory and all network access,
//! Tectonic's `--untrusted` refuses shell escape, and the wrapper blocks the
//! file primitives a figure body could otherwise use. A body that tries any of
//! them is refused before TeX starts (the static scan) or fails to compile (the
//! neutralised primitives), and a body that never terminates is stopped with its
//! whole process tree at the deadline.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fetch::{self, Download, HttpPolicy};
use crate::lock::RootLock;
use crate::manifest::Workspace;
use crate::platform;
use crate::root::Root;
use crate::runner::{self, RunSpec};
use crate::sandbox::{Isolation, Sandbox};
use crate::tool::{self, Consent, PlatformSource};
use crate::{document, gc, svg, workspace};

/// Bumped whenever anything that shapes the output changes: the wrapper
/// preamble, the allowed libraries, the border, the SVG rewrite or the PDF
/// converter. Cached figures then miss instead of being served stale.
pub const FORMAT: u32 = 1;
/// Default deadline for one render.
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
/// Deadline for the PDF to SVG step.
const CONVERT_TIMEOUT_SECS: u64 = 120;
/// Deadline for the priming compile during `tikz install`.
const PRIMING_TIMEOUT_SECS: u64 = 900;
/// Space kept around the figure.
pub const BORDER_PT: u32 = 2;
/// A body is authored text, not a document; anything larger is refused.
pub const MAX_SOURCE_BYTES: u64 = 256 * 1024;
/// A figure that converts to more than this is not a figure.
pub const MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;
/// Largest PDF accepted from TeX before it is converted.
const MAX_PDF_BYTES: u64 = 64 * 1024 * 1024;

const SOURCE_FILE: &str = "figure.tex";
const PDF_FILE: &str = "figure.pdf";
const LOG_FILE: &str = "figure.log";
const SVG_FILE: &str = "output.svg";
const RECORD_FILE: &str = "record.toml";
const MARKER_FILE: &str = "install.toml";
const FONT_SUBDIR: &str = "fonts";

/// Root-relative directories this feature owns.
const CACHE_DIR: &str = "cache/tikz";
const BUNDLE_DIR: &str = "cache/tectonic";
const FONT_DIR: &str = "models/fonts";
/// The offline bundle cache is handed to Tectonic through this variable.
const BUNDLE_ENV: &str = "TECTONIC_CACHE_DIR";

/// The TikZ libraries a body may use. Each one is loaded by the wrapper, so a
/// body cannot pull in a package the primed bundle does not contain.
pub const LIBRARIES: [&str; 20] = [
    "arrows.meta",
    "arrows.spaced",
    "angles",
    "backgrounds",
    "calc",
    "chains",
    "decorations.markings",
    "decorations.pathmorphing",
    "decorations.pathreplacing",
    "fit",
    "intersections",
    "math",
    "matrix",
    "patterns",
    "plotmarks",
    "positioning",
    "quotes",
    "shapes.arrows",
    "shapes.geometric",
    "shapes.misc",
];

/// The distributable CJK font every figure is typeset with.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FontAsset {
    /// Font name for humans.
    pub name: &'static str,
    /// File name inside `models/fonts/`.
    pub file: &'static str,
    /// Name fontspec resolves, without the extension.
    pub stem: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub license: &'static str,
    pub license_url: &'static str,
}

/// Noto Sans CJK TC: Traditional Chinese coverage, licensed under the SIL Open
/// Font License, downloaded from a commit-pinned URL so the bytes cannot change
/// under the pin. A system font is never used, and Fandol (which ships inside
/// the Tectonic bundle) is not enough here: it has no Traditional Chinese
/// glyphs such as 籤.
pub const FONT: FontAsset = FontAsset {
    name: "Noto Sans CJK TC Regular",
    file: "NotoSansCJKtc-Regular.otf",
    stem: "NotoSansCJKtc-Regular",
    url: "https://raw.githubusercontent.com/googlefonts/noto-cjk/165c01b46ea533872e002e0785ff17e44f6d97d8/Sans/OTF/TraditionalChinese/NotoSansCJKtc-Regular.otf",
    sha256: "dce08bd4fd91aa8aa76ed8fea4b694c2dfb8550f67871e326843212ddbeb88b4",
    size: 16_435_884,
    license: "OFL-1.1",
    license_url: "https://github.com/notofonts/noto-cjk/blob/main/LICENSE",
};

/// The pinned TeX engine this feature drives.
pub fn engine() -> &'static tool::Tool {
    tool::find("tectonic").expect("tectonic is a compiled-in tool")
}

/// One render request, as the CLI hands it over.
pub struct RenderRequest {
    /// Workspace directory.
    pub workspace: PathBuf,
    /// Figure body, relative to the current directory or absolute.
    pub source: PathBuf,
    /// SVG destination; defaults to `assets/<stem>.svg`.
    pub output: Option<PathBuf>,
    /// Render again even when the cache holds this figure.
    pub force: bool,
    /// Permit a render with only the environment redirected.
    pub allow_redirected: bool,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderReport {
    pub source: String,
    pub sha256: String,
    pub output: String,
    pub svg_sha256: String,
    pub svg_bytes: u64,
    pub key: String,
    pub cached: bool,
    pub isolation: Isolation,
    pub engine: String,
    pub engine_version: String,
    pub font: String,
    pub ink_colours: usize,
    pub duration_ms: u64,
    pub warnings: Vec<String>,
}

/// What `tikz install` recorded, and what a render insists on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub format: u32,
    pub kit_version: String,
    pub engine: String,
    pub engine_version: String,
    pub engine_target: String,
    pub engine_archive_sha256: String,
    pub font_file: String,
    pub font_stem: String,
    pub font_sha256: String,
    pub font_bytes: u64,
    /// SHA-256 of the document that was compiled to prime the bundle. It covers
    /// the wrapper preamble, the libraries and the priming body, so a kit build
    /// that changed any of them asks for a new install instead of rendering
    /// against a bundle that may be missing a file.
    pub prime_sha256: String,
    pub primed_at: String,
}

/// One cached figure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheRecord {
    format: u32,
    key: String,
    source_sha256: String,
    svg_sha256: String,
    svg_bytes: u64,
    ink_colours: usize,
    isolation: Isolation,
    engine_version: String,
    font_sha256: String,
    created_at: String,
}

/// Renders one figure and writes its SVG into the workspace.
pub fn render(request: &RenderRequest, progress: &mut dyn FnMut(&str)) -> Result<RenderReport> {
    let started = Instant::now();
    let workspace = Workspace::open(&request.workspace)?;
    let source = resolve_source(&workspace.root, &request.source)?;
    let output = resolve_output(&workspace.root, request.output.as_ref(), &source)?;
    let body = fs::read_to_string(&source).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidData {
            Error::Usage(format!(
                "{} is not valid UTF-8; a figure body must be UTF-8 text",
                source.display()
            ))
        } else {
            Error::io(source.display(), error)
        }
    })?;
    check_body(&body).map_err(|message| {
        Error::Usage(format!(
            "{}: {message}",
            workspace::display_path(&workspace.root, &source)
        ))
    })?;
    let source_sha256 = sha256_bytes(body.as_bytes());

    let root = Root::open()?;
    // Hold the shared lock for the whole command: gc must not empty the bundle
    // cache or the figure cache under a running render.
    let shared = RootLock::shared(&root)?;
    let marker = match read_marker(&root)? {
        Some(marker) if marker_is_current(&marker) => marker,
        Some(marker) => return Err(stale_install(&root, &marker)),
        None => return Err(not_installed()),
    };
    let key = cache_key(&source_sha256, &marker);
    let cache_directory = root.path.join(CACHE_DIR).join(&key);

    let cached = if request.force {
        None
    } else {
        read_cache(&root, &cache_directory, &key, &source_sha256, &marker)?
    };
    let rendered = match cached {
        Some(hit) => {
            progress(&format!(
                "{}: cached",
                workspace::display_path(&workspace.root, &source)
            ));
            hit
        }
        None => Uncached {
            root: &root,
            lock: &shared,
            marker: &marker,
            request,
            source_sha256: &source_sha256,
            key: &key,
        }
        .render(&body, progress)?,
    };

    write_output(&output, rendered.svg.as_bytes())?;
    Ok(RenderReport {
        source: workspace::display_path(&workspace.root, &source),
        sha256: source_sha256,
        output: workspace::display_path(&workspace.root, &output),
        svg_sha256: rendered.svg_sha256,
        svg_bytes: rendered.svg.len() as u64,
        key,
        cached: rendered.cached,
        isolation: rendered.isolation,
        engine: marker.engine.clone(),
        engine_version: rendered.engine_version,
        font: marker.font_file.clone(),
        ink_colours: rendered.ink_colours,
        duration_ms: document::elapsed_ms(started),
        warnings: rendered.warnings,
    })
}

/// A figure either read from the cache or just rendered.
struct Rendered {
    svg: String,
    svg_sha256: String,
    cached: bool,
    isolation: Isolation,
    engine_version: String,
    ink_colours: usize,
    warnings: Vec<String>,
}

/// One uncached render, with everything that shapes it.
struct Uncached<'a> {
    root: &'a Root,
    lock: &'a RootLock,
    marker: &'a Marker,
    request: &'a RenderRequest,
    source_sha256: &'a str,
    key: &'a str,
}

impl Uncached<'_> {
    fn render(&self, body: &str, progress: &mut dyn FnMut(&str)) -> Result<Rendered> {
        let (root, lock, marker, request) = (self.root, self.lock, self.marker, self.request);
        let (source_sha256, key) = (self.source_sha256, self.key);
        let sandbox = Sandbox::detect(root);
        if sandbox.isolation() != Isolation::Sandboxed && !request.allow_redirected {
            return Err(Error::Environment(format!(
                "rendering is offline and requires a working sandbox, but this machine is at \
                 isolation `{}`: {}. Install bubblewrap, or pass --allow-redirected to render with \
                 only the environment redirected (the level is recorded in the cached figure)",
                sandbox.isolation().as_str(),
                sandbox.reason()
            )));
        }
        let font_path = font_path(root, marker)?;
        let engine_binary = pinned_engine(root, marker)?;
        let bundle = root.path.join(BUNDLE_DIR);
        fs::create_dir_all(&bundle).map_err(|error| Error::io(bundle.display(), error))?;

        let run = runner::RunDirectory::create(root)?;
        let document_text = wrap(body, &marker.font_stem);
        fs::write(run.path.join(SOURCE_FILE), &document_text)
            .map_err(|error| Error::io(run.path.join(SOURCE_FILE).display(), error))?;
        let fonts = run.path.join(FONT_SUBDIR);
        fs::create_dir_all(&fonts).map_err(|error| Error::io(fonts.display(), error))?;
        fs::copy(&font_path, fonts.join(&marker.font_file))
            .map_err(|error| Error::io(font_path.display(), error))?;
        let out_dir = run.path.join("out");
        fs::create_dir_all(&out_dir).map_err(|error| Error::io(out_dir.display(), error))?;

        progress("typesetting with the pinned Tectonic build");
        let mut spec = RunSpec::new(
            engine_binary,
            vec![
                "--untrusted".to_owned(),
                "--only-cached".to_owned(),
                "--keep-logs".to_owned(),
                "-o".to_owned(),
                out_dir.display().to_string(),
                run.path.join(SOURCE_FILE).display().to_string(),
            ],
            "tikz".to_owned(),
            request.timeout,
            true,
        )
        .with_env_path(BUNDLE_ENV, bundle);
        // The document, the font, the log and the PDF all live in the staging
        // directory, which is therefore the one path the sandbox may write.
        spec.write_paths = vec![run.path.clone()];
        let outcome = runner::run_with(root, &sandbox, &spec, lock)?;
        if outcome.timed_out {
            return Err(Error::Environment(format!(
                "typesetting did not finish within {} seconds; the whole process tree was stopped and \
                 no figure was written",
                request.timeout.as_secs()
            )));
        }
        if !outcome.success {
            let captured = format!("{}\n{}", outcome.stderr_tail, outcome.stdout_tail);
            return Err(Error::Environment(format!(
                "typesetting failed ({}): {}{}",
                describe_failure(&outcome),
                last_lines(&outcome.stderr_tail, 6),
                failure_hint(&captured)
                    .map(|hint| format!(". {hint}"))
                    .unwrap_or_default()
            )));
        }
        let pdf = out_dir.join(PDF_FILE);
        let pdf_metadata = fs::metadata(&pdf).map_err(|error| {
            Error::Environment(format!(
                "the pinned Tectonic build produced no {}: {error}. Run `reinforce-kit tikz install --yes` \
                 to rebuild the offline bundle",
                pdf.display()
            ))
        })?;
        if !pdf_metadata.is_file() || pdf_metadata.len() == 0 {
            return Err(Error::Environment(format!(
                "the pinned Tectonic build produced {} that is not a regular, non-empty file",
                pdf.display()
            )));
        }
        if pdf_metadata.len() > MAX_PDF_BYTES {
            return Err(Error::Environment(format!(
                "the figure produced {} bytes of PDF, which is more than the {} byte limit",
                pdf_metadata.len(),
                MAX_PDF_BYTES
            )));
        }
        let log = fs::read_to_string(out_dir.join(LOG_FILE)).unwrap_or_default();
        let mut warnings = missing_glyphs(&log);
        warnings.extend(undefined_shapes(&log));
        warnings.extend(oversized_figure(&log));

        progress("converting the PDF into paths");
        let svg_path = out_dir.join(SVG_FILE);
        let converter = std::env::current_exe().map_err(|error| {
            Error::Environment(format!(
                "cannot locate this executable to convert the figure: {error}"
            ))
        })?;
        let mut convert = RunSpec::new(
            converter,
            vec![
                "internal-pdf-svg".to_owned(),
                "--input".to_owned(),
                pdf.display().to_string(),
                "--output".to_owned(),
                svg_path.display().to_string(),
            ],
            "tikz-convert".to_owned(),
            Duration::from_secs(CONVERT_TIMEOUT_SECS),
            true,
        );
        // The converter writes its SVG next to the PDF it was given.
        convert.write_paths = vec![run.path.clone()];
        let converted = runner::run_with(root, &sandbox, &convert, lock)?;
        if !converted.success {
            return Err(Error::Environment(format!(
                "converting the figure into SVG failed ({}): {}",
                describe_failure(&converted),
                last_lines(&converted.stderr_tail, 6)
            )));
        }
        let raw =
            fs::read_to_string(&svg_path).map_err(|error| Error::io(svg_path.display(), error))?;
        if raw.len() as u64 > MAX_SVG_BYTES {
            return Err(Error::Environment(format!(
                "the figure converted to {} bytes of SVG, which is more than the {} byte limit",
                raw.len(),
                MAX_SVG_BYTES
            )));
        }
        let normalised = svg::normalise(&raw)?;
        let svg_sha256 = sha256_bytes(normalised.svg.as_bytes());
        let record = CacheRecord {
            format: FORMAT,
            key: key.to_owned(),
            source_sha256: source_sha256.to_owned(),
            svg_sha256: svg_sha256.clone(),
            svg_bytes: normalised.svg.len() as u64,
            ink_colours: normalised.ink_colours,
            isolation: outcome.isolation,
            engine_version: marker.engine_version.clone(),
            font_sha256: marker.font_sha256.clone(),
            created_at: reinforce_core::Timestamp::now().to_string(),
        };
        write_cache(
            root,
            &root.path.join(CACHE_DIR),
            key,
            &normalised.svg,
            &record,
        )?;
        Ok(Rendered {
            svg: normalised.svg,
            svg_sha256,
            cached: false,
            isolation: outcome.isolation,
            engine_version: marker.engine_version.clone(),
            ink_colours: normalised.ink_colours,
            warnings,
        })
    }
}

/// The whole wrapped document: fixed preamble, neutralised primitives, body.
pub fn wrap(body: &str, font_stem: &str) -> String {
    let mut text = String::with_capacity(body.len() + 2048);
    text.push_str(
        "% Generated by reinforce-kit: the preamble is fixed, only the body is authored.\n",
    );
    text.push_str(&format!(
        "\\documentclass[border={BORDER_PT}pt]{{standalone}}\n"
    ));
    text.push_str("\\usepackage{amsmath}\n");
    text.push_str("\\usepackage{amssymb}\n");
    text.push_str("\\usepackage{xcolor}\n");
    text.push_str("\\usepackage{tikz}\n");
    for library in LIBRARIES {
        text.push_str(&format!("\\usetikzlibrary{{{library}}}\n"));
    }
    text.push_str("\\usepackage{chemfig}\n");
    text.push_str("\\usepackage{fontspec}\n");
    text.push_str("\\usepackage{xeCJK}\n");
    // Latin text is set from single OpenType files rather than the default
    // TeX font shapes: one file per family and series works at every size, so
    // `\\small` inside a picture does not need one more bundle file per size.
    text.push_str(
        "\\setmainfont{lmroman10-regular.otf}[BoldFont=lmroman10-bold.otf,\
         ItalicFont=lmroman10-italic.otf,BoldItalicFont=lmroman10-bolditalic.otf]\n",
    );
    text.push_str(
        "\\setsansfont{lmsans10-regular.otf}[BoldFont=lmsans10-bold.otf,\
         ItalicFont=lmsans10-oblique.otf,BoldItalicFont=lmsans10-boldoblique.otf]\n",
    );
    text.push_str("\\setmonofont{lmmono10-regular.otf}\n");
    text.push_str(&format!(
        "\\setCJKmainfont[Path={FONT_SUBDIR}/,Extension=.otf]{{{font_stem}}}\n"
    ));
    text.push_str("\\pagestyle{empty}\n");
    text.push_str("\\begin{document}\n");
    text.push_str("% The body may not read or write files; see BLOCKED below.\n");
    text.push_str("\\makeatletter\n");
    text.push_str(
        "\\def\\reinforcekit@blocked{\\errmessage{reinforce-kit: this command is not available \
         in a figure body}}\n",
    );
    for name in NEUTRALISED {
        text.push_str(&format!(
            "\\ifdefined\\{name}\\let\\reinforcekit@save@{name}\\{name}"
        ));
        text.push_str("\\let\\");
        text.push_str(name);
        text.push_str("\\reinforcekit@blocked\\fi\n");
    }
    text.push_str("\\makeatother\n");
    text.push_str(body);
    if !body.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("\\makeatletter\n");
    for name in NEUTRALISED {
        text.push_str(&format!(
            "\\ifdefined\\reinforcekit@save@{name}\\let\\{name}\\reinforcekit@save@{name}\\fi\n"
        ));
    }
    text.push_str("\\makeatother\n");
    text.push_str("\\end{document}\n");
    text
}

/// User-facing readers the wrapper replaces for the duration of the body.
///
/// Only these can be replaced without breaking legitimate typesetting. The
/// primitives LaTeX itself uses to load a font's `.fd` file the first time a
/// font is used — `\openin`, `\read`, `\InputIfFileExists`, `\@input` — are
/// left alone on purpose: replacing them makes every formula fail. They are
/// refused by [`check_body`] instead, which is sound because a body cannot spell
/// a control sequence it must not write: `\csname` and `\catcode` are refused,
/// and without them a name can only be written literally.
///
/// `\write`, `\openout` and `\special` also stay usable: `xcolor` issues
/// specials and LaTeX writes its own auxiliary file at the end of the document.
/// They are refused by [`check_body`] instead.
const NEUTRALISED: [&str; 12] = [
    "input",
    "include",
    "includegraphics",
    "includepdf",
    "lstinputlisting",
    "verbatiminput",
    "subfile",
    "import",
    "subimport",
    "pgfdeclareimage",
    "pgfimage",
    "pgfuseimage",
];

/// Commands a figure body may not contain. The list is refused before TeX
/// starts, so a body that tries to read a file outside the root, escape to a
/// shell or change how the wrapper is parsed never reaches the engine.
pub const BLOCKED: [&str; 33] = [
    "\\input",
    "\\include",
    "\\includeonly",
    "\\openin",
    "\\openout",
    "\\closein",
    "\\closeout",
    "\\read",
    "\\readline",
    "\\write",
    "\\immediate",
    "\\special",
    "\\catcode",
    "\\makeatletter",
    "\\makeatother",
    "\\csname",
    "\\documentclass",
    "\\usepackage",
    "\\RequirePackage",
    "\\begin{document}",
    "\\end{document}",
    "\\endinput",
    "\\directlua",
    "\\latelua",
    "\\pdfximage",
    "\\XeTeXpdffile",
    "\\includegraphics",
    "\\includepdf",
    "\\IfFileExists",
    "\\InputIfFileExists",
    "\\newwrite",
    "\\font",
    "\\pdfmapfile",
];

/// Refuses a body that tries to leave the figure environment.
///
/// This is the first of the layers described in the module docs: it gives a
/// clear error before anything runs, and it covers spellings the TeX-level
/// replacement cannot see (a `\write` inside a macro argument, for example).
pub fn check_body(body: &str) -> std::result::Result<(), String> {
    for command in BLOCKED {
        if let Some(offset) = find_command(body, command) {
            let line = body[..offset].matches('\n').count() + 1;
            return Err(format!(
                "line {line}: `{command}` is not available in a figure body. A figure is typeset \
                 in a fixed preamble: it may not read or write files, run a shell command, load a \
                 package or change how the document is parsed. Allowed TikZ libraries: {}",
                LIBRARIES.join(", ")
            ));
        }
    }
    Ok(())
}

/// Index of `command` in `body`, only where it stands as a whole control word.
fn find_command(body: &str, command: &str) -> Option<usize> {
    let mut from = 0usize;
    while let Some(offset) = body[from..].find(command) {
        let index = from + offset;
        let next = body[index + command.len()..].chars().next();
        let whole_word = match next {
            // `\includegraphics` must not be reported as `\include`, and
            // `\write18` must not be reported as `\write` at all.
            None => true,
            Some(character) => !character.is_ascii_alphabetic() && character != '@',
        };
        if whole_word {
            return Some(index);
        }
        from = index + command.len();
    }
    None
}

/// The document `tikz install` compiles to prime the offline bundle.
///
/// Priming caches every bundle file the wrapper may need, so a later render can
/// run with `--only-cached` and no network. The sample therefore has to touch
/// each feature the preamble enables: every size of the Latin families and of
/// the maths fonts (TeX picks a maths font per size, including the script and
/// scriptscript sizes a fraction needs), the AMS symbols, a TikZ picture with an
/// arrow and an aligned label, chemical structures with a ring, a chain and an
/// isotope label, and CJK text in three sizes. A figure that needs something
/// outside this set fails with a message naming the missing resource instead of
/// silently leaving it out.
pub fn primed_body() -> &'static str {
    // Maths fonts are chosen per size, so the sample is repeated at every size
    // the document classes offer; one pass only primes the fonts of that size.
    r"\def\kitsample{$\displaystyle\sum_{i=1}^{n}\frac{\frac{a}{b}}{c}\,\mathcal{A}\,\mathbf{x}\,\mathfrak{g}\,\mathrm{d}x\,\sqrt[3]{x}\,x^{y^{z}}\,\mathbb{R}\,\nleq\,\alpha_{\beta_{\gamma}}\,\oint\,\Rightarrow$}
{\tiny 小 \kitsample}{\scriptsize 小 \kitsample}{\footnotesize 小 \kitsample}{\small 小 \kitsample}{\normalsize 小 \kitsample}
{\large 大 \kitsample}{\Large 大 \kitsample}{\LARGE 大 \kitsample}{\huge 大 \kitsample}{\Huge 大 \kitsample}
\par\textbf{bold} \textit{italic} \textsf{sans} \textsf{\textbf{sans bold}} \texttt{mono} \emph{emphasis} \underline{underlined}
\par\fbox{框} \textbf{中文} \textit{中文} \textsf{無襯線}
\par\begin{tikzpicture}[>=Stealth, node distance=1.6cm]
  \node (a) at (0,0) {$\mathrm{CH_3CH_2OH}$};
  \node (b) at (3.1,0) {$\mathrm{CH_3CHO}$};
  \draw[->,thick] (a) -- node[above,align=center,font=\footnotesize]{氧化\\$\mathrm{-2H}$} (b);
  \node[right] at (5.4,0) {乙醛};
\end{tikzpicture}
\par\textcolor{blue}{\chemfig{*6(-=-(-CH_3)=-=)}}\qquad
\chemfig{-[:30]-[:-30](-[:-90]OH)-[:30]}\qquad
\chemfig{^{14}_{6}C}
\par\begin{tabular}{cc}甲 & $\Delta$\\ 乙 & $x^2$\end{tabular}
"
}

/// The record exists but was primed by another build: the bundle may be missing
/// a file this build needs, so re-priming is required rather than a render.
fn stale_install(root: &Root, marker: &Marker) -> Error {
    Error::Environment(format!(
        "the TikZ install record in {} was primed by a different kit build (primed at {}). Run \
         `reinforce-kit tikz install --yes` while online to prime the bundle for this build",
        root.path.join(CACHE_DIR).join(MARKER_FILE).display(),
        marker.primed_at
    ))
}

fn not_installed() -> Error {
    Error::Environment(format!(
        "TikZ rendering is not installed in this root: run `reinforce-kit tikz install --yes` \
         while online. It downloads the pinned Tectonic {} build and the {} font, and primes the \
         offline bundle that every later render reads",
        engine().version,
        FONT.name
    ))
}

/// What `tikz install` would download, for the consent prompt.
pub fn install_details() -> Result<Vec<String>> {
    let source = tool::platform_source(engine())?;
    Ok(vec![
        "feature: TikZ rendering (`reinforce-kit tikz render`)".to_owned(),
        format!(
            "engine: tectonic {} ({})",
            engine().version,
            engine().license
        ),
        format!("platform: {}", source.target),
        format!("engine source: {}", source.url),
        format!(
            "engine size: {} bytes ({})",
            source.size,
            crate::cli::format_bytes(source.size)
        ),
        format!(
            "font: {} ({}) {}",
            FONT.name, FONT.license, FONT.license_url
        ),
        format!("font source: {}", FONT.url),
        format!(
            "font size: {} bytes ({})",
            FONT.size,
            crate::cli::format_bytes(FONT.size)
        ),
        format!(
            "offline bundle: primed once into {BUNDLE_DIR}/ from the pinned Tectonic bundle, then \
             reused by every render"
        ),
    ])
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallOutcome {
    pub engine: String,
    pub engine_version: String,
    pub engine_target: String,
    pub engine_already_installed: bool,
    pub font: String,
    pub font_already_installed: bool,
    pub primed: bool,
    pub downloaded_bytes: u64,
    pub bundle_files: usize,
    pub bundle_bytes: u64,
    pub isolation: Isolation,
    pub primed_at: String,
}

/// Downloads the pinned engine and font and primes the offline bundle.
pub fn install(
    root: &Root,
    consent: Consent,
    policy: &HttpPolicy,
    progress: &mut dyn FnMut(&str),
) -> Result<InstallOutcome> {
    let source = tool::platform_source(engine())?;
    install_with(root, source, &FONT, consent, policy, progress)
}

/// `install` with explicit sources: the CLI always passes the compiled-in pins,
/// the tests pass their own.
#[doc(hidden)]
pub fn install_with(
    root: &Root,
    source: &PlatformSource,
    font: &FontAsset,
    consent: Consent,
    policy: &HttpPolicy,
    progress: &mut dyn FnMut(&str),
) -> Result<InstallOutcome> {
    if consent != Consent::Granted {
        return Err(Error::Usage(
            "the TikZ install was not confirmed; nothing was downloaded".to_owned(),
        ));
    }
    runner::prepare_directories(root)?;
    let engine_tool = engine();
    progress(&format!("installing tectonic {}", engine_tool.version));
    let installed = tool::install_from(root, engine_tool, source, Consent::Granted, policy)?;
    let font_installed = install_font(root, font, policy, progress)?;
    let bundle = root.path.join(BUNDLE_DIR);
    fs::create_dir_all(&bundle).map_err(|error| Error::io(bundle.display(), error))?;
    // The record names the exact inputs this root renders with; a render refuses
    // to use a root whose record and files disagree.
    let marker = marker_for(root, source, font)?;
    let engine_binary = pinned_engine(root, &marker)?;
    // A shared lock keeps `gc` out while the bundle is being filled.
    let shared = RootLock::shared(root)?;

    // Priming downloads whatever the wrapper needs and caches it under the root.
    // It is the one step that uses the network; every later render is offline.
    progress("priming the offline bundle (this uses the network once)");
    let priming_sandbox = Sandbox::redirected("priming downloads the bundle once");
    let run = runner::RunDirectory::create(root)?;
    stage_document(&run.path, &wrap(primed_body(), font.stem), font, root)?;
    let out_dir = run.path.join("out");
    let spec = RunSpec::new(
        engine_binary.clone(),
        vec![
            "--untrusted".to_owned(),
            "--keep-logs".to_owned(),
            "-o".to_owned(),
            out_dir.display().to_string(),
            run.path.join(SOURCE_FILE).display().to_string(),
        ],
        "tikz-prime".to_owned(),
        Duration::from_secs(PRIMING_TIMEOUT_SECS),
        false,
    )
    .with_env_path(BUNDLE_ENV, bundle.clone());
    let mut spec = spec;
    spec.write_paths = vec![run.path.clone()];
    let outcome = runner::run_with(root, &priming_sandbox, &spec, &shared)?;
    if !outcome.success {
        return Err(Error::Environment(format!(
            "priming the offline bundle failed ({}): {}",
            describe_failure(&outcome),
            last_lines(&outcome.stderr_tail, 8)
        )));
    }

    // Prove that the primed bundle really is enough: the same document must
    // compile with `--only-cached` inside the offline sandbox.
    progress("checking that the primed bundle renders offline");
    let verify_sandbox = Sandbox::detect(root);
    let verify_run = runner::RunDirectory::create(root)?;
    stage_document(
        &verify_run.path,
        &wrap(primed_body(), font.stem),
        font,
        root,
    )?;
    let verify_out = verify_run.path.join("out");
    let verify_spec = RunSpec::new(
        engine_binary,
        vec![
            "--untrusted".to_owned(),
            "--only-cached".to_owned(),
            "--keep-logs".to_owned(),
            "-o".to_owned(),
            verify_out.display().to_string(),
            verify_run.path.join(SOURCE_FILE).display().to_string(),
        ],
        "tikz-prime-verify".to_owned(),
        Duration::from_secs(PRIMING_TIMEOUT_SECS),
        true,
    )
    .with_env_path(BUNDLE_ENV, bundle.clone());
    let mut verify_spec = verify_spec;
    verify_spec.write_paths = vec![verify_run.path.clone()];
    let verified = runner::run_with(root, &verify_sandbox, &verify_spec, &shared)?;
    if !verified.success {
        return Err(Error::Environment(format!(
            "the primed bundle does not render offline ({}): {}. The install did not complete; \
             run `reinforce-kit tikz install --yes` again while online",
            describe_failure(&verified),
            last_lines(&verified.stderr_tail, 8)
        )));
    }

    write_marker(root, &marker)?;
    let (bundle_files, bundle_bytes) = measure(&bundle)?;
    let font_bytes = if font_installed { 0 } else { font.size };
    Ok(InstallOutcome {
        engine: engine_tool.name.to_owned(),
        engine_version: engine_tool.version.to_owned(),
        engine_target: source.target.to_owned(),
        engine_already_installed: installed.already_installed,
        font: format!("{} {}", font.name, font.file),
        font_already_installed: font_installed,
        primed: true,
        downloaded_bytes: if installed.already_installed {
            font_bytes
        } else {
            installed.bytes + font_bytes
        },
        bundle_files,
        bundle_bytes,
        isolation: verified.isolation,
        primed_at: marker.primed_at,
    })
}

fn stage_document(run: &Path, document_text: &str, font: &FontAsset, root: &Root) -> Result<()> {
    let source = run.join(SOURCE_FILE);
    fs::write(&source, document_text).map_err(|error| Error::io(source.display(), error))?;
    let fonts = run.join(FONT_SUBDIR);
    fs::create_dir_all(&fonts).map_err(|error| Error::io(fonts.display(), error))?;
    let installed = font_path_of(root, font)?;
    fs::copy(&installed, fonts.join(font.file))
        .map_err(|error| Error::io(installed.display(), error))?;
    let out = run.join("out");
    fs::create_dir_all(&out).map_err(|error| Error::io(out.display(), error))?;
    Ok(())
}

/// Downloads the font once, or reports that the verified copy is already there.
fn install_font(
    root: &Root,
    font: &FontAsset,
    policy: &HttpPolicy,
    progress: &mut dyn FnMut(&str),
) -> Result<bool> {
    let destination = root.path.join(FONT_DIR).join(font.file);
    if verified_file(&destination, font.size, font.sha256)? {
        return Ok(true);
    }
    progress(&format!("downloading {}", font.name));
    let temporary = destination.with_file_name(format!(
        "{}.{}-{}.part",
        font.file,
        std::process::id(),
        document::unique_nanos()
    ));
    let result = fetch::fetch_file(
        &Download {
            url: font.url.to_owned(),
            sha256: font.sha256.to_owned(),
            size: font.size,
        },
        &temporary,
        policy,
    );
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
    }
    fs::rename(&temporary, &destination).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        Error::io(destination.display(), error)
    })?;
    Ok(false)
}

/// The recorded facts for this root and these pins, without touching the disk
/// beyond what it must verify.
fn marker_for(root: &Root, source: &PlatformSource, font: &FontAsset) -> Result<Marker> {
    // The font must already be installed here: `install_with` downloads it
    // before it asks for the marker.
    let font_path = root.path.join(FONT_DIR).join(font.file);
    require_verified(&font_path, font.size, font.sha256)?;
    Ok(Marker {
        format: FORMAT,
        kit_version: env!("CARGO_PKG_VERSION").to_owned(),
        engine: engine().name.to_owned(),
        engine_version: engine().version.to_owned(),
        engine_target: source.target.to_owned(),
        engine_archive_sha256: source.sha256.to_owned(),
        font_file: font.file.to_owned(),
        font_stem: font.stem.to_owned(),
        font_sha256: font.sha256.to_owned(),
        font_bytes: font.size,
        prime_sha256: prime_document_sha256(font.stem),
        primed_at: reinforce_core::Timestamp::now().to_string(),
    })
}

/// SHA-256 of the document `tikz install` compiles, in the spelling this build
/// would compile today.
fn prime_document_sha256(font_stem: &str) -> String {
    sha256_bytes(wrap(primed_body(), font_stem).as_bytes())
}

/// Whether a recorded install was primed by this build.
fn marker_is_current(marker: &Marker) -> bool {
    marker.format == FORMAT && marker.prime_sha256 == prime_document_sha256(&marker.font_stem)
}

fn read_marker(root: &Root) -> Result<Option<Marker>> {
    let path = root.path.join(CACHE_DIR).join(MARKER_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    let marker: Marker = toml::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a valid TikZ install record: {error}. Run `reinforce-kit tikz install --yes`",
            path.display()
        ))
    })?;
    if marker.font_file.contains('/') || marker.font_file.contains('\\') || marker.font_file == ".."
    {
        return Err(Error::Environment(format!(
            "{} records an unusable font file `{}`; run `reinforce-kit tikz install --yes`",
            path.display(),
            marker.font_file
        )));
    }
    Ok(Some(marker))
}

fn write_marker(root: &Root, marker: &Marker) -> Result<()> {
    let directory = root.path.join(CACHE_DIR);
    fs::create_dir_all(&directory).map_err(|error| Error::io(directory.display(), error))?;
    let text = toml::to_string_pretty(marker).map_err(|error| {
        Error::Environment(format!("cannot serialize the install record: {error}"))
    })?;
    crate::config::write_atomic(&directory.join(MARKER_FILE), text.as_bytes())
}

/// The verified font file this root renders with.
fn font_path(root: &Root, marker: &Marker) -> Result<PathBuf> {
    let path = root.path.join(FONT_DIR).join(&marker.font_file);
    require_verified(&path, marker.font_bytes, &marker.font_sha256)?;
    Ok(path)
}

fn font_path_of(root: &Root, font: &FontAsset) -> Result<PathBuf> {
    let path = root.path.join(FONT_DIR).join(font.file);
    require_verified(&path, font.size, font.sha256)?;
    Ok(path)
}

fn require_verified(path: &Path, size: u64, sha256: &str) -> Result<()> {
    if verified_file(path, size, sha256)? {
        Ok(())
    } else {
        Err(Error::Environment(format!(
            "{} is missing or damaged; run `reinforce-kit tikz install --yes` to restore it",
            path.display()
        )))
    }
}

/// The installed engine binary for the pinned version, after re-hashing every
/// file of the installation it came from.
///
/// `tool::verify` is deliberate rather than `tool::verify_pinned`: the latter
/// also insists that the installation record names this platform's pinned
/// archive, which would refuse an installation a user rebuilt themselves. What
/// a render needs is an unmodified 0.17.0 build, and the install record already
/// names the archive that render's cache key was computed from.
fn pinned_engine(root: &Root, marker: &Marker) -> Result<PathBuf> {
    let tool = engine();
    if marker.engine != tool.name || marker.engine_version != tool.version {
        return Err(Error::Environment(format!(
            "the installed TikZ engine is {} {} but this build pins {} {}; run \
             `reinforce-kit tikz install --yes`",
            marker.engine, marker.engine_version, tool.name, tool.version
        )));
    }
    let report = tool::verify(root, tool)?;
    if !report.ok() {
        return Err(Error::Environment(format!(
            "the pinned {} {} installation does not verify: {}. Run `reinforce-kit tikz install \
             --yes` (or `reinforce-kit tool install {} --yes`) while online",
            tool.name,
            tool.version,
            report.problems.join("; "),
            tool.name
        )));
    }
    runner::pinned_binary(root, tool)
}

/// Whether the file matches its recorded size and hash. A file that exists but
/// does not match is removed, so a damaged download is never reused.
fn verified_file(path: &Path, size: u64, sha256: &str) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    if platform::is_link_like(&metadata) || !metadata.is_file() {
        return Err(Error::Environment(format!(
            "{} is not a regular file; refusing to reuse it",
            path.display()
        )));
    }
    if metadata.len() == size && sha256_path(path)? == sha256.to_ascii_lowercase() {
        return Ok(true);
    }
    fs::remove_file(path).map_err(|error| Error::io(path.display(), error))?;
    Ok(false)
}

fn cache_key(source_sha256: &str, marker: &Marker) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"reinforce-kit tikz\0");
    hasher.update(FORMAT.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(source_sha256.as_bytes());
    hasher.update(b"\0");
    hasher.update(marker.engine.as_bytes());
    hasher.update(b"\0");
    hasher.update(marker.engine_version.as_bytes());
    hasher.update(b"\0");
    hasher.update(marker.engine_target.as_bytes());
    hasher.update(b"\0");
    hasher.update(marker.engine_archive_sha256.as_bytes());
    hasher.update(b"\0");
    hasher.update(marker.font_sha256.as_bytes());
    hex(hasher.finalize())
}

fn read_cache(
    root: &Root,
    directory: &Path,
    key: &str,
    source_sha256: &str,
    marker: &Marker,
) -> Result<Option<Rendered>> {
    let record_path = directory.join(RECORD_FILE);
    let text = match fs::read_to_string(&record_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::io(record_path.display(), error)),
    };
    let record: CacheRecord = match toml::from_str(&text) {
        Ok(record) => record,
        Err(_) => {
            gc::remove_tree(root, directory)?;
            return Ok(None);
        }
    };
    let fresh = record.format == FORMAT
        && record.key == key
        && record.source_sha256 == source_sha256
        && record.engine_version == marker.engine_version
        && record.font_sha256 == marker.font_sha256;
    if !fresh {
        gc::remove_tree(root, directory)?;
        return Ok(None);
    }
    let svg_path = directory.join(SVG_FILE);
    let svg = match fs::read_to_string(&svg_path) {
        Ok(svg) => svg,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            gc::remove_tree(root, directory)?;
            return Ok(None);
        }
        Err(error) => return Err(Error::io(svg_path.display(), error)),
    };
    if svg.len() as u64 != record.svg_bytes || sha256_bytes(svg.as_bytes()) != record.svg_sha256 {
        gc::remove_tree(root, directory)?;
        return Ok(None);
    }
    Ok(Some(Rendered {
        svg,
        svg_sha256: record.svg_sha256,
        cached: true,
        isolation: record.isolation,
        engine_version: record.engine_version,
        ink_colours: record.ink_colours,
        warnings: Vec::new(),
    }))
}

fn write_cache(
    root: &Root,
    cache: &Path,
    key: &str,
    svg_text: &str,
    record: &CacheRecord,
) -> Result<()> {
    fs::create_dir_all(cache).map_err(|error| Error::io(cache.display(), error))?;
    document::require_real_directory(cache, "the figure cache directory")?;
    let staging = cache.join(format!(
        ".staging-{}-{}",
        std::process::id(),
        document::unique_nanos()
    ));
    let result = (|| -> Result<()> {
        fs::create_dir_all(&staging).map_err(|error| Error::io(staging.display(), error))?;
        fs::write(staging.join(SVG_FILE), svg_text)
            .map_err(|error| Error::io(staging.join(SVG_FILE).display(), error))?;
        let text = toml::to_string_pretty(record).map_err(|error| {
            Error::Environment(format!("cannot serialize the figure cache: {error}"))
        })?;
        fs::write(staging.join(RECORD_FILE), text)
            .map_err(|error| Error::io(staging.join(RECORD_FILE).display(), error))?;
        let destination = cache.join(key);
        if destination.exists() || fs::symlink_metadata(&destination).is_ok() {
            gc::remove_tree(root, &destination)?;
        }
        fs::rename(&staging, &destination).map_err(|error| {
            Error::Environment(format!(
                "cannot move the figure cache into {}: {error}",
                destination.display()
            ))
        })
    })();
    if result.is_err() {
        let _ = gc::remove_tree(root, &staging);
    }
    result
}

/// Writes the SVG into the workspace, replacing an existing file atomically and
/// never following a link out of the workspace.
fn write_output(path: &Path, bytes: &[u8]) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if platform::is_link_like(&metadata) => {
            return Err(Error::Environment(format!(
                "refusing to write {}: it is a symbolic link, and the SVG must stay inside the \
                 workspace",
                path.display()
            )));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(Error::Environment(format!(
                "refusing to write {}: it exists and is not a file",
                path.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::io(path.display(), error)),
    }
    crate::config::write_atomic(path, bytes)
}

/// The figure body, which must be a regular file inside the workspace.
fn resolve_source(root: &Path, given: &Path) -> Result<PathBuf> {
    let absolute = if given.is_absolute() {
        given.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| Error::io(".", error))?
            .join(given)
    };
    let canonical =
        platform::canonicalize(&absolute).map_err(|error| Error::io(absolute.display(), error))?;
    if !workspace::is_inside(root, &canonical) {
        return Err(Error::Usage(format!(
            "{} is outside the workspace {}; a figure body must live inside the workspace",
            absolute.display(),
            root.display()
        )));
    }
    let metadata =
        fs::metadata(&canonical).map_err(|error| Error::io(canonical.display(), error))?;
    if !metadata.is_file() {
        return Err(Error::Usage(format!(
            "{} is not a file",
            canonical.display()
        )));
    }
    if metadata.len() > MAX_SOURCE_BYTES {
        return Err(Error::Usage(format!(
            "{} is {} bytes; a figure body may be at most {} bytes",
            canonical.display(),
            metadata.len(),
            MAX_SOURCE_BYTES
        )));
    }
    let extension = canonical
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(extension.as_str(), "tex" | "tikz") {
        return Err(Error::Usage(format!(
            "{} is not a .tex or .tikz figure body",
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// Where the SVG goes: `--out`, or `assets/<stem>.svg`, always inside the
/// workspace.
fn resolve_output(root: &Path, given: Option<&PathBuf>, source: &Path) -> Result<PathBuf> {
    let candidate = match given {
        Some(path) => {
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|error| Error::io(".", error))?
                    .join(path)
            };
            let name = absolute.file_name().ok_or_else(|| {
                Error::Usage(format!("{} does not name an SVG file", absolute.display()))
            })?;
            if !name
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".svg")
            {
                return Err(Error::Usage(format!(
                    "{} does not end in .svg",
                    absolute.display()
                )));
            }
            let parent = absolute
                .parent()
                .ok_or_else(|| Error::Usage(format!("{} has no directory", absolute.display())))?;
            fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
            let canonical_parent = platform::canonicalize(parent)
                .map_err(|error| Error::io(parent.display(), error))?;
            if !workspace::is_inside(root, &canonical_parent) {
                return Err(Error::Usage(format!(
                    "{} is outside the workspace {}; a rendered figure must be written inside the \
                     workspace",
                    absolute.display(),
                    root.display()
                )));
            }
            canonical_parent.join(name)
        }
        None => {
            let stem = source
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "figure".to_owned());
            let assets = root.join(workspace::ASSETS_DIR);
            fs::create_dir_all(&assets).map_err(|error| Error::io(assets.display(), error))?;
            let canonical = platform::canonicalize(&assets)
                .map_err(|error| Error::io(assets.display(), error))?;
            if !workspace::is_inside(root, &canonical) {
                return Err(Error::Environment(format!(
                    "{} is outside the workspace {}",
                    assets.display(),
                    root.display()
                )));
            }
            canonical.join(format!("{stem}.svg"))
        }
    };
    Ok(candidate)
}

/// What `tikz status` reports. Never downloads and never starts a process.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub ready: bool,
    pub engine: String,
    pub engine_version: String,
    pub engine_installed: bool,
    pub engine_verified: bool,
    pub engine_target: Option<String>,
    pub font: String,
    /// The file the install record names, or the compiled-in pin.
    pub font_file: String,
    pub font_installed: bool,
    pub bundle_files: usize,
    pub bundle_bytes: u64,
    pub cache_entries: usize,
    pub cache_bytes: u64,
    pub primed_at: Option<String>,
    pub problems: Vec<String>,
}

pub fn status(root: &Root) -> Status {
    let tool = engine();
    let mut problems = Vec::new();
    let verification = tool::verify(root, tool);
    let (engine_installed, engine_verified, engine_target) = match verification {
        Ok(report) => {
            if report.installed {
                problems.extend(report.problems.iter().cloned());
            }
            (
                report.installed,
                report.ok(),
                tool::read_installed_record(root, tool)
                    .ok()
                    .flatten()
                    .map(|record| record.target),
            )
        }
        Err(error) => {
            problems.push(error.to_string());
            (false, false, None)
        }
    };
    let marker = read_marker(root).unwrap_or(None);
    let current = marker.as_ref().is_some_and(marker_is_current);
    // A record names the font this root renders with; without one the compiled-in
    // pin is what an install would download.
    let (font_file, font_bytes, font_sha256) = match &marker {
        Some(marker) => (
            marker.font_file.clone(),
            marker.font_bytes,
            marker.font_sha256.clone(),
        ),
        None => (FONT.file.to_owned(), FONT.size, FONT.sha256.to_owned()),
    };
    let font_path = root.path.join(FONT_DIR).join(&font_file);
    let font_installed = verified_file(&font_path, font_bytes, &font_sha256).unwrap_or(false);
    if !font_installed {
        problems.push(format!(
            "{font_file} is not installed: run `reinforce-kit tikz install --yes`"
        ));
    }
    if marker.is_none() {
        problems.push(
            "the offline bundle is not primed: run `reinforce-kit tikz install --yes`".to_owned(),
        );
    } else if !current {
        problems.push(
            "the offline bundle was primed by a different kit build: run `reinforce-kit tikz install --yes`"
                .to_owned(),
        );
    }
    let bundle = root.path.join(BUNDLE_DIR);
    let (bundle_files, bundle_bytes) = measure(&bundle).unwrap_or((0, 0));
    let cache = root.path.join(CACHE_DIR);
    let (cache_entries, cache_bytes) = match fs::read_dir(&cache) {
        Ok(entries) => {
            let mut count = 0usize;
            let mut bytes = 0u64;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || name == MARKER_FILE {
                    continue;
                }
                if let Ok((files, size)) = measure(&entry.path()) {
                    let _ = files;
                    count += 1;
                    bytes += size;
                }
            }
            (count, bytes)
        }
        Err(_) => (0, 0),
    };
    Status {
        ready: problems.is_empty(),
        engine: tool.name.to_owned(),
        engine_version: tool.version.to_owned(),
        engine_installed,
        engine_verified,
        engine_target,
        font: FONT.name.to_owned(),
        font_file,
        font_installed,
        bundle_files,
        bundle_bytes,
        cache_entries,
        cache_bytes,
        primed_at: marker.map(|marker| marker.primed_at),
        problems,
    }
}

/// Files and bytes below `directory`, never following links.
fn measure(directory: &Path) -> Result<(usize, u64)> {
    fn walk(directory: &Path, depth: usize, files: &mut usize, bytes: &mut u64) -> Result<()> {
        if depth > 32 {
            return Ok(());
        }
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::io(directory.display(), error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| Error::io(directory.display(), error))?;
            let path = entry.path();
            let metadata =
                fs::symlink_metadata(&path).map_err(|error| Error::io(path.display(), error))?;
            if platform::is_link_like(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                walk(&path, depth + 1, files, bytes)?;
                continue;
            }
            *files += 1;
            *bytes += metadata.len();
        }
        Ok(())
    }
    let mut files = 0usize;
    let mut bytes = 0u64;
    walk(directory, 0, &mut files, &mut bytes)?;
    Ok((files, bytes))
}

fn describe_failure(outcome: &runner::RunOutcome) -> String {
    if outcome.output_limit_exceeded {
        return "it produced more output than the limit allows".to_owned();
    }
    if outcome.cancelled {
        return "it was cancelled".to_owned();
    }
    match outcome.exit_code {
        Some(code) => format!("exit code {code}"),
        None => "it was terminated by a signal".to_owned(),
    }
}

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return "no diagnostic output".to_owned();
    }
    let start = lines.len().saturating_sub(count);
    lines[start..].join(" | ")
}

/// Warnings for glyphs the font could not represent. A missing CJK glyph would
/// otherwise become an invisible gap in the figure.
fn missing_glyphs(log: &str) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    for line in log.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Missing character: There is no ") else {
            continue;
        };
        if missing.len() == 5 {
            missing.push("further missing-glyph warnings were omitted".to_owned());
            break;
        }
        missing.push(format!("a character is missing from the font: {rest}"));
    }
    if missing.is_empty() {
        Vec::new()
    } else {
        let mut warnings = vec![
            "the typesetting log reports characters the CJK font does not contain; the figure is \
             written, but those glyphs are blank"
                .to_owned(),
        ];
        warnings.extend(missing);
        warnings
    }
}

/// A hint for the two failures a figure realistically hits: a TeX resource the
/// primed bundle does not have, and a refusal by the sandbox. Both are named
/// instead of being reported as a bare engine error.
fn failure_hint(captured: &str) -> Option<String> {
    const MISSING_RESOURCE: [&str; 6] = [
        "not loadable",
        "cannot be found",
        "Could not locate",
        "Metric (TFM) file",
        "file not found",
        "not found.",
    ];
    if MISSING_RESOURCE
        .iter()
        .any(|marker| captured.contains(marker))
    {
        return Some(
            "the offline bundle does not contain every TeX file this figure needs. Run \
             `reinforce-kit tikz install --yes` while online and render again"
                .to_owned(),
        );
    }
    if captured.contains("Operation not permitted") {
        return Some(
            "the sandbox refused an operation. A render may only write its own run directory and \
             may not reach the network; if the figure needs nothing outside them, report this \
             with the log line above"
                .to_owned(),
        );
    }
    None
}

/// Warnings for font shapes TikZ could not find, which is how a bold or italic
/// CJK run ends up invisible in the difference it should make.
fn undefined_shapes(log: &str) -> Vec<String> {
    let mut shapes: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(rest) = line.trim().strip_prefix("LaTeX Font Warning: Font shape `") else {
            continue;
        };
        let Some(end) = rest.find('\'') else {
            continue;
        };
        let shape = &rest[..end];
        if shapes.iter().any(|known| known == shape) {
            continue;
        }
        if shapes.len() == 3 {
            shapes.push("further undefined font shapes were omitted".to_owned());
            break;
        }
        shapes.push(shape.to_owned());
    }
    if shapes.is_empty() {
        return Vec::new();
    }
    let mut warnings = vec![
        "the typesetting log reports font shapes that are not installed; text in them falls back \
         to the regular face instead of the requested weight or slant"
            .to_owned(),
    ];
    warnings.extend(
        shapes
            .into_iter()
            .map(|shape| format!("font shape `{shape}`")),
    );
    warnings
}

fn oversized_figure(log: &str) -> Vec<String> {
    if log.contains("Overfull \\hbox") {
        vec![
            "the figure is wider than its page; check the bounding box for clipped content"
                .to_owned(),
        ]
    } else {
        Vec::new()
    }
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes))
}

fn sha256_path(path: &Path) -> Result<String> {
    let bytes = fs::read(path).map_err(|error| Error::io(path.display(), error))?;
    Ok(sha256_bytes(&bytes))
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    let digest = digest.as_ref();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_figure_body_is_accepted() {
        let body = "\\begin{tikzpicture}[>=Stealth]\n  \\draw[->] (0,0) -- (1,1);\n  \\node at (0,0) {$\\frac{1}{2}$ 中文};\n\\end{tikzpicture}\n\\chemfig{H_3C-CH_3}\n";
        check_body(body).expect("a figure body");
    }

    #[test]
    fn every_blocked_command_is_refused_with_its_line() {
        for command in BLOCKED {
            let body = format!("\\begin{{tikzpicture}}\n  {command}{{x}}\n\\end{{tikzpicture}}\n");
            let error = check_body(&body).expect_err("must be refused");
            assert!(error.contains("line 2"), "{command}: {error}");
            assert!(error.contains("figure body"), "{command}: {error}");
        }
    }

    #[test]
    fn a_command_that_only_starts_like_a_blocked_one_is_allowed() {
        // `\includegraphics` is blocked, `\includegraphicsX` is not a command
        // name TeX would see as blocked; the check must not report a substring.
        check_body("\\node at (0,0) {\\inputX};").expect("not a blocked command");
        check_body("\\node at (0,0) {\\fontseries};").expect("not a blocked command");
    }

    #[test]
    fn the_wrapper_loads_every_library_and_neutralises_reads() {
        let text = wrap("\\chemfig{CH_4}\n", "TestFont");
        for library in LIBRARIES {
            assert!(
                text.contains(&format!("\\usetikzlibrary{{{library}}}")),
                "missing {library}"
            );
        }
        assert!(text.contains("\\setCJKmainfont[Path=fonts/,Extension=.otf]{TestFont}"));
        assert!(text.contains("\\let\\input\\reinforcekit@blocked"));
        assert!(text.contains("\\let\\input\\reinforcekit@save@input"));
        assert!(text.trim_end().ends_with("\\end{document}"));
        // The body sits between the neutralised primitives and their restore.
        let body_at = text.find("\\chemfig{CH_4}").expect("the body");
        let neutralise_at = text
            .find("\\let\\input\\reinforcekit@blocked")
            .expect("block");
        assert!(body_at > neutralise_at);
        assert!(text[body_at..].contains("\\let\\input\\reinforcekit@save@input"));
    }

    #[test]
    fn the_cache_key_covers_every_pinned_input() {
        let marker = Marker {
            format: FORMAT,
            kit_version: "0.0.0".to_owned(),
            engine: "tectonic".to_owned(),
            engine_version: "0.17.0".to_owned(),
            engine_target: "aarch64-apple-darwin".to_owned(),
            engine_archive_sha256: "aa".repeat(32),
            font_file: FONT.file.to_owned(),
            font_stem: FONT.stem.to_owned(),
            font_sha256: FONT.sha256.to_owned(),
            font_bytes: FONT.size,
            prime_sha256: prime_document_sha256(FONT.stem),
            primed_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let base = cache_key("bb", &marker);
        assert_eq!(base, cache_key("bb", &marker));
        assert_ne!(base, cache_key("cc", &marker));
        let mut other_engine = marker.clone();
        other_engine.engine_version = "0.17.1".to_owned();
        assert_ne!(base, cache_key("bb", &other_engine));
        let mut other_font = marker.clone();
        other_font.font_sha256 = "dd".repeat(32);
        assert_ne!(base, cache_key("bb", &other_font));
        assert_ne!(base, cache_key("bb", &other_engine));
    }

    #[test]
    fn missing_glyph_warnings_are_reported_once_per_character() {
        let log = "Missing character: There is no 籤 (U+7C64) in font [x]/OT;\n\
                   Missing character: There is no 龘 (U+9F98) in font [x]/OT;\n";
        let warnings = missing_glyphs(log);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].contains("does not contain"));
        assert!(missing_glyphs("nothing to see").is_empty());
    }
}
