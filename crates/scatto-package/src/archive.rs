use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use crate::error::PackageError;
use crate::util::{lower_hex, valid_lower_sha256};

pub(crate) const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_TREE_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_ARCHIVE_ENTRIES: usize = 4096;
pub(crate) const MAX_PATH_BYTES: usize = 512;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

pub(crate) fn sha256_file(path: &Path) -> Result<String, PackageError> {
    let mut file = File::open(path).map_err(|source| PackageError::Io {
        operation: "open archive for SHA-256",
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; COPY_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buffer).map_err(|source| PackageError::Io {
            operation: "read archive for SHA-256",
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(lower_hex(&hasher.finalize()))
}

pub(crate) fn verify_sha256(path: &Path, expected: &str) -> Result<(), PackageError> {
    if !valid_lower_sha256(expected) {
        return Err(PackageError::UnsafeArchive(
            "expected SHA-256 is not lowercase hexadecimal".to_owned(),
        ));
    }
    let actual = sha256_file(path)?;
    if actual != expected {
        return Err(PackageError::ArchiveChecksumMismatch {
            path: path.to_path_buf(),
            expected: expected.to_owned(),
            actual,
        });
    }
    Ok(())
}

pub(crate) fn extract_archive(
    archive_path: &Path,
    expected_sha256: &str,
    destination: &Path,
) -> Result<(), PackageError> {
    if destination.exists() {
        return Err(PackageError::UnsafeArchive(format!(
            "extraction destination already exists: {}",
            destination.display()
        )));
    }
    scan_archive(
        archive_path,
        expected_sha256,
        |relative| {
            let target = destination.join(relative);
            fs::create_dir_all(&target).map_err(|source| PackageError::Io {
                operation: "create package directory",
                path: target,
                source,
            })
        },
        |relative, input| {
            let target = destination.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|source| PackageError::Io {
                    operation: "create package parent directory",
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            let mut output = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&target)
                .map_err(|source| PackageError::Io {
                    operation: "create package file",
                    path: target.clone(),
                    source,
                })?;
            io::copy(input, &mut output).map_err(|source| PackageError::Io {
                operation: "write package file",
                path: target.clone(),
                source,
            })?;
            output.sync_all().map_err(|source| PackageError::Io {
                operation: "sync package file",
                path: target,
                source,
            })
        },
    )
}

pub(crate) fn inspect_archive(
    archive_path: &Path,
    expected_sha256: &str,
) -> Result<(), PackageError> {
    scan_archive(archive_path, expected_sha256, |_| Ok(()), |_, _| Ok(()))
}

fn scan_archive(
    archive_path: &Path,
    expected_sha256: &str,
    mut on_directory: impl FnMut(&Path) -> Result<(), PackageError>,
    mut on_file: impl FnMut(&Path, &mut dyn Read) -> Result<(), PackageError>,
) -> Result<(), PackageError> {
    let metadata = fs::symlink_metadata(archive_path).map_err(|source| PackageError::Io {
        operation: "inspect package archive",
        path: archive_path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(PackageError::UnsafeArchive(format!(
            "{} is not a regular archive file",
            archive_path.display()
        )));
    }
    if metadata.len() > MAX_ARCHIVE_BYTES {
        return Err(PackageError::UnsafeArchive(format!(
            "compressed archive exceeds {MAX_ARCHIVE_BYTES} bytes"
        )));
    }
    verify_sha256(archive_path, expected_sha256)?;

    let file = File::open(archive_path).map_err(|source| PackageError::Io {
        operation: "open package archive",
        path: archive_path.to_path_buf(),
        source,
    })?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive.entries().map_err(|source| PackageError::Io {
        operation: "read package archive entries",
        path: archive_path.to_path_buf(),
        source,
    })?;
    let mut seen = BTreeSet::new();
    let mut folded = BTreeSet::new();
    let mut total_bytes = 0u64;
    let mut source_count = 0usize;
    let mut entry_count = 0usize;
    let mut has_manifest = false;
    for entry in entries {
        entry_count += 1;
        if entry_count > MAX_ARCHIVE_ENTRIES {
            return Err(PackageError::UnsafeArchive(format!(
                "archive has more than {MAX_ARCHIVE_ENTRIES} entries"
            )));
        }
        let entry = entry.map_err(|source| PackageError::Io {
            operation: "read package archive entry",
            path: archive_path.to_path_buf(),
            source,
        })?;
        let path = entry.path().map_err(|source| PackageError::Io {
            operation: "decode package archive path",
            path: archive_path.to_path_buf(),
            source,
        })?;
        let normalized = safe_relative_path(&path)?;
        let key = normalized.to_string_lossy().to_string();
        if !seen.insert(key.clone()) {
            return Err(PackageError::UnsafeArchive(format!(
                "duplicate archive path `{key}`"
            )));
        }
        let folded_key = key.to_ascii_lowercase();
        if !folded.insert(folded_key.clone()) {
            return Err(PackageError::UnsafeArchive(format!(
                "case-colliding archive path `{key}`"
            )));
        }

        let entry_type = entry.header().entry_type();
        let mode = entry.header().mode().map_err(|source| PackageError::Io {
            operation: "read package archive mode",
            path: archive_path.to_path_buf(),
            source,
        })?;
        if entry_type.is_dir() {
            on_directory(&normalized)?;
            continue;
        }
        if !entry_type.is_file() {
            return Err(PackageError::UnsafeArchive(format!(
                "entry `{key}` is not a regular file or directory"
            )));
        }
        if mode & 0o111 != 0 {
            return Err(PackageError::UnsafeArchive(format!(
                "entry `{key}` has executable permission bits"
            )));
        }
        let declared = entry.size();
        if declared > MAX_FILE_BYTES {
            return Err(PackageError::UnsafeArchive(format!(
                "entry `{key}` exceeds {MAX_FILE_BYTES} bytes"
            )));
        }
        if key == "scatto.toml" {
            has_manifest = true;
        }
        if key.ends_with(".sctt") && key.starts_with("src/") {
            source_count += 1;
        }
        let mut reader = BoundedReader {
            inner: entry,
            file_read: 0,
            total_read: &mut total_bytes,
            limit_exceeded: None,
        };
        if let Err(error) = on_file(&normalized, &mut reader) {
            return Err(reader_error(archive_path, &reader, error));
        }
        if let Err(source) = io::copy(&mut reader, &mut io::sink()) {
            let error = PackageError::Io {
                operation: "read package file",
                path: archive_path.to_path_buf(),
                source,
            };
            return Err(reader_error(archive_path, &reader, error));
        }
    }
    if !has_manifest {
        return Err(PackageError::UnsafeArchive(
            "archive is missing scatto.toml".to_owned(),
        ));
    }
    if source_count == 0 {
        return Err(PackageError::UnsafeArchive(
            "archive has no .sctt source below src/".to_owned(),
        ));
    }
    Ok(())
}

struct BoundedReader<'a, R> {
    inner: R,
    file_read: u64,
    total_read: &'a mut u64,
    limit_exceeded: Option<&'static str>,
}

impl<R: Read> Read for BoundedReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        if read == 0 {
            return Ok(0);
        }
        let next_file = self.file_read.checked_add(read as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "package file size overflow")
        })?;
        if next_file > MAX_FILE_BYTES {
            self.limit_exceeded = Some("package entry exceeds the file size limit");
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "package entry exceeds the file size limit",
            ));
        }
        let next_total = (*self.total_read).checked_add(read as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "package tree size overflow")
        })?;
        if next_total > MAX_TREE_BYTES {
            self.limit_exceeded = Some("uncompressed package archive exceeds the size limit");
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "uncompressed package archive exceeds the size limit",
            ));
        }
        self.file_read = next_file;
        *self.total_read = next_total;
        Ok(read)
    }
}

fn reader_error<R: Read>(
    archive_path: &Path,
    reader: &BoundedReader<'_, R>,
    error: PackageError,
) -> PackageError {
    if let Some(reason) = reader.limit_exceeded {
        return PackageError::UnsafeArchive(format!("{reason}: {}", archive_path.display()));
    }
    error
}

pub(crate) fn tree_digest(root: &Path) -> Result<String, PackageError> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files)?;
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scatto-package-tree-v1\0");
    for (relative, path) in files {
        hasher.update(relative.as_bytes());
        hasher.update(&[0]);
        let bytes = fs::read(&path).map_err(|source| PackageError::Io {
            operation: "read package file for tree digest",
            path,
            source,
        })?;
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn collect_files(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), PackageError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|source| PackageError::Io {
            operation: "list package directory",
            path: directory.to_path_buf(),
            source,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| PackageError::Io {
            operation: "read package directory entry",
            path: directory.to_path_buf(),
            source,
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|source| PackageError::Io {
            operation: "inspect package tree entry",
            path: path.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() {
            return Err(PackageError::UnsafeArchive(format!(
                "package tree contains symlink {}",
                path.display()
            )));
        }
        if metadata.is_dir() {
            collect_files(root, &path, files)?;
        } else if metadata.is_file() {
            let relative = path.strip_prefix(root).map_err(|_| {
                PackageError::UnsafeArchive("package path escaped extraction root".to_owned())
            })?;
            let relative = relative.to_str().ok_or_else(|| {
                PackageError::UnsafeArchive("package tree path is not UTF-8".to_owned())
            })?;
            files.push((relative.replace('\\', "/"), path));
        } else {
            return Err(PackageError::UnsafeArchive(format!(
                "package tree contains unsupported entry {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn safe_relative_path(path: &Path) -> Result<PathBuf, PackageError> {
    let text = path
        .to_str()
        .ok_or_else(|| PackageError::UnsafeArchive("archive path is not valid UTF-8".to_owned()))?;
    if text.is_empty()
        || text.len() > MAX_PATH_BYTES
        || !text.is_ascii()
        || text.contains('\\')
        || path.is_absolute()
    {
        return Err(PackageError::UnsafeArchive(format!(
            "invalid archive path `{text}`"
        )));
    }
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(PackageError::UnsafeArchive(format!(
            "archive path `{text}` is not normalized"
        )));
    }
    Ok(path.to_path_buf())
}

pub(crate) fn copy_verified_archive(
    source: &Path,
    destination: &Path,
    expected_sha256: &str,
) -> Result<(), PackageError> {
    let metadata = fs::symlink_metadata(source).map_err(|source_error| PackageError::Io {
        operation: "inspect source package archive",
        path: source.to_path_buf(),
        source: source_error,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(PackageError::UnsafeArchive(format!(
            "{} is not a regular package archive",
            source.display()
        )));
    }
    if metadata.len() > MAX_ARCHIVE_BYTES {
        return Err(PackageError::UnsafeArchive(format!(
            "compressed archive exceeds {MAX_ARCHIVE_BYTES} bytes"
        )));
    }
    let mut input = File::open(source).map_err(|source_error| PackageError::Io {
        operation: "open source package archive",
        path: source.to_path_buf(),
        source: source_error,
    })?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)
        .map_err(|source_error| PackageError::Io {
            operation: "create cached package archive",
            path: destination.to_path_buf(),
            source: source_error,
        })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; COPY_BUFFER_BYTES];
    let mut copied = 0u64;
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(|source_error| PackageError::Io {
                operation: "read source package archive",
                path: source.to_path_buf(),
                source: source_error,
            })?;
        if read == 0 {
            break;
        }
        copied = copied.saturating_add(read as u64);
        if copied > MAX_ARCHIVE_BYTES {
            let _ = fs::remove_file(destination);
            return Err(PackageError::UnsafeArchive(format!(
                "compressed archive exceeds {MAX_ARCHIVE_BYTES} bytes"
            )));
        }
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|source_error| PackageError::Io {
                operation: "write cached package archive",
                path: destination.to_path_buf(),
                source: source_error,
            })?;
    }
    output.sync_all().map_err(|source_error| PackageError::Io {
        operation: "sync cached package archive",
        path: destination.to_path_buf(),
        source: source_error,
    })?;
    let actual = lower_hex(&hasher.finalize());
    if actual != expected_sha256 {
        let _ = fs::remove_file(destination);
        return Err(PackageError::ArchiveChecksumMismatch {
            path: source.to_path_buf(),
            expected: expected_sha256.to_owned(),
            actual,
        });
    }
    Ok(())
}

pub(crate) fn remove_tree(path: &Path) -> Result<(), PackageError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir_all(path).map_err(|source| PackageError::Io {
                operation: "remove corrupt package tree",
                path: path.to_path_buf(),
                source,
            })
        }
        Ok(_) => fs::remove_file(path).map_err(|source| PackageError::Io {
            operation: "remove corrupt package entry",
            path: path.to_path_buf(),
            source,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(PackageError::Io {
            operation: "inspect corrupt package entry",
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, EntryType, Header};

    use super::*;

    struct ArchiveEntry<'a> {
        path: &'a str,
        bytes: &'a [u8],
        mode: u32,
        kind: EntryType,
        link: Option<&'a str>,
    }

    fn temp_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "scatto-archive-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn archive(root: &Path, label: &str, entries: &[ArchiveEntry<'_>]) -> PathBuf {
        let path = root.join(format!("{label}.tar.gz"));
        let file = File::create(&path).unwrap();
        let encoder = GzEncoder::new(file, Compression::fast());
        let mut builder = Builder::new(encoder);
        for entry in entries {
            let mut header = Header::new_gnu();
            header.set_entry_type(entry.kind);
            header.set_mode(entry.mode);
            header.set_size(entry.bytes.len() as u64);
            if let Some(link) = entry.link {
                header.set_link_name(link).unwrap();
            }
            if entry.path.contains("..") {
                let name = entry.path.as_bytes();
                header.as_old_mut().name[..name.len()].copy_from_slice(name);
                header.set_cksum();
                builder.append(&header, Cursor::new(entry.bytes)).unwrap();
            } else {
                header.set_cksum();
                builder
                    .append_data(&mut header, entry.path, Cursor::new(entry.bytes))
                    .unwrap();
            }
        }
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();
        path
    }

    fn regular<'a>(path: &'a str, bytes: &'a [u8], mode: u32) -> ArchiveEntry<'a> {
        ArchiveEntry {
            path,
            bytes,
            mode,
            kind: EntryType::Regular,
            link: None,
        }
    }

    #[test]
    fn valid_archive_extracts_to_a_deterministic_tree() {
        let root = temp_root("valid");
        let path = archive(
            &root,
            "valid",
            &[
                regular("scatto.toml", b"manifest", 0o644),
                regular("src/lib.sctt", b"fn answer() -> Int { return 42 }", 0o644),
            ],
        );
        let hash = sha256_file(&path).unwrap();
        let destination = root.join("tree");
        extract_archive(&path, &hash, &destination).unwrap();
        let first = tree_digest(&destination).unwrap();
        let second = tree_digest(&destination).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            fs::read_to_string(destination.join("src/lib.sctt")).unwrap(),
            "fn answer() -> Int { return 42 }"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_extension_is_not_a_package_source() {
        let root = temp_root("legacy-extension");
        let path = archive(
            &root,
            "legacy-extension",
            &[
                regular("scatto.toml", b"manifest", 0o644),
                regular("src/lib.scatto", b"fn legacy() -> Unit {}", 0o644),
            ],
        );
        let hash = sha256_file(&path).unwrap();
        let error = extract_archive(&path, &hash, &root.join("tree")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("archive has no .sctt source below src/"),
            "{error}"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn traversal_executable_symlink_and_case_collisions_are_rejected() {
        for (label, entries) in [
            (
                "traversal",
                vec![
                    regular("scatto.toml", b"manifest", 0o644),
                    regular("../escape.sctt", b"", 0o644),
                ],
            ),
            (
                "executable",
                vec![
                    regular("scatto.toml", b"manifest", 0o644),
                    regular("src/run.sctt", b"", 0o755),
                ],
            ),
            (
                "symlink",
                vec![
                    regular("scatto.toml", b"manifest", 0o644),
                    ArchiveEntry {
                        path: "src/link.sctt",
                        bytes: b"",
                        mode: 0o644,
                        kind: EntryType::Symlink,
                        link: Some("../escape"),
                    },
                ],
            ),
            (
                "case",
                vec![
                    regular("scatto.toml", b"manifest", 0o644),
                    regular("src/Main.sctt", b"", 0o644),
                    regular("src/main.sctt", b"", 0o644),
                ],
            ),
        ] {
            let root = temp_root(label);
            let path = archive(&root, label, &entries);
            let hash = sha256_file(&path).unwrap();
            let result = extract_archive(&path, &hash, &root.join("tree"));
            assert!(result.is_err(), "{label} archive was accepted");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn checksum_mismatch_is_rejected_before_extraction() {
        let root = temp_root("checksum");
        let path = archive(
            &root,
            "checksum",
            &[
                regular("scatto.toml", b"manifest", 0o644),
                regular("src/lib.sctt", b"", 0o644),
            ],
        );
        let error = extract_archive(&path, &"0".repeat(64), &root.join("tree")).unwrap_err();
        assert!(matches!(
            error,
            PackageError::ArchiveChecksumMismatch { .. }
        ));
        assert!(!root.join("tree").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
