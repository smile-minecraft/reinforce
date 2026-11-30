//! Unpacking a pinned tool archive without trusting it.
//!
//! Archives are unpacked into a fresh temporary directory and only later moved
//! into `runtimes/`. Every entry is checked first: absolute paths, `..`
//! components, Windows drive prefixes and backslashes, symbolic links, hard
//! links, device nodes and oversized entries are refused as a whole, so a
//! hostile archive cannot place a single file outside the temporary directory.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};

/// Largest single file that may be unpacked.
const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
/// Largest total that may be unpacked.
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
/// Deepest directory nesting that may be unpacked.
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    TarGz,
    Zip,
}

impl ArchiveFormat {
    pub fn for_file(name: &str) -> Option<Self> {
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Some(Self::TarGz)
        } else if name.ends_with(".zip") {
            Some(Self::Zip)
        } else {
            None
        }
    }
}

/// Unpacks `archive` into `destination`, which must be empty or absent.
pub fn extract(archive: &Path, format: ArchiveFormat, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination).map_err(|error| Error::io(destination.display(), error))?;
    let result = match format {
        ArchiveFormat::TarGz => extract_tar_gz(archive, destination),
        ArchiveFormat::Zip => extract_zip(archive, destination),
    };
    if result.is_err() {
        let _ = fs::remove_dir_all(destination);
    }
    result
}

fn extract_tar_gz(archive: &Path, destination: &Path) -> Result<()> {
    let file = fs::File::open(archive).map_err(|error| Error::io(archive.display(), error))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    let mut seen = std::collections::BTreeSet::new();
    let mut total: u64 = 0;
    let entries = tar
        .entries()
        .map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?;
    for entry in entries {
        let mut entry =
            entry.map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?;
        let kind = entry.header().entry_type();
        let path = entry
            .path()
            .map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?
            .into_owned();
        let relative = safe_relative(&path, archive)?;
        if !seen.insert(relative.clone()) {
            return Err(refuse(
                archive,
                &path,
                "the archive contains this path twice",
            ));
        }
        if kind.is_dir() {
            create_directory(destination, &relative)?;
            continue;
        }
        if !kind.is_file() {
            return Err(refuse(
                archive,
                &path,
                "only regular files and directories are allowed",
            ));
        }
        let size = entry
            .header()
            .size()
            .map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?;
        total = add_size(archive, &path, total, size)?;
        let target = destination.join(&relative);
        if let Some(parent) = target.parent() {
            create_directory(
                destination,
                parent.strip_prefix(destination).unwrap_or(parent),
            )?;
        }
        copy_entry(&mut entry, &target, archive, &path)?;
    }
    Ok(())
}

fn extract_zip(archive: &Path, destination: &Path) -> Result<()> {
    let file = fs::File::open(archive).map_err(|error| Error::io(archive.display(), error))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?;
    let mut seen = std::collections::BTreeSet::new();
    let mut total: u64 = 0;
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?;
        let name = entry
            .name()
            .map_err(|error| Error::Environment(format!("{}: {error}", archive.display())))?;
        let raw = PathBuf::from(name.as_ref());
        let relative = safe_relative(&raw, archive)?;
        if !seen.insert(relative.clone()) {
            return Err(refuse(
                archive,
                &raw,
                "the archive contains this path twice",
            ));
        }
        if entry.is_dir() {
            create_directory(destination, &relative)?;
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(refuse(
                archive,
                &raw,
                "symbolic link entries are not allowed",
            ));
        }
        total = add_size(archive, &raw, total, entry.size())?;
        let target = destination.join(&relative);
        if let Some(parent) = target.parent() {
            create_directory(
                destination,
                parent.strip_prefix(destination).unwrap_or(parent),
            )?;
        }
        let mut file =
            fs::File::create(&target).map_err(|error| Error::io(target.display(), error))?;
        std::io::copy(&mut entry, &mut file).map_err(|error| Error::io(target.display(), error))?;
        file.sync_all()
            .map_err(|error| Error::io(target.display(), error))?;
        drop(file);
        file_permissions(&target);
    }
    Ok(())
}

fn add_size(archive: &Path, path: &Path, total: u64, size: u64) -> Result<u64> {
    if size > MAX_ENTRY_BYTES {
        return Err(refuse(
            archive,
            path,
            &format!("the entry declares {size} bytes, more than the limit of {MAX_ENTRY_BYTES}"),
        ));
    }
    let total = total.saturating_add(size);
    if total > MAX_TOTAL_BYTES {
        return Err(refuse(
            archive,
            path,
            &format!("the archive declares more than the limit of {MAX_TOTAL_BYTES} bytes"),
        ));
    }
    Ok(total)
}

fn copy_entry<R: Read>(entry: &mut R, target: &Path, archive: &Path, path: &Path) -> Result<()> {
    let mut file = fs::File::create(target).map_err(|error| Error::io(target.display(), error))?;
    let copied = std::io::copy(entry, &mut file);
    drop(file);
    match copied {
        Ok(_) => {
            file_permissions(target);
            Ok(())
        }
        Err(error) => Err(refuse(
            archive,
            path,
            &format!("cannot write the entry: {error}"),
        )),
    }
}

/// Marks an unpacked regular file executable on Unix. Tools ship as binaries;
/// the mode recorded in the archive is not trusted beyond this bit.
#[cfg(unix)]
fn file_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn file_permissions(_path: &Path) {}

fn create_directory(destination: &Path, relative: &Path) -> Result<()> {
    if relative.as_os_str().is_empty() {
        return Ok(());
    }
    let path = destination.join(relative);
    fs::create_dir_all(&path).map_err(|error| Error::io(path.display(), error))
}

/// Rejects any path that could leave the destination directory.
fn safe_relative(path: &Path, archive: &Path) -> Result<PathBuf> {
    let as_text = path.to_string_lossy();
    if as_text.contains('\\') {
        return Err(refuse(
            archive,
            path,
            "backslashes in entry names are not allowed",
        ));
    }
    let bytes = as_text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(refuse(
            archive,
            path,
            "absolute entry names and drive prefixes are not allowed",
        ));
    }
    let mut relative = PathBuf::new();
    let mut depth = 0usize;
    for component in path.components() {
        match component {
            Component::Normal(name) => {
                if name.is_empty() {
                    return Err(refuse(archive, path, "the entry name is empty"));
                }
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(refuse(archive, path, "the entry is nested too deeply"));
                }
                relative.push(name);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(refuse(
                    archive,
                    path,
                    "`..` components are not allowed in entry names",
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(refuse(
                    archive,
                    path,
                    "absolute entry names and drive prefixes are not allowed",
                ));
            }
        }
    }
    if relative.as_os_str().is_empty() {
        return Err(refuse(archive, path, "the entry name is empty"));
    }
    Ok(relative)
}

fn refuse(archive: &Path, path: &Path, reason: &str) -> Error {
    Error::Environment(format!(
        "{}: refusing entry `{}`: {reason}. The archive was discarded",
        archive.display(),
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tar_gz(path: &Path, entries: &[(&str, &[u8], tar::EntryType)]) {
        let file = fs::File::create(path).expect("create archive");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (name, bytes, kind) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_entry_type(*kind);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, name, std::io::Cursor::new(bytes))
                .expect("append entry");
        }
        let encoder = builder.into_inner().expect("finish tar");
        encoder.finish().expect("finish gzip");
    }

    #[test]
    fn oversized_declared_entries_are_refused_before_reading() {
        let archive = Path::new("tool.tar.gz");
        let error = add_size(archive, Path::new("huge"), 0, MAX_ENTRY_BYTES + 1)
            .expect_err("one entry above the limit must be refused");
        assert!(error.to_string().contains("more than the limit"), "{error}");
        let error = add_size(archive, Path::new("many"), MAX_TOTAL_BYTES, 1)
            .expect_err("the total above the limit must be refused");
        assert!(error.to_string().contains("more than the limit"), "{error}");
    }

    #[test]
    fn private_paths_that_escape_are_rejected() {
        let archive = Path::new("tool.tar.gz");
        for (path, expected) in [
            ("../escape", "`..`"),
            ("/etc/passwd", "absolute"),
            ("C:/Windows/System32/evil", "drive prefix"),
            ("tool\\\\escape", "backslashes"),
        ] {
            let error = safe_relative(Path::new(path), archive)
                .expect_err("a hostile entry must be refused");
            assert!(
                error.to_string().contains(expected),
                "expected `{expected}` in {error}"
            );
        }
        assert_eq!(
            safe_relative(Path::new("tool/bin/uv"), archive).expect("a normal entry"),
            Path::new("tool/bin/uv")
        );
    }

    #[test]
    fn rejects_links_and_writes_regular_files() {
        let directory = tempfile::tempdir().expect("temp dir");
        let archive = directory.path().join("good.tar.gz");
        tar_gz(
            &archive,
            &[
                ("tool/bin", b"binary", tar::EntryType::Regular),
                ("tool/readme", b"text", tar::EntryType::Regular),
            ],
        );
        let destination = directory.path().join("out");
        extract(&archive, ArchiveFormat::TarGz, &destination).expect("extract");
        assert_eq!(
            fs::read(destination.join("tool/bin")).expect("read file"),
            b"binary"
        );

        let link_archive = directory.path().join("link.tar.gz");
        tar_gz(
            &link_archive,
            &[("tool/link", b"target", tar::EntryType::Symlink)],
        );
        let link_destination = directory.path().join("link-out");
        let error = extract(&link_archive, ArchiveFormat::TarGz, &link_destination)
            .expect_err("links must be refused");
        assert!(error.to_string().contains("regular files"), "{error}");
        assert!(!link_destination.exists());
    }

    #[test]
    fn zip_entry_traversal_is_refused() {
        use zip::write::SimpleFileOptions;
        let directory = tempfile::tempdir().expect("temp dir");
        let archive = directory.path().join("bad.zip");
        let file = fs::File::create(&archive).expect("create zip");
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("../escape", SimpleFileOptions::default())
            .expect("start entry");
        writer.write_all(b"x").expect("write entry");
        writer.finish().expect("finish zip");
        let destination = directory.path().join("out");
        let error = extract(&archive, ArchiveFormat::Zip, &destination)
            .expect_err("traversal must be refused");
        assert!(error.to_string().contains("`..`"), "{error}");
        assert!(!destination.exists());
    }
}
