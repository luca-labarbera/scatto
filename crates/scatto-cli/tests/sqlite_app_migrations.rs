use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const SOURCE: &str = include_str!("fixtures/sqlite-app-migrations/src/main.sctt");

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("Cargo integration test runs under target/debug/deps")
}

fn build_archive(manifest: &Path, package: &str, archive_name: &str, release: bool) -> PathBuf {
    let target = target_root();
    let mut command = Command::new(env!("CARGO"));
    command.args(["build", "--offline", "--locked"]);
    if release {
        command.arg("--release");
    }
    let output = command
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
    let profile = if release { "release" } else { "debug" };
    let archive = target.join(profile).join(archive_name);
    assert!(archive.is_file(), "archive {} exists", archive.display());
    archive
}

fn runtime_archive(release: bool) -> &'static Path {
    static DEBUG: OnceLock<PathBuf> = OnceLock::new();
    static RELEASE: OnceLock<PathBuf> = OnceLock::new();
    let slot = if release { &RELEASE } else { &DEBUG };
    slot.get_or_init(|| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
        build_archive(&manifest, "scatto-runtime", "libscatto_runtime.a", release)
    })
    .as_path()
}

fn sqlite_adapter_archive(release: bool) -> &'static Path {
    static DEBUG: OnceLock<PathBuf> = OnceLock::new();
    static RELEASE: OnceLock<PathBuf> = OnceLock::new();
    let slot = if release { &RELEASE } else { &DEBUG };
    slot.get_or_init(|| {
        let manifest =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-sqlite-adapter/Cargo.toml");
        build_archive(
            &manifest,
            "scatto-sqlite-adapter",
            "libscatto_sqlite_adapter.a",
            release,
        )
    })
    .as_path()
}

fn scatto(args: &[&str], project: &Path, release: bool) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .current_dir(project)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive(release))
        .env(
            "SCATTO_SQLITE_ADAPTER_ARCHIVE",
            sqlite_adapter_archive(release),
        )
        .env("SCATTO_GC_STRESS", "1")
        .output()
        .expect("Scatto process starts")
}

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let root = target_root().join("tmp").join(format!(
            "cli-sqlite-app-migrations-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("source directory is created");
        fs::create_dir_all(root.join("data")).expect("data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"sqlite_app_migrations\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
        )
        .expect("manifest is written");
        fs::write(root.join("src/main.sctt"), SOURCE).expect("source is written");
        Self(root)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sqlite_app_owned_migrations_are_explicit_idempotent_and_atomic() {
    let project = TempProject::new();
    let check = scatto(&["check", "--locked"], &project.0, false);
    assert!(
        check.status.success(),
        "app-owned migration pattern should type-check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let format = scatto(&["fmt", "--check"], &project.0, false);
    assert!(
        format.status.success(),
        "app-owned migration fixture should be formatted:\n{}",
        String::from_utf8_lossy(&format.stderr)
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
        false,
    );
    assert!(
        run.status.success(),
        "app-owned migrations should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "sqlite-app-migrations-ok\nsqlite-app-migrations-main-ok\n"
    );
    assert!(run.stderr.is_empty());

    let release_project = TempProject::new();
    let release_build = scatto(
        &["build", "--release", "--locked"],
        &release_project.0,
        true,
    );
    assert!(
        release_build.status.success(),
        "app-owned migrations should build in Release:\n{}",
        String::from_utf8_lossy(&release_build.stderr)
    );
    let data_root = fs::canonicalize(release_project.0.join("data"))
        .expect("database permission root is canonicalized");
    let extracted = release_project.0.join("extracted");
    fs::create_dir_all(&extracted).expect("extracted package directory is created");
    let executable = extracted.join("scatto-app-migrations");
    fs::copy(release_project.0.join("dist/program"), &executable)
        .expect("linked Release executable is copied into extracted package");
    let run = Command::new(&executable)
        .current_dir(&release_project.0)
        .env("SCATTO_GC_STRESS", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &data_root)
        .env("SCATTO_FS_WRITE_ROOT_COUNT", "1")
        .env("SCATTO_FS_WRITE_ROOT_0", &data_root)
        .env_remove("SCATTO_RUNTIME_ARCHIVE")
        .env_remove("SCATTO_SQLITE_ADAPTER_ARCHIVE")
        .output()
        .expect("extracted Release executable starts without archive variables");
    assert!(
        run.status.success(),
        "extracted app-owned migration program should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "sqlite-app-migrations-ok\nsqlite-app-migrations-main-ok\n"
    );
    assert!(run.stderr.is_empty());
}
