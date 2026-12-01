//! `reinforce-kit parse`: one source file, one engine, chunked and cached.
//!
//! Parsing is split into page ranges (40 pages by default). Each finished range
//! is written to `cache/parse/<engine>/<key>/` with its images and a SHA-256 of
//! its payload, so an interrupted run only parses the missing ranges and a later
//! run with the same source, engine version, lock, models and parameters reuses
//! all of them. Anything that changes the output (source hash, page range,
//! engine version, model or lock digest, parameters) changes the key, so stale
//! results are never mixed in.
//!
//! The finished document replaces `parsed/<source>/` atomically: it is staged
//! next to the destination, the previous directory is moved aside, the new one
//! renamed into place, and only then is the previous one removed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::document::{self, Chunk, Document, EngineInfo, Page, Product, Source};
use crate::engine::{self, Descriptor, PageRange, ParseJob};
use crate::error::{Error, Result};
use crate::lock::RootLock;
use crate::manifest::Workspace;
use crate::platform;
use crate::root::Root;
use crate::runner;
use crate::sandbox::{Isolation, Sandbox};
use crate::workspace;

/// Chunk records inside `cache/parse/`.
const CACHE_FORMAT: u32 = 1;

pub struct ParseRequest {
    /// Workspace directory.
    pub workspace: PathBuf,
    /// Source file as given on the command line.
    pub source: PathBuf,
    pub engine: String,
    pub parameters: BTreeMap<String, String>,
    pub chunk_pages: u32,
    pub force: bool,
    pub allow_redirected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParseReport {
    pub source: String,
    pub sha256: String,
    pub engine: String,
    pub engine_version: String,
    pub parameters: BTreeMap<String, String>,
    pub page_count: u32,
    pub chunks: usize,
    pub parsed_chunks: usize,
    pub cached_chunks: usize,
    pub needs_ocr_pages: Vec<u32>,
    pub output: String,
    pub images: usize,
    pub isolation: Isolation,
    pub duration_ms: u64,
}

impl ParseReport {
    /// True when every page produced text. A document where every page still
    /// needs OCR is written but reported as incomplete, never as a success.
    pub fn ok(&self) -> bool {
        self.needs_ocr_pages.len() != self.page_count as usize
    }
}

pub fn parse(request: &ParseRequest, progress: &mut dyn FnMut(&str)) -> Result<ParseReport> {
    let started = Instant::now();
    let workspace = Workspace::open(&request.workspace)?;
    let descriptor = engine::descriptor(&request.engine).ok_or_else(|| {
        Error::Usage(format!(
            "unknown engine `{}`; engines in this build: {}",
            request.engine,
            engine::NAMES.join(", ")
        ))
    })?;
    let engine = engine::find(&request.engine)
        .ok_or_else(|| Error::Usage(format!("unknown engine `{}`", request.engine)))?;
    if request.engine == "text-layer" && !request.parameters.is_empty() {
        return Err(Error::Usage(
            "`text-layer` accepts no parameters in this build".to_owned(),
        ));
    }
    let source = resolve_source(&workspace.root, &request.source)?;
    let metadata = fs::metadata(&source).map_err(|error| Error::io(source.display(), error))?;
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if extension != "pdf" {
        return Err(Error::Usage(format!(
            "{} is not a PDF; this build parses PDF sources only",
            source.display()
        )));
    }
    if metadata.len() > crate::engine::text_layer::MAX_SOURCE_BYTES {
        return Err(Error::Environment(format!(
            "{} is {} bytes; the parser refuses sources above {} bytes",
            source.display(),
            metadata.len(),
            crate::engine::text_layer::MAX_SOURCE_BYTES
        )));
    }

    let root = Root::open()?;
    // Hold the shared lock for the whole command: gc must not empty the cache
    // between verification and the final document. The runner takes its own
    // shared lock for each child, which shared locks allow.
    let _lock = RootLock::shared(&root)?;
    let sandbox = Sandbox::detect(&root);
    if sandbox.isolation() != Isolation::Sandboxed && !request.allow_redirected {
        return Err(Error::Environment(format!(
            "parsing is offline and requires a working sandbox, but this machine is at isolation `{}`: {}. Install bubblewrap, or pass --allow-redirected to parse with only the environment redirected (the level is recorded in the document)",
            sandbox.isolation().as_str(),
            sandbox.reason()
        )));
    }
    let verification = engine.verify(&root);
    if !verification.ready {
        return Err(Error::Environment(format!(
            "the `{}` engine is not ready: {}",
            descriptor.name,
            verification.problems.join("; ")
        )));
    }
    let inputs_sha256 = engine.inputs_sha256(&root)?;
    let source_sha256 = engine::sha256_file(&source)?;
    progress(&format!(
        "reading the page tree of {}",
        workspace::display_path(&workspace.root, &source)
    ));
    let page_count = crate::engine::text_layer::page_count(&root, &sandbox, &source)?;
    let ranges = engine::ranges(page_count, request.chunk_pages)?;
    let parameters_digest = engine::parameters_digest(&request.parameters);

    let cache = root.path.join("cache").join("parse").join(descriptor.name);
    fs::create_dir_all(&cache).map_err(|error| Error::io(cache.display(), error))?;

    let mut cached_chunks = 0usize;
    let mut parsed_chunks = 0usize;
    let mut collected: Vec<CollectedChunk> = Vec::with_capacity(ranges.len());
    for range in &ranges {
        if runner::interrupted() {
            return Err(Error::Environment(format!(
                "parsing was interrupted; {parsed_chunks} chunk(s) were recorded and the next run continues with the missing ones"
            )));
        }
        let identity = ChunkIdentity {
            source_sha256: &source_sha256,
            descriptor,
            inputs_sha256: &inputs_sha256,
            parameters_digest: &parameters_digest,
            range: *range,
        };
        let key = identity.key();
        let mut entry = if request.force {
            None
        } else {
            read_chunk(&cache, &key, &identity)?
        };
        if let Some(entry) = entry.take() {
            progress(&format!("pages {}: cached", range.label()));
            cached_chunks += 1;
            collected.push(entry);
            continue;
        }
        progress(&format!(
            "pages {}: parsing with {}",
            range.label(),
            descriptor.name
        ));
        let job = ParseJob {
            root: &root,
            source: &source,
            parameters: &request.parameters,
            sandbox: &sandbox,
            inputs_sha256: &inputs_sha256,
        };
        let chunk = engine.parse(&job, *range)?;
        validate_chunk(&chunk, *range)?;
        ensure_source_unchanged(&source, &source_sha256)?;
        write_chunk(&cache, &key, &identity, &chunk)?;
        parsed_chunks += 1;
        let images = chunk
            .images
            .iter()
            .map(|image| CachedImageFile {
                name: image.name.clone(),
                path: cache.join(&key).join("images").join(&image.name),
            })
            .collect();
        collected.push(CollectedChunk {
            isolation: chunk.isolation,
            pages: chunk.pages,
            images,
            warnings: chunk.warnings,
        });
    }

    let mut pages: Vec<Page> = Vec::with_capacity(page_count as usize);
    let mut images: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut isolation = Isolation::Sandboxed;
    for chunk in &collected {
        warnings.extend(chunk.warnings.iter().cloned());
        isolation = weakest(isolation, chunk.isolation);
        for page in &chunk.pages {
            pages.push(page.clone());
        }
        for image in &chunk.images {
            let relative = format!("{}/{}", document::IMAGE_DIR, image.name);
            if images
                .insert(relative.clone(), image.path.clone())
                .is_some()
            {
                return Err(Error::Environment(format!(
                    "two chunks produced the same image name `{}`; the document would overwrite one",
                    image.name
                )));
            }
        }
    }
    pages.sort_by_key(|page| page.page);
    let needs_ocr_pages: Vec<u32> = pages
        .iter()
        .filter(|page| page.needs_ocr)
        .map(|page| page.page)
        .collect();
    let document = Document {
        format: document::FORMAT,
        source: Source {
            path: workspace::display_path(&workspace.root, &source),
            sha256: source_sha256.clone(),
            bytes: metadata.len(),
        },
        engine: EngineInfo {
            name: descriptor.name.to_owned(),
            version: descriptor.version.to_owned(),
            parameters: request.parameters.clone(),
            isolation,
        },
        created_at: reinforce_core::Timestamp::now().to_string(),
        page_count,
        complete: needs_ocr_pages.is_empty(),
        warnings,
        pages,
    };
    document.validate()?;

    let key = document_key(&source)?;
    let parsed_dir = workspace.root.join(workspace::PARSED_DIR);
    fs::create_dir_all(&parsed_dir).map_err(|error| Error::io(parsed_dir.display(), error))?;
    document::require_real_directory(&parsed_dir, "the parsed/ directory")?;
    let destination = parsed_dir.join(&key);
    document::require_real_directory(&destination, "the document directory")?;
    check_existing_source(&destination, &document.source.path, request.force)?;
    let mut staging = document::Staging::create(&parsed_dir, &key)?;
    let product = Product {
        document,
        images: images.into_iter().collect(),
    };
    ensure_source_unchanged(&source, &source_sha256)?;
    product.write(&staging.path)?;
    document::replace_directory(&destination, &staging.path)?;
    staging.keep();

    Ok(ParseReport {
        source: product.document.source.path.clone(),
        sha256: source_sha256,
        engine: descriptor.name.to_owned(),
        engine_version: descriptor.version.to_owned(),
        parameters: request.parameters.clone(),
        page_count,
        chunks: ranges.len(),
        parsed_chunks,
        cached_chunks,
        needs_ocr_pages,
        output: workspace::display_path(
            &workspace.root,
            &destination.join(document::DOCUMENT_FILE),
        ),
        images: product.images.len(),
        isolation,
        duration_ms: document::elapsed_ms(started),
    })
}

/// One chunk of the final document, either from the cache or freshly parsed.
struct CollectedChunk {
    isolation: Isolation,
    pages: Vec<Page>,
    images: Vec<CachedImageFile>,
    warnings: Vec<document::Warning>,
}

/// An image already written into the chunk cache.
struct CachedImageFile {
    name: String,
    path: PathBuf,
}

/// Everything that shapes one chunk's output, and therefore its cache key.
struct ChunkIdentity<'a> {
    source_sha256: &'a str,
    descriptor: &'a Descriptor,
    inputs_sha256: &'a str,
    parameters_digest: &'a str,
    range: PageRange,
}

impl ChunkIdentity<'_> {
    /// Everything that shapes the output is part of the key, so a different
    /// engine version, lock, model set, parameter or page range can never reuse
    /// a chunk from another combination.
    fn key(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"reinforce-kit parse chunk 1\0");
        hasher.update(self.source_sha256.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.descriptor.name.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.descriptor.version.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.inputs_sha256.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.parameters_digest.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.range.label().as_bytes());
        engine::hex(&hasher.finalize())
    }
}

fn weakest(left: Isolation, right: Isolation) -> Isolation {
    if left == Isolation::Redirected || right == Isolation::Redirected {
        Isolation::Redirected
    } else {
        Isolation::Sandboxed
    }
}

/// The canonical, non-escaping path of the source inside `sources/`.
fn resolve_source(workspace_root: &Path, source: &Path) -> Result<PathBuf> {
    let absolute = if source.is_absolute() {
        source.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| Error::io(".", error))?
            .join(source)
    };
    let sources = workspace_root.join(workspace::SOURCES_DIR);
    let sources = platform::canonicalize(&sources).map_err(|error| {
        Error::Environment(format!(
            "the workspace has no readable sources/ directory at {}: {error}",
            sources.display()
        ))
    })?;
    let canonical =
        platform::canonicalize(&absolute).map_err(|error| Error::io(absolute.display(), error))?;
    // One containment check for the whole crate: `starts_with` on the raw
    // encoding would fail whenever the two canonical spellings differ.
    if !workspace::is_inside(&sources, &canonical) {
        return Err(Error::Usage(format!(
            "{} is outside {}/; only sources inside the workspace are parsed",
            absolute.display(),
            workspace::SOURCES_DIR
        )));
    }
    let metadata =
        fs::metadata(&canonical).map_err(|error| Error::io(canonical.display(), error))?;
    if !metadata.is_file() {
        return Err(Error::Usage(format!(
            "{} is not a regular file",
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// Fails when the source changed while it was being parsed, so a chunk or a
/// document can never be recorded against bytes that were not read.
pub fn ensure_source_unchanged(source: &Path, expected_sha256: &str) -> Result<()> {
    let actual = engine::sha256_file(source)?;
    if actual != expected_sha256 {
        return Err(Error::Environment(format!(
            "{} changed while it was being parsed (sha256 {actual}, started with {expected_sha256}); nothing was recorded",
            source.display()
        )));
    }
    Ok(())
}

/// The key of the document directory: the source stem, normalised like an entity
/// key. A name that cannot be a key is reduced to a safe, stable form instead of
/// refusing a perfectly readable PDF.
pub fn document_key(source: &Path) -> Result<String> {
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            Error::Usage(format!(
                "{} has no UTF-8 file stem; rename it before parsing",
                source.display()
            ))
        })?;
    if let Ok(key) = workspace::canonical_key(stem) {
        return Ok(key);
    }
    let mut sanitized = String::with_capacity(stem.len());
    for character in stem.chars() {
        if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
            sanitized.push(character);
        } else if !sanitized.ends_with('-') {
            sanitized.push('-');
        }
    }
    let sanitized = sanitized
        .trim_matches(|character| character == '-' || character == '.')
        .to_owned();
    let sanitized = if sanitized.is_empty() {
        "source".to_owned()
    } else {
        sanitized.chars().take(64).collect::<String>()
    };
    workspace::canonical_key(&sanitized).map_err(|reason| {
        Error::Usage(format!(
            "cannot derive a parsed/ directory name from `{stem}`: {reason}"
        ))
    })
}

/// Refuses to overwrite a document directory that belongs to another source.
/// `--force` replaces whatever is there, including a document that no longer
/// parses.
fn check_existing_source(destination: &Path, source: &str, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    let document = destination.join(document::DOCUMENT_FILE);
    let text = match fs::read_to_string(&document) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::io(document.display(), error)),
    };
    let existing: Document = serde_json::from_str(&text).map_err(|error| {
        Error::Environment(format!(
            "{} is not a readable document; remove it or parse with --force: {error}",
            document.display()
        ))
    })?;
    if existing.source.path != source {
        return Err(Error::Usage(format!(
            "{} already holds the document of `{}`; rename one of the sources",
            destination.display(),
            existing.source.path
        )));
    }
    Ok(())
}

fn validate_chunk(chunk: &Chunk, range: PageRange) -> Result<()> {
    if chunk.pages.len() as u32 != range.count() {
        return Err(Error::Environment(format!(
            "the engine returned {} page(s) for range {}",
            chunk.pages.len(),
            range.label()
        )));
    }
    for (index, page) in chunk.pages.iter().enumerate() {
        let expected = range.first + index as u32;
        if page.page != expected {
            return Err(Error::Environment(format!(
                "the engine returned page {} where {expected} was requested",
                page.page
            )));
        }
        page.validate()?;
    }
    let mut names = BTreeSet::new();
    for image in &chunk.images {
        if !names.insert(image.name.as_str()) {
            return Err(Error::Environment(format!(
                "the engine returned two images named `{}`",
                image.name
            )));
        }
        document::validate_image_name(&image.name).map_err(|reason| {
            Error::Environment(format!("engine image `{}`: {reason}", image.name))
        })?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedChunk {
    format: u32,
    key: String,
    source_sha256: String,
    engine: String,
    engine_version: String,
    inputs_sha256: String,
    parameters_digest: String,
    range: PageRange,
    isolation: Isolation,
    payload_sha256: String,
    #[serde(default)]
    warnings: Vec<document::Warning>,
    pages: Vec<Page>,
    images: Vec<CachedImage>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedImage {
    name: String,
    sha256: String,
    size: u64,
}

impl CachedChunk {
    fn payload(pages: &[Page], warnings: &[document::Warning]) -> Result<String> {
        let bytes = serde_json::to_vec(&(pages, warnings)).map_err(|error| {
            Error::Environment(format!("cannot serialize the chunk payload: {error}"))
        })?;
        Ok(engine::hex(&Sha256::digest(&bytes)))
    }
}

/// Reads a chunk only when every recorded identity matches and every byte
/// verifies. A corrupt or stale entry is removed and treated as missing.
fn read_chunk(
    cache: &Path,
    key: &str,
    identity: &ChunkIdentity<'_>,
) -> Result<Option<CollectedChunk>> {
    let directory = cache.join(key);
    let path = directory.join("chunk.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::io(path.display(), error)),
    };
    let entry: CachedChunk = match serde_json::from_str(&text) {
        Ok(entry) => entry,
        Err(_) => {
            let _ = gc_remove(&directory);
            return Ok(None);
        }
    };
    let matches = entry.format == CACHE_FORMAT
        && entry.key == key
        && entry.source_sha256 == identity.source_sha256
        && entry.engine == identity.descriptor.name
        && entry.engine_version == identity.descriptor.version
        && entry.inputs_sha256 == identity.inputs_sha256
        && entry.parameters_digest == identity.parameters_digest
        && entry.range == identity.range
        && entry.pages.len() as u32 == identity.range.count();
    if !matches {
        let _ = gc_remove(&directory);
        return Ok(None);
    }
    let mut valid = entry.payload_sha256 == CachedChunk::payload(&entry.pages, &entry.warnings)?;
    if valid {
        for (index, page) in entry.pages.iter().enumerate() {
            if page.page != identity.range.first + index as u32 || page.validate().is_err() {
                valid = false;
                break;
            }
        }
    }
    let mut images = Vec::with_capacity(entry.images.len());
    if valid {
        for image in &entry.images {
            if document::validate_image_name(&image.name).is_err() {
                valid = false;
                break;
            }
            let file = directory.join("images").join(&image.name);
            let metadata = match fs::symlink_metadata(&file) {
                Ok(metadata) => metadata,
                Err(_) => {
                    valid = false;
                    break;
                }
            };
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() != image.size
                || engine::sha256_file(&file)? != image.sha256
            {
                valid = false;
                break;
            }
            images.push(CachedImageFile {
                name: image.name.clone(),
                path: file,
            });
        }
    }
    if !valid {
        let _ = gc_remove(&directory);
        return Ok(None);
    }
    Ok(Some(CollectedChunk {
        isolation: entry.isolation,
        pages: entry.pages,
        images,
        warnings: entry.warnings,
    }))
}

fn gc_remove(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn write_chunk(cache: &Path, key: &str, identity: &ChunkIdentity<'_>, chunk: &Chunk) -> Result<()> {
    let staging = cache.join(format!(
        ".staging-{key}-{}-{}",
        std::process::id(),
        document::unique_nanos()
    ));
    fs::create_dir_all(staging.join("images"))
        .map_err(|error| Error::io(staging.display(), error))?;
    let mut images = Vec::with_capacity(chunk.images.len());
    for image in &chunk.images {
        let destination = staging.join("images").join(&image.name);
        document::validate_image_name(&image.name).map_err(|reason| {
            Error::Environment(format!("chunk image `{}`: {reason}", image.name))
        })?;
        fs::write(&destination, &image.bytes)
            .map_err(|error| Error::io(destination.display(), error))?;
        images.push(CachedImage {
            name: image.name.clone(),
            sha256: engine::hex(&Sha256::digest(&image.bytes)),
            size: image.bytes.len() as u64,
        });
    }
    let entry = CachedChunk {
        format: CACHE_FORMAT,
        key: key.to_owned(),
        source_sha256: identity.source_sha256.to_owned(),
        engine: identity.descriptor.name.to_owned(),
        engine_version: identity.descriptor.version.to_owned(),
        inputs_sha256: identity.inputs_sha256.to_owned(),
        parameters_digest: identity.parameters_digest.to_owned(),
        range: identity.range,
        isolation: chunk.isolation,
        payload_sha256: CachedChunk::payload(&chunk.pages, &chunk.warnings)?,
        warnings: chunk.warnings.clone(),
        pages: chunk.pages.clone(),
        images,
    };
    let text = serde_json::to_vec(&entry).map_err(|error| {
        Error::Environment(format!("cannot serialize the chunk cache: {error}"))
    })?;
    crate::config::write_atomic(&staging.join("chunk.json"), &text)?;
    let destination = cache.join(key);
    if destination.exists() {
        fs::remove_dir_all(&destination)
            .map_err(|error| Error::io(destination.display(), error))?;
    }
    fs::rename(&staging, &destination).map_err(|error| {
        let _ = fs::remove_dir_all(&staging);
        Error::Environment(format!(
            "cannot move the chunk cache into {}: {error}",
            destination.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor() -> &'static Descriptor {
        engine::descriptor("mineru").expect("mineru")
    }

    fn identity<'a>(
        source: &'a str,
        inputs: &'a str,
        parameters: &'a str,
        range: PageRange,
    ) -> ChunkIdentity<'a> {
        ChunkIdentity {
            source_sha256: source,
            descriptor: descriptor(),
            inputs_sha256: inputs,
            parameters_digest: parameters,
            range,
        }
    }

    #[test]
    fn the_cache_key_covers_every_input() {
        let range = PageRange::new(1, 40).expect("range");
        let base = identity("aa", "inputs", "params", range).key();
        assert_eq!(base.len(), 64);
        let changes = [
            identity("bb", "inputs", "params", range).key(),
            identity("aa", "other", "params", range).key(),
            identity("aa", "inputs", "other", range).key(),
            identity(
                "aa",
                "inputs",
                "params",
                PageRange::new(2, 41).expect("range"),
            )
            .key(),
        ];
        for changed in changes {
            assert_ne!(base, changed);
        }
    }

    #[test]
    fn document_keys_are_safe_and_stable() {
        assert_eq!(
            document_key(Path::new("/w/sources/exam.pdf")).expect("key"),
            "exam"
        );
        let key = document_key(Path::new("/w/sources/我的 考卷 (1).pdf")).expect("key");
        assert!(workspace::canonical_key(&key).is_ok(), "{key}");
        assert!(!key.contains(' '), "{key}");
        assert_eq!(
            key,
            document_key(Path::new("/w/sources/我的 考卷 (1).pdf")).expect("key")
        );
    }

    #[test]
    fn a_chunk_must_cover_its_range_in_order() {
        let page = |number: u32| Page {
            page: number,
            width: None,
            height: None,
            needs_ocr: false,
            blocks: Vec::new(),
        };
        let range = PageRange::new(1, 2).expect("range");
        let chunk = Chunk {
            pages: vec![page(1), page(2)],
            images: Vec::new(),
            isolation: Isolation::Sandboxed,
            warnings: Vec::new(),
        };
        validate_chunk(&chunk, range).expect("valid chunk");
        let mut wrong = chunk.clone();
        wrong.pages[0].page = 3;
        assert!(validate_chunk(&wrong, range).is_err());
        let mut missing = chunk.clone();
        missing.pages.pop();
        assert!(validate_chunk(&missing, range).is_err());
    }

    #[test]
    fn a_source_that_changes_under_the_parser_is_detected() {
        let directory = tempfile::tempdir().expect("temp dir");
        let source = directory.path().join("source.pdf");
        fs::write(&source, b"first").expect("write");
        let digest = engine::sha256_file(&source).expect("hash");
        ensure_source_unchanged(&source, &digest).expect("unchanged");
        fs::write(&source, b"second").expect("rewrite");
        let error = ensure_source_unchanged(&source, &digest).expect_err("changed");
        assert!(
            error
                .to_string()
                .contains("changed while it was being parsed"),
            "{error}"
        );
    }

    #[test]
    fn a_cached_chunk_keeps_and_verifies_its_images_and_warnings() {
        let directory = tempfile::tempdir().expect("temp dir");
        let cache = directory.path().join("cache");
        fs::create_dir_all(&cache).expect("cache");
        let identity = identity(
            "source",
            "inputs",
            "params",
            PageRange::new(1, 1).expect("range"),
        );
        let key = identity.key();
        let chunk = Chunk {
            pages: vec![Page {
                page: 1,
                width: None,
                height: None,
                needs_ocr: false,
                blocks: vec![document::Block {
                    kind: "image".to_owned(),
                    text: None,
                    // A box normalised from PDF points carries more significant
                    // digits than a naive float parse keeps; the payload hash
                    // must survive the round trip or the cache re-parses every
                    // run (`serde_json`'s `float_roundtrip`).
                    bbox: Some([
                        0.23745519713261642,
                        0.1,
                        0.9974238351254479,
                        0.9745198706978513,
                    ]),
                    images: vec!["images/page-0001-00.png".to_owned()],
                    confidence: None,
                }],
            }],
            images: vec![document::ImageFile {
                name: "page-0001-00.png".to_owned(),
                bytes: b"png".to_vec(),
            }],
            isolation: Isolation::Sandboxed,
            warnings: vec![document::Warning::new(
                Some(1),
                Some(0),
                "bbox",
                Some("[2, 3, 4, 5]".to_owned()),
                "dropped",
            )],
        };
        write_chunk(&cache, &key, &identity, &chunk).expect("write chunk");
        let read = read_chunk(&cache, &key, &identity)
            .expect("read chunk")
            .expect("cached chunk");
        assert_eq!(read.images.len(), 1);
        assert_eq!(read.images[0].name, "page-0001-00.png");
        assert_eq!(read.warnings.len(), 1);
        assert_eq!(
            read.pages[0].blocks[0].bbox,
            Some([
                0.23745519713261642,
                0.1,
                0.9974238351254479,
                0.9745198706978513
            ]),
            "a box with 17 significant digits must round-trip exactly"
        );
        fs::write(
            cache.join(&key).join("images").join("page-0001-00.png"),
            b"not the image",
        )
        .expect("corrupt the image");
        assert!(read_chunk(&cache, &key, &identity).expect("read").is_none());
    }

    #[test]
    fn the_weakest_isolation_is_recorded() {
        assert_eq!(
            weakest(Isolation::Sandboxed, Isolation::Sandboxed),
            Isolation::Sandboxed
        );
        assert_eq!(
            weakest(Isolation::Redirected, Isolation::Sandboxed),
            Isolation::Redirected
        );
    }
}
