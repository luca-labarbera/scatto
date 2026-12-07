use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum RuntimeArchiveError {
    ExplicitMissing(PathBuf),
    ExecutableWithoutDirectory(PathBuf),
    SidecarMissing(PathBuf),
}

impl fmt::Display for RuntimeArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExplicitMissing(path) => write!(
                formatter,
                "SCATTO_RUNTIME_ARCHIVE does not name a file: {}",
                path.display()
            ),
            Self::ExecutableWithoutDirectory(path) => write!(
                formatter,
                "cannot locate the runtime archive beside executable {}",
                path.display()
            ),
            Self::SidecarMissing(path) => write!(
                formatter,
                "runtime archive is missing beside the compiler: {}",
                path.display()
            ),
        }
    }
}

impl Error for RuntimeArchiveError {}

pub fn resolve_runtime_archive(
    explicit: Option<&Path>,
    executable: &Path,
) -> Result<PathBuf, RuntimeArchiveError> {
    if let Some(explicit) = explicit {
        return if explicit.is_file() {
            Ok(explicit.to_path_buf())
        } else {
            Err(RuntimeArchiveError::ExplicitMissing(explicit.to_path_buf()))
        };
    }
    let directory = executable
        .parent()
        .ok_or_else(|| RuntimeArchiveError::ExecutableWithoutDirectory(executable.to_path_buf()))?;
    let candidate = directory.join(scatto_abi::RUNTIME_ARCHIVE_BASENAME);
    if candidate.is_file() {
        Ok(candidate)
    } else {
        Err(RuntimeArchiveError::SidecarMissing(candidate))
    }
}

/// Resolves the optional network adapter archive (ADR 0067, option 2).
///
/// Returns `Ok(None)` when neither an explicit path nor a sidecar archive is
/// present, so programs that do not use the `Network` effect link no TLS
/// adapter and the base runtime stays TLS-free. An explicit path that does not
/// name a file is rejected rather than silently ignored.
pub fn resolve_net_adapter_archive(
    explicit: Option<&Path>,
    executable: &Path,
) -> Result<Option<PathBuf>, RuntimeArchiveError> {
    if let Some(explicit) = explicit {
        return if explicit.is_file() {
            Ok(Some(explicit.to_path_buf()))
        } else {
            Err(RuntimeArchiveError::ExplicitMissing(explicit.to_path_buf()))
        };
    }
    let Some(directory) = executable.parent() else {
        return Ok(None);
    };
    let candidate = directory.join(scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME);
    Ok(candidate.is_file().then_some(candidate))
}

/// Resolves the optional M4.4 server adapter archive.
///
/// The archive is independent from the outbound client adapter. It is not
/// selected until a checked program reaches a server operation; this resolver
/// only makes packaging and explicit-path validation deterministic.
pub fn resolve_http_server_adapter_archive(
    explicit: Option<&Path>,
    executable: &Path,
) -> Result<Option<PathBuf>, RuntimeArchiveError> {
    if let Some(explicit) = explicit {
        return if explicit.is_file() {
            Ok(Some(explicit.to_path_buf()))
        } else {
            Err(RuntimeArchiveError::ExplicitMissing(explicit.to_path_buf()))
        };
    }
    let Some(directory) = executable.parent() else {
        return Ok(None);
    };
    let candidate = directory.join(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME);
    Ok(candidate.is_file().then_some(candidate))
}

/// Resolves the optional SQLite adapter archive used by `std.sqlite`.
pub fn resolve_sqlite_adapter_archive(
    explicit: Option<&Path>,
    executable: &Path,
) -> Result<Option<PathBuf>, RuntimeArchiveError> {
    if let Some(explicit) = explicit {
        return if explicit.is_file() {
            Ok(Some(explicit.to_path_buf()))
        } else {
            Err(RuntimeArchiveError::ExplicitMissing(explicit.to_path_buf()))
        };
    }
    let Some(directory) = executable.parent() else {
        return Ok(None);
    };
    let candidate = directory.join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME);
    Ok(candidate.is_file().then_some(candidate))
}

/// Resolves the optional gzip/zlib adapter archive.
pub fn resolve_compress_adapter_archive(
    explicit: Option<&Path>,
    executable: &Path,
) -> Result<Option<PathBuf>, RuntimeArchiveError> {
    if let Some(explicit) = explicit {
        return if explicit.is_file() {
            Ok(Some(explicit.to_path_buf()))
        } else {
            Err(RuntimeArchiveError::ExplicitMissing(explicit.to_path_buf()))
        };
    }
    let Some(directory) = executable.parent() else {
        return Ok(None);
    };
    let candidate = directory.join(scatto_abi::compress::COMPRESS_ADAPTER_ARCHIVE_BASENAME);
    Ok(candidate.is_file().then_some(candidate))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!(
                "scatto-runtime-{name}-{}-{unique}",
                std::process::id()
            ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn explicit_archive_wins_when_it_is_a_file() {
        let directory = test_dir("explicit");
        let archive = directory.join("custom.a");
        fs::write(&archive, b"archive").unwrap();

        let resolved = resolve_runtime_archive(Some(&archive), &directory.join("scatto")).unwrap();

        assert_eq!(resolved, archive);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn sidecar_archive_is_found_beside_the_executable() {
        let directory = test_dir("sidecar");
        let executable = directory.join("scatto");
        let archive = directory.join(scatto_abi::RUNTIME_ARCHIVE_BASENAME);
        fs::write(&archive, b"archive").unwrap();

        assert_eq!(resolve_runtime_archive(None, &executable).unwrap(), archive);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_archives_have_distinct_actionable_errors() {
        let directory = test_dir("missing");
        let missing = directory.join("missing.a");
        assert!(matches!(
            resolve_runtime_archive(Some(&missing), &directory.join("scatto")),
            Err(RuntimeArchiveError::ExplicitMissing(path)) if path == missing
        ));
        assert!(matches!(
            resolve_runtime_archive(None, &directory.join("scatto")),
            Err(RuntimeArchiveError::SidecarMissing(_))
        ));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn net_adapter_is_optional_and_only_found_when_present() {
        let directory = test_dir("net-adapter");
        let executable = directory.join("scatto");

        assert_eq!(
            resolve_net_adapter_archive(None, &executable).unwrap(),
            None
        );

        let adapter = directory.join(scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME);
        fs::write(&adapter, b"adapter").unwrap();
        assert_eq!(
            resolve_net_adapter_archive(None, &executable).unwrap(),
            Some(adapter.clone())
        );
        assert_eq!(
            resolve_net_adapter_archive(Some(&adapter), &executable).unwrap(),
            Some(adapter)
        );

        let missing = directory.join("missing-adapter.a");
        assert!(matches!(
            resolve_net_adapter_archive(Some(&missing), &executable),
            Err(RuntimeArchiveError::ExplicitMissing(path)) if path == missing
        ));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn server_adapter_is_independent_and_optional() {
        let directory = test_dir("http-server-adapter");
        let executable = directory.join("scatto");

        assert_eq!(
            resolve_http_server_adapter_archive(None, &executable).unwrap(),
            None
        );

        let adapter = directory.join(scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME);
        fs::write(&adapter, b"server-adapter").unwrap();
        assert_eq!(
            resolve_http_server_adapter_archive(None, &executable).unwrap(),
            Some(adapter.clone())
        );

        let missing = directory.join("missing-server-adapter.a");
        assert!(matches!(
            resolve_http_server_adapter_archive(Some(&missing), &executable),
            Err(RuntimeArchiveError::ExplicitMissing(path)) if path == missing
        ));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn sqlite_adapter_is_optional_and_resolved_from_the_executable_sidecar() {
        let directory = test_dir("sqlite-adapter");
        let executable = directory.join("scatto");
        assert_eq!(
            resolve_sqlite_adapter_archive(None, &executable).unwrap(),
            None
        );

        let archive = directory.join(scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME);
        fs::write(&archive, b"adapter").unwrap();
        assert_eq!(
            resolve_sqlite_adapter_archive(None, &executable).unwrap(),
            Some(archive.clone())
        );
        assert_eq!(
            resolve_sqlite_adapter_archive(Some(&archive), &executable).unwrap(),
            Some(archive.clone())
        );
        let missing = directory.join("missing.a");
        assert!(matches!(
            resolve_sqlite_adapter_archive(Some(&missing), &executable),
            Err(RuntimeArchiveError::ExplicitMissing(path)) if path == missing
        ));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn compression_adapter_is_optional_and_resolved_from_the_executable_sidecar() {
        let directory = test_dir("compression-adapter");
        let executable = directory.join("scatto");
        assert_eq!(
            resolve_compress_adapter_archive(None, &executable).unwrap(),
            None
        );
        let archive = directory.join(scatto_abi::compress::COMPRESS_ADAPTER_ARCHIVE_BASENAME);
        fs::write(&archive, b"adapter").unwrap();
        assert_eq!(
            resolve_compress_adapter_archive(None, &executable).unwrap(),
            Some(archive.clone())
        );
        assert_eq!(
            resolve_compress_adapter_archive(Some(&archive), &executable).unwrap(),
            Some(archive.clone())
        );
        let missing = directory.join("missing.a");
        assert!(matches!(
            resolve_compress_adapter_archive(Some(&missing), &executable),
            Err(RuntimeArchiveError::ExplicitMissing(path)) if path == missing
        ));
        fs::remove_dir_all(directory).unwrap();
    }
}
