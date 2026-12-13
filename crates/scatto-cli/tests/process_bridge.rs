#![cfg(any(
    all(target_arch = "aarch64", target_os = "macos"),
    all(target_arch = "x86_64", target_os = "linux", target_env = "gnu")
))]

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "../../../scripts/test_support/native_runtime.rs"]
mod native_runtime;

const EXAMPLE_SOURCE: &str =
    include_str!("../../../examples/extensions/process-bridge/src/main.sctt");
const MANIFEST: &str = include_str!("../../../examples/extensions/process-bridge/scatto.toml");
const IDL: &[u8] = include_bytes!("../../../examples/extensions/process-bridge/bridge.idl.json");
const ERROR_SOURCE: &str = include_str!("fixtures/process-bridge/src/main.sctt");
static NEXT_PROJECT_ID: AtomicU64 = AtomicU64::new(0);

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
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-process-bridge-{}-{nonce}-{project_id}",
            std::process::id()
        ));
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

const GO_IDL: &str = include_str!("../../../examples/extensions/go-worker/bridge.idl.json");
const GO_SOURCE: &str = include_str!("../../../examples/extensions/go-worker/go/main.go");
const GO_CLIENT: &str = include_str!("../../../examples/extensions/go-worker/src/main.sctt");

fn bridge_command(
    project: &TempProject,
    action: &str,
    options: &[&str],
    expected: i32,
) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .current_dir(&project.0)
        .env("SCATTO_HOME", project.0.join("home"))
        .args(["bind", "bridge", action, "--idl", "bridge.idl.json"])
        .args(options)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected), "{}", report(&output));
    assert!(output.stderr.is_empty(), "{}", report(&output));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    let validator = VALIDATOR.get_or_init(|| {
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/extensions/bridge-bind-report.schema.json"
        ))
        .unwrap();
        jsonschema::validator_for(&schema).unwrap()
    });
    assert!(validator.is_valid(&value), "{value}");
    value
}

#[test]
fn bridge_idl_regeneration_is_deterministic_and_preserves_edits() {
    let project = TempProject::new(GO_CLIENT, true);
    let idl = project.0.join("bridge.idl.json");
    fs::write(&idl, GO_IDL).unwrap();
    let plan = bridge_command(&project, "plan", &[], 0);
    assert_eq!(plan["idl_sha256"], format!("{:x}", Sha256::digest(GO_IDL)));
    assert_eq!(plan["methods"][0]["idempotent"], true);
    for (lang, directory, name) in [
        ("scatto", "src", "bridge.sctt"),
        ("go", "go", "bridge.go"),
        ("scatto-worker", "worker-src", "bridge.sctt"),
        ("go-host", "host-go", "bridge.go"),
    ] {
        let options = ["--lang", lang, "--output", directory];
        let first = bridge_command(&project, "generate", &options, 0);
        assert_eq!(first, bridge_command(&project, "generate", &options, 0));
        let path = project.0.join(directory).join(name);
        let source = fs::read(&path).unwrap();
        assert_eq!(
            first["source_sha256"],
            format!("{:x}", Sha256::digest(&source))
        );
        assert_eq!(
            bridge_command(&project, "check", &options, 0)["source_sha256"],
            first["source_sha256"]
        );
        fs::write(&idl, format!("{GO_IDL}\n")).unwrap();
        let stale = bridge_command(&project, "check", &options, 1);
        assert_eq!(stale["diagnostics"][0]["code"], "bridge.stale");
        assert_eq!(fs::read(&path).unwrap(), source);
        fs::write(&idl, GO_IDL).unwrap();
        fs::write(&path, "edited").unwrap();
        assert_eq!(
            bridge_command(&project, "generate", &options, 1)["diagnostics"][0]["code"],
            "bridge.output"
        );
        assert_eq!(fs::read(&path).unwrap(), b"edited");
    }
    let missing = ["--lang", "go", "--output", "missing"];
    assert_eq!(
        bridge_command(&project, "check", &missing, 1)["diagnostics"][0]["code"],
        "bridge.stale"
    );
    assert!(!project.0.join("missing").exists());
    std::os::unix::fs::symlink(project.0.join("go"), project.0.join("redirect")).unwrap();
    let redirected = ["--lang", "go", "--output", "redirect"];
    assert_eq!(
        bridge_command(&project, "generate", &redirected, 1)["diagnostics"][0]["code"],
        "bridge.output"
    );
    assert_eq!(fs::read(project.0.join("go/bridge.go")).unwrap(), b"edited");
    fs::write(&idl, IDL).unwrap();
    let compatible = bridge_command(&project, "plan", &[], 0);
    assert_eq!(
        compatible["idl_sha256"],
        format!("{:x}", Sha256::digest(IDL))
    );
    for (invalid, code, pointer) in [
        (
            GO_IDL.replace("\"ping\"", "\"echo\""),
            "bridge.method",
            "/methods/1/name",
        ),
        (
            GO_IDL.replace("\"I64\"", "\"Fictional\""),
            "bridge.schema",
            "/methods/0/params/record/fields/0/type",
        ),
        (
            GO_IDL.replacen(
                "\"type\": \"I32\"",
                "\"type\": \"I32\", \"max_bytes\": 4",
                1,
            ),
            "bridge.schema",
            "/methods/0/params/record/fields/3/type",
        ),
        (
            GO_IDL.replacen("\"EchoReply\"", "\"EchoRequest\"", 1),
            "bridge.record",
            "/methods/0/result/record/name",
        ),
        (
            GO_IDL.replacen("\"service\":", "\"service\":\"duplicate\",\"service\":", 1),
            "BE0103",
            "/service",
        ),
        (
            GO_IDL.replacen("\"label\"", "\"value\"", 1),
            "bridge.field",
            "/methods/0/params/record/fields/1/name",
        ),
    ] {
        fs::write(&idl, invalid).unwrap();
        let failed = bridge_command(&project, "generate", &missing, 1);
        assert_eq!(failed["diagnostics"][0]["code"], code, "{failed}");
        assert_eq!(failed["diagnostics"][0]["pointer"], pointer, "{failed}");
        assert!(!project.0.join("missing").exists());
    }
}

#[test]
fn bridge_idl_rejects_ambiguous_types_and_conflicting_enum_declarations() {
    let project = TempProject::new(GO_CLIENT, true);
    let field_path = "/methods/2/params/record/fields/0/type";
    for (field, code, pointer) in [
        (
            serde_json::json!({"option": {"option": "Bool"}}),
            "bridge.option",
            format!("{field_path}/option"),
        ),
        (
            serde_json::json!({"enum": {"name": "Branch", "variants": [{"name": "Leaf"}, {"name": "Leaf"}]}}),
            "bridge.variant",
            format!("{field_path}/enum/variants/1/name"),
        ),
        (
            serde_json::json!({"enum": {"name": "Inspection", "variants": [{"name": "Leaf"}]}}),
            "bridge.enum",
            format!("{field_path}/enum/name"),
        ),
    ] {
        let mut idl: serde_json::Value = serde_json::from_str(GO_IDL).unwrap();
        // Change both copies so the shared record continues to have one definition.
        for role in ["params", "result"] {
            idl["methods"][2][role]["record"]["fields"][0]["type"] = field.clone();
        }
        fs::write(project.0.join("bridge.idl.json"), idl.to_string()).unwrap();
        let report = bridge_command(&project, "plan", &[], 1);
        assert_eq!(report["diagnostics"][0]["code"], code, "{report}");
        assert_eq!(report["diagnostics"][0]["pointer"], pointer, "{report}");
    }

    let mut idl: serde_json::Value = serde_json::from_str(GO_IDL).unwrap();
    let reply = &mut idl["methods"][2]["result"]["record"];
    reply["name"] = serde_json::json!("InspectionReply");
    reply["fields"][0]["type"]["option"]["enum"]["variants"][0]["name"] =
        serde_json::json!("Different");
    fs::write(project.0.join("bridge.idl.json"), idl.to_string()).unwrap();
    let report = bridge_command(&project, "plan", &[], 1);
    assert_eq!(report["diagnostics"][0]["code"], "bridge.enum", "{report}");
    assert_eq!(
        report["diagnostics"][0]["pointer"],
        "/methods/2/result/record/fields/0/type/option/enum/name",
        "{report}"
    );
}

#[test]
fn bridge_generated_scatto_client_calls_the_go_worker_offline() {
    let project = TempProject::new(GO_CLIENT, true);
    fs::write(project.0.join("bridge.idl.json"), GO_IDL).unwrap();
    for (language, directory) in [("scatto", "src"), ("go", "go")] {
        bridge_command(
            &project,
            "generate",
            &["--lang", language, "--output", directory],
            0,
        );
    }
    fs::write(project.0.join("go/main.go"), GO_SOURCE).unwrap();
    fs::write(
        project.0.join("go/bridge_test.go"),
        include_str!("fixtures/go-worker/bridge_test.go"),
    )
    .unwrap();
    run_go(
        &project,
        &["test", "bridge.go", "main.go", "bridge_test.go"],
    );
    run_go(
        &project,
        &["build", "-o", "../worker", "bridge.go", "main.go"],
    );
    let denied = project.run(&["run"]);
    assert!(!denied.status.success());
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("E3002"),
        "{}",
        report(&denied)
    );
    let output = project.run(&["run", "--allow", "process"]);
    assert!(output.status.success(), "{}", report(&output));
    assert_eq!(
        output.stdout,
        "ready\n9007199254740993\ncaffè\ni32-ok\n9007199254740993\noption-none\n".as_bytes(),
        "{}",
        report(&output)
    );
    let errors = r#"import bridge
import std.io

async fn main() -> Unit effects [Console, Process, Task] {
    let denied = await bridge.call_echo("./worker", bridge.EchoRequest {value: 7, label: "a", enabled: false, offset: 0}, 2000)
    let _remote = match denied {
        Err((ProcessError.Remote, 0, _)) => io.print("remote"),
        _ => io.print("unexpected"),
    }
    let oversized = await bridge.call_echo("./worker", bridge.EchoRequest {value: 7, label: "0123456789abcde☀", enabled: true, offset: 0}, 2000)
    let optional = await bridge.call_inspect("./worker", bridge.Inspection {decision: None, note: Some("1234567è"), sequence: None}, 2000)
    let _optional = match optional {
        Err((ProcessError.InvalidRequest, 0, _)) => io.print("optional-limit"),
        _ => io.print("unexpected"),
    }
    let _limit = match oversized {
        Err((ProcessError.InvalidRequest, 0, _)) => io.print("limit"),
        _ => io.print("unexpected"),
    }
}
"#;
    fs::write(project.0.join("src/main.sctt"), errors).unwrap();
    let output = project.run(&["run", "--allow", "process"]);
    assert!(output.status.success(), "{}", report(&output));
    assert_eq!(
        output.stdout,
        b"remote\noptional-limit\nlimit\n",
        "{}",
        report(&output)
    );
}

fn run_go(project: &TempProject, args: &[&str]) {
    let output = Command::new("go")
        .current_dir(project.0.join("go"))
        .env("GOCACHE", target_root().join("tmp/bridge-go-cache"))
        .env("GOTMPDIR", project.0.join("tmp"))
        .env("TMPDIR", project.0.join("tmp"))
        .env("GOPROXY", "off")
        .env("GOTOOLCHAIN", "local")
        .env("GOWORK", "off")
        .env("CGO_ENABLED", "0")
        .env("SCATTO_WORKER_FIXTURE", project.0.join("dist/program"))
        .env(
            "SCATTO_BAD_WORKER_FIXTURE",
            project.0.join("invalid-worker"),
        )
        .env("PROCESS_BRIDGE_FIXTURE_SECRET", "must-stay-in-the-parent")
        .args(args)
        .output()
        .expect("Go is required for the bridge conformance fixtures");
    assert!(output.status.success(), "{}", report(&output));
}

#[test]
fn bridge_generated_go_host_calls_the_scatto_worker_offline() {
    let project = TempProject::new(
        include_str!("../../../examples/extensions/scatto-worker/src/main.sctt"),
        false,
    );
    fs::write(
        project.0.join("scatto.toml"),
        include_str!("../../../examples/extensions/scatto-worker/scatto.toml"),
    )
    .unwrap();
    fs::write(project.0.join("bridge.idl.json"), GO_IDL).unwrap();
    for (language, directory) in [("scatto-worker", "src"), ("go-host", "go")] {
        bridge_command(
            &project,
            "generate",
            &["--lang", language, "--output", directory],
            0,
        );
    }
    let output = project.run(&["build", "--offline"]);
    assert!(output.status.success(), "{}", report(&output));
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/go-host/invalid_worker.c");
    let output = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()))
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
        .arg(fixture)
        .arg("-o")
        .arg(project.0.join("invalid-worker"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", report(&output));
    fs::write(
        project.0.join("go/bridge_test.go"),
        include_str!("fixtures/go-host/bridge_test.go"),
    )
    .unwrap();
    fs::write(
        project.0.join("go/main.go"),
        include_str!("../../../examples/extensions/scatto-worker/go/main.go"),
    )
    .unwrap();
    run_go(
        &project,
        &[
            "test",
            "-timeout=15s",
            "-v",
            "bridge.go",
            "bridge_test.go",
            "main.go",
        ],
    );
}

#[test]
fn bridge_compounds_round_trip_in_both_directions_offline() {
    let idl = include_str!("fixtures/bridge-compound/bridge.idl.json");
    let client = TempProject::new(include_str!("fixtures/bridge-compound/client.sctt"), true);
    let idl_path = client.0.join("bridge.idl.json");
    for (invalid, code, pointer) in [
        (
            idl.replacen(
                r#""note", "type": {"option": "String"}"#,
                r#""note", "type": {"option": {"option": "String"}}"#,
                1,
            ),
            "bridge.option",
            "/methods/0/params/record/fields/1/type/option",
        ),
        (
            idl.replacen(r#""wide", "type": "I64""#, r#""wide", "type": "String""#, 1),
            "bridge.record",
            "/methods/0/result/record/name",
        ),
    ] {
        fs::write(&idl_path, invalid).unwrap();
        let report = bridge_command(&client, "plan", &[], 1);
        assert_eq!(report["diagnostics"][0]["code"], code, "{report}");
        assert_eq!(report["diagnostics"][0]["pointer"], pointer, "{report}");
    }

    for (language, reserved) in [
        ("go-host", "BridgeClient"),
        ("scatto-worker", "BridgeOutcome"),
    ] {
        fs::write(
            &idl_path,
            idl.replace(r#""Item""#, &format!("\"{reserved}\"")),
        )
        .unwrap();
        let report = bridge_command(
            &client,
            "generate",
            &["--lang", language, "--output", "reserved"],
            1,
        );
        assert_eq!(
            report["diagnostics"][0]["code"], "bridge.record",
            "{report}"
        );
        assert_eq!(
            report["diagnostics"][0]["pointer"],
            "/methods/0/params/record/fields/0/type/map/array/option/record/name",
            "{report}"
        );
    }

    fs::write(&idl_path, idl).unwrap();
    for (language, directory) in [("scatto", "src"), ("go", "go")] {
        let options = ["--lang", language, "--output", directory];
        let generated = bridge_command(&client, "generate", &options, 0);
        assert_eq!(
            generated["source_sha256"],
            bridge_command(&client, "check", &options, 0)["source_sha256"]
        );
    }
    fs::write(
        client.0.join("go/main.go"),
        include_str!("fixtures/bridge-compound/go_worker.go"),
    )
    .unwrap();
    fs::write(
        client.0.join("go/bridge_test.go"),
        include_str!("fixtures/bridge-compound/go_worker_test.go"),
    )
    .unwrap();
    run_go(&client, &["test", "bridge.go", "main.go", "bridge_test.go"]);
    run_go(
        &client,
        &["build", "-o", "../worker", "bridge.go", "main.go"],
    );
    let output = client.run(&["run", "--allow", "process"]);
    assert!(output.status.success(), "{}", report(&output));
    assert_eq!(output.stdout, b"compound-ok\n", "{}", report(&output));

    let worker = TempProject::new(
        include_str!("fixtures/bridge-compound/scatto_worker.sctt"),
        false,
    );
    fs::write(
        worker.0.join("scatto.toml"),
        include_str!("../../../examples/extensions/scatto-worker/scatto.toml"),
    )
    .unwrap();
    fs::write(worker.0.join("bridge.idl.json"), idl).unwrap();
    for (language, directory) in [("scatto-worker", "src"), ("go-host", "go")] {
        bridge_command(
            &worker,
            "generate",
            &["--lang", language, "--output", directory],
            0,
        );
    }
    let output = worker.run(&["build", "--offline"]);
    assert!(output.status.success(), "{}", report(&output));
    fs::write(
        worker.0.join("go/bridge_test.go"),
        include_str!("fixtures/bridge-compound/go_host_test.go"),
    )
    .unwrap();
    run_go(&worker, &["test", "bridge.go", "bridge_test.go"]);
}
