use std::error::Error;
use std::fmt;
use std::io;
use std::path::PathBuf;

use scatto_cache::CacheError;
use scatto_cranelift::CodegenError;
use scatto_diagnostics::DiagnosticReport;
use scatto_interface::InterfaceError;
use scatto_link::LinkError;
use scatto_mir::LowerError;
use scatto_package::PackageError;
use scatto_source::SourceError;

use crate::manifest::ManifestError;
use crate::process::ProcessError;

#[derive(Debug)]
pub enum ProjectError {
    RootNotFound(PathBuf),
    RootNotDirectory(PathBuf),
    SourceDirectoryMissing(PathBuf),
    EntrySourceMissing(PathBuf),
    SymlinkNotAllowed(PathBuf),
    NonUtf8Path(PathBuf),
    NoSourceFiles(PathBuf),
    Manifest(ManifestError),
    Package(PackageError),
    Source(SourceError),
    Interface(InterfaceError),
    Workspace(String),
    LibraryCannotBuild(PathBuf),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for ProjectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootNotFound(path) => {
                write!(
                    formatter,
                    "project directory does not exist: {}",
                    path.display()
                )
            }
            Self::RootNotDirectory(path) => {
                write!(
                    formatter,
                    "project root is not a directory: {}",
                    path.display()
                )
            }
            Self::SourceDirectoryMissing(path) => write!(
                formatter,
                "Scatto project requires a source directory: {}",
                path.display()
            ),
            Self::EntrySourceMissing(path) => write!(
                formatter,
                "Scatto project requires an entry source: {}",
                path.display()
            ),
            Self::SymlinkNotAllowed(path) => {
                write!(
                    formatter,
                    "symlink is not allowed in source tree: {}",
                    path.display()
                )
            }
            Self::NonUtf8Path(path) => {
                write!(formatter, "source path is not UTF-8: {}", path.display())
            }
            Self::NoSourceFiles(path) => {
                write!(
                    formatter,
                    "no .sctt source files found under {}",
                    path.display()
                )
            }
            Self::Manifest(error) => error.fmt(formatter),
            Self::Package(error) => error.fmt(formatter),
            Self::Source(error) => error.fmt(formatter),
            Self::Interface(error) => error.fmt(formatter),
            Self::Workspace(message) => formatter.write_str(message),
            Self::LibraryCannotBuild(path) => write!(
                formatter,
                "package is a library and cannot be built as a native executable: {}",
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

impl Error for ProjectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Manifest(error) => Some(error),
            Self::Package(error) => Some(error),
            Self::Source(error) => Some(error),
            Self::Interface(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl ProjectError {
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Package(_) => 3,
            _ => 2,
        }
    }
}

#[derive(Debug)]
pub enum BuildError {
    Project(ProjectError),
    Diagnostics(DiagnosticReport),
    RuntimeArchiveMissing(PathBuf),
    MissingNetworkAdapter,
    MissingHttpServerAdapter,
    MissingSqliteAdapter,
    MissingCompressAdapter,
    Lower(LowerError),
    Codegen(CodegenError),
    Link(LinkError),
    Cache(CacheError),
    Process(ProcessError),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    ApplicationTerminated,
}

impl BuildError {
    pub fn diagnostics(&self) -> Option<&DiagnosticReport> {
        match self {
            Self::Diagnostics(report) => Some(report),
            _ => None,
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Diagnostics(_) => 1,
            Self::Project(error) => error.exit_code(),
            Self::RuntimeArchiveMissing(_) => 2,
            Self::MissingNetworkAdapter => 2,
            Self::MissingHttpServerAdapter => 2,
            Self::MissingSqliteAdapter => 2,
            Self::MissingCompressAdapter => 2,
            Self::Codegen(CodegenError::UnsupportedTarget(_)) => 4,
            Self::Lower(_)
            | Self::Codegen(_)
            | Self::Link(_)
            | Self::Cache(_)
            | Self::Process(_)
            | Self::Io { .. }
            | Self::ApplicationTerminated => 70,
        }
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project(error) => error.fmt(formatter),
            Self::Diagnostics(report) => write!(
                formatter,
                "build failed with {} diagnostic(s)",
                report.diagnostics().len()
            ),
            Self::RuntimeArchiveMissing(path) => {
                write!(formatter, "runtime archive not found at {}", path.display())
            }
            Self::MissingNetworkAdapter => write!(
                formatter,
                "program uses the Network effect but the network adapter archive ({} or SCATTO_NET_ADAPTER_ARCHIVE) is missing",
                scatto_abi::NET_ADAPTER_ARCHIVE_BASENAME
            ),
            Self::MissingHttpServerAdapter => write!(
                formatter,
                "program uses std.http_server but the server adapter archive ({} or SCATTO_HTTP_SERVER_ADAPTER_ARCHIVE) is missing",
                scatto_abi::http_server::HTTP_SERVER_ADAPTER_ARCHIVE_BASENAME
            ),
            Self::MissingSqliteAdapter => write!(
                formatter,
                "program uses std.sqlite but the SQLite adapter archive ({} or SCATTO_SQLITE_ADAPTER_ARCHIVE) is missing",
                scatto_abi::sqlite::SQLITE_ADAPTER_ARCHIVE_BASENAME
            ),
            Self::MissingCompressAdapter => write!(
                formatter,
                "program uses std.compress but the compression adapter archive ({} or SCATTO_COMPRESS_ADAPTER_ARCHIVE) is missing",
                scatto_abi::compress::COMPRESS_ADAPTER_ARCHIVE_BASENAME
            ),
            Self::Lower(error) => write!(formatter, "MIR lowering failed: {error}"),
            Self::Codegen(error) => write!(formatter, "native code generation failed: {error}"),
            Self::Link(error) => error.fmt(formatter),
            Self::Cache(error) => write!(formatter, "build cache failed: {error}"),
            Self::Process(error) => error.fmt(formatter),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
            Self::ApplicationTerminated => {
                formatter.write_str("application terminated without a numeric exit code")
            }
        }
    }
}

impl Error for BuildError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Project(error) => Some(error),
            Self::Lower(error) => Some(error),
            Self::Codegen(error) => Some(error),
            Self::Link(error) => Some(error),
            Self::Cache(error) => Some(error),
            Self::Process(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<ProjectError> for BuildError {
    fn from(error: ProjectError) -> Self {
        Self::Project(error)
    }
}
