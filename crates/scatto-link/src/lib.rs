use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

const MAX_DIAGNOSTIC_CHARS: usize = 8_192;

#[derive(Debug, Clone, Copy)]
pub enum LinkInputKind {
    Object,
    RuntimeArchive,
    AdapterArchive,
    HttpServerAdapterArchive,
    SqliteAdapterArchive,
    CompressionAdapterArchive,
    NativeAdapterArchive,
}

/// Optional first-party and package adapter archives for one link operation.
#[derive(Debug, Default, Clone, Copy)]
pub struct AdapterArchives<'a> {
    /// Network client adapter.
    pub network: Option<&'a Path>,
    /// HTTP server adapter.
    pub http_server: Option<&'a Path>,
    /// SQLite adapter.
    pub sqlite: Option<&'a Path>,
    /// Optional gzip/zlib compression adapter.
    pub compression: Option<&'a Path>,
    /// Dependency-ordered, validated C-ABI package archives.
    pub native: &'a [PathBuf],
}

impl fmt::Display for LinkInputKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Object => formatter.write_str("object"),
            Self::RuntimeArchive => formatter.write_str("runtime archive"),
            Self::AdapterArchive => formatter.write_str("network adapter archive"),
            Self::HttpServerAdapterArchive => formatter.write_str("HTTP server adapter archive"),
            Self::SqliteAdapterArchive => formatter.write_str("SQLite adapter archive"),
            Self::CompressionAdapterArchive => formatter.write_str("compression adapter archive"),
            Self::NativeAdapterArchive => formatter.write_str("native adapter archive"),
        }
    }
}

#[derive(Debug)]
pub enum LinkError {
    EmptyObjects,
    MissingInput {
        kind: LinkInputKind,
        path: PathBuf,
    },
    InvalidOutput(PathBuf),
    CannotStart {
        linker: PathBuf,
        source: io::Error,
    },
    Failed {
        linker: PathBuf,
        status: ExitStatus,
        stderr: String,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for LinkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyObjects => formatter.write_str("link requires at least one object input"),
            Self::MissingInput { kind, path } => {
                write!(formatter, "missing {kind} input: {}", path.display())
            }
            Self::InvalidOutput(path) => write!(
                formatter,
                "link output must name a file inside an existing directory: {}",
                path.display()
            ),
            Self::CannotStart { linker, source } => write!(
                formatter,
                "cannot start linker {}: {source}; {}",
                linker.display(),
                linker_install_hint()
            ),
            Self::Failed {
                linker,
                status,
                stderr,
            } => write!(
                formatter,
                "linker {} failed with {status}:\n{stderr}",
                linker.display()
            ),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
        }
    }
}

impl Error for LinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CannotStart { source, .. } | Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SystemLinker {
    executable: PathBuf,
}

impl SystemLinker {
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
        }
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// Links an object and runtime archive, replacing the output only on success.
    pub fn link(
        &self,
        object: &Path,
        runtime_archive: &Path,
        output: &Path,
    ) -> Result<(), LinkError> {
        self.link_objects(&[object], runtime_archive, output)
    }

    /// Links ordered object inputs and one runtime archive, replacing the
    /// output only on success.
    pub fn link_objects(
        &self,
        objects: &[&Path],
        runtime_archive: &Path,
        output: &Path,
    ) -> Result<(), LinkError> {
        self.link_objects_with_adapter(objects, runtime_archive, None, output)
    }

    /// Links ordered object inputs, one runtime archive and an optional network
    /// adapter archive, replacing the output only on success.
    ///
    /// The adapter archive is linked after the base runtime so its
    /// `scatto_net_`-prefixed entry points resolve against the shared runtime
    /// symbols. It is supplied only when a program uses the `Network` effect
    /// (ADR 0067, packaging option 2); the base runtime stays TLS-free.
    pub fn link_objects_with_adapter(
        &self,
        objects: &[&Path],
        runtime_archive: &Path,
        adapter_archive: Option<&Path>,
        output: &Path,
    ) -> Result<(), LinkError> {
        self.link_objects_with_adapters(objects, runtime_archive, adapter_archive, None, output)
    }

    /// Links ordered objects, the base runtime and independent optional client
    /// and HTTP server archives.
    pub fn link_objects_with_adapters(
        &self,
        objects: &[&Path],
        runtime_archive: &Path,
        adapter_archive: Option<&Path>,
        http_server_archive: Option<&Path>,
        output: &Path,
    ) -> Result<(), LinkError> {
        self.link_objects_with_sqlite_adapter(
            objects,
            runtime_archive,
            adapter_archive,
            http_server_archive,
            None,
            output,
        )
    }

    /// Links the base runtime and optional network, HTTP server and SQLite adapters.
    pub fn link_objects_with_sqlite_adapter(
        &self,
        objects: &[&Path],
        runtime_archive: &Path,
        adapter_archive: Option<&Path>,
        http_server_archive: Option<&Path>,
        sqlite_adapter_archive: Option<&Path>,
        output: &Path,
    ) -> Result<(), LinkError> {
        self.link_objects_with_adapter_set(
            objects,
            runtime_archive,
            &AdapterArchives {
                network: adapter_archive,
                http_server: http_server_archive,
                sqlite: sqlite_adapter_archive,
                compression: None,
                native: &[],
            },
            output,
        )
    }

    /// Links the base runtime, the existing first-party adapters and any
    /// number of explicitly selected C-ABI package archives. Process adapters
    /// are not link inputs and must be started by the process bridge.
    pub fn link_objects_with_adapter_set(
        &self,
        objects: &[&Path],
        runtime_archive: &Path,
        adapters: &AdapterArchives<'_>,
        output: &Path,
    ) -> Result<(), LinkError> {
        if objects.is_empty() {
            return Err(LinkError::EmptyObjects);
        }
        for object in objects {
            require_file(LinkInputKind::Object, object)?;
        }
        require_file(LinkInputKind::RuntimeArchive, runtime_archive)?;
        if let Some(adapter_archive) = adapters.network {
            require_file(LinkInputKind::AdapterArchive, adapter_archive)?;
        }
        if let Some(http_server_archive) = adapters.http_server {
            require_file(LinkInputKind::HttpServerAdapterArchive, http_server_archive)?;
        }
        if let Some(sqlite_adapter_archive) = adapters.sqlite {
            require_file(LinkInputKind::SqliteAdapterArchive, sqlite_adapter_archive)?;
        }
        if let Some(compression_adapter_archive) = adapters.compression {
            require_file(
                LinkInputKind::CompressionAdapterArchive,
                compression_adapter_archive,
            )?;
        }
        for archive in adapters.native {
            require_file(LinkInputKind::NativeAdapterArchive, archive)?;
        }
        // On Linux, Command may report a missing executable as an exit-127
        // child instead of a spawn error. Preflight so this diagnostic is
        // stable across supported hosts.
        if !linker_is_available(&self.executable) {
            return Err(LinkError::CannotStart {
                linker: self.executable.clone(),
                source: io::Error::new(
                    io::ErrorKind::NotFound,
                    "linker executable was not found or is not executable",
                ),
            });
        }

        let parent = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.is_dir() {
            return Err(LinkError::InvalidOutput(output.to_path_buf()));
        }
        let file_name = output
            .file_name()
            .ok_or_else(|| LinkError::InvalidOutput(output.to_path_buf()))?;
        let mut temporary_name = OsString::from(".");
        temporary_name.push(file_name);
        temporary_name.push(format!(".{}.tmp", std::process::id()));
        let temporary_output = parent.join(temporary_name);

        let _ = fs::remove_file(&temporary_output);
        let mut command = Command::new(&self.executable);
        configure_linker_command_with_native_adapters(
            &mut command,
            objects,
            runtime_archive,
            adapters,
            &temporary_output,
        );
        let result = command.output().map_err(|source| LinkError::CannotStart {
            linker: self.executable.clone(),
            source,
        })?;

        if !result.status.success() {
            let _ = fs::remove_file(&temporary_output);
            return Err(LinkError::Failed {
                linker: self.executable.clone(),
                status: result.status,
                stderr: bounded_diagnostic(&result.stderr),
            });
        }

        fs::rename(&temporary_output, output).map_err(|source| {
            let _ = fs::remove_file(&temporary_output);
            LinkError::Io {
                operation: "replace link output",
                path: output.to_path_buf(),
                source,
            }
        })
    }
}

#[cfg(test)]
fn configure_linker_command(
    command: &mut Command,
    objects: &[&Path],
    runtime_archive: &Path,
    adapter_archive: Option<&Path>,
    http_server_archive: Option<&Path>,
    sqlite_adapter_archive: Option<&Path>,
    output: &Path,
) {
    configure_linker_command_with_native_adapters(
        command,
        objects,
        runtime_archive,
        &AdapterArchives {
            network: adapter_archive,
            http_server: http_server_archive,
            sqlite: sqlite_adapter_archive,
            compression: None,
            native: &[],
        },
        output,
    );
}

fn configure_linker_command_with_native_adapters(
    command: &mut Command,
    objects: &[&Path],
    runtime_archive: &Path,
    adapters: &AdapterArchives<'_>,
    output: &Path,
) {
    #[cfg(target_os = "macos")]
    command.arg("-Wl,-dead_strip");
    #[cfg(target_os = "linux")]
    command.arg("-Wl,--gc-sections");

    command
        .arg("-o")
        .arg(output)
        .args(objects)
        .arg(runtime_archive);

    if let Some(adapter_archive) = adapters.network {
        command.arg(adapter_archive);
    }
    if let Some(http_server_archive) = adapters.http_server {
        command.arg(http_server_archive);
    }
    if let Some(sqlite_adapter_archive) = adapters.sqlite {
        command.arg(sqlite_adapter_archive);
    }
    if let Some(compression_adapter_archive) = adapters.compression {
        command.arg(compression_adapter_archive);
    }
    command.args(adapters.native);

    #[cfg(target_os = "linux")]
    command.args([
        "-lgcc_s",
        "-lutil",
        "-lrt",
        "-lpthread",
        "-lm",
        "-ldl",
        "-lc",
    ]);
}

fn linker_install_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "install Xcode Command Line Tools or configure a linker with CC"
    }
    #[cfg(target_os = "linux")]
    {
        "install a C toolchain such as clang or gcc, or configure a linker with CC"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        "install a supported C toolchain or configure a linker with CC"
    }
}

fn linker_is_available(linker: &Path) -> bool {
    let executable = if linker.components().count() == 1 {
        let paths = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/bin:/usr/bin"));
        std::env::split_paths(&paths)
            .map(|directory| directory.join(linker))
            .find(|candidate| is_executable_file(candidate))
    } else {
        Some(linker.to_path_buf()).filter(|candidate| is_executable_file(candidate))
    };
    executable.is_some()
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn require_file(kind: LinkInputKind, path: &Path) -> Result<(), LinkError> {
    if path.is_file() {
        Ok(())
    } else {
        Err(LinkError::MissingInput {
            kind,
            path: path.to_path_buf(),
        })
    }
}

fn bounded_diagnostic(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let mut chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_DIAGNOSTIC_CHARS {
        return text.into_owned();
    }

    let suffix: String = chars
        .split_off(chars.len() - MAX_DIAGNOSTIC_CHARS)
        .into_iter()
        .collect();
    format!("[linker output truncated]\n{suffix}")
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("{name}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn missing_linker_has_actionable_error_and_preserves_output() {
        let directory = test_dir("missing-linker");
        let object = directory.join("main.o");
        let archive = directory.join("libscatto_runtime.a");
        let output = directory.join("program");
        fs::write(&object, b"object").unwrap();
        fs::write(&archive, b"archive").unwrap();
        fs::write(&output, b"old-output").unwrap();

        let missing = directory.join("linker-does-not-exist");
        let error = SystemLinker::new(&missing)
            .link(&object, &archive, &output)
            .unwrap_err();
        assert!(matches!(&error, LinkError::CannotStart { .. }));
        let message = error.to_string();

        assert!(message.contains("cannot start linker"));
        assert!(message.contains("configure a linker with CC"));
        assert_eq!(fs::read(&output).unwrap(), b"old-output");

        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn non_executable_linker_is_reported_as_cannot_start() {
        let directory = test_dir("non-executable-linker");
        let object = directory.join("main.o");
        let archive = directory.join("libscatto_runtime.a");
        let output = directory.join("program");
        let linker = directory.join("linker");
        fs::write(&object, b"object").unwrap();
        fs::write(&archive, b"archive").unwrap();
        fs::write(&linker, b"not executable").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&linker, fs::Permissions::from_mode(0o644)).unwrap();

        let error = SystemLinker::new(&linker)
            .link(&object, &archive, &output)
            .unwrap_err();

        assert!(matches!(&error, LinkError::CannotStart { .. }));
        assert!(!output.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn empty_object_list_is_rejected_without_touching_output() {
        let directory = test_dir("empty-objects");
        let archive = directory.join("libscatto_runtime.a");
        let output = directory.join("program");
        fs::write(&archive, b"archive").unwrap();
        fs::write(&output, b"old-output").unwrap();

        let error = SystemLinker::new("cc")
            .link_objects(&[], &archive, &output)
            .unwrap_err();

        assert!(matches!(error, LinkError::EmptyObjects));
        assert_eq!(fs::read(&output).unwrap(), b"old-output");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_link_preserves_existing_output() {
        let directory = test_dir("failed-link");
        let object = directory.join("main.o");
        let archive = directory.join("libscatto_runtime.a");
        let output = directory.join("program");
        fs::write(&object, b"not an object").unwrap();
        fs::write(&archive, b"not an archive").unwrap();
        fs::write(&output, b"old-output").unwrap();

        let error = SystemLinker::new("cc")
            .link(&object, &archive, &output)
            .unwrap_err();

        assert!(matches!(error, LinkError::Failed { .. }));
        assert_eq!(fs::read(&output).unwrap(), b"old-output");

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn linker_diagnostic_is_bounded() {
        let input = "x".repeat(MAX_DIAGNOSTIC_CHARS + 20);
        let bounded = bounded_diagnostic(input.as_bytes());

        assert!(bounded.starts_with("[linker output truncated]\n"));
        assert_eq!(
            bounded
                .trim_start_matches("[linker output truncated]\n")
                .chars()
                .count(),
            MAX_DIAGNOSTIC_CHARS
        );
    }

    fn link_arguments(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn adapter_archive_is_linked_after_the_base_runtime_only_when_supplied() {
        let object = Path::new("main.o");
        let runtime = Path::new("libscatto_runtime.a");
        let adapter = Path::new("libscatto_net_adapter.a");
        let output = Path::new("program");

        let mut without = Command::new("cc");
        configure_linker_command(&mut without, &[object], runtime, None, None, None, output);
        let arguments = link_arguments(&without);
        assert!(
            arguments
                .iter()
                .any(|argument| argument == "libscatto_runtime.a")
        );
        assert!(
            !arguments
                .iter()
                .any(|argument| argument == "libscatto_net_adapter.a")
        );

        let mut with = Command::new("cc");
        configure_linker_command(
            &mut with,
            &[object],
            runtime,
            Some(adapter),
            None,
            None,
            output,
        );
        let arguments = link_arguments(&with);
        let runtime_index = arguments
            .iter()
            .position(|argument| argument == "libscatto_runtime.a")
            .expect("base runtime archive");
        let adapter_index = arguments
            .iter()
            .position(|argument| argument == "libscatto_net_adapter.a")
            .expect("network adapter archive");
        assert!(adapter_index > runtime_index);
    }

    #[test]
    fn compression_archive_is_independently_optional_and_linked_after_runtime() {
        let object = Path::new("main.o");
        let runtime = Path::new("libscatto_runtime.a");
        let compression = Path::new("libscatto_compress_adapter.a");
        let output = Path::new("program");

        let mut without = Command::new("cc");
        configure_linker_command_with_native_adapters(
            &mut without,
            &[object],
            runtime,
            &AdapterArchives::default(),
            output,
        );
        assert!(
            !link_arguments(&without)
                .iter()
                .any(|argument| argument == "libscatto_compress_adapter.a")
        );

        let mut with = Command::new("cc");
        configure_linker_command_with_native_adapters(
            &mut with,
            &[object],
            runtime,
            &AdapterArchives {
                compression: Some(compression),
                ..AdapterArchives::default()
            },
            output,
        );
        let arguments = link_arguments(&with);
        let runtime_index = arguments
            .iter()
            .position(|argument| argument == "libscatto_runtime.a")
            .expect("base runtime archive");
        let compression_index = arguments
            .iter()
            .position(|argument| argument == "libscatto_compress_adapter.a")
            .expect("compression archive");
        assert!(compression_index > runtime_index);
    }
}
