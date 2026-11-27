use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_diagnostics::{Diagnostic, DiagnosticCode, DiagnosticReport, Span};
use scatto_hir::{Analysis, AnalysisOptions, ModuleSource, Type, analyze, analyze_with_options};
use scatto_link::SystemLinker;
use scatto_mir::lower;
use scatto_source::{SourceLimits, Vfs};
use scatto_types::{CheckedProgram, check};

use crate::error::ProjectError;
use crate::{BuildError, Manifest};

pub const ARTIFACT_RELATIVE_PATH: &str = "dist/program";
const ENTRY_SOURCE_PATH: &str = "src/main.scatto";
const ENTRY_FUNCTION_NAME: &str = "main";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildProfile {
    Debug,
    Release,
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub profile: BuildProfile,
    pub linker: PathBuf,
    pub runtime_archive: PathBuf,
}

impl BuildOptions {
    pub fn new(linker: impl Into<PathBuf>, runtime_archive: impl Into<PathBuf>) -> Self {
        Self {
            profile: BuildProfile::Debug,
            linker: linker.into(),
            runtime_archive: runtime_archive.into(),
        }
    }
}

#[derive(Debug)]
pub struct CheckOutput {
    report: DiagnosticReport,
    checked: Option<CheckedProgram>,
}

impl CheckOutput {
    pub fn report(&self) -> &DiagnosticReport {
        &self.report
    }

    pub fn revision(&self) -> &str {
        self.report.revision()
    }

    pub fn success(&self) -> bool {
        self.report.success()
    }

    pub fn checked(&self) -> Option<&CheckedProgram> {
        self.checked.as_ref()
    }

    pub(crate) fn into_checked(self) -> Option<CheckedProgram> {
        self.checked
    }
}

#[derive(Debug)]
pub struct BuildOutput {
    pub artifact: PathBuf,
    pub source_revision: String,
}

#[derive(Debug)]
pub struct RunOutput {
    pub exit_code: u8,
    pub artifact: PathBuf,
    pub source_revision: String,
}

#[derive(Debug)]
pub struct Project {
    root: PathBuf,
    manifest: Manifest,
}

impl Project {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, ProjectError> {
        let requested = root.as_ref().to_path_buf();
        let root = fs::canonicalize(&requested).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                ProjectError::RootNotFound(requested.clone())
            } else {
                ProjectError::Io {
                    operation: "resolve project root",
                    path: requested,
                    source: error,
                }
            }
        })?;
        if !root.is_dir() {
            return Err(ProjectError::RootNotDirectory(root));
        }
        let manifest = Manifest::load(&root).map_err(ProjectError::Manifest)?;
        let source_dir = root.join("src");
        require_directory(&source_dir)?;
        require_file(&root.join(ENTRY_SOURCE_PATH))?;
        Ok(Self { root, manifest })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn check(&self) -> Result<CheckOutput, ProjectError> {
        self.check_sources(false)
    }

    pub(crate) fn check_tests(&self) -> Result<CheckOutput, ProjectError> {
        self.check_sources(true)
    }

    fn check_sources(&self, include_tests: bool) -> Result<CheckOutput, ProjectError> {
        let mut vfs =
            Vfs::new(&self.root, SourceLimits::default()).map_err(ProjectError::Source)?;
        let paths = self.source_paths(include_tests)?;
        let mut sources = Vec::with_capacity(paths.len());
        for path in &paths {
            let file = vfs.load(path).map_err(ProjectError::Source)?;
            sources.push(ModuleSource::new(file.path(), file.text().to_owned()));
        }
        let mut analysis = if include_tests {
            analyze_with_options(sources, AnalysisOptions { test_mode: true })
        } else {
            analyze(sources)
        };
        if include_tests {
            validate_test_signatures(&mut analysis);
        }
        let checked = check(&analysis);
        let report = DiagnosticReport::new(vfs.source_revision(), checked.diagnostics.clone())
            .map_err(|error| ProjectError::Io {
                operation: "create diagnostic report",
                path: self.root.clone(),
                source: io::Error::other(error.to_string()),
            })?;
        Ok(CheckOutput {
            report,
            checked: checked.program,
        })
    }

    pub(crate) fn source_paths(&self, include_tests: bool) -> Result<Vec<String>, ProjectError> {
        let mut paths = discover_source_paths(&self.root.join("src"), "src")?;
        if paths.is_empty() {
            return Err(ProjectError::NoSourceFiles(self.root.join("src")));
        }
        if include_tests {
            let tests = self.root.join("tests");
            match fs::symlink_metadata(&tests) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(ProjectError::SymlinkNotAllowed(tests));
                }
                Ok(metadata) if metadata.is_dir() => {
                    paths.extend(discover_source_paths(&tests, "tests")?);
                }
                Ok(_) => return Err(ProjectError::SourceDirectoryMissing(tests)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(ProjectError::Io {
                        operation: "inspect tests directory",
                        path: tests,
                        source,
                    });
                }
            }
        }
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    pub fn build(&self, options: &BuildOptions) -> Result<BuildOutput, BuildError> {
        let _lock = self.acquire_lock()?;
        self.build_locked(options)
    }

    pub fn run(&self, options: &BuildOptions) -> Result<RunOutput, BuildError> {
        let _lock = self.acquire_lock()?;
        let output = self.build_locked(options)?;
        let status = Command::new(&output.artifact)
            .status()
            .map_err(|source| BuildError::Io {
                operation: "execute built program",
                path: output.artifact.clone(),
                source,
            })?;
        let code = status.code().ok_or(BuildError::ApplicationTerminated)?;
        let exit_code = u8::try_from(code).map_err(|_| BuildError::ApplicationTerminated)?;
        Ok(RunOutput {
            exit_code,
            artifact: output.artifact,
            source_revision: output.source_revision,
        })
    }

    fn build_locked(&self, options: &BuildOptions) -> Result<BuildOutput, BuildError> {
        if !options.runtime_archive.is_file() {
            return Err(BuildError::RuntimeArchiveMissing(
                options.runtime_archive.clone(),
            ));
        }
        let checked = self.check()?;
        if !checked.success() {
            return Err(BuildError::Diagnostics(checked.report().clone()));
        }
        let revision = checked.revision().to_owned();
        let checked_program = checked.into_checked().ok_or_else(|| BuildError::Io {
            operation: "retain checked program",
            path: self.root.clone(),
            source: io::Error::other("successful check produced no checked program"),
        })?;
        validate_entry(&checked_program, &revision)?;
        let mir = lower(&checked_program).map_err(BuildError::Lower)?;
        let entry = mir
            .functions
            .iter()
            .find(|function| {
                function.source_path == ENTRY_SOURCE_PATH && function.name == ENTRY_FUNCTION_NAME
            })
            .ok_or_else(|| BuildError::Io {
                operation: "locate MIR entry function",
                path: self.root.join(ENTRY_SOURCE_PATH),
                source: io::Error::other("checked entry function is missing from MIR"),
            })?;
        let export = NativeExport::process_main(entry.id);
        let profile = match options.profile {
            BuildProfile::Debug => CodegenProfile::Debug,
            BuildProfile::Release => CodegenProfile::Release,
        };
        let object = emit_program_object_with_profile(&mir, Some(&export), profile)
            .map_err(BuildError::Codegen)?;

        let dist = self.root.join("dist");
        require_or_create_directory(&dist)?;
        let temporary_dir = self.root.join(".scatto/tmp");
        require_or_create_directory(&temporary_dir)?;
        let object_path = temporary_dir.join(format!("program-{}.o", std::process::id()));
        let _ = fs::remove_file(&object_path);
        write_object(&object_path, &object)?;
        let artifact = self.root.join(ARTIFACT_RELATIVE_PATH);
        let link_result = SystemLinker::new(&options.linker).link(
            &object_path,
            &options.runtime_archive,
            &artifact,
        );
        let _ = fs::remove_file(&object_path);
        link_result.map_err(BuildError::Link)?;
        Ok(BuildOutput {
            artifact,
            source_revision: revision,
        })
    }

    pub(crate) fn acquire_lock(&self) -> Result<File, BuildError> {
        let directory = self.root.join(".scatto");
        require_or_create_directory(&directory)?;
        let path = directory.join("build.lock");
        if let Ok(metadata) = fs::symlink_metadata(&path)
            && metadata.file_type().is_symlink()
        {
            return Err(ProjectError::SymlinkNotAllowed(path).into());
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| BuildError::Io {
                operation: "open build lock",
                path: path.clone(),
                source,
            })?;
        file.lock().map_err(|source| BuildError::Io {
            operation: "lock project build",
            path,
            source,
        })?;
        Ok(file)
    }
}

fn validate_entry(program: &CheckedProgram, revision: &str) -> Result<(), BuildError> {
    let module = program
        .module_by_source_path(ENTRY_SOURCE_PATH)
        .ok_or_else(|| entry_failure(revision, 0, 0, "entry module src/main.scatto is missing"))?;
    let Some(function) = module.function(ENTRY_FUNCTION_NAME) else {
        return Err(entry_failure(
            revision,
            0,
            0,
            "entry module does not define `main`",
        ));
    };
    if !function.signature.parameters.is_empty() {
        return Err(entry_failure(
            revision,
            function.name_span.start_byte(),
            function.name_span.end_byte(),
            "main must not declare parameters",
        ));
    }
    if function.signature.return_type != Type::Unit {
        return Err(entry_failure(
            revision,
            function.name_span.start_byte(),
            function.name_span.end_byte(),
            "main must return Unit",
        ));
    }
    Ok(())
}

fn validate_test_signatures(analysis: &mut Analysis) {
    for module in &analysis.modules {
        if !module.source_path.starts_with("tests/") {
            continue;
        }
        for function in &module.functions {
            if !function.name.starts_with("test_") {
                continue;
            }
            if function.signature.parameters.is_empty()
                && function.signature.return_type == Some(Type::Unit)
            {
                continue;
            }
            analysis.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E6004,
                format!(
                    "test function `{}` must be parameterless and return Unit",
                    function.name
                ),
                Some(function.name_span.clone()),
            ));
        }
    }
}

fn entry_failure(revision: &str, start: usize, end: usize, message: &str) -> BuildError {
    let span = Span::new(ENTRY_SOURCE_PATH, start, end).ok();
    let diagnostic = Diagnostic::error(DiagnosticCode::E6003, message, span);
    match DiagnosticReport::new(revision, vec![diagnostic]) {
        Ok(report) => BuildError::Diagnostics(report),
        Err(error) => BuildError::Io {
            operation: "create entry diagnostic report",
            path: PathBuf::from(ENTRY_SOURCE_PATH),
            source: io::Error::other(error.to_string()),
        },
    }
}

fn discover_source_paths(
    source_root: &Path,
    logical_root: &str,
) -> Result<Vec<String>, ProjectError> {
    let mut paths = BTreeSet::new();
    visit_directory(source_root, logical_root, &mut paths)?;
    Ok(paths.into_iter().collect())
}

fn visit_directory(
    directory: &Path,
    relative: &str,
    paths: &mut BTreeSet<String>,
) -> Result<(), ProjectError> {
    let mut entries = fs::read_dir(directory)
        .map_err(|source| ProjectError::Io {
            operation: "read source directory",
            path: directory.to_path_buf(),
            source,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| ProjectError::Io {
            operation: "read source directory entry",
            path: directory.to_path_buf(),
            source,
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| ProjectError::Io {
            operation: "inspect source entry",
            path: path.clone(),
            source,
        })?;
        if file_type.is_symlink() {
            return Err(ProjectError::SymlinkNotAllowed(path));
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| ProjectError::NonUtf8Path(path.clone()))?;
        let child_relative = format!("{relative}/{name}");
        if file_type.is_dir() {
            visit_directory(&path, &child_relative, paths)?;
        } else if file_type.is_file() && name.ends_with(".scatto") {
            paths.insert(child_relative);
        }
    }
    Ok(())
}

fn require_directory(path: &Path) -> Result<(), ProjectError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(ProjectError::SymlinkNotAllowed(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(ProjectError::SourceDirectoryMissing(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(ProjectError::SourceDirectoryMissing(path.to_path_buf()))
        }
        Err(source) => Err(ProjectError::Io {
            operation: "inspect directory",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn require_file(path: &Path) -> Result<(), ProjectError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(ProjectError::SymlinkNotAllowed(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(ProjectError::EntrySourceMissing(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(ProjectError::EntrySourceMissing(path.to_path_buf()))
        }
        Err(source) => Err(ProjectError::Io {
            operation: "inspect entry source",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn require_or_create_directory(path: &Path) -> Result<(), BuildError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(ProjectError::SymlinkNotAllowed(path.to_path_buf()).into());
        }
        Ok(metadata) if metadata.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(BuildError::Io {
                operation: "create build directory",
                path: path.to_path_buf(),
                source: io::Error::other("path exists but is not a directory"),
            });
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(BuildError::Io {
                operation: "inspect build directory",
                path: path.to_path_buf(),
                source,
            });
        }
    }
    fs::create_dir_all(path).map_err(|source| BuildError::Io {
        operation: "create build directory",
        path: path.to_path_buf(),
        source,
    })
}

fn write_object(path: &Path, object: &[u8]) -> Result<(), BuildError> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|source| BuildError::Io {
            operation: "create intermediate object",
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(object).map_err(|source| BuildError::Io {
        operation: "write intermediate object",
        path: path.to_path_buf(),
        source,
    })
}
