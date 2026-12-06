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
            "cli-toml-schema-{}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"toml_schema\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .expect("project manifest is written");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/toml-schema/src/main.sctt"),
            root.join("src/main.sctt"),
        )
        .expect("TOML schema fixture is copied");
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
fn toml_schema_applies_typed_defaults_and_reports_errors_under_gc_stress() {
    let project = TempProject::new();
    let output = project.run();
    assert!(
        output.status.success(),
        "TOML schema fixture failed in {}:\n{}",
        project.0.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr in {}:\n{}",
        project.0.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        concat!(
            "0\n",                // schema application succeeds
            "0\n",                // an explicit zero is not replaced by the integer default
            "0\n",                // an explicit false is not replaced by the boolean default
            "\n",                 // an explicit empty string is not replaced by the string default
            "3\n",                // default below an existing table
            "guest\n",            // default creates missing parent tables
            "optional-filled\n",  // a default fills an optional missing field
            "slash-and-tilde\n",  // schema paths decode RFC 6901 escapes
            "4\n",                // optional missing field remains absent
            "4\n",                // the source snapshot did not receive the default
            "0\n",                // original zero remains visible
            "0\n",                // original false remains visible
            "\n",                 // original empty string remains visible
            "0\n",                // a returned document survives its source function's scope
            "retained-default\n", // and survives managed allocation pressure
            "1\n",                // malformed schema TOML is Syntax
            "2\n",                // duplicate field rules are InvalidSchema
            "2\n",                // malformed RFC 6901 rule paths are InvalidSchema
            "2\n",                // a default must have the declared scalar kind
            "3\n",                // omitted required defaults to true
            "/required\n",
            "4\n", // a present value with the wrong scalar type
            "/port\n",
            "4\n", // scalar parent where a table is required
            "/server\n",
            "5\n", // unknown defaults to reject; first key is deterministic
            "/alpha\n",
            "0\n", // unknown = allow preserves undeclared data
            "kept\n",
            "toml-schema-ok\n",
        )
    );
}
