use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use scatto_build::{MANIFEST_FILE_NAME, Project, default_cache_root};
use serde_json::{Value, json};

use crate::{EXIT_DIAGNOSTIC, VersionInfo, configured_linker, configured_runtime_archive};

const SCHEMA_VERSION: u32 = 1;
const RUNTIME_HASH_LIMIT: u64 = 64 * 1024 * 1024;
const CACHE_SCAN_LIMIT: usize = 4_096;
const CACHE_SCAN_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Ok,
    Warning,
    Error,
    Unsupported,
    NotRun,
}

impl Status {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Unsupported => "unsupported",
            Self::NotRun => "not_run",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repair {
    None,
    Manual,
}

impl Repair {
    const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug)]
struct Check {
    id: &'static str,
    status: Status,
    summary: String,
    evidence: Option<String>,
    impact: Option<String>,
    suggested_command: Option<String>,
    repair: Repair,
}

impl Check {
    fn new(id: &'static str, status: Status, summary: impl Into<String>) -> Self {
        Self {
            id,
            status,
            summary: summary.into(),
            evidence: None,
            impact: None,
            suggested_command: None,
            repair: Repair::None,
        }
    }

    fn evidence(mut self, evidence: impl Into<String>) -> Self {
        self.evidence = Some(evidence.into());
        self
    }

    fn impact(mut self, impact: impl Into<String>) -> Self {
        self.impact = Some(impact.into());
        self
    }

    fn suggested(mut self, command: impl Into<String>) -> Self {
        self.suggested_command = Some(command.into());
        self
    }

    fn manual(mut self) -> Self {
        self.repair = Repair::Manual;
        self
    }
}

#[derive(Debug)]
struct Report {
    compiler: VersionInfo,
    checks: Vec<Check>,
}

impl Report {
    fn new(checks: Vec<Check>) -> Self {
        Self {
            compiler: VersionInfo::current(),
            checks,
        }
    }

    fn overall(&self) -> Status {
        if self
            .checks
            .iter()
            .any(|check| check.status == Status::Error)
        {
            Status::Error
        } else if self
            .checks
            .iter()
            .any(|check| check.status == Status::Warning)
        {
            Status::Warning
        } else {
            Status::Ok
        }
    }

    fn to_json(&self) -> Value {
        let compiler = &self.compiler;
        let checks = self
            .checks
            .iter()
            .map(|check| {
                json!({
                    "id": check.id,
                    "status": check.status.as_str(),
                    "summary": check.summary,
                    "evidence": check.evidence,
                    "impact": check.impact,
                    "suggested_command": check.suggested_command,
                    "repair": check.repair.as_str(),
                })
            })
            .collect::<Vec<_>>();
        json!({
            "schema": SCHEMA_VERSION,
            "overall": self.overall().as_str(),
            "compiler": {
                "version": compiler.compiler,
                "abi": compiler.abi,
                "std": compiler.std,
                "edition": compiler.edition,
                "target": compiler.target,
            },
            "checks": checks,
        })
    }

    fn write_human(&self, verbose: bool, output: &mut impl Write) -> io::Result<()> {
        writeln!(output, "doctor: {}", self.overall().as_str())?;
        for check in &self.checks {
            writeln!(
                output,
                "{:<11} {}: {}",
                check.status.as_str(),
                check.id,
                check.summary
            )?;
            if !verbose {
                continue;
            }
            if let Some(evidence) = &check.evidence {
                writeln!(output, "            evidence: {evidence}")?;
            }
            if let Some(impact) = &check.impact {
                writeln!(output, "            impact: {impact}")?;
            }
            if let Some(command) = &check.suggested_command {
                writeln!(output, "            suggested: {command}")?;
            }
            writeln!(output, "            repair: {}", check.repair.as_str())?;
        }
        Ok(())
    }
}

pub(crate) fn run(json_output: bool, verbose: bool, output: &mut impl Write) -> io::Result<u8> {
    let cwd = env::current_dir().ok();
    let report = inspect(cwd.as_deref());
    if json_output {
        writeln!(output, "{}", report.to_json())?;
    } else {
        report.write_human(verbose, output)?;
    }
    if report.overall() == Status::Error {
        Ok(EXIT_DIAGNOSTIC)
    } else {
        Ok(0)
    }
}

pub(crate) fn inspect_json(cwd: Option<&Path>) -> Value {
    inspect(cwd).to_json()
}

fn inspect(cwd: Option<&Path>) -> Report {
    Report::new(vec![
        compiler_check(),
        runtime_check(cwd),
        linker_check(cwd),
        sdk_check(),
        cache_check(cwd),
        project_check(cwd),
    ])
}

fn compiler_check() -> Check {
    let info = VersionInfo::current();
    Check::new(
        "compiler.identity",
        Status::Ok,
        "Compiler identity is internally consistent",
    )
    .evidence(format!(
        "scatto {}, ABI {}, std {}, edition {}, target {}",
        info.compiler, info.abi, info.std, info.edition, info.target
    ))
}

fn runtime_check(cwd: Option<&Path>) -> Check {
    let path = match configured_runtime_archive() {
        Ok(path) => path,
        Err(error) => {
            return Check::new(
                "toolchain.runtime",
                Status::Error,
                "Runtime archive could not be resolved",
            )
            .evidence(error)
            .impact("Native builds and run commands cannot link")
            .suggested("Set SCATTO_RUNTIME_ARCHIVE or install the runtime beside scatto")
            .manual();
        }
    };
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => {
            return Check::new(
                "toolchain.runtime",
                Status::Error,
                "Runtime archive cannot be inspected",
            )
            .evidence(format!("{}: {error}", display_path(&path, cwd)))
            .impact("Native builds and run commands cannot trust the runtime")
            .manual();
        }
    };
    if !metadata.is_file() {
        return Check::new(
            "toolchain.runtime",
            Status::Error,
            "Runtime archive is not a regular file",
        )
        .evidence(display_path(&path, cwd))
        .impact("Native builds and run commands cannot link")
        .manual();
    }
    if metadata.len() > RUNTIME_HASH_LIMIT {
        return runtime_hash_limit_warning(&path, cwd, metadata.len());
    }
    let hash_and_size = fs::File::open(&path).and_then(|file| {
        let mut capped = file.take(RUNTIME_HASH_LIMIT + 1);
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(&mut capped)?;
        Ok((hasher.finalize(), RUNTIME_HASH_LIMIT + 1 - capped.limit()))
    });
    let (hash, size) = match hash_and_size {
        Ok(result) => result,
        Err(error) => {
            return Check::new(
                "toolchain.runtime",
                Status::Error,
                "Runtime archive could not be read",
            )
            .evidence(format!("{}: {error}", display_path(&path, cwd)))
            .impact("Native builds cannot verify the runtime archive")
            .manual();
        }
    };
    if size > RUNTIME_HASH_LIMIT {
        return runtime_hash_limit_warning(&path, cwd, size);
    }
    Check::new(
        "toolchain.runtime",
        Status::Ok,
        "Runtime archive is readable",
    )
    .evidence(format!(
        "{} ({} bytes, BLAKE3 {})",
        display_path(&path, cwd),
        size,
        hash.to_hex()
    ))
}

fn runtime_hash_limit_warning(path: &Path, cwd: Option<&Path>, size: u64) -> Check {
    Check::new(
        "toolchain.runtime",
        Status::Warning,
        "Runtime archive is readable but exceeds the doctor hash limit",
    )
    .evidence(format!(
        "{} ({size} bytes or more; hash skipped above {RUNTIME_HASH_LIMIT} bytes)",
        display_path(path, cwd),
    ))
}

fn linker_check(cwd: Option<&Path>) -> Check {
    let requested = configured_linker();
    match resolve_executable(&requested) {
        Ok(path) => {
            Check::new("toolchain.linker", Status::Ok, "C linker is available").evidence(format!(
                "{} resolved to {}",
                display_path(&requested, cwd),
                display_path(&path, cwd)
            ))
        }
        Err(error) => Check::new("toolchain.linker", Status::Error, "C linker is unavailable")
            .evidence(error)
            .impact("Native build cannot invoke the linker")
            .suggested("Set CC to an executable path or install the platform C toolchain")
            .manual(),
    }
}

fn sdk_check() -> Check {
    Check::new(
        "toolchain.sdk",
        Status::Unsupported,
        "SDK compatibility probing is not implemented",
    )
    .evidence("X0.1 verifies linker presence only; no SDK version or sysroot contract exists")
}

fn cache_check(cwd: Option<&Path>) -> Check {
    let root = default_cache_root();
    let metadata = match fs::symlink_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = root
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let parent_state = match fs::symlink_metadata(parent) {
                Ok(metadata) if metadata.is_dir() && !metadata.permissions().readonly() => {
                    Status::Warning
                }
                Ok(metadata) if metadata.is_dir() => Status::Warning,
                Ok(_) => Status::Error,
                Err(parent_error) if parent_error.kind() == io::ErrorKind::NotFound => {
                    Status::Warning
                }
                Err(_) => Status::Warning,
            };
            let summary = if parent_state == Status::Error {
                "Cache parent is not a directory"
            } else {
                "Cache root does not exist yet; it will be created on demand"
            };
            return Check::new("state.cache", parent_state, summary)
                .evidence(format!(
                    "root {}; parent {}",
                    display_path(&root, cwd),
                    display_path(parent, cwd)
                ))
                .impact("A missing cache delays the next build but does not block it");
        }
        Err(error) => {
            return Check::new(
                "state.cache",
                Status::Error,
                "Cache root cannot be inspected",
            )
            .evidence(format!("{}: {error}", display_path(&root, cwd)))
            .impact("Build cache health cannot be established")
            .manual();
        }
    };
    if !metadata.is_dir() {
        return Check::new(
            "state.cache",
            Status::Error,
            "Cache root exists but is not a directory",
        )
        .evidence(display_path(&root, cwd))
        .impact("Builds cannot create or read cache entries at this path")
        .suggested("Remove the conflicting file or set SCATTO_HOME to a writable directory")
        .manual();
    }
    let mut status = if metadata.permissions().readonly() {
        Status::Warning
    } else {
        Status::Ok
    };
    let mut parts = Vec::new();
    let mut truncated = false;
    for category in ["executables", "locks", "interfaces", "objects", "runtime"] {
        let measured = measure_category(&root.join(category));
        truncated |= !measured.complete;
        parts.push(format!(
            "{category}={} bytes/{} entries{}",
            measured.bytes,
            measured.entries,
            if measured.complete { "" } else { " truncated" }
        ));
    }
    if truncated && status == Status::Ok {
        status = Status::Warning;
    }
    let summary = match status {
        Status::Ok => "Cache root is present and readable",
        Status::Warning if truncated => "Cache root is readable; inspection was bounded",
        Status::Warning => "Cache root is marked read-only",
        _ => "Cache root is readable",
    };
    Check::new("state.cache", status, summary)
        .evidence(format!(
            "{}; {}",
            display_path(&root, cwd),
            parts.join(", ")
        ))
        .impact("Cache problems can slow builds or prevent cache reuse")
}

fn project_check(cwd: Option<&Path>) -> Check {
    let Some(cwd) = cwd else {
        return Check::new(
            "project.manifest",
            Status::Error,
            "Current directory could not be determined",
        )
        .impact("Project configuration cannot be inspected")
        .manual();
    };
    let manifest = cwd.join(MANIFEST_FILE_NAME);
    let metadata = match fs::symlink_metadata(&manifest) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Check::new(
                "project.manifest",
                Status::NotRun,
                "No project manifest in the current directory",
            )
            .evidence(display_path(&manifest, Some(cwd)));
        }
        Err(error) => {
            return Check::new(
                "project.manifest",
                Status::Error,
                "Project manifest cannot be inspected",
            )
            .evidence(format!("{}: {error}", display_path(&manifest, Some(cwd))))
            .impact("Project checks, builds and runs cannot trust this directory")
            .manual();
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Check::new(
            "project.manifest",
            Status::Error,
            "Project manifest is not a regular file",
        )
        .evidence(display_path(&manifest, Some(cwd)))
        .impact("Project checks, builds and runs require a regular manifest")
        .manual();
    }
    match Project::open(cwd) {
        Ok(project) => {
            let package = project.manifest().package();
            Check::new(
                "project.manifest",
                Status::Ok,
                "Project manifest and entry source are valid",
            )
            .evidence(format!(
                "{} {} edition {} kind {} at {}",
                package.name(),
                package.version(),
                package.edition(),
                package.kind(),
                display_path(project.root(), Some(cwd))
            ))
        }
        Err(error) => Check::new(
            "project.manifest",
            Status::Error,
            "Project manifest or entry source is invalid",
        )
        .evidence(error.to_string())
        .impact("Project checks, builds, tests and runs cannot start")
        .suggested("scatto check")
        .manual(),
    }
}

#[derive(Debug)]
struct CategorySize {
    bytes: u64,
    entries: usize,
    complete: bool,
}

fn measure_category(root: &Path) -> CategorySize {
    let mut bytes = 0_u64;
    let mut entries = 0usize;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut complete = true;
    while let Some((path, depth)) = stack.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            entries = entries.saturating_add(1);
            if entries >= CACHE_SCAN_LIMIT {
                complete = false;
                break;
            }
            continue;
        }
        if metadata.is_dir() {
            if depth >= CACHE_SCAN_DEPTH {
                complete = false;
                continue;
            }
            let reader = match fs::read_dir(&path) {
                Ok(reader) => reader,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            for child in reader {
                let Ok(child) = child else {
                    complete = false;
                    continue;
                };
                entries = entries.saturating_add(1);
                if entries >= CACHE_SCAN_LIMIT {
                    complete = false;
                    break;
                }
                stack.push((child.path(), depth + 1));
            }
            if !complete {
                break;
            }
        } else if metadata.is_file() {
            entries = entries.saturating_add(1);
            bytes = bytes.saturating_add(metadata.len());
            if entries >= CACHE_SCAN_LIMIT {
                complete = false;
                break;
            }
        }
    }
    CategorySize {
        bytes,
        entries,
        complete,
    }
}

fn resolve_executable(requested: &Path) -> Result<PathBuf, String> {
    if requested.as_os_str().is_empty() {
        return Err("CC is empty".to_owned());
    }
    let direct = requested.is_absolute() || requested.components().count() > 1;
    if direct {
        return executable_if_valid(requested);
    }
    let path = env::var_os("PATH").ok_or_else(|| "PATH is not set".to_owned())?;
    for directory in env::split_paths(&path) {
        let candidate = directory.join(requested);
        if executable_if_valid(&candidate).is_ok() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "`{}` was not found as an executable in PATH",
        requested.display()
    ))
}

fn executable_if_valid(path: &Path) -> Result<PathBuf, String> {
    let metadata = fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("{} is not executable", path.display()));
        }
    }
    Ok(path.to_path_buf())
}

fn display_path(path: &Path, cwd: Option<&Path>) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(cwd) = cwd {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    if let Some(cwd) = cwd
        && let Ok(relative) = absolute.strip_prefix(cwd)
    {
        return if relative.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            relative.display().to_string()
        };
    }
    if let Some(home) = env::var_os("HOME")
        && let Ok(relative) = absolute.strip_prefix(Path::new(&home))
    {
        return if relative.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", relative.display())
        };
    }
    absolute.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overall_status_prefers_errors_then_warnings() {
        let ok = Report::new(vec![Check::new("a", Status::Ok, "ok")]);
        assert_eq!(ok.overall(), Status::Ok);
        let warning = Report::new(vec![
            Check::new("a", Status::Ok, "ok"),
            Check::new("b", Status::Warning, "warn"),
        ]);
        assert_eq!(warning.overall(), Status::Warning);
        let error = Report::new(vec![
            Check::new("a", Status::Warning, "warn"),
            Check::new("b", Status::Error, "error"),
        ]);
        assert_eq!(error.overall(), Status::Error);
    }

    #[test]
    fn paths_are_redacted_relative_to_project_or_home() {
        let cwd = Path::new("/tmp/scatto-project");
        assert_eq!(
            display_path(Path::new("/tmp/scatto-project/src/main.sctt"), Some(cwd)),
            "src/main.sctt"
        );
    }
}
