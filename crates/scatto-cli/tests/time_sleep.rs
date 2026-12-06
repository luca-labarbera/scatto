use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SLEEP_SOURCE: &str = include_str!("fixtures/time-sleep/src/main.sctt");
const MISSING_CLOCK_SOURCE: &str = include_str!("fixtures/time-sleep/missing-clock/src/main.sctt");
const MISSING_AWAIT_SOURCE: &str = include_str!("fixtures/time-sleep/missing-await/src/main.sctt");
const ARGUMENT_PERMISSION_SOURCE: &str =
    include_str!("fixtures/time-sleep/argument-permission/src/main.sctt");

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
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-time-sleep-{}-{project_id}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"time_sleep\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .expect("project manifest is written");
        fs::write(root.join("src/main.sctt"), SLEEP_SOURCE)
            .expect("sleep fixture is copied into the project");
        Self(root)
    }

    fn scatto(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(args)
            .current_dir(&self.0)
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("SCATTO_GC_STRESS", "1")
            .output()
            .expect("Scatto process starts")
    }

    fn run_with_deadline(&self, timeout: Duration) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_scatto"))
            .arg("run")
            .current_dir(&self.0)
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("SCATTO_GC_STRESS", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("Scatto process starts");
        let started = Instant::now();

        loop {
            if child
                .try_wait()
                .expect("Scatto process can be polled")
                .is_some()
            {
                return child
                    .wait_with_output()
                    .expect("completed Scatto output is collected");
            }
            if started.elapsed() >= timeout {
                child.kill().expect("timed-out Scatto process is stopped");
                let output = child
                    .wait_with_output()
                    .expect("timed-out Scatto output is collected");
                panic!(
                    "Scatto run exceeded {timeout:?}; stdout={:?}; stderr={:?}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn time_sleep_validates_delays_resumes_and_cancels_under_gc_stress() {
    let project = TempProject::new();
    let run = project.run_with_deadline(Duration::from_secs(30));
    assert!(
        run.status.success(),
        "time.sleep fixture failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "zero-ok\nnegative-invalid\nzero-rounds-ok\ninterval-ok\ntimeout-ok\nafter-timeout-ok\n"
    );
    assert!(run.stderr.is_empty());
}

#[test]
fn time_sleep_requires_the_clock_effect_without_a_manifest_capability() {
    let project = TempProject::new();
    fs::write(project.0.join("src/main.sctt"), MISSING_CLOCK_SOURCE)
        .expect("negative Clock-effect fixture is written");

    let check = project.scatto(&["check", "--json"]);
    assert!(
        !check.status.success(),
        "missing Clock effect must fail check"
    );
    assert!(check.stderr.is_empty());
    let report: serde_json::Value =
        serde_json::from_slice(&check.stdout).expect("check report is JSON");
    let diagnostics = report["diagnostics"]
        .as_array()
        .expect("check report contains diagnostics");
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E3001")
        .expect("time.sleep without Clock reports E3001");
    let awaited = "await time.sleep(1)";
    let call_start = MISSING_CLOCK_SOURCE
        .find(awaited)
        .expect("fixture contains the awaited sleep");
    assert_eq!(diagnostic["primary"]["path"], "src/main.sctt");
    assert_eq!(
        diagnostic["primary"]["start_byte"].as_u64(),
        Some(call_start as u64)
    );
    assert_eq!(
        diagnostic["primary"]["end_byte"].as_u64(),
        Some((call_start + awaited.len()) as u64)
    );
}

#[test]
fn time_sleep_cannot_be_used_without_await() {
    let project = TempProject::new();
    fs::write(project.0.join("src/main.sctt"), MISSING_AWAIT_SOURCE)
        .expect("negative await-only fixture is written");

    let check = project.scatto(&["check", "--json"]);
    assert!(!check.status.success(), "unawaited sleep must fail check");
    assert!(check.stderr.is_empty());
    let report: serde_json::Value =
        serde_json::from_slice(&check.stdout).expect("check report is JSON");
    let diagnostics = report["diagnostics"]
        .as_array()
        .expect("check report contains diagnostics");
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E2001")
        .expect("unawaited time.sleep reports E2001");
    let call_start = MISSING_AWAIT_SOURCE
        .find("time.sleep(1)")
        .expect("fixture contains the sleep call");
    assert_eq!(diagnostic["primary"]["path"], "src/main.sctt");
    assert_eq!(
        diagnostic["primary"]["start_byte"].as_u64(),
        Some(call_start as u64)
    );
    assert_eq!(
        diagnostic["primary"]["end_byte"].as_u64(),
        Some((call_start + "time.sleep(1)".len()) as u64)
    );
}

#[test]
fn time_sleep_applies_the_run_policy_to_calls_in_the_delay_expression() {
    let project = TempProject::new();
    fs::write(project.0.join("src/main.sctt"), ARGUMENT_PERMISSION_SOURCE)
        .expect("timer policy fixture is written");
    fs::write(
        project.0.join("scatto.toml"),
        "[package]\nname = \"time_sleep\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nenv = [\"APP_MODE\"]\n",
    )
    .expect("manifest grants an environment name but does not request process arguments");

    let run = project.scatto(&["run", "--allow", "env"]);
    assert!(!run.status.success());
    let error = String::from_utf8_lossy(&run.stderr);
    let name_start = ARGUMENT_PERMISSION_SOURCE
        .find("fn main")
        .expect("fixture contains a main function")
        + "fn ".len();
    let span = format!(
        "src/main.sctt:bytes {name_start}..{}",
        name_start + "main".len()
    );
    assert!(
        error.contains("E3002")
            && error.contains(&span)
            && error
                .contains("calls `env.args()` but the manifest does not request process arguments"),
        "{error}"
    );
}
