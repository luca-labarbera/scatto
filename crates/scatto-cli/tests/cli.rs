use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

fn scatto(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .output()
        .expect("scatto process must start")
}

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join("cli-m1.5-runtime");
        fs::create_dir_all(&directory).unwrap();
        let archive = directory.join("libscatto_runtime.a");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../scatto-runtime/src/lib.rs")
            .canonicalize()
            .unwrap();
        let rebuild = match (fs::metadata(&archive), fs::metadata(&source)) {
            (Ok(archive), Ok(source)) => match (archive.modified(), source.modified()) {
                (Ok(archive), Ok(source)) => archive < source,
                _ => true,
            },
            _ => true,
        };
        if !rebuild {
            return archive;
        }

        let temporary = directory.join(format!(".libscatto_runtime.{}.a", std::process::id()));
        let _ = fs::remove_file(&temporary);
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let output = Command::new(rustc)
            .arg("--crate-type=staticlib")
            .arg("--crate-name=scatto_runtime")
            .arg("--edition=2024")
            .arg("-C")
            .arg("panic=abort")
            .arg("-O")
            .arg(source)
            .arg("-o")
            .arg(&temporary)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "runtime build failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::rename(temporary, &archive).unwrap();
        archive
    })
}

struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("cli-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        Self { root }
    }

    fn source(&self, source: &str) {
        let path = self.root.join("src/main.scatto");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, source).unwrap();
    }

    fn command(&self, args: &[&str]) -> Output {
        self.command_with_runtime(args, runtime_archive())
    }

    fn command_with_runtime(&self, args: &[&str], archive: &Path) -> Output {
        Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SCATTO_HOME", self.root.join("home"))
            .env("TMPDIR", self.root.join("tmp"))
            .env("SCATTO_RUNTIME_ARCHIVE", archive)
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .output()
            .expect("scatto project command must start")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const HELLO: &str = "\
import std.io

fn main() -> Unit effects [Console] {
    io.print_int(42)
}
";

#[test]
fn version_json_is_machine_readable_and_clean() {
    let output = scatto(&["--version", "--json"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());

    let text = String::from_utf8(output.stdout).expect("version output must be UTF-8");
    assert!(text.ends_with('\n'));
    let value: Value = serde_json::from_str(&text).expect("version output must be JSON");
    let object = value.as_object().expect("version output must be an object");
    let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();

    assert_eq!(
        keys,
        ["abi", "compiler", "edition", "schema", "std", "target"]
    );
    assert_eq!(object["compiler"], "0.1.0");
    assert_eq!(object["abi"], "0.1.0");
    assert_eq!(object["std"], "0.1.0");
    assert_eq!(object["schema"], 1);
    assert_eq!(object["edition"], "2026");
    assert!(object["target"].is_string());
}

#[test]
fn plain_version_and_help_succeed() {
    let version = scatto(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    assert!(version.stderr.is_empty());
    assert_eq!(String::from_utf8(version.stdout).unwrap(), "scatto 0.1.0\n");

    let help = scatto(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Strict code. Instant feedback."));
    assert!(help_text.contains("--version"));
}

#[test]
fn invalid_commands_exit_two() {
    for args in [
        vec!["unknown"],
        vec!["--json"],
        vec!["--version", "--unexpected"],
    ] {
        let output = scatto(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?} must be a usage error"
        );
        assert!(output.stdout.is_empty(), "args {args:?} wrote to stdout");
        assert!(!output.stderr.is_empty(), "args {args:?} wrote no error");
    }
}

#[test]
fn check_json_and_hello_build_run_work_end_to_end() {
    let project = TempProject::new("hello");
    project.source(HELLO);

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(0));
    assert!(check.stderr.is_empty());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stdout.is_empty());
    assert!(build.stderr.is_empty());
    let artifact = project.root.join("dist/program");
    assert!(artifact.is_file());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn effect_denial_blocks_build_and_run() {
    let project = TempProject::new("effect");
    project.source("import std.io\n\nfn main() -> Unit {\n    io.print_int(1)\n}\n");

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(check.stderr.is_empty());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], false);
    assert_eq!(report["diagnostics"][0]["code"], "E3001");

    let build = project.command(&["build"]);
    assert_eq!(build.status.code(), Some(1));
    assert!(build.stdout.is_empty());
    assert!(String::from_utf8_lossy(&build.stderr).contains("E3001"));
    assert!(!project.root.join("dist/program").exists());
}

#[test]
fn missing_runtime_archive_is_a_configuration_error() {
    let project = TempProject::new("runtime-missing");
    project.source(HELLO);
    let missing = project.root.join("missing-runtime.a");

    let build = project.command_with_runtime(&["build"], &missing);

    assert_eq!(build.status.code(), Some(2));
    assert!(build.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(stderr.contains("SCATTO_RUNTIME_ARCHIVE"));
    assert!(stderr.contains("does not name a file"));
}

#[test]
fn failed_rebuild_never_executes_the_stale_artifact() {
    let project = TempProject::new("stale");
    project.source(HELLO);
    let first = project.command(&["run"]);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(first.stdout, b"42\n");

    project.source("import std.io\n\nfn main() -> Unit {\n    io.print_int(99)\n}\n");
    let failed = project.command(&["run"]);

    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty(), "stale artifact must not execute");
    assert!(String::from_utf8_lossy(&failed.stderr).contains("E3001"));
    assert!(project.root.join("dist/program").is_file());
}

#[test]
fn missing_main_reports_e6003() {
    let project = TempProject::new("entry");
    project.source("fn helper() -> Unit {\n}\n");

    let build = project.command(&["build"]);

    assert_eq!(build.status.code(), Some(1));
    assert!(build.stdout.is_empty());
    assert!(String::from_utf8_lossy(&build.stderr).contains("E6003"));
}

#[test]
fn release_build_produces_a_runnable_artifact() {
    let project = TempProject::new("release");
    project.source(HELLO);

    let build = project.command(&["build", "--release"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(project.root.join("dist/program"))
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}
