use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const SOURCE: &str = include_str!("fixtures/scatto-outbox/src/main.sctt");
static NEXT_PROJECT_ID: AtomicU64 = AtomicU64::new(0);

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("integration test executable path")
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("Cargo integration test runs under target/debug/deps")
}

fn build_archive(manifest: &Path, package: &str, archive_name: &str) -> PathBuf {
    let target = target_root();
    let output = Command::new(env!("CARGO"))
        .args(["build", "--offline", "--locked"])
        .args([
            "--manifest-path",
            manifest.to_str().expect("manifest path is UTF-8"),
            "--package",
            package,
            "--target-dir",
            target.to_str().expect("target path is UTF-8"),
        ])
        .output()
        .expect("native archive build process starts");
    assert!(
        output.status.success(),
        "building {package} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let archive = target.join("debug").join(archive_name);
    assert!(archive.is_file(), "archive {} exists", archive.display());
    archive
}

fn archive_from_env_or_build(
    variable: &str,
    manifest: &Path,
    package: &str,
    archive_name: &str,
) -> PathBuf {
    if let Some(path) = std::env::var_os(variable).map(PathBuf::from) {
        assert!(
            path.is_file(),
            "{variable} archive {} exists",
            path.display()
        );
        return path;
    }
    build_archive(manifest, package, archive_name)
}

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            archive_from_env_or_build(
                "SCATTO_RUNTIME_ARCHIVE",
                &repository.join("Cargo.toml"),
                "scatto-runtime",
                "libscatto_runtime.a",
            )
        })
        .as_path()
}

fn sqlite_adapter_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            archive_from_env_or_build(
                "SCATTO_SQLITE_ADAPTER_ARCHIVE",
                &repository.join("crates/scatto-sqlite-adapter/Cargo.toml"),
                "scatto-sqlite-adapter",
                "libscatto_sqlite_adapter.a",
            )
        })
        .as_path()
}

fn scatto(args: &[&str], project: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .current_dir(project)
        .env("SCATTO_HOME", project.join(".scatto-home"))
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env("SCATTO_SQLITE_ADAPTER_ARCHIVE", sqlite_adapter_archive())
        .env("SCATTO_GC_STRESS", "1")
        .output()
        .expect("Scatto process starts")
}

fn run(project: &Path, mode: &str) -> Output {
    scatto(
        &[
            "run",
            "--allow",
            "env",
            "--allow",
            "filesystem_read",
            "--allow",
            "filesystem_write",
            "--",
            mode,
        ],
        project,
    )
}

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-scatto-outbox-{}-{nonce}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src/scatto_outbox"))
            .expect("package module directory is created");
        fs::create_dir_all(root.join("data")).expect("SQLite data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"scatto_outbox_fixture\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nargs = true\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
        )
        .expect("fixture manifest is written");
        fs::write(root.join("src/main.sctt"), SOURCE).expect("fixture source is written");
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let package_source =
            fs::read_to_string(repository.join("packages/scatto-outbox/src/lib.sctt"))
                .expect("outbox package source is available");
        fs::write(root.join("src/scatto_outbox/lib.sctt"), package_source)
            .expect("outbox package source is copied into fixture project");
        Self(root)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_run(project: &Path, mode: &str, expected: &str) {
    let output = run(project, mode);
    assert!(
        output.status.success(),
        "mode {mode} should run successfully:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    assert!(
        output.stderr.is_empty(),
        "mode {mode} wrote unexpected stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn generic_outbox_is_durable_idempotent_bounded_and_acknowledgeable() {
    let project = TempProject::new();
    let check = scatto(&["check", "--locked", "--offline"], &project.0);
    assert!(
        check.status.success(),
        "generic outbox fixture should type-check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let format_write = scatto(&["fmt"], &project.0);
    assert!(
        format_write.status.success(),
        "generic outbox fixture should format:\n{}",
        String::from_utf8_lossy(&format_write.stderr)
    );
    let format = scatto(&["fmt", "--check"], &project.0);
    assert!(
        format.status.success(),
        "generic outbox fixture should be formatted:\n{}",
        String::from_utf8_lossy(&format.stderr)
    );

    // Each run is a new process, proving the SQLite state survives restart.
    assert_run(&project.0, "apply", "queued-and-checkpointed\n");
    assert_run(&project.0, "replay", "exact-replay-preserved\n");
    assert_run(
        &project.0,
        "cursor-conflict",
        "cursor-conflict-preserved-original\n",
    );
    assert_run(&project.0, "conflict", "conflict-rolled-back\n");
    assert_run(&project.0, "second", "second-queued\n");
    assert_run(&project.0, "stale", "stale-sequence-rolled-back\n");
    assert_run(&project.0, "pending", "pending-read-bounded\n");
    assert_run(&project.0, "ack", "local-acknowledgement-is-idempotent\n");

    let first_project = project.0.clone();
    let first = thread::spawn(move || run(&first_project, "race-a"));
    let second_project = project.0.clone();
    let second = thread::spawn(move || run(&second_project, "race-b"));
    let first = first.join().expect("first outbox subprocess completes");
    let second = second.join().expect("second outbox subprocess completes");
    for (name, output) in [("first", &first), ("second", &second)] {
        assert!(
            output.status.success(),
            "{name} outbox race process failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{name} outbox race process wrote stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let outcomes = [
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&second.stdout),
    ];
    assert_eq!(
        outcomes
            .iter()
            .filter(|value| **value == "race-queued\n")
            .count(),
        1,
        "exactly one raced sequence may advance the checkpoint: {outcomes:?}"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|value| **value == "race-stale\n")
            .count(),
        1,
        "the other key must be rejected as stale: {outcomes:?}"
    );
    assert_run(&project.0, "verify-race", "race-left-one-atomic-head\n");
}
