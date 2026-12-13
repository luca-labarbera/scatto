use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use scatto_cache::Cache;
use scatto_cranelift::{
    CodegenProfile, NativeExport, emit_program_object_with_profile, optimization_identity,
};
use scatto_db::WorkspaceState;
use scatto_diagnostics::{Diagnostic, DiagnosticCode, DiagnosticReport, Span};
use scatto_effects::Effect;
use scatto_hir::{Analysis, AnalysisOptions, BuiltinModule, CallTarget, ModuleSource, Type};
use scatto_interface::{PackageInterface, compute as compute_interfaces};
use scatto_link::{AdapterArchives, SystemLinker};
use scatto_mir::lower_owned;
use scatto_package::Lockfile;
use scatto_source::{SourceLimits, Vfs};
use scatto_types::{
    CheckedBlock, CheckedExpr, CheckedExprKind, CheckedProgram, CheckedStmt, ElseBranch, TypedHole,
    check,
};
use sha2::Digest;

use crate::error::ProjectError;
use crate::packages::{PackageCacheMode, PinnedNativeArchive, prepare_dependencies};
use crate::permission::{entry_policy_diagnostics, restricted_execution_command};
use crate::{BuildError, MAX_NATIVE_ADAPTER_ARTIFACT_BYTES, Manifest, RunPolicy};

/// Whether the program calls a compiler-recognised `std.http` operation.
///
/// This is the precise adapter trigger (ADR 0067 option 2): only a program
/// that actually issues an HTTP operation needs the adapter symbols, so a
/// program that merely declares the broader `Network` effect still links no
/// TLS adapter.
fn program_requires_network(program: &CheckedProgram) -> bool {
    program_uses_builtin_module(program, BuiltinModule::StdHttp)
}

fn program_requires_http_server(program: &CheckedProgram) -> bool {
    program_uses_builtin_module(program, BuiltinModule::StdHttpServer)
}

fn program_requires_sqlite(program: &CheckedProgram) -> bool {
    // `std.sql` values and kind descriptors are pure codecs implemented by
    // the base runtime. Only database operations in `std.sqlite` need the
    // optional adapter archive.
    program_uses_builtin_module(program, BuiltinModule::StdSqlite)
}

fn program_requires_compress(program: &CheckedProgram) -> bool {
    program_uses_builtin_module(program, BuiltinModule::StdCompress)
}

fn program_uses_builtin_module(program: &CheckedProgram, module: BuiltinModule) -> bool {
    program
        .modules
        .iter()
        .flat_map(|module| module.functions.iter())
        .any(|function| block_uses_builtin_module(&function.body, module))
}

fn block_uses_builtin_module(block: &CheckedBlock, module: BuiltinModule) -> bool {
    block
        .statements
        .iter()
        .any(|statement| statement_uses_builtin_module(statement, module))
}

fn statement_uses_builtin_module(statement: &CheckedStmt, module: BuiltinModule) -> bool {
    match statement {
        CheckedStmt::Using { value, .. }
        | CheckedStmt::Let { value, .. }
        | CheckedStmt::Assign { value, .. } => expression_uses_builtin_module(value, module),
        CheckedStmt::Return { value, .. } => value
            .as_ref()
            .is_some_and(|value| expression_uses_builtin_module(value, module)),
        CheckedStmt::If {
            condition,
            then_block,
            else_branch,
            ..
        } => {
            expression_uses_builtin_module(condition, module)
                || block_uses_builtin_module(then_block, module)
                || else_branch.as_ref().is_some_and(|branch| match branch {
                    ElseBranch::Block(block) => block_uses_builtin_module(block, module),
                    ElseBranch::If(statement) => statement_uses_builtin_module(statement, module),
                })
        }
        CheckedStmt::While {
            condition, body, ..
        } => {
            expression_uses_builtin_module(condition, module)
                || block_uses_builtin_module(body, module)
        }
        CheckedStmt::ForEach { iterable, body, .. } => {
            expression_uses_builtin_module(iterable, module)
                || block_uses_builtin_module(body, module)
        }
        CheckedStmt::Expr { expr, .. } => expression_uses_builtin_module(expr, module),
        CheckedStmt::Break { .. } | CheckedStmt::Continue { .. } => false,
    }
}

fn expression_uses_builtin_module(expression: &CheckedExpr, module: BuiltinModule) -> bool {
    match &expression.kind {
        CheckedExprKind::Call { target, arguments } => {
            matches!(
                target,
                CallTarget::Builtin(function) if function.module() == module
                    && (module != BuiltinModule::StdHttp || function.effects().contains(&Effect::Network))
            ) || arguments
                .iter()
                .any(|argument| expression_uses_builtin_module(argument, module))
        }
        CheckedExprKind::TaskIntrinsic {
            intrinsic,
            arguments,
        } => {
            (intrinsic.module() == module
                && (module != BuiltinModule::StdHttp
                    || intrinsic.effects().contains(&Effect::Network)))
                || arguments
                    .iter()
                    .any(|argument| expression_uses_builtin_module(argument, module))
        }
        CheckedExprKind::TimeSleep { delay } => {
            module == BuiltinModule::StdTime || expression_uses_builtin_module(delay, module)
        }
        CheckedExprKind::Group(inner)
        | CheckedExprKind::Await(inner)
        | CheckedExprKind::Try(inner)
        | CheckedExprKind::Field { base: inner, .. }
        | CheckedExprKind::TupleField { base: inner, .. }
        | CheckedExprKind::Unary(_, inner) => expression_uses_builtin_module(inner, module),
        CheckedExprKind::Tuple(elements) => elements
            .iter()
            .any(|element| expression_uses_builtin_module(element, module)),
        CheckedExprKind::Struct { fields, .. } => fields
            .iter()
            .any(|field| expression_uses_builtin_module(&field.value, module)),
        CheckedExprKind::Constructor { arguments, .. } => arguments
            .iter()
            .any(|argument| expression_uses_builtin_module(argument, module)),
        CheckedExprKind::ServerRun { server, .. } => {
            module == BuiltinModule::StdHttpServer || expression_uses_builtin_module(server, module)
        }
        CheckedExprKind::Match { scrutinee, arms } => {
            expression_uses_builtin_module(scrutinee, module)
                || arms
                    .iter()
                    .any(|arm| expression_uses_builtin_module(&arm.value, module))
        }
        CheckedExprKind::Binary(_, left, right) => {
            expression_uses_builtin_module(left, module)
                || expression_uses_builtin_module(right, module)
        }
        _ => false,
    }
}

/// Selects the adapter archive for the link step.
///
/// A program that reaches `Network` must supply the adapter archive; the base
/// runtime stays TLS-free and no adapter is linked otherwise.
fn select_adapter_archive(
    requires_network: bool,
    configured: Option<&Path>,
) -> Result<Option<&Path>, BuildError> {
    if !requires_network {
        return Ok(None);
    }
    configured
        .map(Some)
        .ok_or(BuildError::MissingNetworkAdapter)
}

fn select_http_server_archive(
    requires_server: bool,
    configured: Option<&Path>,
) -> Result<Option<&Path>, BuildError> {
    if !requires_server {
        return Ok(None);
    }
    configured
        .map(Some)
        .ok_or(BuildError::MissingHttpServerAdapter)
}

fn select_sqlite_adapter_archive(
    requires_sqlite: bool,
    configured: Option<&Path>,
) -> Result<Option<&Path>, BuildError> {
    if !requires_sqlite {
        return Ok(None);
    }
    configured.map(Some).ok_or(BuildError::MissingSqliteAdapter)
}

fn select_compress_adapter_archive(
    requires_compress: bool,
    configured: Option<&Path>,
) -> Result<Option<&Path>, BuildError> {
    if !requires_compress {
        return Ok(None);
    }
    configured
        .map(Some)
        .ok_or(BuildError::MissingCompressAdapter)
}

pub const ARTIFACT_RELATIVE_PATH: &str = "dist/program";
pub const MANIFEST_RELATIVE_PATH: &str = "scatto.toml";
pub const LOCK_RELATIVE_PATH: &str = "scatto.lock";
pub(crate) const ENTRY_SOURCE_PATH: &str = "src/main.sctt";
pub(crate) const ENTRY_FUNCTION_NAME: &str = "main";
const CACHE_NAMESPACE: &str = "executables";
const CACHE_ARTIFACT_KIND: &str = "native-executable";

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
    /// Optional network adapter archive, linked only when the program uses the
    /// `Network` effect (ADR 0067, packaging option 2).
    pub adapter_archive: Option<PathBuf>,
    /// Optional HTTP server adapter, linked only for `std.http_server`.
    pub http_server_adapter_archive: Option<PathBuf>,
    /// Optional SQLite adapter archive, linked only when a checked program uses std.sqlite.
    pub sqlite_adapter_archive: Option<PathBuf>,
    /// Optional gzip/zlib adapter archive, linked only when a checked program
    /// uses std.compress.
    pub compress_adapter_archive: Option<PathBuf>,
    pub cache_root: Option<PathBuf>,
}

impl BuildOptions {
    pub fn new(linker: impl Into<PathBuf>, runtime_archive: impl Into<PathBuf>) -> Self {
        Self {
            profile: BuildProfile::Debug,
            linker: linker.into(),
            runtime_archive: runtime_archive.into(),
            adapter_archive: None,
            http_server_adapter_archive: None,
            sqlite_adapter_archive: None,
            compress_adapter_archive: None,
            cache_root: None,
        }
    }

    pub fn with_adapter_archive(mut self, archive: impl Into<PathBuf>) -> Self {
        self.adapter_archive = Some(archive.into());
        self
    }

    pub fn with_http_server_adapter_archive(mut self, archive: impl Into<PathBuf>) -> Self {
        self.http_server_adapter_archive = Some(archive.into());
        self
    }

    pub fn with_sqlite_adapter_archive(mut self, archive: impl Into<PathBuf>) -> Self {
        self.sqlite_adapter_archive = Some(archive.into());
        self
    }

    pub fn with_compress_adapter_archive(mut self, archive: impl Into<PathBuf>) -> Self {
        self.compress_adapter_archive = Some(archive.into());
        self
    }

    pub fn with_cache_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.cache_root = Some(root.into());
        self
    }

    /// Both build and test objects can reference builtins outside the entry's call graph.
    pub(crate) fn first_party_adapter_archives(
        &self,
        program: &CheckedProgram,
    ) -> Result<AdapterArchives<'_>, BuildError> {
        Ok(AdapterArchives {
            network: select_adapter_archive(
                program_requires_network(program),
                self.adapter_archive.as_deref(),
            )?,
            http_server: select_http_server_archive(
                program_requires_http_server(program),
                self.http_server_adapter_archive.as_deref(),
            )?,
            sqlite: select_sqlite_adapter_archive(
                program_requires_sqlite(program),
                self.sqlite_adapter_archive.as_deref(),
            )?,
            compression: select_compress_adapter_archive(
                program_requires_compress(program),
                self.compress_adapter_archive.as_deref(),
            )?,
            native: &[],
        })
    }
}

#[derive(Debug)]
pub struct CheckOutput {
    report: DiagnosticReport,
    analysis: Arc<Analysis>,
    sources: Vec<ModuleSource>,
    local_paths: Vec<String>,
    native_adapter_archives: Vec<PinnedNativeArchive>,
    checked: Option<CheckedProgram>,
    holes: Vec<TypedHole>,
    interfaces: Option<PackageInterface>,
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

    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    pub fn sources(&self) -> &[ModuleSource] {
        &self.sources
    }

    pub fn local_paths(&self) -> &[String] {
        &self.local_paths
    }

    pub fn checked(&self) -> Option<&CheckedProgram> {
        self.checked.as_ref()
    }

    pub fn holes(&self) -> &[TypedHole] {
        &self.holes
    }

    pub fn interfaces(&self) -> Option<&PackageInterface> {
        self.interfaces.as_ref()
    }

    pub(crate) fn into_checked(self) -> Option<CheckedProgram> {
        self.checked
    }
}

#[derive(Debug)]
pub struct BuildOutput {
    pub artifact: PathBuf,
    pub source_revision: String,
    pub cache_hit: bool,
    pub cache_corruption_recovered: bool,
    pub timings: BuildTimings,
}

/// Monotonic phase measurements from one real production build.
///
/// `None` means the phase was not executed, typically because a verified cache
/// hit skipped MIR, code generation and linking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuildTimings {
    pub check: Option<Duration>,
    pub cache_lookup: Option<Duration>,
    pub mir: Option<Duration>,
    pub codegen: Option<Duration>,
    pub object_write: Option<Duration>,
    pub link: Option<Duration>,
    pub cache_publish: Option<Duration>,
    pub total: Option<Duration>,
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

pub(crate) struct LoadedAnalysis {
    pub(crate) analysis: Arc<Analysis>,
    pub(crate) sources: Vec<ModuleSource>,
    pub(crate) local_paths: Vec<String>,
    pub(crate) dependency_lock: Option<Lockfile>,
    pub(crate) native_adapter_archives: Vec<PinnedNativeArchive>,
    pub(crate) revision: String,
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
        if manifest.package().kind() == "bin" {
            require_file(&root.join(ENTRY_SOURCE_PATH))?;
        }
        Ok(Self { root, manifest })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn check(&self) -> Result<CheckOutput, ProjectError> {
        self.check_sources(false, false, PackageCacheMode::EvictCorrupt)
    }

    pub(crate) fn check_tests(&self) -> Result<CheckOutput, ProjectError> {
        self.check_sources(true, false, PackageCacheMode::EvictCorrupt)
    }

    pub fn check_read_only(&self) -> Result<CheckOutput, ProjectError> {
        self.check_sources(false, false, PackageCacheMode::ReadOnly)
    }

    pub(crate) fn check_tests_read_only(&self) -> Result<CheckOutput, ProjectError> {
        self.check_sources(true, false, PackageCacheMode::ReadOnly)
    }

    fn check_sources(
        &self,
        include_tests: bool,
        include_interfaces: bool,
        cache_mode: PackageCacheMode,
    ) -> Result<CheckOutput, ProjectError> {
        let LoadedAnalysis {
            analysis,
            sources,
            local_paths,
            native_adapter_archives,
            revision,
            ..
        } = self.load_analysis(include_tests, cache_mode)?;
        let interfaces = if include_interfaces && analysis.diagnostics.is_empty() {
            Some(compute_interfaces(&analysis, &sources).map_err(ProjectError::Interface)?)
        } else {
            None
        };
        let checked = check(&analysis);
        let report =
            DiagnosticReport::new(revision, checked.diagnostics.clone()).map_err(|error| {
                ProjectError::Io {
                    operation: "create diagnostic report",
                    path: self.root.clone(),
                    source: io::Error::other(error.to_string()),
                }
            })?;
        Ok(CheckOutput {
            report,
            analysis,
            sources,
            local_paths,
            native_adapter_archives,
            checked: checked.program,
            holes: checked.holes,
            interfaces,
        })
    }

    pub(crate) fn load_analysis(
        &self,
        include_tests: bool,
        cache_mode: PackageCacheMode,
    ) -> Result<LoadedAnalysis, ProjectError> {
        let mut vfs =
            Vfs::new(&self.root, SourceLimits::default()).map_err(ProjectError::Source)?;
        let paths = self.source_paths(include_tests)?;
        let mut sources = Vec::with_capacity(paths.len());
        for path in &paths {
            let file = vfs.load(path).map_err(ProjectError::Source)?;
            sources.push(ModuleSource::new(file.path(), file.text().to_owned()));
        }
        let packages = prepare_dependencies(&self.root, self.manifest.dependencies(), cache_mode)
            .map_err(ProjectError::Package)?;
        let package_fingerprint = packages.fingerprint;
        let native_adapter_archives = packages.native_adapter_archives;
        sources.extend(packages.sources);
        let interface_sources = sources.clone();
        let workspace = WorkspaceState::from_sources_with_scope_options(
            sources
                .iter()
                .map(|source| (source.path().to_owned(), source.text().to_owned())),
            AnalysisOptions {
                test_mode: include_tests,
            },
            package_fingerprint,
        )
        .map_err(ProjectError::Workspace)?;
        let mut analysis = workspace.analysis();
        if include_tests {
            let mut owned = match Arc::try_unwrap(analysis) {
                Ok(analysis) => analysis,
                Err(analysis) => (*analysis).clone(),
            };
            validate_test_signatures(&mut owned);
            analysis = Arc::new(owned);
        }
        let revision = workspace.revision();
        Ok(LoadedAnalysis {
            analysis,
            sources: interface_sources,
            local_paths: paths,
            dependency_lock: packages.lock,
            native_adapter_archives,
            revision,
        })
    }

    pub fn source_paths(&self, include_tests: bool) -> Result<Vec<String>, ProjectError> {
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
        self.build_locked(options, None)
    }

    pub fn run(
        &self,
        options: &BuildOptions,
        policy: &RunPolicy,
        arguments: &[OsString],
    ) -> Result<RunOutput, BuildError> {
        let _lock = self.acquire_lock()?;
        let output = self.build_locked(options, Some(policy))?;
        let status =
            restricted_execution_command(&output.artifact, &self.root, &self.manifest, policy)?
                .args(arguments)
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

    fn build_locked(
        &self,
        options: &BuildOptions,
        policy: Option<&RunPolicy>,
    ) -> Result<BuildOutput, BuildError> {
        let build_started = Instant::now();
        let mut timings = BuildTimings::default();
        if self.manifest.package().kind() != "bin" {
            return Err(ProjectError::LibraryCannotBuild(self.root.clone()).into());
        }
        if !options.runtime_archive.is_file() {
            return Err(BuildError::RuntimeArchiveMissing(
                options.runtime_archive.clone(),
            ));
        }
        let check_started = Instant::now();
        let checked = self.check_sources(false, true, PackageCacheMode::EvictCorrupt)?;
        timings.check = Some(check_started.elapsed());
        if !checked.success() {
            return Err(BuildError::Diagnostics(checked.report().clone()));
        }
        let revision = checked.revision().to_owned();
        let native_adapter_archives = checked.native_adapter_archives.clone();
        let interfaces = checked
            .interfaces()
            .cloned()
            .ok_or_else(|| BuildError::Io {
                operation: "compute build interfaces",
                path: self.root.clone(),
                source: io::Error::other("successful check produced no package interface"),
            })?;
        let checked_program = checked.into_checked().ok_or_else(|| BuildError::Io {
            operation: "retain checked program",
            path: self.root.clone(),
            source: io::Error::other("successful check produced no checked program"),
        })?;
        validate_entry(&checked_program, &revision)?;
        if let Some(policy) = policy {
            let diagnostics = entry_policy_diagnostics(&checked_program, &self.manifest, policy);
            if !diagnostics.is_empty() {
                let report =
                    DiagnosticReport::new(revision.clone(), diagnostics).map_err(|error| {
                        BuildError::Io {
                            operation: "create permission diagnostic report",
                            path: self.root.clone(),
                            source: io::Error::other(error.to_string()),
                        }
                    })?;
                return Err(BuildError::Diagnostics(report));
            }
        }

        let mut adapters = options.first_party_adapter_archives(&checked_program)?;
        let cache_started = Instant::now();
        let cache = Cache::open(resolve_cache_root(options)).map_err(BuildError::Cache)?;
        let cache_key = build_cache_key(
            options,
            &revision,
            &interfaces,
            &native_adapter_archives,
            adapters.compression,
        )?;
        let _cache_lock = cache
            .lock_key(CACHE_NAMESPACE, &cache_key)
            .map_err(BuildError::Cache)?;
        let lookup = cache
            .lookup(CACHE_NAMESPACE, &cache_key)
            .map_err(BuildError::Cache)?;
        timings.cache_lookup = Some(cache_started.elapsed());
        let dist = self.root.join("dist");
        require_or_create_directory(&dist)?;
        let temporary_dir = self.root.join(".scatto/tmp");
        require_or_create_directory(&temporary_dir)?;
        let artifact = self.root.join(ARTIFACT_RELATIVE_PATH);
        if let Some(cached) = lookup.artifact {
            materialize_cached_artifact(&cached, &artifact, &temporary_dir)?;
            timings.total = Some(build_started.elapsed());
            return Ok(BuildOutput {
                artifact,
                source_revision: revision,
                cache_hit: true,
                cache_corruption_recovered: lookup.corruption_recovered,
                timings,
            });
        }

        let mir_started = Instant::now();
        let mir = lower_owned(checked_program).map_err(BuildError::Lower)?;
        timings.mir = Some(mir_started.elapsed());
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
        let codegen_started = Instant::now();
        let object = emit_program_object_with_profile(&mir, Some(&export), profile)
            .map_err(BuildError::Codegen)?;
        timings.codegen = Some(codegen_started.elapsed());

        let staged_native_archives =
            stage_pinned_native_archives(&native_adapter_archives, &temporary_dir)?;
        let object_write_started = Instant::now();
        let object_path = temporary_dir.join(format!("program-{}.o", std::process::id()));
        let _ = fs::remove_file(&object_path);
        write_object(&object_path, &object)?;
        timings.object_write = Some(object_write_started.elapsed());
        adapters.native = &staged_native_archives.paths;
        let link_started = Instant::now();
        let link_result = SystemLinker::new(&options.linker).link_objects_with_adapter_set(
            &[&object_path],
            &options.runtime_archive,
            &adapters,
            &artifact,
        );
        let _ = fs::remove_file(&object_path);
        link_result.map_err(BuildError::Link)?;
        timings.link = Some(link_started.elapsed());
        let publish_started = Instant::now();
        cache
            .publish_file(
                CACHE_NAMESPACE,
                &cache_key,
                CACHE_ARTIFACT_KIND,
                &artifact,
                BTreeMap::from([
                    (
                        "public_surface_hash".to_owned(),
                        interfaces.public_surface_hash.clone(),
                    ),
                    (
                        "private_code_hash".to_owned(),
                        interfaces.private_code_hash.clone(),
                    ),
                    (
                        "generic_bodies_hash".to_owned(),
                        interfaces.generic_bodies_hash.clone(),
                    ),
                    (
                        "profile".to_owned(),
                        profile_name(options.profile).to_owned(),
                    ),
                    ("source_revision".to_owned(), revision.clone()),
                ]),
            )
            .map_err(BuildError::Cache)?;
        timings.cache_publish = Some(publish_started.elapsed());
        timings.total = Some(build_started.elapsed());
        Ok(BuildOutput {
            artifact,
            source_revision: revision,
            cache_hit: false,
            cache_corruption_recovered: lookup.corruption_recovered,
            timings,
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
        .ok_or_else(|| entry_failure(revision, 0, 0, "entry module src/main.sctt is missing"))?;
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

fn resolve_cache_root(options: &BuildOptions) -> PathBuf {
    options
        .cache_root
        .clone()
        .unwrap_or_else(default_cache_root)
}

/// Returns the cache root used when `BuildOptions` does not override it.
pub fn default_cache_root() -> PathBuf {
    if let Some(root) = std::env::var_os("SCATTO_HOME") {
        return PathBuf::from(root).join("cache");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".scatto/cache");
    }
    std::env::temp_dir().join("scatto-cache")
}

fn build_cache_key(
    options: &BuildOptions,
    revision: &str,
    interfaces: &PackageInterface,
    native_adapter_archives: &[PinnedNativeArchive],
    compress_adapter: Option<&Path>,
) -> Result<String, BuildError> {
    let compiler = std::env::current_exe().map_err(|source| BuildError::Io {
        operation: "locate compiler for cache identity",
        path: PathBuf::from("compiler executable"),
        source,
    })?;
    let compiler_hash = hash_file(&compiler, "hash compiler for cache identity")?;
    let runtime_hash = hash_file(
        &options.runtime_archive,
        "hash runtime archive for cache identity",
    )?;
    let adapter_hash = options
        .adapter_archive
        .as_deref()
        .map(|path| hash_file(path, "hash network adapter for cache identity"))
        .transpose()?;
    let http_server_adapter_hash = options
        .http_server_adapter_archive
        .as_deref()
        .map(|path| hash_file(path, "hash HTTP server adapter for cache identity"))
        .transpose()?;
    let sqlite_adapter_hash = options
        .sqlite_adapter_archive
        .as_deref()
        .map(|path| hash_file(path, "hash SQLite adapter for cache identity"))
        .transpose()?;
    let compress_adapter_hash = compress_adapter
        .map(|path| hash_file(path, "hash compression adapter for cache identity"))
        .transpose()?;
    let linker = linker_identity(&options.linker)?;

    let mut hasher = KeyHasher::new();
    hasher.field(b"scatto-build-cache");
    hasher.field(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.field(scatto_cache::CACHE_SCHEMA_VERSION.to_string().as_bytes());
    hasher.field(scatto_abi::ABI_VERSION.as_bytes());
    hasher.field(b"2026");
    hasher.field(target_identity().as_bytes());
    hasher.field(profile_name(options.profile).as_bytes());
    let codegen_profile = match options.profile {
        BuildProfile::Debug => CodegenProfile::Debug,
        BuildProfile::Release => CodegenProfile::Release,
    };
    hasher.field(optimization_identity(codegen_profile).as_bytes());
    hasher.field(revision.as_bytes());
    hasher.field(compiler_hash.as_bytes());
    hasher.field(runtime_hash.as_bytes());
    hasher.field(adapter_hash.as_deref().unwrap_or("missing").as_bytes());
    hasher.field(
        http_server_adapter_hash
            .as_deref()
            .unwrap_or("missing")
            .as_bytes(),
    );
    hasher.field(
        sqlite_adapter_hash
            .as_deref()
            .unwrap_or("missing")
            .as_bytes(),
    );
    hasher.field(
        compress_adapter_hash
            .as_deref()
            .unwrap_or("missing")
            .as_bytes(),
    );
    hasher.field(native_adapter_archives.len().to_string().as_bytes());
    for archive in native_adapter_archives {
        hasher.field(archive.sha256.as_bytes());
    }
    hasher.field(linker.as_bytes());
    hasher.field(interfaces.public_surface_hash.as_bytes());
    hasher.field(interfaces.private_code_hash.as_bytes());
    hasher.field(interfaces.generic_bodies_hash.as_bytes());
    for module in &interfaces.modules {
        hasher.field(module.source_path.as_bytes());
        hasher.field(module.module_path.as_bytes());
        hasher.field(module.source_hash.as_bytes());
        hasher.field(module.public_surface_hash.as_bytes());
        hasher.field(module.layout_hash.as_bytes());
        hasher.field(module.private_code_hash.as_bytes());
        hasher.field(module.generic_bodies_hash.as_bytes());
    }
    for name in [
        "SDKROOT",
        "DEVELOPER_DIR",
        "MACOSX_DEPLOYMENT_TARGET",
        "LIBRARY_PATH",
        "PATH",
    ] {
        hasher.field(name.as_bytes());
        hasher.field(std::env::var(name).unwrap_or_default().as_bytes());
    }
    Ok(hasher.finish())
}

fn materialize_cached_artifact(
    cached: &Path,
    artifact: &Path,
    temporary_dir: &Path,
) -> Result<(), BuildError> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temporary = temporary_dir.join(format!("cached-program-{}-{nonce}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    fs::copy(cached, &temporary).map_err(|source| BuildError::Io {
        operation: "copy cached executable",
        path: cached.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&temporary)
            .map_err(|source| BuildError::Io {
                operation: "inspect cached executable permissions",
                path: temporary.clone(),
                source,
            })?
            .permissions();
        permissions.set_mode(permissions.mode() | 0o100);
        fs::set_permissions(&temporary, permissions).map_err(|source| BuildError::Io {
            operation: "mark cached executable runnable",
            path: temporary.clone(),
            source,
        })?;
    }
    File::open(&temporary)
        .and_then(|file| file.sync_all())
        .map_err(|source| BuildError::Io {
            operation: "sync cached executable",
            path: temporary.clone(),
            source,
        })?;
    fs::rename(&temporary, artifact).map_err(|source| BuildError::Io {
        operation: "commit cached executable",
        path: artifact.to_path_buf(),
        source,
    })
}

fn hash_file(path: &Path, operation: &'static str) -> Result<String, BuildError> {
    let mut file = File::open(path).map_err(|source| BuildError::Io {
        operation,
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|source| BuildError::Io {
            operation,
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

struct StagedNativeArchives {
    directory: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

impl Drop for StagedNativeArchives {
    fn drop(&mut self) {
        if let Some(directory) = &self.directory {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

fn stage_pinned_native_archives(
    archives: &[PinnedNativeArchive],
    temporary_dir: &Path,
) -> Result<StagedNativeArchives, BuildError> {
    if archives.is_empty() {
        return Ok(StagedNativeArchives {
            directory: None,
            paths: Vec::new(),
        });
    }
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let directory = loop {
        let nonce = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let candidate =
            temporary_dir.join(format!("native-adapters-{}-{nonce}", std::process::id()));
        let create_result = create_private_directory(&candidate);
        match create_result {
            Ok(()) => break candidate,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(BuildError::Io {
                    operation: "create private native adapter staging directory",
                    path: candidate,
                    source,
                });
            }
        }
    };
    let mut staged = StagedNativeArchives {
        directory: Some(directory),
        paths: Vec::with_capacity(archives.len()),
    };
    for (index, archive) in archives.iter().enumerate() {
        let source_path = &archive.path;
        let expected = &archive.sha256;
        let staged_path = staged
            .directory
            .as_ref()
            .expect("created above")
            .join(format!("adapter-{index}.a"));
        let mut source = open_pinned_source(source_path).map_err(|source| BuildError::Io {
            operation: "open pinned native adapter for staging",
            path: source_path.clone(),
            source,
        })?;
        let mut destination = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged_path)
            .map_err(|source| BuildError::Io {
                operation: "create staged native adapter archive",
                path: staged_path.clone(),
                source,
            })?;
        let mut hasher = sha2::Sha256::new();
        let mut copied = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = source.read(&mut buffer).map_err(|source| BuildError::Io {
                operation: "read pinned native adapter for staging",
                path: source_path.clone(),
                source,
            })?;
            if read == 0 {
                break;
            }
            copied = copied.saturating_add(read as u64);
            if copied > MAX_NATIVE_ADAPTER_ARTIFACT_BYTES {
                return Err(BuildError::Io {
                    operation: "validate staged native adapter size",
                    path: source_path.clone(),
                    source: io::Error::new(
                        io::ErrorKind::InvalidData,
                        "native adapter exceeds size limit",
                    ),
                });
            }
            hasher.update(&buffer[..read]);
            destination
                .write_all(&buffer[..read])
                .map_err(|source| BuildError::Io {
                    operation: "write staged native adapter archive",
                    path: staged_path.clone(),
                    source,
                })?;
        }
        let actual = format!("{:x}", hasher.finalize());
        if actual != *expected {
            return Err(BuildError::Io {
                operation: "verify staged native adapter digest",
                path: source_path.clone(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("pinned SHA-256 mismatch: expected {expected}, got {actual}"),
                ),
            });
        }
        drop(destination);
        staged.paths.push(staged_path);
    }
    Ok(staged)
}

pub(crate) fn open_pinned_source(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "native adapter archive is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(unix)]
pub(crate) fn create_private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(not(unix))]
pub(crate) fn create_private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

fn linker_identity(linker: &Path) -> Result<String, BuildError> {
    let resolved = if linker.components().count() == 1 {
        std::env::var_os("PATH")
            .and_then(|path| {
                std::env::split_paths(&path)
                    .map(|directory| directory.join(linker))
                    .find(|candidate| candidate.is_file())
            })
            .unwrap_or_else(|| linker.to_path_buf())
    } else {
        linker.to_path_buf()
    };
    let mut hasher = KeyHasher::new();
    hasher.field(linker.to_string_lossy().as_bytes());
    if resolved.is_file() {
        let canonical = fs::canonicalize(&resolved).map_err(|source| BuildError::Io {
            operation: "resolve linker identity",
            path: resolved.clone(),
            source,
        })?;
        hasher.field(canonical.to_string_lossy().as_bytes());
        hasher.field(hash_file(&canonical, "hash linker for cache identity")?.as_bytes());
    } else {
        hasher.field(b"missing-linker");
    }
    Ok(hasher.finish())
}

fn target_identity() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

fn profile_name(profile: BuildProfile) -> &'static str {
    match profile {
        BuildProfile::Debug => "debug",
        BuildProfile::Release => "release",
    }
}

struct KeyHasher(blake3::Hasher);

impl KeyHasher {
    fn new() -> Self {
        Self(blake3::Hasher::new())
    }

    fn field(&mut self, value: &[u8]) {
        self.0.update(&(value.len() as u64).to_le_bytes());
        self.0.update(value);
    }

    fn finish(self) -> String {
        self.0.finalize().to_hex().to_string()
    }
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
        } else if file_type.is_file() && name.ends_with(".sctt") {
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

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn staged_adapters_keep_verified_bytes_and_reject_a_changed_archive() {
        let parent = TempParent::new();
        let path = parent.0.join("original.a");
        let original = b"validated archive bytes";
        fs::write(&path, original).unwrap();
        let archives = [PinnedNativeArchive {
            path: path.clone(),
            sha256: format!("{:x}", sha2::Sha256::digest(original)),
        }];

        let staged = stage_pinned_native_archives(&archives, &parent.0).unwrap();
        let staged_path = staged.paths[0].clone();
        fs::write(&path, b"changed").unwrap();
        assert_eq!(fs::read(&staged_path).unwrap(), original);
        drop(staged);
        assert!(!staged_path.exists());

        let error = stage_pinned_native_archives(&archives, &parent.0)
            .err()
            .expect("a changed archive must be rejected");
        assert!(error.to_string().contains("pinned SHA-256 mismatch"));
        assert_eq!(fs::read_dir(&parent.0).unwrap().count(), 1);
    }

    #[test]
    fn adapter_archive_is_selected_only_when_network_is_required() {
        let archive = PathBuf::from("libscatto_net_adapter.a");
        assert_eq!(select_adapter_archive(false, None).unwrap(), None);
        assert_eq!(select_adapter_archive(false, Some(&archive)).unwrap(), None);
        assert!(matches!(
            select_adapter_archive(true, None),
            Err(BuildError::MissingNetworkAdapter)
        ));
        assert_eq!(
            select_adapter_archive(true, Some(&archive)).unwrap(),
            Some(archive.as_path())
        );
    }

    #[test]
    fn compression_archive_is_selected_only_for_std_compress() {
        let archive = PathBuf::from("libscatto_compress_adapter.a");
        assert_eq!(select_compress_adapter_archive(false, None).unwrap(), None);
        assert_eq!(
            select_compress_adapter_archive(false, Some(&archive)).unwrap(),
            None
        );
        assert!(matches!(
            select_compress_adapter_archive(true, None),
            Err(BuildError::MissingCompressAdapter)
        ));
        assert_eq!(
            select_compress_adapter_archive(true, Some(&archive)).unwrap(),
            Some(archive.as_path())
        );
    }

    #[test]
    fn server_archive_is_selected_only_when_the_server_module_is_used() {
        let archive = PathBuf::from("libscatto_http_server_adapter.a");
        assert_eq!(select_http_server_archive(false, None).unwrap(), None);
        assert_eq!(
            select_http_server_archive(false, Some(&archive)).unwrap(),
            None
        );
        assert!(matches!(
            select_http_server_archive(true, None),
            Err(BuildError::MissingHttpServerAdapter)
        ));
        assert_eq!(
            select_http_server_archive(true, Some(&archive)).unwrap(),
            Some(archive.as_path())
        );
    }

    #[test]
    fn program_requires_network_only_when_a_std_http_call_is_present() {
        let plain = check(&scatto_hir::analyze([ModuleSource::new(
            "src/main.sctt",
            "fn main() -> Unit effects [Network] {\n    return\n}\n",
        )]))
        .program
        .expect("checked plain program");
        assert!(!program_requires_network(&plain));

        let http = check(&scatto_hir::analyze([ModuleSource::new(
            "src/main.sctt",
            "import std.http\n\n\
             async fn fetch() -> Result<String, HttpError> effects [Network, Task] {\n\
                 let options = http.defaults()\n\
                 let body = (await http.body_text((await http.get(\"https://example.com/\", options))?, 8))?\n\
                 return Ok(body)\n\
             }\n",
        )]))
        .program
        .expect("checked http program");
        assert!(program_requires_network(&http));
    }

    #[test]
    fn program_requires_the_server_archive_only_for_std_http_server_calls() {
        let client = check(&scatto_hir::analyze([ModuleSource::new(
            "src/main.sctt",
            "import std.http\n\n\
             async fn fetch() -> Result<String, HttpError> effects [Network, Task] {\n\
                 let options = http.defaults()\n\
                 let body = (await http.body_text((await http.get(\"https://example.com/\", options))?, 8))?\n\
                 return Ok(body)\n\
             }\n",
        )]))
        .program
        .expect("checked client program");
        assert!(!program_requires_http_server(&client));

        let checked = check(&scatto_hir::analyze([ModuleSource::new(
            "src/main.sctt",
            "import std.http_server\nimport std.array as array\n\n\
             async fn serve() -> Result<Unit, ServerError> effects [Network, Task] {\n\
                 let routes = array.empty<ServerRoute>()\n\
                 let options = (http_server.defaults(18080))?\n\
                 let server = (await http_server.start(options, routes))?\n\
                 let _ = (await http_server.run(server, dispatch))?\n\
                 return Ok(())\n\
             }\n\
             async fn dispatch(_route_id: Int, _request: ServerRequest) -> Result<ServerAction, ServerError> effects [Task] {\n\
                 return Err(ServerError.InvalidOptions)\n\
             }\n",
        )]));
        let server = checked
            .program
            .unwrap_or_else(|| panic!("checked server program: {:?}", checked.diagnostics));
        assert!(program_requires_http_server(&server));
    }

    struct TempParent(PathBuf);

    impl TempParent {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/tmp")
                .join(format!(
                    "project-cached-syntax-{}-{unique}",
                    std::process::id()
                ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempParent {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn project_check_uses_the_cached_syntax_query() {
        let parent = TempParent::new();
        let root = crate::create_project(&parent.0, "cached_syntax").unwrap();
        fs::write(
            root.join("src/util.sctt"),
            "pub fn answer() -> Int {\n    return 42\n}\n",
        )
        .unwrap();

        let project = Project::open(&root).unwrap();
        for include_tests in [false, true] {
            let loaded = project
                .load_analysis(include_tests, PackageCacheMode::ReadOnly)
                .unwrap();
            assert_eq!(loaded.analysis.stats.syntax_parses, 0);
            assert_eq!(
                loaded.analysis.modules.len(),
                if include_tests { 3 } else { 2 }
            );
        }
    }
}
