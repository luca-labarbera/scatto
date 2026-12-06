use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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
            let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
            let target = target_root();
            let output = Command::new(env!("CARGO"))
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "--manifest-path",
                    manifest.join("../../Cargo.toml").to_str().unwrap(),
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
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let sequence = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-toml-config-{}-{sequence}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"toml_config\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .expect("project manifest is written");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/toml-config/src/main.sctt"),
            root.join("src/main.sctt"),
        )
        .expect("TOML source fixture is copied");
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
fn toml_config_typed_access_paths_errors_and_string_liveness_under_gc_stress() {
    let project = TempProject::new();
    let output = project.run();
    assert!(
        output.status.success(),
        "TOML configuration fixture failed in {}:\n{}",
        project.0.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr in {}:\n{}",
        project.0.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = stdout.lines().collect();
    let expected_before_duplicate_offset = [
        "Scatto",
        "7",
        "1",
        "0",
        "literal-dot",
        "nested-dot",
        "slash-and-tilde",
        "empty-key",
        "",
        "8080",
        "1",
        "5", // the empty path denotes the root table, not a string
        "4", // missing key
        "3", // invalid ~ escape
        "5", // integer requested as a string
        "5", // float requested as an integer
        "5", // string requested as a boolean
        "4", // a child path below a scalar is missing
        "5", // TOML float is parsed but is not a string
        "5", // TOML date is parsed but is not a string
        "5", // TOML array is parsed but is not a string
        "1", // malformed TOML is a Syntax error
    ];
    assert_eq!(
        lines.get(..expected_before_duplicate_offset.len()),
        Some(expected_before_duplicate_offset.as_slice()),
        "unexpected TOML observations from {}:\n{stdout}",
        project.0.display()
    );
    let duplicate_offset: i64 = lines
        .get(expected_before_duplicate_offset.len())
        .expect("duplicate assignment emits its Syntax byte offset")
        .parse()
        .expect("duplicate Syntax byte offset is an integer");
    assert_eq!(
        duplicate_offset,
        "name = \"first\"\n".len() as i64,
        "duplicate Syntax error must point at the second assignment"
    );
    assert_eq!(
        lines.get(expected_before_duplicate_offset.len() + 1),
        Some(&"copied-after-doc-drop"),
        "get_string must return a managed copy that outlives its document"
    );
    assert_eq!(
        lines.get(expected_before_duplicate_offset.len() + 2),
        Some(&"toml-config-ok"),
        "fixture must complete every assertion path"
    );
    assert_eq!(
        lines.len(),
        expected_before_duplicate_offset.len() + 3,
        "unexpected extra TOML output from {}:\n{stdout}",
        project.0.display()
    );
}
