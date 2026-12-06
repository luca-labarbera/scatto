use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SOURCE: &str = include_str!("fixtures/crawler-persistence/src/main.sctt");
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

fn net_adapter_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            if let Some(path) = std::env::var_os("SCATTO_NET_ADAPTER_ARCHIVE") {
                let path = PathBuf::from(path);
                if path.is_file() {
                    return path;
                }
            }

            let existing = target_root().join("debug/libscatto_net_adapter.a");
            if existing.is_file() {
                return existing;
            }

            let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
            build_archive(&manifest, "scatto-net-adapter", "libscatto_net_adapter.a")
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
        .env("SCATTO_NET_ADAPTER_ARCHIVE", net_adapter_archive())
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

fn launch_program(project: &Path, mode: &str) -> Child {
    let data_root =
        fs::canonicalize(project.join("data")).expect("SQLite permission root is canonicalized");
    Command::new(project.join("dist/program"))
        .arg(mode)
        .current_dir(project)
        .env("SCATTO_GC_STRESS", "1")
        .env("SCATTO_ENV_ARGS_ALLOWED", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &data_root)
        .env("SCATTO_FS_WRITE_ROOT_COUNT", "1")
        .env("SCATTO_FS_WRITE_ROOT_0", &data_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("compiled Scatto process starts")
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
            "cli-crawler-persistence-{}-{nonce}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src/scatto_crawler"))
            .expect("crawler source directory is created");
        fs::create_dir_all(root.join("src/scatto_crawler_store"))
            .expect("crawler store source directory is created");
        fs::create_dir_all(root.join("data")).expect("SQLite data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"crawler_persistence\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nargs = true\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
        )
        .expect("manifest is written");
        fs::write(root.join("src/main.sctt"), SOURCE).expect("application source is written");

        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let crawler_source =
            fs::read_to_string(repository.join("packages/scatto-crawler/src/lib.sctt"))
                .expect("the existing crawler library source is available");
        fs::write(root.join("src/scatto_crawler/lib.sctt"), crawler_source)
            .expect("crawler library is copied into the test project");

        let store_source =
            fs::read_to_string(repository.join("packages/scatto-crawler-store/src/lib.sctt"))
                .expect("the crawler persistence library source is available");
        fs::write(root.join("src/scatto_crawler_store/lib.sctt"), store_source)
            .expect("crawler persistence library is copied into the test project");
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
fn crawler_write_once_is_durable_scoped_and_atomic_across_processes() {
    let project = TempProject::new();

    let check = scatto(&["check", "--locked", "--offline"], &project.0);
    assert!(
        check.status.success(),
        "crawler persistence fixture should type-check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let format = scatto(&["fmt", "--check"], &project.0);
    assert!(
        format.status.success(),
        "crawler persistence fixture should be formatted:\n{}",
        String::from_utf8_lossy(&format.stderr)
    );

    // Each run starts a new Scatto executable process against the same SSD DB.
    assert_run(&project.0, "apply", "applied-and-readable\n");
    assert_run(&project.0, "replay", "replayed-without-overwrite\n");
    assert_run(&project.0, "conflict", "conflict-preserved-original\n");
    assert_run(&project.0, "other-stream", "same-key-is-stream-scoped\n");
    assert_run(&project.0, "invalid", "invalid-key-rejected\n");

    let build = scatto(&["build", "--locked", "--offline"], &project.0);
    assert!(
        build.status.success(),
        "concurrency fixture should build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let first = launch_program(&project.0, "concurrent");
    let second = launch_program(&project.0, "concurrent");
    let first = first
        .wait_with_output()
        .expect("first concurrent process completes");
    let second = second
        .wait_with_output()
        .expect("second concurrent process completes");
    for (name, output) in [("first", &first), ("second", &second)] {
        assert!(
            output.status.success(),
            "{name} concurrent write failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{name} concurrent write wrote stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let first_stdout = String::from_utf8_lossy(&first.stdout);
    let second_stdout = String::from_utf8_lossy(&second.stdout);
    let outputs = [first_stdout.as_ref(), second_stdout.as_ref()];
    assert_eq!(
        outputs
            .iter()
            .filter(|value| **value == "concurrent-applied\n")
            .count(),
        1,
        "exactly one process must apply the concurrent idempotent write: {outputs:?}"
    );
    assert_eq!(
        outputs
            .iter()
            .filter(|value| **value == "concurrent-already-applied\n")
            .count(),
        1,
        "the other process must observe the committed write: {outputs:?}"
    );
}
