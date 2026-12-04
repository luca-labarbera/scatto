use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let target = target_root();
            let output = Command::new(env!("CARGO"))
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "--manifest-path",
                    root.join("../../Cargo.toml").to_str().unwrap(),
                    "--package",
                    "scatto-runtime",
                    "--target-dir",
                    target.to_str().unwrap(),
                ])
                .output()
                .expect("native runtime archive build starts");
            assert!(
                output.status.success(),
                "runtime archive build failed:\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            target.join("debug/libscatto_runtime.a")
        })
        .as_path()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-json-object-len-{}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"json_object_len\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .expect("project manifest is written");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/json-object-len/src/main.sctt"),
            root.join("src/main.sctt"),
        )
        .expect("project source is copied");
        Self(root)
    }

    fn run(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_scatto"))
            .arg("run")
            .current_dir(&self.0)
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("SCATTO_GC_STRESS", "1")
            .output()
            .expect("Scatto process starts")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn json_object_len_counts_members_and_reports_wrong_type_path_under_gc_stress() {
    let project = TempProject::new();
    let output = project.run();
    assert!(
        output.status.success(),
        "JSON object length fixture failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "3\n0\n2\n/array\n");
    assert!(output.stderr.is_empty());
}
