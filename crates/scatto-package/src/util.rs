use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::PackageError;

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), PackageError> {
    let parent = path.parent().ok_or_else(|| PackageError::Io {
        operation: "determine atomic write parent",
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"),
    })?;
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            return Err(PackageError::Io {
                operation: "replace symlink",
                path: path.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "symlink is not allowed"),
            });
        }
        if !metadata.is_file() {
            return Err(PackageError::Io {
                operation: "replace non-file",
                path: path.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "target is not a regular file"),
            });
        }
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let temporary = parent.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("scatto"),
        std::process::id(),
        nonce
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|source| PackageError::Io {
                operation: "create temporary file",
                path: temporary.clone(),
                source,
            })?;
        file.write_all(bytes).map_err(|source| PackageError::Io {
            operation: "write temporary file",
            path: temporary.clone(),
            source,
        })?;
        file.sync_all().map_err(|source| PackageError::Io {
            operation: "sync temporary file",
            path: temporary.clone(),
            source,
        })?;
        if let Ok(metadata) = fs::metadata(path) {
            fs::set_permissions(&temporary, metadata.permissions()).map_err(|source| {
                PackageError::Io {
                    operation: "preserve file permissions",
                    path: temporary.clone(),
                    source,
                }
            })?;
        }
        fs::rename(&temporary, path).map_err(|source| PackageError::Io {
            operation: "commit atomic file",
            path: path.to_path_buf(),
            source,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn read_bounded(
    path: &Path,
    limit: u64,
    kind: &'static str,
) -> Result<String, PackageError> {
    use std::io::Read;

    let metadata = fs::symlink_metadata(path).map_err(|source| PackageError::Io {
        operation: "inspect metadata file",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(PackageError::PackageNotFetched {
            package: kind.to_owned(),
            version: path.display().to_string(),
        });
    }
    if metadata.len() > limit {
        return Err(PackageError::Io {
            operation: "read oversized metadata file",
            path: path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{kind} exceeds {limit} bytes"),
            ),
        });
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .map_err(|source| PackageError::Io {
            operation: "open metadata file",
            path: path.to_path_buf(),
            source,
        })?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| PackageError::Io {
            operation: "read metadata file",
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > limit {
        return Err(PackageError::Io {
            operation: "read oversized metadata file",
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, "file grew while reading"),
        });
    }
    String::from_utf8(bytes).map_err(|_| PackageError::Io {
        operation: "decode metadata file",
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, "file is not valid UTF-8"),
    })
}

pub(crate) fn data_root() -> PathBuf {
    if let Some(root) = std::env::var_os("SCATTO_HOME") {
        return PathBuf::from(root);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".scatto");
    }
    std::env::temp_dir().join("scatto")
}

pub(crate) fn lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

pub(crate) fn valid_lower_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
