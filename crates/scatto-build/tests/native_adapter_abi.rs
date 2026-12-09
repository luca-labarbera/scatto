#![cfg(any(
    all(target_arch = "aarch64", target_os = "macos"),
    all(target_arch = "x86_64", target_os = "linux")
))]

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use scatto_build::{
    NativeAdapterManifestError, NativeAdapterManifestValidationError,
    validate_native_adapter_manifest,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const BRIDGE_ABI: u32 = 1;
const C_ARGS: &[&str] = &["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-c"];
const CXX_ARGS: &[&str] = &["-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror", "-c"];
const RUST_ARGS: &[&str] = &[
    "--edition=2024",
    "--crate-type=lib",
    "--emit=obj",
    "--crate-name=scatto_abi_probe_fixture",
    "-Copt-level=2",
    "-Cpanic=abort",
    "-Dwarnings",
];

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let target_tmp = env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = target_tmp.join(format!("native-abi-probe-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&target_tmp).expect("Cargo test directory exists");
        fs::create_dir(&path).expect("native probe owns a fresh directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Fixture<'a> {
    name: &'static str,
    source: &'static str,
    compiler: &'a OsStr,
    linker: &'a OsStr,
    compile_args: &'static [&'static str],
    wrong_signature: &'static [&'static str],
    signature_error: &'static str,
}

impl Fixture<'_> {
    fn compiler(&self, fixtures: &Path, object: &Path) -> Command {
        let mut command = Command::new(self.compiler);
        command
            .args(self.compile_args)
            .arg(fixtures.join(self.source))
            .arg("-o")
            .arg(object);
        command
    }
}

fn tool(variable: &str, fallback: &str) -> OsString {
    env::var_os(variable).unwrap_or_else(|| fallback.into())
}

fn run_ok(command: &mut Command, step: &str) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{step}: {error}"));
    assert!(
        output.status.success(),
        "{step}: {command:?}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn validate_archive(directory: &Path, archive: &Path, name: &str, target: &str) {
    let digest = format!("{:x}", Sha256::digest(fs::read(archive).unwrap()));
    let symbol = |name, signature, result, parameters, error_convention, error_tags| {
        json!({
            "name": name,
            "signature": signature,
            "ownership": {"parameters": parameters, "result": result},
            "error_convention": error_convention,
            "error_tags": error_tags,
            "threading": "caller-thread",
            "may_block": false,
            "max_input_bytes": 0,
            "max_output_bytes": 0
        })
    };
    let manifest = json!({
        "schema": 1,
        "id": format!("native-probe-{name}"),
        "version": "0.1.0",
        "bridge": "c-abi",
        "bridge_abi": BRIDGE_ABI,
        "target": target,
        "artifact": "libprobe.a",
        "sha256": digest,
        "license": "MIT",
        "effects": ["Native"],
        "permissions": ["native.library"],
        "symbols": [
            symbol("scatto_probe_layout", "(u32) -> u64", "value",
                   json!(["value"]), "none", json!([])),
            symbol("scatto_probe_exchange", "(ProbeRequest, i16, u64, f32) -> ProbeReply",
                   "value", json!(["value", "value", "value", "value"]),
                   "tagged-result", json!(["invalid_tag", "invalid_handle"])),
        ]
    });
    let path = directory.join("adapter.json");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    validate_native_adapter_manifest(&path, directory, target, Some(BRIDGE_ABI))
        .unwrap_or_else(|error| panic!("{name} manifest: {error}"));
}

fn archive_and_link(
    ar: &OsStr,
    fixture: &Fixture<'_>,
    directory: &Path,
    object: &Path,
    consumer: &Path,
    target: &str,
) -> PathBuf {
    let archive = directory.join("libprobe.a");
    run_ok(
        Command::new(ar).arg("crs").arg(&archive).arg(object),
        fixture.name,
    );
    validate_archive(directory, &archive, fixture.name, target);
    let executable = directory.join("probe");
    run_ok(
        Command::new(fixture.linker)
            .arg(consumer)
            .arg(&archive)
            .arg("-o")
            .arg(&executable),
        fixture.name,
    );
    executable
}

fn check_probe_report(directory: &Path, executable: &Path, target: &str, check_errors: bool) {
    let path = directory.join("adapter.json");
    let report_path = directory.join("abi-probe.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["abi_probe"] = json!("abi-probe.json");
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    fs::write(&path, &manifest_bytes).unwrap();
    let report = json!({
        "schema": 1,
        "target": target,
        "bridge_abi": BRIDGE_ABI,
        "manifest_sha256": format!("{:x}", Sha256::digest(&manifest_bytes)),
        "artifact_sha256": manifest["sha256"],
        "probe_sha256": format!("{:x}", Sha256::digest(fs::read(executable).unwrap())),
    });
    let report_bytes = serde_json::to_vec(&report).unwrap();
    fs::write(&report_path, &report_bytes).unwrap();
    let validate = || validate_native_adapter_manifest(&path, directory, target, Some(BRIDGE_ABI));
    assert_eq!(
        validate().unwrap().abi_probe.as_deref(),
        Some("abi-probe.json"),
    );
    if !check_errors {
        return;
    }

    let assert_invalid = |expected| {
        let error = validate().unwrap_err();
        assert!(
            matches!(
                &error,
                NativeAdapterManifestError::Validation(
                    NativeAdapterManifestValidationError::InvalidField { field, .. }
                ) if *field == expected
            ),
            "expected rejection at {expected}, got {error}"
        );
    };
    for (field, value, expected) in [
        ("schema", json!(2), "abi_probe.schema"),
        ("target", json!("unsupported"), "abi_probe.target"),
        ("bridge_abi", json!(BRIDGE_ABI + 1), "abi_probe.bridge_abi"),
        (
            "artifact_sha256",
            json!("0".repeat(64)),
            "abi_probe.artifact_sha256",
        ),
        (
            "probe_sha256",
            json!("not-a-hash"),
            "abi_probe.probe_sha256",
        ),
        ("unknown", json!(true), "abi_probe"),
    ] {
        let mut bad = report.clone();
        bad[field] = value;
        fs::write(&report_path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert_invalid(expected);
    }
    fs::write(&report_path, vec![b' '; 4097]).unwrap();
    assert_invalid("abi_probe");
    fs::remove_file(&report_path).unwrap();
    assert_invalid("abi_probe");
    let relocated = directory.join("relocated.json");
    fs::write(&relocated, &report_bytes).unwrap();
    std::os::unix::fs::symlink(&relocated, &report_path).unwrap();
    assert_invalid("abi_probe");
    fs::remove_file(&report_path).unwrap();
    fs::write(&report_path, report_bytes).unwrap();

    manifest["symbols"][1]["signature"] = json!("changed signature");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_invalid("abi_probe.manifest_sha256");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_accepts_native_pie_and_rejects_shared_library() {
    use std::os::unix::fs::PermissionsExt;

    let target = "x86_64-unknown-linux-gnu";
    let scratch = Scratch::new();
    let cc = tool("CC", "cc");
    let source = scratch.0.join("healthy.c");
    fs::write(&source, "int main(void) { return 0; }\n").unwrap();
    let manifest = scratch.0.join("adapter.json");
    let validate = |name, flags: &[&str]| {
        let artifact = scratch.0.join(name);
        run_ok(
            Command::new(&cc)
                .args(flags)
                .arg(&source)
                .arg("-o")
                .arg(&artifact),
            "compile ELF validation fixture",
        );
        fs::set_permissions(&artifact, fs::Permissions::from_mode(0o700)).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(fs::read(&artifact).unwrap()));
        fs::write(
            &manifest,
            serde_json::to_vec(&json!({
                "schema": 1,
                "id": "elf-fixture",
                "version": "1.0.0",
                "bridge": "process",
                "target": target,
                "artifact": name,
                "sha256": sha256,
                "license": "MIT",
                "effects": ["Process"],
                "permissions": ["process.exec"],
                "process": {
                    "protocol": "bytes-v1",
                    "max_stdin_bytes": 4096,
                    "max_stdout_bytes": 4096,
                    "max_stderr_bytes": 4096,
                    "timeout_ms": 1000
                }
            }))
            .unwrap(),
        )
        .unwrap();
        validate_native_adapter_manifest(&manifest, &scratch.0, target, None)
    };
    validate("fixture-pie", &["-fPIE", "-pie"]).unwrap();
    run_ok(
        &mut Command::new(scratch.0.join("fixture-pie")),
        "run ELF PIE fixture",
    );
    let rejected = validate("fixture-shared.so", &["-fPIC", "-shared", "-Wl,-e,main"]).unwrap_err();
    assert!(matches!(
        rejected,
        NativeAdapterManifestError::ArtifactFormat { path, reason }
            if path.ends_with("fixture-shared.so") && reason.contains("expected executable")
    ));
}

#[test]
fn c_abi_probes_match_signatures_and_layouts() {
    let target = if cfg!(target_os = "macos") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let scratch = Scratch::new();
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native_abi");
    let cc = tool("CC", "cc");
    let cxx = tool("CXX", "c++");
    let ar = tool("AR", "ar");
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| {
        Path::new(env!("CARGO"))
            .with_file_name("rustc")
            .into_os_string()
    });
    let rust = Fixture {
        name: "rust",
        source: "adapter.rs",
        compiler: &rustc,
        linker: &cc,
        compile_args: RUST_ARGS,
        wrong_signature: &["--cfg", "scatto_probe_wrong_signature"],
        signature_error: "error[E0308]",
    };
    let fixtures = [
        Fixture {
            name: "c",
            source: "adapter.c",
            compiler: &cc,
            linker: &cc,
            compile_args: C_ARGS,
            wrong_signature: &["-DSCATTO_PROBE_WRONG_SIGNATURE"],
            signature_error: "native probe signature mismatch",
        },
        Fixture {
            name: "cpp",
            source: "adapter.cpp",
            compiler: &cxx,
            linker: &cxx,
            compile_args: CXX_ARGS,
            wrong_signature: &["-DSCATTO_PROBE_WRONG_SIGNATURE"],
            signature_error: "native probe signature mismatch",
        },
    ];
    let consumer = scratch.0.join("consumer.o");
    run_ok(
        Command::new(&cc)
            .args(C_ARGS)
            .arg(sources.join("consumer.c"))
            .arg("-o")
            .arg(&consumer),
        "compile C consumer",
    );

    for fixture in fixtures.iter().chain(std::iter::once(&rust)) {
        let directory = scratch.0.join(fixture.name);
        fs::create_dir(&directory).unwrap();
        let object = directory.join("adapter.o");
        run_ok(&mut fixture.compiler(&sources, &object), fixture.name);
        let executable = archive_and_link(&ar, fixture, &directory, &object, &consumer, target);
        let output = run_ok(&mut Command::new(&executable), fixture.name);
        assert_eq!(output.stdout, b"native probe layout and calls verified\n");
        assert!(output.stderr.is_empty());
        check_probe_report(&directory, &executable, target, fixture.name == "c");

        let wrong_signature = fixture
            .compiler(&sources, &directory.join("wrong-signature.o"))
            .args(fixture.wrong_signature)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&wrong_signature.stderr);
        assert!(
            !wrong_signature.status.success() && stderr.contains(fixture.signature_error),
            "{} must reject the wrong signature: {stderr}",
            fixture.name
        );
        println!(
            "{target} {}: layout, calls and signature rejection passed",
            fixture.name
        );
    }

    let directory = scratch.0.join("wrong-layout");
    fs::create_dir(&directory).unwrap();
    let object = directory.join("adapter.o");
    run_ok(
        rust.compiler(&sources, &object)
            .args(["--cfg", "scatto_probe_wrong_layout"]),
        "compile Rust fixture with reordered fields",
    );
    let executable = archive_and_link(&ar, &rust, &directory, &object, &consumer, target);
    let output = Command::new(executable).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"request.tag: expected 0, got 8\n");
    println!("{target}: reordered fields rejected before calling the adapter");
}
