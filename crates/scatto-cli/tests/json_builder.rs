use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "../../../scripts/test_support/native_runtime.rs"]
mod native_runtime;

const SOURCE: &str = include_str!("fixtures/json-builder/src/main.sctt");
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
            "cli-json-builder-{}-{nonce}-{project_id}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"json_builder\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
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
fn typed_json_builders_preserve_immutable_views_and_serialize_in_debug_and_release() {
    for release in [false, true] {
        let project = TempProject::new();
        let output = project.run(release);
        let profile = if release { "Release" } else { "Debug" };
        assert!(
            output.status.success(),
            "{profile} JSON builder fixture failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), EXPECTED_OUTPUT);
        assert!(output.stderr.is_empty());
    }
}

const EXPECTED_OUTPUT: &str = concat!(
    "{\"items\":[{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"},null,true,-42,1.25,\"quote \\\" and slash \\\\ café 🧪\",{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"}],\"slash/key\":-42,\"label\":\"quote \\\" and slash \\\\ café 🧪\",\"enabled\":true,\"fraction\":1.25,\"nothing\":null,\"empty-array\":[],\"empty-object\":{},\"quote\\\"\\\\key\":true,\"café\":-42}\n",
    "{\"items\":[{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"},null,true,-42,1.25,\"quote \\\" and slash \\\\ café 🧪\"],\"slash/key\":-7,\"label\":\"quote \\\" and slash \\\\ café 🧪\",\"enabled\":true,\"fraction\":1.25,\"nothing\":null,\"empty-array\":[],\"empty-object\":{},\"quote\\\"\\\\key\":true,\"café\":-42}\n",
    "[{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"},null,true,-42,1.25,\"quote \\\" and slash \\\\ café 🧪\"]\n",
    "{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"}\n",
    "[{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"},null,true,-42,1.25,\"quote \\\" and slash \\\\ café 🧪\",{\"nested\":\"quote \\\" and slash \\\\ café 🧪\"}]\n",
    "[]\n{}\n-42\nfloat-ok\nbool-ok\nnull-ok\nquote \" and slash \\ café 🧪\n10\n/items/0\n/0\n/slash~1key\njson-builder-ok\n",
);
