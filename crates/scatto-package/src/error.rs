use std::error::Error;
use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub enum PackageError {
    InvalidPackageId(String),
    InvalidAlias(String),
    InvalidVersionRequirement(String),
    InvalidVersion(String),
    InvalidManifest(String),
    InvalidLock(String),
    InvalidRegistry(String),
    DependencyNotFound {
        package: String,
        requirement: String,
    },
    DependencyConflict(String),
    ResolutionLimit(&'static str),
    LockMissing(PathBuf),
    LockStale(String),
    PackageNotFetched {
        package: String,
        version: String,
    },
    ArchiveChecksumMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },
    UnsafeArchive(String),
    CacheCorrupt {
        path: PathBuf,
        reason: String,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl PackageError {
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::InvalidPackageId(_)
            | Self::InvalidAlias(_)
            | Self::InvalidVersionRequirement(_)
            | Self::InvalidVersion(_)
            | Self::InvalidManifest(_)
            | Self::InvalidLock(_)
            | Self::InvalidRegistry(_) => 2,
            _ => 3,
        }
    }
}

impl fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPackageId(value) => write!(
                formatter,
                "invalid package identity `{value}`; expected lowercase `scope/name`"
            ),
            Self::InvalidAlias(value) => write!(
                formatter,
                "invalid package alias `{value}`; expected a non-reserved identifier"
            ),
            Self::InvalidVersionRequirement(value) => write!(
                formatter,
                "invalid package version requirement `{value}`; use an exact version or `^major.minor.patch`"
            ),
            Self::InvalidVersion(value) => {
                write!(formatter, "invalid semantic package version `{value}`")
            }
            Self::InvalidManifest(reason) => {
                write!(formatter, "invalid package manifest: {reason}")
            }
            Self::InvalidLock(reason) => write!(formatter, "invalid scatto.lock: {reason}"),
            Self::InvalidRegistry(reason) => {
                write!(formatter, "invalid package registry: {reason}")
            }
            Self::DependencyNotFound {
                package,
                requirement,
            } => write!(
                formatter,
                "no registry version of `{package}` satisfies `{requirement}`"
            ),
            Self::DependencyConflict(reason) => {
                write!(formatter, "package dependency conflict: {reason}")
            }
            Self::ResolutionLimit(limit) => {
                write!(formatter, "package resolution exceeded the {limit} limit")
            }
            Self::LockMissing(path) => write!(
                formatter,
                "dependencies require a lock file at {}; run `scatto update`",
                path.display()
            ),
            Self::LockStale(reason) => write!(
                formatter,
                "scatto.lock does not match scatto.toml: {reason}; run `scatto update`"
            ),
            Self::PackageNotFetched { package, version } => write!(
                formatter,
                "package `{package}` version `{version}` is not present in the verified cache; run `scatto fetch`"
            ),
            Self::ArchiveChecksumMismatch {
                path,
                expected,
                actual,
            } => write!(
                formatter,
                "package archive checksum mismatch for {}: expected {expected}, got {actual}",
                path.display()
            ),
            Self::UnsafeArchive(reason) => {
                write!(formatter, "unsafe or unsupported package archive: {reason}")
            }
            Self::CacheCorrupt { path, reason } => write!(
                formatter,
                "package cache entry {} is corrupt: {reason}; run `scatto fetch`",
                path.display()
            ),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
        }
    }
}

impl Error for PackageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
