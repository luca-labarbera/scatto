use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "../../../scripts/test_support/native_runtime.rs"]
mod native_runtime;

const SOURCE: &str = include_str!("fixtures/json-decode/src/main.sctt");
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

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-json-decode-{}-{nonce}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"json_decode\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .expect("project manifest is written");
        fs::write(root.join("src/main.sctt"), SOURCE).expect("source fixture is copied");
        Self(root)
    }

    fn run(&self, release: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scatto"));
        command
            .arg("run")
            .current_dir(&self.0)
            .env(
                "SCATTO_RUNTIME_ARCHIVE",
                native_runtime::build_runtime(release),
            )
            .env("SCATTO_GC_STRESS", "1");
        if release {
            command.args(["--profile", "release"]);
        }
        command.output().expect("Scatto process starts")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn typed_json_decode_handles_nested_values_and_errors_in_debug_and_release() {
    for release in [false, true] {
        let project = TempProject::new();
        let output = project.run(release);
        let profile = if release { "Release" } else { "Debug" };
        assert!(
            output.status.success(),
            "{profile} JSON decode fixture failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), EXPECTED_OUTPUT);
        assert!(output.stderr.is_empty());
    }
}

const EXPECTED_OUTPUT: &str = concat!(
    "Prague\n",
    "Oslo\n",
    "details\n",
    "unit-ok\n",
    "scalar-ok\n",
    "Ada\n",
    "option-some-ok\n",
    "hi\n",
    "red\n",
    "map-ok\n",
    "Rome\n",
    "tuple-ok\n",
    "ok\n",
    "missing\n",
    "raw-view-ok\n",
    "1\n",
    "Rome\n",
    "42\n",
    "optional-null-ok\n",
    "accepted\n",
    "empty\n",
    "short-empty\n",
    "7\n",
    "1\n/0\n",
    "6\n/a~1b~0c\n",
    "2\n/note\n",
    "3\n/a~1b~0c\n",
    "3\n/profile/city\n",
    "2\n/profile/zip\n",
    "4\n/profile/zip\n",
    "3\n/1/city\n",
    "3\n\n",
    "3\n\n",
    "4\n\n",
    "4\n/a~1b~0c\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "4\n\n",
    "0\n",
    "integer-array\n",
    "-9223372036854775808\n0\n9223372036854775807\n",
    "4\n/1\n",
    "4\n/1\n",
    "3\n/1\n",
    "1\n/1\n",
    "json-decode-ok\n",
);
