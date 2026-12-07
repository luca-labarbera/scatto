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

use scatto_build::validate_native_adapter_manifest;
use serde_json::json;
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
        let output = run_ok(&mut Command::new(executable), fixture.name);
        assert_eq!(output.stdout, b"native probe layout and calls verified\n");
        assert!(output.stderr.is_empty());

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
