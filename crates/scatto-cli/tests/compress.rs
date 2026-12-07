use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const SOURCE: &str = r#"import std.compress
import std.io
import std.text

fn exercise() -> Result<Unit, CompressError> {
    let original = text.to_utf8("gzip and zlib payload")
    let gzip = compress.gzip_compress(original, 4096)?
    let gzip_decoded = compress.gzip_decompress(gzip, 4096)?
    let zlib = compress.zlib_compress(original, 4096)?
    let zlib_decoded = compress.zlib_decompress(zlib, 4096)?
    if gzip_decoded != original || zlib_decoded != original {
        return Err(CompressError.InvalidData)
    }
    return Ok(())
}

pub fn main() -> Unit effects [Console] {
    let code = match exercise() {
        Ok(_) => 1,
        Err(_) => 0,
    }
    let _ = io.print_int(code)
}
"#;

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("integration test runs under target/debug/deps")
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

fn compress_adapter_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let manifest =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-compress-adapter/Cargo.toml");
            build_archive(
                &manifest,
                "scatto-compress-adapter",
                "libscatto_compress_adapter.a",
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
        .env(
            "SCATTO_COMPRESS_ADAPTER_ARCHIVE",
            compress_adapter_archive(),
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
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root = target_root()
            .join("tmp")
            .join(format!("cli-compress-{}-{nonce}", std::process::id()));
        fs::create_dir_all(root.join("src")).expect("source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"compress_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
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
fn gzip_and_zlib_source_api_round_trips_under_gc_stress() {
    let project = TempProject::new();
    let check = scatto(&["check"], &project.0);
    assert!(
        check.status.success(),
        "std.compress source should type check:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let run = scatto(&["run"], &project.0);
    assert!(
        run.status.success(),
        "gzip/zlib source round trips should succeed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "1");
}

#[test]
fn missing_explicit_compression_archive_explains_configuration() {
    let project = TempProject::new();
    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["build"])
        .current_dir(&project.0)
        .env("SCATTO_HOME", project.0.join(".scatto-home"))
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env(
            "SCATTO_COMPRESS_ADAPTER_ARCHIVE",
            project.0.join("missing-compress-adapter.a"),
        )
        .output()
        .expect("Scatto process starts");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("SCATTO_COMPRESS_ADAPTER_ARCHIVE"),
        "missing optional adapter should explain how to configure it: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
