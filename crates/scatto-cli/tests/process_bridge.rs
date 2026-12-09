#![cfg(any(
    all(target_arch = "aarch64", target_os = "macos"),
    all(target_arch = "x86_64", target_os = "linux", target_env = "gnu")
))]

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "../../../scripts/test_support/native_runtime.rs"]
mod native_runtime;

const EXAMPLE_SOURCE: &str =
    include_str!("../../../examples/extensions/process-bridge/src/main.sctt");
const MANIFEST: &str = include_str!("../../../examples/extensions/process-bridge/scatto.toml");
const IDL: &[u8] = include_bytes!("../../../examples/extensions/process-bridge/bridge.idl.json");
const ERROR_SOURCE: &str = include_str!("fixtures/process-bridge/src/main.sctt");

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
        .ancestors()
        .nth(3)
        .expect("test executable runs under target/profile/deps")
        .to_path_buf()
}

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| native_runtime::build_runtime(false))
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(source: &str, with_permission: bool) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let root = target_root()
            .join("tmp")
            .join(format!("cli-process-bridge-{}-{nonce}", std::process::id()));
        fs::create_dir_all(root.join("src")).expect("creates project source directory");
        fs::create_dir(root.join("tmp")).expect("creates project temporary directory");
        let manifest = if with_permission {
            MANIFEST
        } else {
            MANIFEST.split_once("[permissions]").unwrap().0
        };
        fs::write(root.join("scatto.toml"), manifest).expect("writes project manifest");
        fs::write(root.join("src/main.sctt"), source).expect("writes project source");
        Self(root)
    }

    fn build_worker(&self, enable_test_modes: bool) {
        let worker_source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/extensions/process-bridge/worker.c");
        let mut cc = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()));
        cc.args(["-std=c11", "-Wall", "-Wextra", "-Werror"]);
        if enable_test_modes {
            let path = serde_json::to_string(self.0.to_str().expect("UTF-8 fixture path")).unwrap();
            cc.arg(format!("-DPROCESS_BRIDGE_TEST_DIR={path}"));
        }
        let worker = cc
            .arg(worker_source)
            .arg("-o")
            .arg(self.0.join("worker"))
            .output()
            .expect("C compiler starts");
        assert!(worker.status.success(), "{}", report(&worker));
    }

    fn run(&self, args: &[&str]) -> Output {
        let stdout = self.0.join("stdout");
        let stderr = self.0.join("stderr");
        let mut child = Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(args)
            .current_dir(&self.0)
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("SCATTO_GC_STRESS", "1")
            .env("SCATTO_HOME", self.0.join("home"))
            .env("TMPDIR", self.0.join("tmp"))
            .env("PROCESS_BRIDGE_FIXTURE_SECRET", "must-stay-in-the-parent")
            .stdout(File::create(&stdout).expect("creates stdout capture"))
            .stderr(File::create(&stderr).expect("creates stderr capture"))
            .spawn()
            .expect("Scatto process starts");
        let deadline = Instant::now() + Duration::from_secs(45);
        let status = loop {
            if let Some(status) = child.try_wait().expect("polls Scatto process") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().expect("reaps timed-out Scatto process");
                panic!(
                    "Scatto {args:?} exceeded harness timeout\nstdout:\n{}\nstderr:\n{}",
                    fs::read_to_string(&stdout).unwrap_or_default(),
                    fs::read_to_string(&stderr).unwrap_or_default()
                );
            }
            thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: fs::read(stdout).expect("reads Scatto stdout"),
            stderr: fs::read(stderr).expect("reads Scatto stderr"),
        }
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn report(output: &Output) -> String {
    format!(
        "status: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn process_bridge_round_trips_a_typed_i64_with_a_native_worker() {
    let digest = format!("{:x}", Sha256::digest(IDL));
    assert!(EXAMPLE_SOURCE.contains(&digest));
    let project = TempProject::new(EXAMPLE_SOURCE, true);
    project.build_worker(false);
    let output = project.run(&["run", "--allow", "process"]);
    assert!(output.status.success(), "{}", report(&output));
    assert!(output.stderr.is_empty(), "{}", report(&output));
    assert_eq!(output.stdout, b"9007199254740994\n", "{}", report(&output));
}

#[test]
fn process_bridge_requires_both_manifest_request_and_operator_grant() {
    for (with_permission, args, expected) in [
        (
            false,
            &["run", "--allow", "process"][..],
            "manifest does not request `process`",
        ),
        (true, &["run"][..], "operator did not grant `process`"),
    ] {
        let project = TempProject::new(EXAMPLE_SOURCE, with_permission);
        project.build_worker(false);
        let output = project.run(args);
        assert!(!output.status.success(), "{}", report(&output));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("E3002") && error.contains(expected),
            "{}",
            report(&output)
        );
    }
}

#[test]
fn process_bridge_checks_wire_errors_and_reaps_timed_out_and_cancelled_workers() {
    let project = TempProject::new(ERROR_SOURCE, true);
    project.build_worker(true);
    fs::copy(project.0.join("worker"), project.0.join("unlisted-worker"))
        .expect("installs an executable outside the allowlist");
    let output = project.run(&["run", "--allow", "process"]);
    assert!(output.status.success(), "{}", report(&output));
    assert!(output.stderr.is_empty(), "{}", report(&output));
    assert_eq!(
        output.stdout,
        concat!(
            "denied\ninvalid-request\nmalformed\noversized\npolluted\nwrong-hash\n",
            "stderr-limit\nremote\nexit\ntimeout\ntimeout-reaped\ncancelled\ncancel-reaped\n"
        )
        .as_bytes(),
        "{}",
        report(&output)
    );
}
