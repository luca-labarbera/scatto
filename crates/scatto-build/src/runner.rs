use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_diagnostics::DiagnosticReport;
use scatto_link::SystemLinker;
use scatto_mir::lower_owned;

use crate::permission::{function_policy_diagnostics, restricted_execution_command};
use crate::process::run_with_timeout;
use crate::project::{
    BuildOptions, BuildProfile, Project, program_requires_network, select_adapter_archive,
};
use crate::{BuildError, ProjectError, RunPolicy};

const TEST_DIRECTORY: &str = ".scatto/test";

#[derive(Debug)]
pub struct TestReport {
    pub results: Vec<TestResult>,
    pub elapsed: Duration,
}

impl TestReport {
    pub fn passed(&self) -> usize {
        self.results.iter().filter(|result| result.passed).count()
    }

    pub fn failed(&self) -> usize {
        self.results.iter().filter(|result| !result.passed).count()
    }

    pub fn success(&self) -> bool {
        self.results.iter().all(|result| result.passed)
    }
}

#[derive(Debug)]
pub struct TestResult {
    pub id: String,
    pub source_path: String,
    pub function: String,
    pub passed: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub elapsed: Duration,
}

#[derive(Debug)]
struct TestSpec {
    id: String,
    source_path: String,
    function: String,
}

impl Project {
    pub fn test(&self, options: &BuildOptions) -> Result<TestReport, BuildError> {
        self.test_filtered(options, None)
    }

    pub fn test_selected(
        &self,
        options: &BuildOptions,
        selected: &[String],
    ) -> Result<TestReport, BuildError> {
        self.test_filtered(options, Some(selected))
    }

    fn test_filtered(
        &self,
        options: &BuildOptions,
        selected: Option<&[String]>,
    ) -> Result<TestReport, BuildError> {
        let _lock = self.acquire_lock()?;
        if !options.runtime_archive.is_file() {
            return Err(BuildError::RuntimeArchiveMissing(
                options.runtime_archive.clone(),
            ));
        }

        let checked = self.check_tests()?;
        if !checked.success() {
            return Err(BuildError::Diagnostics(checked.report().clone()));
        }
        let revision = checked.revision().to_owned();
        let checked_program = checked.into_checked().ok_or_else(|| BuildError::Io {
            operation: "retain checked test program",
            path: self.root().to_path_buf(),
            source: io::Error::other("successful test check produced no checked program"),
        })?;
        let mut tests = discover_tests(&checked_program);
        if let Some(selected) = selected {
            let selected = selected
                .iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            tests.retain(|test| selected.contains(&test.id));
        }
        if tests.is_empty() {
            return Ok(TestReport {
                results: Vec::new(),
                elapsed: Duration::ZERO,
            });
        }
        let policy = RunPolicy::restricted();
        let mut policy_diagnostics = Vec::new();
        for test in &tests {
            let Some(module) = checked_program.module_by_source_path(&test.source_path) else {
                continue;
            };
            let Some(function) = module.function(&test.function) else {
                continue;
            };
            policy_diagnostics.extend(function_policy_diagnostics(
                &checked_program,
                function,
                self.manifest(),
                &policy,
            ));
        }
        if !policy_diagnostics.is_empty() {
            let report = DiagnosticReport::new(revision, policy_diagnostics).map_err(|error| {
                BuildError::Io {
                    operation: "create test permission diagnostic report",
                    path: self.root().to_path_buf(),
                    source: io::Error::other(error.to_string()),
                }
            })?;
            return Err(BuildError::Diagnostics(report));
        }

        // Each test object includes the whole program. Even a pure test can
        // contain link references from an HTTP function outside its call graph.
        let network_archive = select_adapter_archive(
            program_requires_network(&checked_program),
            options.adapter_archive.clone(),
        )?;
        let mir = lower_owned(checked_program).map_err(BuildError::Lower)?;
        let directory = TestDirectory::new(self.root())?;
        let profile = match options.profile {
            BuildProfile::Debug => CodegenProfile::Debug,
            BuildProfile::Release => CodegenProfile::Release,
        };
        let mut artifacts = Vec::with_capacity(tests.len());
        for (index, test) in tests.iter().enumerate() {
            let function = mir
                .functions
                .iter()
                .find(|function| {
                    function.source_path == test.source_path && function.name == test.function
                })
                .ok_or_else(|| BuildError::Io {
                    operation: "locate MIR test function",
                    path: PathBuf::from(&test.source_path),
                    source: io::Error::other("checked test function is missing from MIR"),
                })?;
            let export = NativeExport::process_main(function.id);
            let object = emit_program_object_with_profile(&mir, Some(&export), profile)
                .map_err(BuildError::Codegen)?;
            let object_path = directory.path().join(format!("test-{index:04}.o"));
            write_object(&object_path, &object)?;
            let artifact = directory.path().join(format!("test-{index:04}"));
            let link_result = SystemLinker::new(&options.linker).link_objects_with_adapter(
                &[&object_path],
                &options.runtime_archive,
                network_archive.as_deref(),
                &artifact,
            );
            let _ = fs::remove_file(&object_path);
            link_result.map_err(BuildError::Link)?;
            artifacts.push(artifact);
        }

        let started = Instant::now();
        let timeout = self.manifest().test_timeout();
        let mut results = Vec::with_capacity(tests.len());
        for (test, artifact) in tests.into_iter().zip(artifacts) {
            let command =
                restricted_execution_command(&artifact, self.root(), self.manifest(), &policy)?;
            let outcome = run_with_timeout(command, timeout).map_err(BuildError::Process)?;
            let passed = !outcome.timed_out && outcome.status.code() == Some(0);
            let (stdout, stderr, stdout_truncated, stderr_truncated) = if passed {
                (String::new(), String::new(), false, false)
            } else {
                (
                    String::from_utf8_lossy(&outcome.stdout).into_owned(),
                    String::from_utf8_lossy(&outcome.stderr).into_owned(),
                    outcome.stdout_truncated,
                    outcome.stderr_truncated,
                )
            };
            results.push(TestResult {
                id: test.id,
                source_path: test.source_path,
                function: test.function,
                passed,
                exit_code: outcome.status.code(),
                timed_out: outcome.timed_out,
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
                elapsed: outcome.elapsed,
            });
        }

        Ok(TestReport {
            results,
            elapsed: started.elapsed(),
        })
    }
}

fn discover_tests(program: &scatto_types::CheckedProgram) -> Vec<TestSpec> {
    let mut tests = Vec::new();
    for module in &program.modules {
        if !module.source_path.starts_with("tests/") {
            continue;
        }
        for function in &module.functions {
            if function.name.starts_with("test_")
                && function.signature.parameters.is_empty()
                && function.signature.return_type == scatto_hir::Type::Unit
            {
                tests.push(TestSpec {
                    id: format!("{}::{}", module.path, function.name),
                    source_path: module.source_path.clone(),
                    function: function.name.clone(),
                });
            }
        }
    }
    tests
}

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new(root: &Path) -> Result<Self, BuildError> {
        let path = root.join(TEST_DIRECTORY);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(ProjectError::SymlinkNotAllowed(path).into());
            }
            Ok(metadata) if metadata.is_dir() => {
                fs::remove_dir_all(&path).map_err(|source| BuildError::Io {
                    operation: "clear test artifact directory",
                    path: path.clone(),
                    source,
                })?;
            }
            Ok(_) => {
                return Err(BuildError::Io {
                    operation: "prepare test artifact directory",
                    path,
                    source: io::Error::other("path exists but is not a directory"),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(BuildError::Io {
                    operation: "inspect test artifact directory",
                    path,
                    source,
                });
            }
        }
        fs::create_dir_all(&path).map_err(|source| BuildError::Io {
            operation: "create test artifact directory",
            path: path.clone(),
            source,
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_object(path: &Path, object: &[u8]) -> Result<(), BuildError> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|source| BuildError::Io {
            operation: "create test object",
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(object).map_err(|source| BuildError::Io {
        operation: "write test object",
        path: path.to_path_buf(),
        source,
    })
}
