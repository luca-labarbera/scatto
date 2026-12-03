use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SOURCE: &str = include_str!("fixtures/sqlite-async-connection/src/main.sctt");
const TIMEOUT_SOURCE: &str = include_str!("fixtures/sqlite-async-connection-timeout/src/main.sctt");
static NEXT_PROJECT_ID: AtomicU64 = AtomicU64::new(0);

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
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

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
            build_archive(&manifest, "scatto-runtime", "libscatto_runtime.a")
        })
        .as_path()
}

fn sqlite_adapter_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let manifest =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-sqlite-adapter/Cargo.toml");
            build_archive(
                &manifest,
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
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env("SCATTO_SQLITE_ADAPTER_ARCHIVE", sqlite_adapter_archive())
        .env("SCATTO_GC_STRESS", "1")
        .output()
        .expect("Scatto process starts")
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(source: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-sqlite-async-connection-{}-{nonce}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("source directory is created");
        fs::create_dir_all(root.join("data")).expect("database directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"sqlite_async_connection\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
        )
        .expect("manifest is written");
        fs::write(root.join("src/main.sctt"), source).expect("source is written");
        Self(root)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn task_owned_sqlite_connection_survives_async_suspension() {
    let project = TempProject::new(SOURCE);
    let check = scatto(&["check", "--json"], &project.0);
    assert!(
        check.status.success(),
        "connection should remain usable across await:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr),
    );

    let run = scatto(
        &[
            "run",
            "--allow",
            "filesystem_read",
            "--allow",
            "filesystem_write",
        ],
        &project.0,
    );
    assert!(
        run.status.success(),
        "async SQLite program should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        run.stdout,
        b"42\nsqlite-async-connection-ok\n43\nsqlite-async-checkpoint-ok\n"
    );
    assert!(run.stderr.is_empty());
}

#[test]
fn timeout_cancellation_releases_task_owned_sqlite_connections() {
    let project = TempProject::new(TIMEOUT_SOURCE);
    let check = scatto(&["check", "--json"], &project.0);
    assert!(
        check.status.success(),
        "task-owned timeout cleanup should type-check:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr),
    );

    let run = scatto(
        &[
            "run",
            "--allow",
            "filesystem_read",
            "--allow",
            "filesystem_write",
        ],
        &project.0,
    );
    assert!(
        run.status.success(),
        "task-owned timeout cleanup should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let counts = std::str::from_utf8(&run.stdout)
        .expect("timeout/error cleanup row counts are UTF-8")
        .lines()
        .map(|line| line.parse::<u64>().expect("row count is an integer"))
        .collect::<Vec<_>>();
    assert_eq!(counts.len(), 4);
    assert!(
        counts[0] >= 1025,
        "timeout cleanup inserted {} rows",
        counts[0]
    );
    assert!(
        counts[1] >= 1025,
        "error cleanup inserted {} rows",
        counts[1]
    );
    assert!(
        counts[2] >= 1025,
        "checkpoint cleanup inserted {} rows",
        counts[2]
    );
    assert_eq!(counts[3], counts[0] + counts[1] + counts[2]);
    assert!(run.stderr.is_empty());
}
