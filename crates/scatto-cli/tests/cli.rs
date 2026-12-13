use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use scatto_diagnostics::DIAGNOSTIC_REGISTRY;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn scatto(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .output()
        .expect("scatto process must start")
}

fn build_adapter_fixture_archive(package_root: &Path) -> PathBuf {
    let artifacts = package_root.join("artifacts");
    fs::create_dir_all(&artifacts).expect("adapter artifacts directory is created");
    let source = artifacts.join("adapter.c");
    let object = artifacts.join("adapter.o");
    let archive = artifacts.join("libadapter.a");
    fs::write(&source, "int transform(int value) { return value + 1; }\n")
        .expect("adapter C fixture is written");

    let compiler = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let compiled = Command::new(compiler)
        .args(["-c"])
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .output()
        .expect("C compiler starts for adapter object fixture");
    assert!(
        compiled.status.success(),
        "compile native adapter fixture failed:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );

    let archiver = std::env::var_os("AR").unwrap_or_else(|| "ar".into());
    let archived = Command::new(archiver)
        .arg("crs")
        .arg(&archive)
        .arg(&object)
        .output()
        .expect("ar starts for adapter archive fixture");
    assert!(
        archived.status.success(),
        "create native adapter archive failed:\n{}",
        String::from_utf8_lossy(&archived.stderr)
    );
    archive
}

fn host_native_adapter_target() -> (&'static str, &'static str) {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        ("aarch64-apple-darwin", "x86_64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("x86_64-unknown-linux-gnu", "aarch64-apple-darwin")
    } else {
        panic!("native adapter object fixture supports macOS arm64 and Linux x86_64")
    }
}

#[test]
fn sqlite_source_fixture_checks_and_requires_optional_adapter() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sqlite-basic");
    let check = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["check", "--locked"])
        .current_dir(&fixture)
        .output()
        .expect("scatto check process must start");
    assert!(
        check.status.success(),
        "SQLite source fixture should type-check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let compiler_dir = isolated_compiler_dir("sqlite-required");
    fs::create_dir_all(&compiler_dir).expect("isolated compiler directory must be created");
    let isolated_compiler = compiler_dir.join("scatto");
    fs::copy(env!("CARGO_BIN_EXE_scatto"), &isolated_compiler)
        .expect("compiler binary must be copied without adapter sidecars");
    let build = Command::new(&isolated_compiler)
        .arg("build")
        .current_dir(&fixture)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env_remove("SCATTO_SQLITE_ADAPTER_ARCHIVE")
        .output()
        .expect("scatto build process must start");
    fs::remove_dir_all(&compiler_dir).expect("isolated compiler directory must be removed");
    assert!(
        !build.status.success(),
        "build without SQLite adapter must fail"
    );
    assert!(
        String::from_utf8_lossy(&build.stderr).contains("SQLite adapter archive"),
        "missing adapter diagnostic should be actionable:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
}

#[test]
fn adapter_validate_checks_offline_manifest_and_artifact_integrity() {
    let package = TempProject::new("adapter-validate");
    let (target, other_target) = host_native_adapter_target();
    let artifact_path = build_adapter_fixture_archive(&package.root);
    let artifact = fs::read(&artifact_path).expect("native adapter archive is readable");
    let digest = format!("{:x}", Sha256::digest(&artifact));
    let manifest = serde_json::json!({
        "schema": 1,
        "id": "fixture-adapter",
        "version": "1.2.3",
        "bridge": "c-abi",
        "bridge_abi": 7,
        "target": target,
        "artifact": "artifacts/libadapter.a",
        "sha256": digest,
        "license": "MIT",
        "effects": ["Native"],
        "permissions": ["native.library"],
        "symbols": [{
            "name": "transform",
            "signature": "(Int) -> Int",
            "ownership": {"parameters": ["copy-in"], "result": "copy-out"},
            "error_convention": "status32",
            "error_tags": ["invalid_argument"],
            "threading": "caller-thread",
            "may_block": false,
            "max_input_bytes": 4096,
            "max_output_bytes": 4096
        }]
    });
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/native-adapter-manifest.schema.json");
    let schema: serde_json::Value =
        serde_json::from_slice(&fs::read(schema_path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    type InvalidManifestCase = (&'static str, fn(&mut Value));
    let assert_invalid_manifests = |base: &Value, bridge_abi, cases: &[InvalidManifestCase]| {
        let path = package.root.join("schema-rejected.json");
        let mut disagreements = Vec::new();
        for (name, mutate) in cases {
            let mut candidate = base.clone();
            mutate(&mut candidate);
            package.write("schema-rejected.json", &candidate.to_string());
            let schema_accepts = validator.is_valid(&candidate);
            let adapter_accepts = scatto_build::validate_native_adapter_manifest(
                &path,
                &package.root,
                target,
                bridge_abi,
            )
            .is_ok();
            if schema_accepts || adapter_accepts {
                disagreements.push(format!(
                    "{name}: schema accepted={schema_accepts}, adapter accepted={adapter_accepts}"
                ));
            }
        }
        assert!(disagreements.is_empty(), "{}", disagreements.join("\n"));
    };
    assert!(
        validator.is_valid(&manifest),
        "C-ABI manifest matches schema"
    );
    package.write("adapter.json", &manifest.to_string());

    let valid = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "7",
    ]);
    assert!(
        valid.status.success(),
        "valid adapter manifest should pass: {}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(
        String::from_utf8_lossy(&valid.stdout).contains("validated adapter fixture-adapter@1.2.3")
    );
    let validate_json = [
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "7",
        "--json",
    ];
    let read_report = |output: Output, code| {
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        validate_schema(
            "../../schemas/extensions/adapter-validation-report.schema.json",
            &report,
            "adapter validation",
        );
        report
    };
    let summary = read_report(package.command(&validate_json), 0);
    assert_eq!(summary["adapter"]["bridge_abi"], 7);
    assert_eq!(summary["adapter"]["artifact_sha256"], digest);
    assert!(summary["adapter"]["abi_probe"].is_null());
    let require_probe = read_report(
        package.command(&[validate_json.as_slice(), &["--require-probe"]].concat()),
        1,
    );
    assert_eq!(
        require_probe["diagnostic"]["code"],
        "adapter.probe_required"
    );

    let mut infallible = manifest.clone();
    infallible["symbols"][0]["error_convention"] = serde_json::json!("none");
    infallible["symbols"][0]["error_tags"] = serde_json::json!([]);
    assert!(validator.is_valid(&infallible));
    package.write("infallible-adapter.json", &infallible.to_string());
    scatto_build::validate_native_adapter_manifest(
        &package.root.join("infallible-adapter.json"),
        &package.root,
        target,
        Some(7),
    )
    .expect("an infallible symbol accepts an empty error tag list");

    assert_invalid_manifests(
        &manifest,
        Some(7),
        &[
            ("null process field", |item| item["process"] = Value::Null),
            ("empty symbol list", |item| {
                item["symbols"] = serde_json::json!([])
            }),
            ("ABI number exceeds u32", |item| {
                item["bridge_abi"] = serde_json::json!(4_294_967_296_u64)
            }),
            ("error tags with no error convention", |item| {
                item["symbols"][0]["error_convention"] = serde_json::json!("none")
            }),
            ("status32 without error tags", |item| {
                item["symbols"][0]["error_tags"] = serde_json::json!([])
            }),
            ("tagged result without error tags", |item| {
                item["symbols"][0]["error_convention"] = serde_json::json!("tagged-result");
                item["symbols"][0]["error_tags"] = serde_json::json!([]);
            }),
            ("symbol input limit above 64 MiB", |item| {
                item["symbols"][0]["max_input_bytes"] = serde_json::json!(67_108_865)
            }),
            ("non-normalized artifact path", |item| {
                item["artifact"] = serde_json::json!("artifacts/./libadapter.a")
            }),
            ("non-normalized ABI probe path", |item| {
                item["abi_probe"] = serde_json::json!("evidence/../probe.json")
            }),
            ("null ABI probe field", |item| {
                item["abi_probe"] = Value::Null
            }),
        ],
    );

    let wrong_abi = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "8",
    ]);
    assert_eq!(wrong_abi.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&wrong_abi.stderr).contains("does not match expected ABI"));

    let wrong_target = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        other_target,
        "--bridge-abi",
        "7",
    ]);
    assert_eq!(wrong_target.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&wrong_target.stderr).contains("does not match requested target")
    );

    let mut wrong_architecture = manifest.clone();
    wrong_architecture["target"] = serde_json::Value::String(other_target.to_owned());
    package.write("adapter.json", &wrong_architecture.to_string());
    let rejected_architecture = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        other_target,
        "--bridge-abi",
        "7",
    ]);
    assert_eq!(rejected_architecture.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rejected_architecture.stderr).contains("incompatible"));

    let mut missing_symbol = manifest.clone();
    missing_symbol["symbols"][0]["name"] = serde_json::Value::String("not_exported".to_owned());
    package.write("adapter.json", &missing_symbol.to_string());
    let rejected_symbol = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "7",
    ]);
    assert_eq!(rejected_symbol.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rejected_symbol.stderr).contains("not a global definition"));

    let mut bad_digest = manifest.clone();
    bad_digest["sha256"] = serde_json::Value::String("0".repeat(64));
    package.write("adapter.json", &bad_digest.to_string());
    let mismatch = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "7",
    ]);
    assert_eq!(mismatch.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("SHA-256 mismatch"));

    let mut unknown_field = manifest;
    unknown_field["build_script"] = serde_json::Value::String("run-me".to_owned());
    package.write("adapter.json", &unknown_field.to_string());
    let rejected = package.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "7",
    ]);
    assert_eq!(rejected.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("unknown field"));

    let executable = package.root.join("artifacts/worker");
    fs::copy(std::env::current_exe().unwrap(), &executable)
        .expect("test executable is copied as a process-adapter fixture");
    let executable_bytes = fs::read(&executable).expect("process adapter fixture is readable");
    let process_manifest = serde_json::json!({
        "schema": 1,
        "id": "fixture-worker",
        "version": "1.0.0",
        "bridge": "process",
        "target": target,
        "artifact": "artifacts/worker",
        "sha256": format!("{:x}", Sha256::digest(&executable_bytes)),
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
    });
    assert!(
        validator.is_valid(&process_manifest),
        "process manifest matches schema"
    );
    package.write("process-adapter.json", &process_manifest.to_string());
    let process = package.command(&[
        "adapter",
        "validate",
        "process-adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
    ]);
    assert!(
        process.status.success(),
        "valid process adapter manifest should pass: {}",
        String::from_utf8_lossy(&process.stderr)
    );
    let process_json = [
        "adapter",
        "validate",
        "process-adapter.json",
        "--package-root",
        package.root.to_str().unwrap(),
        "--target",
        target,
        "--json",
    ];
    let process_report = read_report(package.command(&process_json), 0);
    assert_eq!(process_report["adapter"]["protocol"], "bytes-v1");
    let rejected_probe = read_report(
        package.command(&[process_json.as_slice(), &["--require-probe"]].concat()),
        1,
    );
    assert_eq!(
        rejected_probe["diagnostic"]["code"],
        "adapter.probe_inapplicable"
    );
    assert_invalid_manifests(
        &process_manifest,
        None,
        &[
            ("null ABI on process bridge", |item| {
                item["bridge_abi"] = Value::Null
            }),
            ("null symbols on process bridge", |item| {
                item["symbols"] = Value::Null
            }),
            ("null process config", |item| item["process"] = Value::Null),
            ("missing Process effect", |item| {
                item["effects"] = serde_json::json!([])
            }),
            ("missing process.exec permission", |item| {
                item["permissions"] = serde_json::json!([])
            }),
            ("ABI probe on a process bridge", |item| {
                item["abi_probe"] = serde_json::json!("evidence/probe.json")
            }),
            ("zero process timeout", |item| {
                item["process"]["timeout_ms"] = serde_json::json!(0)
            }),
            ("process stderr limit above 16 MiB", |item| {
                item["process"]["max_stderr_bytes"] = serde_json::json!(16_777_217)
            }),
        ],
    );
}

#[test]
fn bind_c_inspects_header_with_spans_and_rejects_external_preprocessing() {
    let project = TempProject::new("bind-c-inspect");
    let header = concat!(
        "#pragma once\r\n",
        "#include <stdint.h>\r\n",
        "/* A comment may mention #include and %:. */\r\n",
        "extern uint64_t mix(int32_t value, uint64_t width, double factor);\r\n",
        "void reset(void);\r\n",
        "int32_t legacy();\r\n",
        "int32_t variadic(int32_t value, ...);\r\n",
        "int32_t callback(int32_t (*fn)(void));\r\n",
        "int32_t (*factory(void))(float);\r\n",
        "static int32_t local(void);\r\n",
        "int32_t alias(void) __asm__(\"other_symbol\");\r\n",
        "int32_t body(void) { return 7; }\r\n",
        "struct pair { int32_t lhs; int32_t rhs; };\r\n",
    );
    project.write("open.h", header);
    let args = [
        "bind", "inspect", "--from", "c", "--header", "open.h", "--json",
    ];
    let check = |args: &[&str]| project.command_with_runtime(args, Path::new("unused"));
    let result = check(&args);
    if !Path::new("/usr/bin/clang").is_file() {
        let report = c_binding_report(&result, 1);
        assert_eq!(report["diagnostics"][0]["code"], "bind.clang_unavailable");
        return;
    }
    let inventory = c_binding_report(&result, 0);
    assert_eq!(inventory["mode"], "inspect");
    assert_eq!(
        inventory["header_sha256"],
        format!("{:x}", Sha256::digest(header.as_bytes())),
    );
    assert!(inventory["manifest_draft"].is_null());
    let declarations = inventory["declarations"].as_array().unwrap();
    let declaration = |name| declarations.iter().find(|row| row["name"] == name).unwrap();
    assert_eq!(declarations.len(), 10);
    assert_eq!(
        declaration("mix")["signature"]["parameters"],
        serde_json::json!(["i32", "u64", "f64"])
    );
    assert_eq!(declaration("mix")["signature"]["result"], "u64");
    assert_eq!(declaration("reset")["signature"]["result"], "void");
    for (name, code) in [
        ("legacy", "bind.prototype"),
        ("variadic", "bind.variadic"),
        ("callback", "bind.unsupported_type"),
        ("factory", "bind.unsupported_type"),
        ("local", "bind.linkage"),
        ("alias", "bind.attribute"),
        ("body", "bind.definition"),
        ("pair", "bind.declaration_kind"),
    ] {
        let row = declaration(name);
        assert!(row["signature"].is_null());
        assert_eq!(row["diagnostic"]["code"], code, "{row}");
        let source_at = |span: &Value| {
            let start = span["start"].as_u64().unwrap() as usize;
            let end = span["end"].as_u64().unwrap() as usize;
            &header[start..end]
        };
        assert!(source_at(&row["span"]).contains(name), "{row}");
        assert!(!source_at(&row["diagnostic"]["span"]).is_empty(), "{row}");
    }

    let (_, other_target) = host_native_adapter_target();
    let cross_target = c_binding_report(
        &check(&[args.as_slice(), &["--target", other_target]].concat()),
        0,
    );
    assert_eq!(cross_target["target"], other_target);
    assert_eq!(cross_target["declarations"], inventory["declarations"]);
    assert_eq!(check(&args).stdout, result.stdout);

    for input in [
        "  #include \"other.h\"\n",
        " %:include \"other.h\"\n",
        "// comment \\\nint32_t hidden(void);\n",
        " _Pragma(\"once\")\n",
    ] {
        project.write("open.h", input);
        let rejected = c_binding_report(&check(&args), 1);
        let diagnostic = &rejected["diagnostics"][0];
        assert_eq!(diagnostic["code"], "bind.preprocessor", "{rejected}");
        let start = diagnostic["span"]["start"].as_u64().unwrap() as usize;
        assert!(matches!(
            input.as_bytes()[start],
            b'#' | b'%' | b'\\' | b'_'
        ));
    }
    let malformed = "int32_t broken(;\n";
    project.write("open.h", malformed);
    let rejected = c_binding_report(&check(&args), 1);
    let diagnostic = &rejected["diagnostics"][0];
    assert_eq!(diagnostic["code"], "bind.c_syntax", "{rejected}");
    assert_eq!(diagnostic["span"]["start"], malformed.find(';').unwrap());

    fs::write(project.root.join("open.h"), vec![b' '; 64 * 1024 + 1]).unwrap();
    let oversized = c_binding_report(&check(&args), 1);
    assert_eq!(oversized["diagnostics"][0]["code"], "bind.input_limit");
}

#[test]
fn bind_c_plan_selects_reviewed_symbols_and_pins_input_hashes() {
    let project = TempProject::new("bind-c-plan");
    let header = "#include <stdint.h>\nvoid reset(void);\nint32_t transform(int32_t value);\nint32_t transform(int32_t value);\nint32_t unsupported(int32_t *value);\n";
    let policy = r#"schema = 1
id = "reviewed-library"
version = "1.2.3"
license = "MIT"
bridge_abi = 7
effects = ["Native"]
permissions = ["native.library"]

[symbols.transform]
threading = "caller-thread"
may_block = false

[symbols.reset]
threading = "serialized-worker"
may_block = true
"#;
    project.write("adapter.h", header);
    project.write("bridge.toml", policy);
    let args = [
        "bind",
        "plan",
        "--from",
        "c",
        "--header",
        "adapter.h",
        "--policy",
        "bridge.toml",
    ];
    let run = || project.command_with_runtime(&args, Path::new("unused"));
    let before = tree_fingerprint(&project.root);
    let output = run();
    if !Path::new("/usr/bin/clang").is_file() {
        let report = c_binding_report(&output, 1);
        assert_eq!(report["diagnostics"][0]["code"], "bind.clang_unavailable");
        return;
    }
    let report = c_binding_report(&output, 0);
    assert_eq!(report["mode"], "plan");
    assert_eq!(
        report["policy_sha256"],
        format!("{:x}", Sha256::digest(policy.as_bytes()))
    );
    assert_eq!(
        report["header_sha256"],
        format!("{:x}", Sha256::digest(header.as_bytes()))
    );
    let draft = &report["manifest_draft"];
    assert_eq!(draft["bridge_abi"], 7);
    assert_eq!(draft["symbols"].as_array().unwrap().len(), 2);
    assert_eq!(draft["symbols"][0]["name"], "reset");
    assert_eq!(draft["symbols"][0]["ownership"]["result"], "unit");
    assert_eq!(draft["symbols"][0]["threading"], "serialized-worker");
    assert_eq!(draft["symbols"][1]["signature"], "(i32) -> i32");
    assert_eq!(
        draft["symbols"][1]["ownership"]["parameters"],
        serde_json::json!(["value"])
    );
    assert!(draft.get("artifact").is_none());
    assert_eq!(run().stdout, output.stdout);
    assert_eq!(tree_fingerprint(&project.root), before);

    for (replacement, expected_code) in [
        ("symbols.unsupported", "bind.symbol_unsupported"),
        ("symbols.missing", "bind.symbol_missing"),
    ] {
        let rejected_policy = policy.replace("symbols.transform", replacement);
        project.write("bridge.toml", &rejected_policy);
        let rejected = c_binding_report(&run(), 1);
        let diagnostic = &rejected["diagnostics"][0];
        assert_eq!(diagnostic["code"], expected_code);
        assert_eq!(diagnostic["source"], "policy");
        let start = diagnostic["span"]["start"].as_u64().unwrap() as usize;
        let end = diagnostic["span"]["end"].as_u64().unwrap() as usize;
        assert_eq!(&rejected_policy[start..end], format!("[{replacement}]"));
        assert!(rejected["manifest_draft"].is_null());
    }
    project.write("bridge.toml", &policy.replace("Native", "Unknown"));
    let rejected = c_binding_report(&run(), 1);
    assert_eq!(rejected["diagnostics"][0]["code"], "bind.policy_invalid");
    assert_eq!(rejected["diagnostics"][0]["span"]["start"], 0);
}

fn c_binding_report(output: &Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/c-binding-report.schema.json",
        &report,
        "C binding",
    );
    assert_eq!(report["ok"], code == 0);
    report
}

#[test]
fn bind_c_bundle_builds_callable_facade_and_detects_drift() {
    let project = TempProject::new("bind-c-bundle");
    let header = concat!(
        "#include <stdint.h>\n",
        "uint64_t mix(uint64_t large, int32_t delta);\n",
        "void argument_0(int32_t value);\n",
        "double reading(void);\n",
        "uint64_t layout(uint32_t field);\n",
        "static int32_t internal_only(void) { return 31; }\n",
    );
    let policy = r#"schema = 1
id = "scalar-demo"
version = "1.0.0"
bridge_abi = 1
license = "MIT"
effects = ["Native"]
permissions = ["native.library"]
[symbols.mix]
threading = "caller-thread"
may_block = false
[symbols.argument_0]
threading = "caller-thread"
may_block = false
[symbols.reading]
threading = "caller-thread"
may_block = false
[symbols.layout]
threading = "caller-thread"
may_block = false
"#;
    project.write("api.h", header);
    project.write("bridge.toml", policy);
    fs::create_dir(project.root.join("tmp")).unwrap();
    let cli = |args: &[&str]| project.command_with_runtime(args, Path::new("unused"));
    let plan = cli(&[
        "bind",
        "plan",
        "--from",
        "c",
        "--header",
        "api.h",
        "--policy",
        "bridge.toml",
    ]);
    if !Path::new("/usr/bin/clang").is_file() {
        let report = c_binding_report(&plan, 1);
        assert_eq!(report["diagnostics"][0]["code"], "bind.clang_unavailable");
        return;
    }
    let plan_report = c_binding_report(&plan, 0);
    let plan_text = String::from_utf8(plan.stdout).unwrap();
    project.write("plan.json", &plan_text);

    let bundle = |action, option, directory, code| {
        let result = cli(&[
            "bind",
            action,
            "--plan",
            "plan.json",
            "--header",
            "api.h",
            "--policy",
            "bridge.toml",
            option,
            directory,
            "--json",
        ]);
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        validate_schema(
            "../../schemas/extensions/c-binding-bundle-report.schema.json",
            &report,
            "C binding bundle",
        );
        assert_eq!(report["action"], action);
        assert_eq!(report["ok"], code == 0);
        report
    };
    let generated = bundle("generate", "--output", "generated", 0);
    let verified = bundle("verify", "--generated", "generated", 0);
    assert_eq!(generated["files"], verified["files"]);
    assert!(verified.get("native_probe").is_none());
    for file in generated["files"].as_array().unwrap() {
        let path = project
            .root
            .join("generated")
            .join(file["path"].as_str().unwrap());
        assert_eq!(
            file["sha256"],
            format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
        );
    }
    assert_eq!(
        fs::read(project.root.join("generated/upstream.h")).unwrap(),
        header.as_bytes()
    );
    let existing = bundle("generate", "--output", "generated", 1);
    assert_eq!(existing["diagnostic"]["code"], "bind.output_exists");
    assert_eq!(
        bundle("verify", "--generated", "generated", 0)["files"],
        generated["files"]
    );

    project.write(
        "upstream.c",
        r#"#include "generated/upstream.h"
#include <stddef.h>
static int32_t saved;
uint64_t mix(uint64_t large, int32_t delta) { return large + (uint64_t)(int64_t)delta; }
void argument_0(int32_t value) { saved = value; }
double reading(void) { return (double)saved + 0.25; }
struct ProbeLayout { uint8_t tag; uint64_t value; int32_t count; };
uint64_t layout(uint32_t field) {
    switch (field) {
        case 0: return sizeof(struct ProbeLayout);
        case 1: return _Alignof(struct ProbeLayout);
        case 2: return offsetof(struct ProbeLayout, tag);
        case 3: return offsetof(struct ProbeLayout, value);
        case 4: return offsetof(struct ProbeLayout, count);
        default: return 0;
    }
}
"#,
    );
    project.write(
        "consumer.c",
        r#"#include "generated/adapter.h"
#include <stddef.h>
#include <stdlib.h>
#ifdef WRONG_LAYOUT
struct ProbeLayout { int32_t count; uint64_t value; uint8_t tag; };
#else
struct ProbeLayout { uint8_t tag; uint64_t value; int32_t count; };
#endif
int main(void) {
    if (getenv("SCATTO_HOME") != NULL) return 24;
    if (scatto_bind_scalar_demo_layout(0) != sizeof(struct ProbeLayout)
        || scatto_bind_scalar_demo_layout(1) != _Alignof(struct ProbeLayout)) return 22;
    if (scatto_bind_scalar_demo_layout(2) != offsetof(struct ProbeLayout, tag)
        || scatto_bind_scalar_demo_layout(3) != offsetof(struct ProbeLayout, value)
        || scatto_bind_scalar_demo_layout(4) != offsetof(struct ProbeLayout, count)) return 23;
    const uint64_t large = UINT64_C(0xfedcba9876543210);
    scatto_bind_scalar_demo_argument_0(-13);
    return scatto_bind_scalar_demo_mix(large, -7) != large - 7
        || scatto_bind_scalar_demo_reading() != -12.75;
}
"#,
    );
    let tool = |name: &str, args: &[&str]| {
        Command::new(name)
            .args(args)
            .current_dir(&project.root)
            .output()
            .unwrap()
    };
    let cc = |args: &[&str]| {
        tool(
            "/usr/bin/clang",
            &[&["-std=c17", "-Werror"][..], args].concat(),
        )
    };
    let assert_success = |output: Output| {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    assert_success(cc(&["-fsyntax-only", "generated/abi-check.c"]));
    assert_success(cc(&["-c", "generated/adapter.c", "-o", "adapter.o"]));
    assert_success(cc(&["-c", "upstream.c", "-o", "upstream.o"]));
    assert_success(tool(
        "/usr/bin/ar",
        &["crs", "generated/libscalar.a", "adapter.o", "upstream.o"],
    ));
    assert_success(cc(&["consumer.c", "generated/libscalar.a", "-o", "probe"]));
    assert_success(cc(&[
        "-DWRONG_LAYOUT",
        "consumer.c",
        "generated/libscalar.a",
        "-o",
        "probe-wrong-layout",
    ]));

    let mut manifest: Value = serde_json::from_slice(
        &fs::read(project.root.join("generated/adapter.draft.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest["symbols"][0]["name"],
        "scatto_bind_scalar_demo_argument_0"
    );
    assert_eq!(manifest["symbols"][1]["signature"], "(u32) -> u64");
    assert_eq!(manifest["symbols"][2]["signature"], "(u64, i32) -> u64");
    assert_eq!(manifest["symbols"][3]["signature"], "() -> f64");
    let sha256 = |file: &str| {
        format!(
            "{:x}",
            Sha256::digest(fs::read(project.root.join(file)).unwrap())
        )
    };
    manifest["artifact"] = Value::String("libscalar.a".to_owned());
    manifest["sha256"] = Value::String(sha256("generated/libscalar.a"));
    let first_manifest = manifest.to_string();
    project.write("generated/adapter.json", &first_manifest);
    let native_args = [
        "bind",
        "verify",
        "--plan",
        "plan.json",
        "--header",
        "api.h",
        "--policy",
        "bridge.toml",
        "--generated",
        "generated",
        "--json",
        "--manifest",
        "adapter.json",
        "--probe",
    ];
    let probe_sha256 = sha256("probe");
    let denied = cli(&[
        native_args.as_slice(),
        &["probe", "--probe-sha256", &probe_sha256],
    ]
    .concat());
    assert_eq!(denied.status.code(), Some(2), "{denied:?}");
    assert!(String::from_utf8_lossy(&denied.stderr).contains("--approve-execution"));
    let native = |executable, extra: &[&str], code| {
        let output = cli(&[
            native_args.as_slice(),
            &[executable, "--approve-execution"],
            extra,
        ]
        .concat());
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        validate_schema(
            "../../schemas/extensions/c-binding-bundle-report.schema.json",
            &report,
            "native C binding probe",
        );
        assert_eq!(report["ok"], code == 0);
        report
    };
    let missing_pin = native("probe", &[], 1);
    assert_eq!(
        missing_pin["diagnostic"]["code"],
        "bind.probe_hash_required"
    );
    let passed = native("probe", &["--probe-sha256", &probe_sha256], 0);
    assert_eq!(passed["native_probe"]["probe_sha256"], probe_sha256);
    assert_eq!(
        passed["native_probe"]["manifest_sha256"],
        format!("{:x}", Sha256::digest(first_manifest.as_bytes()))
    );
    assert_eq!(
        passed["native_probe"]["artifact_sha256"],
        manifest["sha256"]
    );

    let wrong_layout = native(
        "probe-wrong-layout",
        &["--probe-sha256", &sha256("probe-wrong-layout")],
        1,
    );
    assert_eq!(wrong_layout["diagnostic"]["code"], "bind.probe_failed");
    assert!(
        wrong_layout["diagnostic"]["message"]
            .as_str()
            .unwrap()
            .ends_with("23")
    );
    assert!(wrong_layout.get("native_probe").is_none());
    project.write("text-probe", "this file is not a native executable\n");
    let text_probe = native("text-probe", &["--probe-sha256", &sha256("text-probe")], 1);
    assert_eq!(text_probe["diagnostic"]["code"], "bind.probe_executable");

    let mut wrong_signature = manifest.clone();
    wrong_signature["symbols"][2]["signature"] = Value::String("(u64, u32) -> u64".to_owned());
    project.write("generated/adapter.json", &wrong_signature.to_string());
    let mismatch = native("probe", &["--probe-sha256", &probe_sha256], 1);
    assert_eq!(mismatch["diagnostic"]["code"], "bind.probe_plan_mismatch");
    assert_eq!(mismatch["diagnostic"]["span"]["start"], 0);

    manifest["abi_probe"] = Value::String("probe.json".to_owned());
    let manifest = manifest.to_string();
    project.write("generated/adapter.json", &manifest);
    project.write(
        "generated/probe.json",
        &serde_json::json!({
            "schema": 1,
            "target": generated["target"],
            "bridge_abi": 1,
            "manifest_sha256": format!("{:x}", Sha256::digest(manifest.as_bytes())),
            "artifact_sha256": sha256("generated/libscalar.a"),
            "probe_sha256": sha256("probe"),
        })
        .to_string(),
    );
    let replayed = native("probe", &[], 0);
    assert_eq!(
        replayed["native_probe"],
        serde_json::from_slice::<Value>(
            &fs::read(project.root.join("generated/probe.json")).unwrap()
        )
        .unwrap()
    );
    let hash_mismatch = native("probe-wrong-layout", &[], 1);
    assert_eq!(hash_mismatch["diagnostic"]["code"], "bind.probe_hash");
    assert_eq!(fs::read_dir(project.root.join("tmp")).unwrap().count(), 0);
    assert_success(cli(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        project.root.join("generated").to_str().unwrap(),
        "--target",
        generated["target"].as_str().unwrap(),
        "--bridge-abi",
        "1",
        "--require-probe",
        "--json",
    ]));

    let changed = header.replace("int32_t delta", "uint32_t delta");
    project.write("generated/upstream.h", &changed);
    let failure = cc(&["-fsyntax-only", "generated/abi-check.c"]);
    assert!(!failure.status.success());
    assert!(
        String::from_utf8_lossy(&failure.stderr)
            .contains("Scatto C binding signature mismatch: mix")
    );
    let altered = bundle("verify", "--generated", "generated", 1);
    assert_eq!(altered["diagnostic"]["code"], "bind.generated_changed");
    assert_eq!(
        altered["diagnostic"]["span"]["start"],
        header.find("int32_t delta").unwrap()
    );
    assert_eq!(
        fs::read(project.root.join("generated/upstream.h")).unwrap(),
        changed.as_bytes()
    );

    let mut changed_plan = plan_report;
    changed_plan["manifest_draft"]["symbols"][2]["signature"] =
        Value::String("(i64) -> u64".to_owned());
    project.write("plan.json", &changed_plan.to_string());
    let tampered = bundle("generate", "--output", "tampered", 1);
    assert_eq!(tampered["diagnostic"]["code"], "bind.plan_mismatch");
    assert_eq!(tampered["diagnostic"]["span"]["start"], 0);
    assert!(!project.root.join("tampered").exists());
    project.write("plan.json", &plan_text);
    project.write("bridge.toml", &format!("{policy}\n"));
    let stale = bundle("generate", "--output", "stale", 1);
    assert_eq!(stale["diagnostic"]["code"], "bind.plan_stale");
    assert_eq!(stale["diagnostic"]["span"]["end"], plan_text.len());
    assert!(!project.root.join("stale").exists());
}

#[test]
fn sqlite_explicit_row_decoder_checks_projection_and_tags() {
    let project = TempProject::new("sqlite-row-decoder");
    let fixture_source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sqlite-basic/src/main.sctt");
    project.source(&fs::read_to_string(fixture_source).expect("SQLite fixture source is readable"));
    project.write(
        "scatto.toml",
        "[package]\nname = \"sqlite_row_decoder\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
    );
    fs::create_dir_all(project.root.join("data")).expect("SQLite data directory is created");

    let adapter = sqlite_adapter_archive();
    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args([
            "run",
            "--allow",
            "filesystem_read",
            "--allow",
            "filesystem_write",
        ])
        .current_dir(&project.root)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env("SCATTO_SQLITE_ADAPTER_ARCHIVE", adapter)
        .output()
        .expect("Scatto run process must start");
    assert!(
        output.status.success(),
        "explicit SQL row decoder should handle valid rows and reject wrong width/tags:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n42\n0\n");
    assert!(output.stderr.is_empty());
}

fn sqlite_adapter_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let manifest =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-sqlite-adapter/Cargo.toml");
        let output = Command::new(env!("CARGO"))
            .args([
                "build",
                "--offline",
                "--manifest-path",
                manifest.to_str().expect("adapter manifest path is UTF-8"),
                "--target-dir",
                target_root()
                    .to_str()
                    .expect("target directory path is UTF-8"),
            ])
            .output()
            .expect("SQLite adapter build process must start");
        assert!(
            output.status.success(),
            "SQLite adapter build failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let archive = target_root().join("debug/libscatto_sqlite_adapter.a");
        assert!(archive.is_file(), "SQLite adapter archive must exist");
        archive
    })
}

#[test]
fn sql_value_codecs_build_and_run_without_sqlite_adapter() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sql-codec-basic");
    let check = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["check", "--locked"])
        .current_dir(&fixture)
        .output()
        .expect("Scatto check process must start");
    assert!(
        check.status.success(),
        "SQL codecs should type-check without importing std.sqlite:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let compiler_dir = isolated_compiler_dir("sql-codecs-no-adapter");
    fs::create_dir_all(&compiler_dir).expect("isolated compiler directory must be created");
    let isolated_compiler = compiler_dir.join("scatto");
    fs::copy(env!("CARGO_BIN_EXE_scatto"), &isolated_compiler)
        .expect("compiler binary must be copied without adapter sidecars");
    let build_without_adapter = Command::new(&isolated_compiler)
        .args(["build"])
        .current_dir(&fixture)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env_remove("SCATTO_SQLITE_ADAPTER_ARCHIVE")
        .output()
        .expect("Scatto build process must start");
    fs::remove_dir_all(&compiler_dir).expect("isolated compiler directory must be removed");
    assert!(
        build_without_adapter.status.success(),
        "pure SQL codecs should link against the base runtime without SQLite adapter:\n{}",
        String::from_utf8_lossy(&build_without_adapter.stderr)
    );
    let executable = fixture.join("dist/program");
    assert!(executable.is_file(), "codec program should be produced");
    let output = Command::new(&executable)
        .current_dir(&fixture)
        .output()
        .expect("codec program must start");
    assert!(
        output.status.success(),
        "codec program should run without the optional adapter:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "codecs-ok\ntag-check-ok\ncodec-main-ok\n"
    );
    assert!(output.stderr.is_empty());
}

fn isolated_compiler_dir(name: &str) -> PathBuf {
    target_root().join("tmp").join(format!(
        "{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos()
    ))
}

#[test]
fn contract_commands_validate_hash_and_publish_sdk_idempotently() {
    let project = TempProject::new("portable-contract-cli");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/backend-production-track/contracts/example.service.json");
    let original_contract = fs::read_to_string(fixture).unwrap();
    project.write("service.json", &original_contract);

    let validate = project.command(&["contract", "validate", "service.json"]);
    assert_eq!(
        validate.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&validate.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&validate.stdout).unwrap()["success"],
        true
    );

    let hash = project.command(&["contract", "hash", "service.json"]);
    assert_eq!(
        hash.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&hash.stderr)
    );
    let hash_text = String::from_utf8(hash.stdout).unwrap();
    assert_eq!(hash_text.trim().len(), 64);
    assert!(
        hash_text
            .trim()
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );

    let mut breaking_contract: Value = serde_json::from_str(&original_contract).unwrap();
    breaking_contract["operations"]
        .as_array_mut()
        .unwrap()
        .pop();
    project.write(
        "service-v2.json",
        &serde_json::to_string(&breaking_contract).unwrap(),
    );
    let diff = project.command(&[
        "contract",
        "diff",
        "service.json",
        "service-v2.json",
        "--strict",
    ]);
    assert_eq!(
        diff.status.code(),
        Some(1),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&diff.stdout),
        String::from_utf8_lossy(&diff.stderr)
    );
    let diff_report: Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert_eq!(diff_report["schema_version"], 1);
    assert!(!diff_report["changes"].as_array().unwrap().is_empty());

    let openapi = project.command(&[
        "contract",
        "openapi",
        "service.json",
        "--out",
        "service.openapi.json",
    ]);
    assert_eq!(
        openapi.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&openapi.stderr)
    );
    let openapi_document: Value =
        serde_json::from_slice(&fs::read(project.root.join("service.openapi.json")).unwrap())
            .unwrap();
    assert_eq!(openapi_document["openapi"], "3.1.0");

    let first = project.command(&["contract", "sdk", "service.json", "--out", "generated"]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let sdk_before = fs::read(project.root.join("generated/sdk.ts")).unwrap();
    let fresh = project.command(&[
        "contract",
        "check-sdk",
        "service.json",
        "--dir",
        "generated",
    ]);
    assert_eq!(
        fresh.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&fresh.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fresh.stdout).unwrap()["state"],
        "fresh"
    );

    let mut changed_contract: Value = serde_json::from_str(&original_contract).unwrap();
    changed_contract["version"] = serde_json::json!("2.0.0");
    fs::write(
        project.root.join("service.json"),
        serde_json::to_vec(&changed_contract).unwrap(),
    )
    .unwrap();
    let stale = project.command(&[
        "contract",
        "check-sdk",
        "service.json",
        "--dir",
        "generated",
    ]);
    assert_eq!(stale.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&stale.stdout).unwrap()["state"],
        "stale"
    );
    fs::write(project.root.join("service.json"), original_contract).unwrap();

    let second = project.command(&["contract", "sdk", "service.json", "--out", "generated"]);
    assert_eq!(
        second.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fs::read(project.root.join("generated/sdk.ts")).unwrap(),
        sdk_before
    );

    fs::write(project.root.join("generated/sdk.ts"), b"edited").unwrap();
    let rejected = project.command(&["contract", "sdk", "service.json", "--out", "generated"]);
    assert_eq!(rejected.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("modified files"));
}

#[path = "../../../scripts/test_support/native_runtime.rs"]
mod native_runtime;

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| native_runtime::build_runtime(false))
}

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))
}

struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = target_root()
            .join("tmp")
            .join(format!("cli-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .unwrap();
        Self { root }
    }

    fn source(&self, source: &str) {
        self.write("src/main.sctt", source);
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn command(&self, args: &[&str]) -> Output {
        self.command_at(&self.root, args, runtime_archive())
    }

    fn command_with_runtime(&self, args: &[&str], archive: &Path) -> Output {
        self.command_at(&self.root, args, archive)
    }

    fn command_with_cc(&self, args: &[&str], cc: &Path) -> Output {
        self.command_with_optional_cc(&self.root, args, runtime_archive(), Some(cc), &[])
    }

    fn command_at(&self, directory: &Path, args: &[&str], archive: &Path) -> Output {
        self.command_with_optional_cc(directory, args, archive, None, &[])
    }

    fn command_with_env(&self, args: &[&str], environment: &[(&str, &str)]) -> Output {
        self.command_with_optional_cc(&self.root, args, runtime_archive(), None, environment)
    }

    #[cfg(unix)]
    fn command_with_os_env(
        &self,
        args: &[&str],
        environment: &[(&str, std::ffi::OsString)],
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scatto"));
        command
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SCATTO_HOME", self.root.join("home"))
            .env("TMPDIR", self.root.join("tmp"))
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("TZ", "UTC")
            .envs(environment.iter().map(|(name, value)| (*name, value)))
            .env("LC_ALL", "C")
            .env("LANG", "C");
        command.output().expect("scatto project command must start")
    }

    fn command_with_optional_cc(
        &self,
        directory: &Path,
        args: &[&str],
        archive: &Path,
        cc: Option<&Path>,
        environment: &[(&str, &str)],
    ) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scatto"));
        command
            .args(args)
            .current_dir(directory)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SCATTO_HOME", self.root.join("home"))
            .env("TMPDIR", self.root.join("tmp"))
            .env("SCATTO_RUNTIME_ARCHIVE", archive)
            .env("TZ", "UTC")
            .envs(environment.iter().copied())
            .env("LC_ALL", "C")
            .env("LANG", "C");
        if let Some(cc) = cc {
            command.env("CC", cc);
        }
        command.output().expect("scatto project command must start")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn tree_fingerprint(root: &Path) -> Vec<(PathBuf, &'static str, Vec<u8>)> {
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let metadata = fs::symlink_metadata(&path).unwrap();
        let relative = path.strip_prefix(root).unwrap().to_path_buf();
        let kind;
        let mut contents = Vec::new();
        if metadata.file_type().is_symlink() {
            kind = "symlink";
            contents = fs::read_link(&path)
                .unwrap()
                .to_string_lossy()
                .as_bytes()
                .to_vec();
        } else if metadata.is_dir() {
            kind = "dir";
            for child in fs::read_dir(&path).unwrap() {
                stack.push(child.unwrap().path());
            }
        } else if metadata.is_file() {
            kind = "file";
            contents = fs::read(&path).unwrap();
        } else {
            kind = "other";
        }
        entries.push((relative, kind, contents));
    }
    entries.sort();
    entries
}

const HELLO: &str = "\
import std.io

fn main() -> Unit effects [Console] {
    io.print_int(42)
}
";

const GETTING_STARTED_CHECKED_ARITHMETIC: &str =
    include_str!("../../../examples/getting-started/checked-arithmetic.sctt");

const DOC_LIBRARY: &str = "\
import std.io

/// Greeting for <script>alert(1)</script>.
pub struct Greeting {
    /// Text content.
    pub text: String,
    hidden: Int,
}

/// Status values.
pub enum Status {
    /// Ready to proceed.
    Ready,
    /// Failed with a code.
    Failed(Int),
}

/// Prints a value.
pub fn show(value: Int) -> Unit effects [Console] {
    io.print_int(value)
}

/// Returns its argument.
pub fn identity<T>(value: T) -> T {
    return value
}

fn hidden() -> Int {
    return 1
}
";

const DOC_CHECK_LIBRARY: &str = "\
/// Documented function. See [guide](../docs/guide.md).
pub fn documented() -> Int {
    return 1
}

pub fn missing_function() -> Int {
    return 2
}

/// Partly documented. See [missing](docs/missing.md).
pub struct Item {
    /// Known field.
    pub known: Int,
    pub unknown: Int,
}

/// Choice values.
pub enum Choice {
    /// Accepted.
    Good,
    Bad,
}

fn hidden() -> Int {
    return 3
}
";

const DOC_REFERENCES_LIBRARY: &str = "\
/// See [guide](../docs/guide.md#start), [encoded](../docs/with%20space.md),
/// [root](/docs/root.md), [web](https://example.com/missing), [anchor](#local),
/// [missing](../docs/missing.md?raw=1#fragment), [again](../docs/missing.md),
/// and [escape](../../outside.md).
pub fn references() -> Int {
    return 1
}
";

fn add_registry_package(root: &Path, name: &str, version: &str, source: &str) -> PathBuf {
    add_registry_package_with_files(root, name, version, source, &[])
}

fn add_registry_package_with_files(
    root: &Path,
    name: &str,
    version: &str,
    source: &str,
    files: &[(&str, &[u8])],
) -> PathBuf {
    let registry = root.join("registry");
    let archives = registry.join("archives");
    fs::create_dir_all(&archives).unwrap();
    let archive_path = archives.join(format!("{name}-{version}.tar.gz"));
    let file = fs::File::create(&archive_path).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    let manifest_name = name.replace('-', "_");
    let manifest = format!(
        "[package]\nname = \"{manifest_name}\"\nversion = \"{version}\"\nedition = \"2026\"\nkind = \"lib\"\n"
    );
    for (path, bytes) in [
        ("scatto.toml", manifest.as_bytes()),
        ("src/lib.sctt", source.as_bytes()),
    ]
    .into_iter()
    .chain(files.iter().copied())
    {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(bytes.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, path, Cursor::new(bytes))
            .unwrap();
    }
    let encoder = builder.into_inner().unwrap();
    encoder.finish().unwrap();
    let archive_bytes = fs::read(&archive_path).unwrap();
    let hash = Sha256::digest(&archive_bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    fs::write(
        registry.join("index.toml"),
        format!(
            "schema = 1\n[[package]]\nname = \"scatto-labs/{name}\"\nversion = \"{version}\"\narchive = \"archives/{name}-{version}.tar.gz\"\nsha256 = \"{hash}\"\n"
        ),
    )
    .unwrap();
    registry
}

fn add_malicious_registry_package(root: &Path, name: &str, version: &str) -> PathBuf {
    let registry = root.join("registry");
    let archives = registry.join("archives");
    fs::create_dir_all(&archives).unwrap();
    let archive_path = archives.join(format!("{name}-{version}.tar.gz"));
    let file = fs::File::create(&archive_path).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2026\"\nkind = \"lib\"\n"
    );
    let mut manifest_header = tar::Header::new_gnu();
    manifest_header.set_mode(0o644);
    manifest_header.set_size(manifest.len() as u64);
    manifest_header.set_cksum();
    builder
        .append_data(
            &mut manifest_header,
            "scatto.toml",
            Cursor::new(manifest.as_bytes()),
        )
        .unwrap();

    let mut link_header = tar::Header::new_gnu();
    link_header.set_entry_type(tar::EntryType::Symlink);
    link_header.set_mode(0o644);
    link_header.set_size(0);
    link_header.set_link_name("../escape").unwrap();
    link_header.set_cksum();
    builder
        .append_data(&mut link_header, "src/lib.sctt", Cursor::new([]))
        .unwrap();

    let encoder = builder.into_inner().unwrap();
    encoder.finish().unwrap();
    let archive_bytes = fs::read(&archive_path).unwrap();
    let hash = Sha256::digest(&archive_bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    fs::write(
        registry.join("index.toml"),
        format!(
            "schema = 1\n[[package]]\nname = \"scatto-labs/{name}\"\nversion = \"{version}\"\narchive = \"archives/{name}-{version}.tar.gz\"\nsha256 = \"{hash}\"\n"
        ),
    )
    .unwrap();
    registry
}

#[test]
fn version_json_is_machine_readable_and_clean() {
    let output = scatto(&["--version", "--json"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());

    let text = String::from_utf8(output.stdout).expect("version output must be UTF-8");
    assert!(text.ends_with('\n'));
    let value: Value = serde_json::from_str(&text).expect("version output must be JSON");
    let object = value.as_object().expect("version output must be an object");
    let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();

    assert_eq!(
        keys,
        ["abi", "compiler", "edition", "schema", "std", "target"]
    );
    assert_eq!(object["compiler"], "0.3.0");
    assert_eq!(object["abi"], "0.63.0");
    assert_eq!(object["std"], "0.3.0");
    assert_eq!(object["schema"], 1);
    assert_eq!(object["edition"], "2026");
    assert!(object["target"].is_string());
}

#[test]
fn package_add_fetch_check_and_native_run_are_offline_and_reproducible() {
    let project = TempProject::new("package-run");
    project.source(
        "import math.lib as math\nimport std.io\n\nfn main() -> Unit effects [Console] {\n    io.print_int(math.answer())\n}\n",
    );
    let registry = add_registry_package(
        &project.root,
        "math",
        "0.1.0",
        "pub fn answer() -> Int {\n    return 42\n}\n",
    );
    let registry = registry.to_str().unwrap();
    let invalid_add = project.command(&["add", "not-a-package"]);
    assert_eq!(invalid_add.status.code(), Some(2));
    let add = project.command_with_env(
        &["add", "scatto-labs/math@^0.1.0"],
        &[("SCATTO_REGISTRY", registry)],
    );
    assert_eq!(
        add.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&add.stdout),
        String::from_utf8_lossy(&add.stderr)
    );
    assert!(add.stderr.is_empty());
    assert!(project.root.join("scatto.lock").is_file());
    let manifest = fs::read_to_string(project.root.join("scatto.toml")).unwrap();
    assert!(manifest.contains("scatto-labs/math"));

    let before_fetch = project.command(&["check", "--locked", "--offline"]);
    assert_eq!(before_fetch.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&before_fetch.stderr).contains("scatto fetch"));

    let export = project.command_with_env(
        &["adapter", "export-registry", "--out", "offline-registry"],
        &[("SCATTO_REGISTRY", registry)],
    );
    assert!(
        export.status.success(),
        "{}",
        String::from_utf8_lossy(&export.stderr)
    );
    let exported_registry = project.root.join("offline-registry");
    let fetch = project.command_with_env(
        &["fetch"],
        &[("SCATTO_REGISTRY", exported_registry.to_str().unwrap())],
    );
    assert_eq!(
        fetch.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&fetch.stdout),
        String::from_utf8_lossy(&fetch.stderr)
    );
    let first_lock = fs::read(project.root.join("scatto.lock")).unwrap();
    let check = project.command(&["check", "--locked", "--offline"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let run = project.command(&["run"]);
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());

    let update = project.command_with_env(&["update"], &[("SCATTO_REGISTRY", registry)]);
    assert_eq!(update.status.code(), Some(0));
    assert_eq!(
        fs::read(project.root.join("scatto.lock")).unwrap(),
        first_lock
    );

    let remove = project.command_with_env(
        &["remove", "scatto-labs/math"],
        &[("SCATTO_REGISTRY", "/definitely/missing")],
    );
    assert_eq!(
        remove.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&remove.stdout),
        String::from_utf8_lossy(&remove.stderr)
    );
    let empty_lock = fs::read_to_string(project.root.join("scatto.lock")).unwrap();
    assert!(!empty_lock.contains("[[package]]"));
}

#[test]
fn adapter_export_registry_checks_probe_reports_and_replays_in_a_clean_cache() {
    const PACKAGE: &str = "scatto-labs/native-fixture";
    const VERSION: &str = "0.1.0";
    const LIBRARY: &str = "pub fn answer() -> Int {\n    return 42\n}\n";
    const SOURCE: &str = "import native_fixture.lib as fixture\nimport std.io\n\nfn main() -> Unit effects [Console] {\n    io.print_int(fixture.answer())\n}\n";

    let publisher = TempProject::new("adapter-registry-publisher");
    publisher.source(SOURCE);
    let (target, other_target) = host_native_adapter_target();
    let archive_path = build_adapter_fixture_archive(&publisher.root);
    let artifact = fs::read(&archive_path).unwrap();
    let artifact_digest = format!("{:x}", Sha256::digest(&artifact));
    publisher.write(
        "probe.c",
        "#include <stdint.h>\nextern int32_t transform(int32_t value);\nint main(void) { return transform(41) != 42; }\n",
    );
    let run_probe = |directory: &Path, archive: &Path| {
        let probe = directory.join("probe");
        let link = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .arg(publisher.root.join("probe.c"))
            .arg(archive)
            .arg("-o")
            .arg(&probe)
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "{}",
            String::from_utf8_lossy(&link.stderr)
        );
        assert!(Command::new(&probe).status().unwrap().success());
        format!("{:x}", Sha256::digest(fs::read(probe).unwrap()))
    };
    let probe_digest = run_probe(&publisher.root, &archive_path);
    let manifest = serde_json::json!({
        "schema": 1,
        "id": "native-fixture",
        "version": VERSION,
        "bridge": "c-abi",
        "bridge_abi": 1,
        "target": target,
        "artifact": "artifacts/libadapter.a",
        "abi_probe": "abi-probe.json",
        "sha256": artifact_digest,
        "license": "MIT",
        "effects": ["Native"],
        "permissions": ["native.library"],
        "symbols": [{
            "name": "transform",
            "signature": "(i32) -> i32",
            "ownership": {"parameters": ["value"], "result": "value"},
            "error_convention": "none",
            "error_tags": [],
            "threading": "caller-thread",
            "may_block": false,
            "max_input_bytes": 0,
            "max_output_bytes": 0
        }]
    })
    .to_string();
    let report = serde_json::json!({
        "schema": 1,
        "target": target,
        "bridge_abi": 1,
        "manifest_sha256": format!("{:x}", Sha256::digest(manifest.as_bytes())),
        "artifact_sha256": artifact_digest,
        "probe_sha256": probe_digest,
    })
    .to_string();
    let create_registry = |root: &Path, adapter_manifest: &str| {
        add_registry_package_with_files(
            root,
            "native-fixture",
            VERSION,
            LIBRARY,
            &[
                ("adapter.json", adapter_manifest.as_bytes()),
                ("abi-probe.json", report.as_bytes()),
                ("artifacts/libadapter.a", &artifact),
            ],
        )
    };
    let archive_digest = |registry: &Path| {
        format!(
            "{:x}",
            Sha256::digest(
                fs::read(registry.join("archives/native-fixture-0.1.0.tar.gz")).unwrap()
            )
        )
    };
    let assert_ok = |output: Output| {
        assert!(
            output.status.success(),
            "stdout: {} stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    };
    let pin = |project: &TempProject| {
        assert_ok(project.command(&[
            "adapter",
            "pin",
            "--package",
            PACKAGE,
            "--manifest",
            "adapter.json",
            "--target",
            target,
            "--bridge-abi",
            "1",
        ]));
    };
    let read_doctor = |output: Output, code| {
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        validate_schema(
            "../../schemas/extensions/bind-doctor-report.schema.json",
            &report,
            "bind doctor",
        );
        report
    };
    let empty = read_doctor(publisher.command(&["bind", "doctor", "--json"]), 0);
    assert_eq!(empty["adapters"], serde_json::json!([]));

    publisher.write("adapter.json", &manifest);
    publisher.write("abi-probe.json", &report);
    let validate = assert_ok(publisher.command(&[
        "adapter",
        "validate",
        "adapter.json",
        "--package-root",
        publisher.root.to_str().unwrap(),
        "--target",
        target,
        "--bridge-abi",
        "1",
        "--require-probe",
        "--json",
    ]));
    let verified: Value = serde_json::from_slice(&validate.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/adapter-validation-report.schema.json",
        &verified,
        "adapter validation",
    );
    assert_eq!(verified["adapter"]["abi_probe"], "abi-probe.json");

    let registry = create_registry(&publisher.root, &manifest);
    let registry_env = &[("SCATTO_REGISTRY", registry.to_str().unwrap())];
    assert_ok(
        publisher.command_with_env(&["add", "scatto-labs/native-fixture@0.1.0"], registry_env),
    );
    assert_ok(publisher.command_with_env(&["fetch"], registry_env));
    pin(&publisher);
    let lock = fs::read_to_string(publisher.root.join("scatto.lock")).unwrap();
    let project_manifest = fs::read_to_string(publisher.root.join("scatto.toml")).unwrap();
    let bind = ["bind", "doctor", "--require-probe", "--json"];
    let doctor = read_doctor(publisher.command(&bind), 0);
    assert_eq!(doctor["compiler_target"], target);
    assert_eq!(doctor["adapters"][0]["package"], PACKAGE);
    assert_eq!(doctor["adapters"][0]["artifact_sha256"], artifact_digest);
    assert_eq!(doctor["adapters"][0]["abi_probe"], "abi-probe.json");
    assert!(doctor["adapters"][0]["diagnostic"].is_null());
    assert!(
        String::from_utf8_lossy(&assert_ok(publisher.command(&["bind", "doctor"])).stdout)
            .contains("ABI probe report matched")
    );
    let audit = assert_ok(publisher.command_with_env(&["audit", "--json"], registry_env));
    let audit_report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&audit_report);
    assert_eq!(audit_report["rule_version"], 2);
    assert_eq!(audit_report["overall"], "pass");
    assert!(
        audit_report["coverage"]["performed"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("pinned_adapter_integrity"))
    );

    let exporter = TempProject::new("adapter-registry-export");
    exporter.source(SOURCE);
    exporter.write("scatto.toml", &project_manifest);
    let missing_lock = read_doctor(exporter.command(&bind), 1);
    assert_eq!(missing_lock["diagnostic"]["code"], "bind.lock_missing");
    exporter.write("scatto.lock", &lock);
    let no_cache = read_doctor(exporter.command(&bind), 1);
    assert_eq!(
        no_cache["adapters"][0]["diagnostic"]["code"],
        "bind.cache_unavailable"
    );
    let audit = assert_ok(exporter.command_with_env(&["audit", "--json"], registry_env));
    let audit_report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&audit_report);
    assert_eq!(audit_report["overall"], "warning");
    assert!(
        !audit_report["coverage"]["performed"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("pinned_adapter_integrity"))
    );
    assert!(
        audit_report["coverage"]["not_performed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|gap| gap["area"] == "pinned_adapter_integrity")
    );
    assert!(!exporter.root.join("home/packages").exists());
    assert_ok(exporter.command_with_env(
        &["adapter", "export-registry", "--out", "offline-registry"],
        registry_env,
    ));
    assert!(!exporter.root.join("home/packages").exists());
    assert!(
        !exporter
            .root
            .join("offline-registry/.adapter-check")
            .exists()
    );

    let receiver = TempProject::new("adapter-registry-receiver");
    receiver.source(SOURCE);
    receiver.write("scatto.toml", &project_manifest);
    receiver.write("scatto.lock", &lock);
    let exported_registry = exporter.root.join("offline-registry");
    assert_ok(receiver.command_with_env(
        &["fetch"],
        &[("SCATTO_REGISTRY", exported_registry.to_str().unwrap())],
    ));
    assert_ok(receiver.command_with_env(
        &["build", "--locked", "--offline"],
        &[("SCATTO_REGISTRY", "/missing-registry")],
    ));
    assert_eq!(
        assert_ok(
            Command::new(receiver.root.join("dist/program"))
                .output()
                .unwrap()
        )
        .stdout,
        b"42\n"
    );
    let receiver_lock = scatto_package::Lockfile::load(&receiver.root).unwrap();
    let package_id = scatto_package::PackageId::parse(PACKAGE).unwrap();
    let cache =
        scatto_package::PackageCache::open_read_only(receiver.root.join("home/packages")).unwrap();
    let installed = cache
        .inspect_locked(receiver_lock.package(&package_id).unwrap())
        .unwrap();
    assert_eq!(
        fs::read(installed.root().join("abi-probe.json")).unwrap(),
        report.as_bytes()
    );
    run_probe(
        &receiver.root,
        &installed.root().join("artifacts/libadapter.a"),
    );

    // Keep the copied package hash consistent with the lock, while the
    // ABI report still refers to the previous manifest bytes.
    let stale_registry = create_registry(&exporter.root, &format!("{manifest}\n"));
    let original_digest = archive_digest(&registry);
    assert_eq!(lock.matches(&original_digest).count(), 2);
    let stale_lock = lock.replace(&original_digest, &archive_digest(&stale_registry));
    exporter.write("scatto.lock", &stale_lock);
    let rejected = exporter.command_with_env(
        &["adapter", "export-registry", "--out", "rejected-registry"],
        &[("SCATTO_REGISTRY", stale_registry.to_str().unwrap())],
    );
    assert_eq!(rejected.status.code(), Some(2), "{rejected:?}");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("abi_probe.manifest_sha256"));
    assert!(!exporter.root.join("rejected-registry").exists());
    assert_eq!(
        fs::read_to_string(exporter.root.join("scatto.lock")).unwrap(),
        stale_lock
    );

    let assert_invalid_audit = |project: &TempProject, registry: &Path, evidence: &str| {
        let audit = project.command_with_env(
            &["audit", "--json"],
            &[("SCATTO_REGISTRY", registry.to_str().unwrap())],
        );
        assert_eq!(audit.status.code(), Some(1), "{audit:?}");
        assert!(audit.stderr.is_empty());
        let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
        validate_audit_schema(&report);
        assert_eq!(report["overall"], "fail");
        let findings = report["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{report}");
        assert_eq!(findings[0]["rule"], "native_adapter.invalid");
        assert_eq!(findings[0]["severity"], "high");
        assert_eq!(findings[0]["source"], "package_cache");
        assert_eq!(findings[0]["subject"], format!("{PACKAGE}@{VERSION}"));
        assert!(findings[0]["evidence"].as_str().unwrap().contains(evidence));
        assert!(
            report["coverage"]["performed"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("pinned_adapter_integrity"))
        );
    };

    let stale_env = &[("SCATTO_REGISTRY", stale_registry.to_str().unwrap())];
    let cache_root = exporter.root.join("home/packages");
    let assert_fetch_rejected = || {
        let output = exporter.command_with_env(&["fetch"], stale_env);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("invalid scatto.lock"));
        assert!(message.contains("abi_probe.manifest_sha256"));
    };
    assert_fetch_rejected();
    let stale = scatto_package::Lockfile::load(&exporter.root).unwrap();
    let stale_package = stale.package(&package_id).unwrap();
    let cache = scatto_package::PackageCache::open_read_only(&cache_root).unwrap();
    assert!(matches!(
        cache.inspect_locked(stale_package),
        Err(scatto_package::PackageError::PackageNotFetched { .. })
    ));
    assert_eq!(fs::read_dir(cache_root.join("tmp")).unwrap().count(), 0);
    let missing = read_doctor(exporter.command(&bind), 1);
    assert_eq!(
        missing["adapters"][0]["diagnostic"]["code"],
        "bind.package_missing"
    );

    // Install as a source dependency, then visit the cache with the stale pin.
    scatto_package::Lockfile::new(stale.packages().to_vec())
        .unwrap()
        .write(&exporter.root)
        .unwrap();
    assert_ok(exporter.command_with_env(&["fetch"], stale_env));
    exporter.write("scatto.lock", &stale_lock);
    let cached_files = tree_fingerprint(&cache_root);
    assert_fetch_rejected();
    let doctor = read_doctor(exporter.command(&bind), 1);
    let diagnostic = &doctor["adapters"][0]["diagnostic"];
    assert_eq!(diagnostic["code"], "bind.adapter_invalid");
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("abi_probe.manifest_sha256")
    );
    assert_invalid_audit(&exporter, &stale_registry, "abi_probe.manifest_sha256");
    assert_eq!(tree_fingerprint(&cache_root), cached_files);
    assert_eq!(
        fs::read_to_string(exporter.root.join("scatto.lock")).unwrap(),
        stale_lock
    );

    publisher.write("scatto.lock", &lock.replace(target, other_target));
    let wrong_target = read_doctor(publisher.command(&bind), 1);
    assert_eq!(
        wrong_target["adapters"][0]["diagnostic"]["code"],
        "bind.target_mismatch"
    );

    // The verified cache and report still match. Only the permission in the
    // consumer lock has changed, which a manifest-only check would miss.
    assert_eq!(lock.matches("native.library").count(), 1);
    publisher.write(
        "scatto.lock",
        &lock.replace("native.library", "native.other"),
    );
    assert_invalid_audit(
        &publisher,
        &registry,
        "manifest metadata differs from its lock entry",
    );

    let without_probe = TempProject::new("adapter-without-probe");
    without_probe.source(SOURCE);
    let mut descriptor: Value = serde_json::from_str(&manifest).unwrap();
    descriptor.as_object_mut().unwrap().remove("abi_probe");
    let registry = create_registry(&without_probe.root, &descriptor.to_string());
    let registry_env = &[("SCATTO_REGISTRY", registry.to_str().unwrap())];
    assert_ok(
        without_probe.command_with_env(&["add", "scatto-labs/native-fixture@0.1.0"], registry_env),
    );
    assert_ok(without_probe.command_with_env(&["fetch"], registry_env));
    pin(&without_probe);
    let optional = read_doctor(without_probe.command(&["bind", "doctor", "--json"]), 0);
    assert!(optional["adapters"][0]["abi_probe"].is_null());
    let required = read_doctor(without_probe.command(&bind), 1);
    assert_eq!(
        required["adapters"][0]["diagnostic"]["code"],
        "bind.probe_required"
    );
}

#[test]
fn crawler_package_installs_offline_and_runs_its_policy_fixtures() {
    const MANIFEST: &str = include_str!("../../../packages/scatto-crawler/scatto.toml");
    const SOURCE: &str = include_str!("../../../packages/scatto-crawler/src/lib.sctt");
    const POLICIES: &str = include_str!("../../../packages/scatto-crawler/tests/policy.sctt");
    let project = TempProject::new("crawler-package");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork = [\"https://example.com:443\"]\n",
    );
    project.source(
        r#"import scatto_crawler.lib as crawler
import std.io

async fn main() -> Unit effects [Clock, Console, Network, Task] {
    let result = await crawler.fetch(crawler.rate_empty(), "invalid", crawler.fetch_defaults())
    let _ = match result.result {
        Err(crawler.FetchError.InvalidUrl) => io.print_int(result.attempts),
        _ => io.print_int(-1),
    }
}
"#,
    );
    let registry = add_registry_package(&project.root, "scatto-crawler", "0.1.0", SOURCE);
    let registry_env = &[("SCATTO_REGISTRY", registry.to_str().unwrap())];
    let add = project.command_with_env(&["add", "scatto-labs/scatto-crawler@0.1.0"], registry_env);
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    let fetch = project.command_with_env(&["fetch"], registry_env);
    assert!(
        fetch.status.success(),
        "{}",
        String::from_utf8_lossy(&fetch.stderr)
    );
    let check = project.command(&["check", "--locked", "--offline"]);
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let denied = project.command(&["run"]);
    let diagnostics = String::from_utf8_lossy(&denied.stderr);
    assert!(!denied.status.success());
    assert!(diagnostics.contains("E3002"), "{diagnostics}");
    assert!(
        diagnostics.contains("scatto run --allow network"),
        "{diagnostics}"
    );

    if let Some(adapter) = std::env::var_os("SCATTO_NET_ADAPTER_ARCHIVE") {
        let package = TempProject::new("crawler-policy");
        package.write("scatto.toml", MANIFEST);
        package.write("src/lib.sctt", SOURCE);
        package.write("tests/policy.sctt", POLICIES);
        let tests = package.command_with_os_env(
            &["test"],
            &[
                ("SCATTO_NET_ADAPTER_ARCHIVE", adapter.clone()),
                ("SCATTO_GC_STRESS", "1".into()),
            ],
        );
        assert!(
            tests.status.success(),
            "{}",
            String::from_utf8_lossy(&tests.stderr)
        );
        assert!(String::from_utf8_lossy(&tests.stdout).contains("9 tests passed"));

        let run = project.command_with_os_env(
            &["run", "--allow", "network", "--profile", "release"],
            &[
                ("SCATTO_NET_ADAPTER_ARCHIVE", adapter),
                ("SCATTO_GC_STRESS", "1".into()),
            ],
        );
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(run.stdout, b"0\n");
    }
}

#[test]
fn cache_stats_limit_and_prune_report_real_state() {
    let project = TempProject::new("cache-cli");
    let limit = project.command(&["cache", "limit", "1MiB"]);
    assert_eq!(limit.status.code(), Some(0));
    assert!(limit.stderr.is_empty());

    let stats = project.command(&["cache", "stats", "--json"]);
    assert_eq!(stats.status.code(), Some(0));
    assert!(stats.stderr.is_empty());
    let report: Value = serde_json::from_slice(&stats.stdout).unwrap();
    assert_eq!(report["schema"], 1);
    assert_eq!(report["limit_bytes"], 1_048_576);
    assert_eq!(report["over_limit"], false);
    assert!(report["categories"].is_object());

    let prune = project.command(&["cache", "prune", "--dry-run"]);
    assert_eq!(prune.status.code(), Some(0));
    assert!(prune.stderr.is_empty());
    assert!(String::from_utf8_lossy(&prune.stdout).contains("would reclaim"));

    let invalid = project.command(&["cache", "limit", "12MB"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
}

#[test]
fn plain_version_and_help_succeed() {
    let version = scatto(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    assert!(version.stderr.is_empty());
    assert_eq!(String::from_utf8(version.stdout).unwrap(), "scatto 0.3.0\n");

    let help = scatto(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Strict code. Instant feedback."));
    assert!(help_text.contains("--version"));
    for command in [
        "check", "build", "run", "fmt", "test", "new", "doctor", "audit", "doc", "cli", "add",
        "remove", "update", "fetch", "cache",
    ] {
        assert!(help_text.contains(command), "help omits {command}");
    }
}

#[test]
fn invalid_commands_exit_two() {
    for args in [
        vec!["unknown"],
        vec!["--json"],
        vec!["--version", "--unexpected"],
        vec!["--version", "check"],
        vec!["doctor", "--unexpected"],
        vec!["audit", "--unexpected"],
        vec!["cli"],
        vec!["cli", "search"],
    ] {
        let output = scatto(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?} must be a usage error"
        );
        assert!(output.stdout.is_empty(), "args {args:?} wrote to stdout");
        assert!(!output.stderr.is_empty(), "args {args:?} wrote no error");
    }
}

#[test]
fn check_json_and_hello_build_run_work_end_to_end() {
    let project = TempProject::new("hello");
    project.source(HELLO);

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(0));
    assert!(check.stderr.is_empty());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stdout.is_empty());
    assert!(build.stderr.is_empty());
    let artifact = project.root.join("dist/program");
    assert!(artifact.is_file());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn getting_started_examples_build_and_run_through_the_public_cli() {
    let workspace = TempProject::new("getting-started");
    let created = workspace.command(&["new", "hello"]);
    assert_eq!(created.status.code(), Some(0));
    assert_eq!(created.stdout, b"created hello\n");
    assert!(created.stderr.is_empty());

    let project = workspace.root.join("hello");
    let first_run = workspace.command_at(&project, &["run"], runtime_archive());
    assert_eq!(
        first_run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first_run.stderr)
    );
    assert_eq!(first_run.stdout, b"42\n");
    assert!(first_run.stderr.is_empty());

    fs::write(
        project.join("src/main.sctt"),
        GETTING_STARTED_CHECKED_ARITHMETIC,
    )
    .unwrap();
    for args in [&["check"][..], &["fmt", "--check"][..], &["test"][..]] {
        let output = workspace.command_at(&project, args, runtime_archive());
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let second_run = workspace.command_at(&project, &["run"], runtime_archive());
    assert_eq!(
        second_run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&second_run.stderr)
    );
    assert_eq!(second_run.stdout, b"42\n");
    assert!(second_run.stderr.is_empty());
}

#[test]
fn aggregate_program_builds_runs_and_prints_through_the_cli() {
    let project = TempProject::new("aggregates");
    project.source(
        "\
import std.io

struct Pair {
    left: Int,
    right: Int,
}

fn make(value: Int) -> Pair {
    return Pair { left: value, right: value + 1 }
}

fn main() -> Unit effects [Console] {
    let pair = make(20)
    let copy = pair
    io.print_int(copy.left + copy.right + 1)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stderr.is_empty());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn async_main_builds_runs_and_preserves_lazy_task_evaluation() {
    let project = TempProject::new("async-tasks");
    project.source(
        "\
import std.io

async fn delayed(value: Int) -> Int effects [Console] {
    io.print_int(value)
    return value + 1
}

async fn nested(value: Int) -> Int effects [Console, Task] {
    let inner = delayed(value)
    return await inner
}

async fn main() -> Unit effects [Console, Task] {
    let task = nested(40)
    io.print_int(1)
    let value = await task
    io.print_int(value)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"1\n40\n41\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn async_loop_budget_checkpoint_builds_and_runs_through_the_cli() {
    let project = TempProject::new("async-budget-loop");
    project.source(
        "\
import std.io

async fn main() -> Unit effects [Console] {
    let mut index = 0
    let mut total = 0
    while index < 300 {
        index = index + 1
        total = total + index
    }
    io.print_int(total)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"45150\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn structured_task_combinators_build_and_run_through_the_cli() {
    let project = TempProject::new("async-combinators");
    project.source(
        "\
import std.io
import std.task

async fn twenty() -> Int {
    return 20
}

async fn twenty_two() -> Int {
    return 22
}

async fn bad() -> Result<Int, FsError> {
    return Err(FsError.IO)
}

async fn good() -> Result<Int, FsError> {
    return Ok(1)
}

async fn main() -> Unit effects [Console, Task] {
    let first = twenty()
    let second = twenty_two()
    let joined = await task.join2(first, second)
    let _sum = match joined {
        Ok(pair) => io.print_int(pair.0 + pair.1),
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(0),
            TaskError.Timeout => io.print_int(1),
            TaskError.InvalidTimeout => io.print_int(2),
            TaskError.Limit => io.print_int(3),
        },
    }
    let third = bad()
    let fourth = good()
    let tried = await task.try_join2(third, fourth)
    let _application = match tried {
        Ok(result) => match result {
            Ok(pair) => io.print_int(pair.0 + pair.1),
            Err(error) => match error {
                FsError.NotFound => io.print_int(0),
                FsError.Denied => io.print_int(1),
                FsError.Limit => io.print_int(2),
                FsError.InvalidPath => io.print_int(3),
                FsError.IO => io.print_int(5),
            },
        },
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(6),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(8),
            TaskError.Limit => io.print_int(9),
        },
    }
    let fifth = twenty()
    let timed = await task.timeout(fifth, 0)
    let _timeout = match timed {
        Ok(value) => io.print_int(value),
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(6),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(8),
            TaskError.Limit => io.print_int(9),
        },
    }
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n5\n7\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn unused_async_function_with_parameters_does_not_break_codegen() {
    let project = TempProject::new("unused-async");
    project.source(
        "\
import std.io

async fn double(value: Int) -> Int {
    return value * 2
}

fn main() -> Unit effects [Console] {
    io.print_int(42)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn text_program_builds_runs_and_reports_text_errors_through_the_cli() {
    let project = TempProject::new("text");
    project.source(
        "\
import std.io
import std.text as txt

fn choose(value: Result<String, TextError>) -> String {
    return match value {
        Ok(text) => text,
        Err(TextError.InvalidUtf8) => \"utf8\",
        Err(TextError.InvalidBoundary) => \"boundary\",
        Err(TextError.OutOfRange) => \"range\",
    }
}

fn main() -> Unit effects [Console] {
    let message = \"héllo\"
    io.print(message)
    io.print_int(txt.char_count(message))
    io.print(choose(txt.slice_bytes(message, 0, 1)))
    io.print(choose(txt.slice_bytes(message, 0, 2)))
    io.print(choose(txt.from_utf8(txt.to_utf8(message))))
    let mut equal = 0
    if message == \"héllo\" {
        equal = 1
    }
    io.print_int(equal)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stderr.is_empty());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, "héllo\n5\nh\nboundary\nhéllo\n1\n".as_bytes());
    assert!(run.stderr.is_empty());

    let stressed = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        stressed.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&stressed.stdout),
        String::from_utf8_lossy(&stressed.stderr)
    );
    assert_eq!(
        stressed.stdout,
        "héllo\n5\nh\nboundary\nhéllo\n1\n".as_bytes()
    );
    assert!(stressed.stderr.is_empty());
}

#[test]
fn immutable_containers_build_run_and_survive_gc_stress() {
    let project = TempProject::new("containers");
    project.source(
        "\
import std.io
import std.array as array
import std.map as map

fn main() -> Unit effects [Console] {
    let empty = array.empty<Int>()
    let one = array.push(empty, 41)
    let two = array.push(one, 42)

    if array.is_empty(empty) {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
    if array.is_empty(two) {
        io.print_int(1)
    } else {
        io.print_int(0)
    }

    let second = match array.get(two, 1) {
        Some(value) => value,
        None => 0,
    }
    let replaced = match array.set(two, 1, 7) {
        Ok(value) => value,
        Err(IndexError.OutOfBounds) => two,
    }
    let original_second = match array.get(two, 1) {
        Some(value) => value,
        None => 0,
    }
    let replaced_second = match array.get(replaced, 1) {
        Some(value) => value,
        None => 0,
    }
    let missing = match array.get(replaced, -1) {
        Some(_) => 0,
        None => 1,
    }
    let rejected_set = match array.set(replaced, 9, 1) {
        Ok(_) => 0,
        Err(IndexError.OutOfBounds) => 1,
    }

    io.print_int(array.len(empty))
    io.print_int(array.len(two))
    io.print_int(second)
    io.print_int(original_second)
    io.print_int(replaced_second)
    io.print_int(missing)
    io.print_int(rejected_set)

    let names = array.push(array.empty<String>(), \"héllo\")
    let _ = match array.get(names, 0) {
        Some(value) => io.print(value),
        None => io.print_int(0),
    }

    let mut labels = map.empty<String, String>()
    labels = map.insert(labels, \"greeting\", \"héllo-🙂\")
    if map.contains_key(labels, \"greeting\") {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
    if map.contains_key(labels, \"missing\") {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
    let _ = match map.get(labels, \"greeting\") {
        Some(value) => io.print(value),
        None => io.print_int(0),
    }

    let mut numbers = map.empty<String, Int>()
    numbers = map.insert(numbers, \"one\", 1)
    numbers = map.insert(numbers, \"two\", 2)
    if map.contains_key(numbers, \"two\") {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
    let _ = match map.get(numbers, \"two\") {
        Some(value) => io.print_int(value),
        None => io.print_int(0),
    }
}
",
    );

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stderr.is_empty());

    let expected = "1\n0\n0\n2\n42\n42\n7\n1\n1\nhéllo\n1\n0\nhéllo-🙂\n1\n2\n";
    for environment in [&[][..], &[("SCATTO_GC_STRESS", "1")][..]] {
        let run = project.command_with_env(&["run"], environment);
        assert_eq!(
            run.status.code(),
            Some(0),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(run.stdout, expected.as_bytes());
        assert!(run.stderr.is_empty());
    }
}

#[test]
fn json_program_builds_runs_and_survives_gc_stress() {
    let project = TempProject::new("json");
    project.source(
        r#"import std.io
import std.json

fn exercise() -> Result<Unit, JsonError> effects [Console] {
    let value = json.parse("{\"name\":\"Ada\\nLovelace\",\"count\":42,\"items\":[true,false,null,2.5],\"empty\":[],\"nested\":[[7]]}")?
    let name_value = json.field(value, "name")?
    let name = json.as_string(name_value)?
    let count_value = json.field(value, "count")?
    let count = json.as_int(count_value)?
    let items = json.field(value, "items")?
    let item_count = json.array_len(items)?
    let first_item = json.array_get(items, 0)?
    let first_bool = json.as_bool(first_item)?
    let second_item = json.array_get(items, 1)?
    let second_bool = json.as_bool(second_item)?
    let null_item = json.array_get(items, 2)?
    let null_check = json.is_null(null_item)
    let non_null_check = json.is_null(count_value)
    let float_item = json.array_get(items, 3)?
    let float_value = json.as_float(float_item)?
    let empty_items = json.field(value, "empty")?
    let empty_count = json.array_len(empty_items)?
    let nested = json.field(value, "nested")?
    let first_inner = json.array_get(nested, 0)?
    let nested_item = json.array_get(first_inner, 0)?
    let nested_serialized = json.stringify(nested_item)?
    let nested_wrong_type_len = match json.array_len(first_item) {
        Ok(_) => "unexpected",
        Err(JsonError.WrongType(path)) => path,
        Err(_) => "wrong",
    }
    let nested_wrong_type_get = match json.array_get(first_item, 0) {
        Ok(_) => "unexpected",
        Err(JsonError.WrongType(path)) => path,
        Err(_) => "wrong",
    }
    let nested_missing = match json.array_get(first_inner, 1) {
        Ok(_) => "unexpected",
        Err(JsonError.MissingField(path)) => path,
        Err(_) => "wrong",
    }
    let serialized = json.stringify(value)?
    io.print(name)
    io.print_int(count)
    io.print_int(item_count)
    if first_bool {
        io.print("bool-true")
    } else {
        io.print("bool-false")
    }
    if !second_bool {
        io.print("bool-false")
    }
    if null_check {
        io.print("null-ok")
    }
    if !non_null_check {
        io.print("not-null-ok")
    }
    if float_value == 2.5 {
        io.print("float-ok")
    }
    let wrong_bool_type = match json.as_bool(count_value) {
        Ok(_) => "unexpected",
        Err(JsonError.WrongType(path)) => path,
        Err(_) => "wrong",
    }
    io.print(wrong_bool_type)
    let wrong_float_type = match json.as_float(name_value) {
        Ok(_) => "unexpected",
        Err(JsonError.WrongType(path)) => path,
        Err(_) => "wrong",
    }
    io.print(wrong_float_type)
    io.print_int(empty_count)
    io.print(nested_serialized)
    io.print(nested_wrong_type_len)
    io.print(nested_wrong_type_get)
    io.print(nested_missing)
    io.print(serialized)
    return Ok(())
}

fn main() -> Unit effects [Console] {
    let _ = match exercise() {
        Ok(_) => (),
        Err(JsonError.Syntax(path)) => io.print(path),
        Err(JsonError.MissingField(_)) => io.print("missing"),
        Err(JsonError.WrongType(_)) => io.print("wrong"),
        Err(JsonError.Range(_)) => io.print("range"),
        Err(JsonError.Limit(_)) => io.print("limit"),
        Err(JsonError.DuplicateKey(_)) => io.print("duplicate"),
    }
    let invalid_path = match json.parse("{\"a\":}") {
        Ok(_) => "unexpected",
        Err(JsonError.Syntax(path)) => path,
        Err(JsonError.MissingField(_)) => "missing",
        Err(JsonError.WrongType(_)) => "wrong",
        Err(JsonError.Range(_)) => "range",
        Err(JsonError.Limit(_)) => "limit",
        Err(JsonError.DuplicateKey(_)) => "duplicate",
    }
    io.print(invalid_path)
    let out_of_range = match json.parse("[1]") {
        Ok(array) => match json.array_get(array, 1) {
            Ok(_) => "unexpected",
            Err(JsonError.MissingField(path)) => path,
            Err(_) => "wrong",
        },
        Err(_) => "parse",
    }
    io.print(out_of_range)
    let negative_index = match json.parse("[1]") {
        Ok(array) => match json.array_get(array, -1) {
            Ok(_) => "unexpected",
            Err(JsonError.MissingField(path)) => path,
            Err(_) => "wrong",
        },
        Err(_) => "parse",
    }
    io.print(negative_index)
    let wrong_type = match json.parse("{\"count\":1}") {
        Ok(value) => match json.array_len(value) {
            Ok(_) => "unexpected",
            Err(JsonError.WrongType(path)) => path,
            Err(_) => "wrong",
        },
        Err(_) => "parse",
    }
    io.print(wrong_type)
    let float_overflow_path = match json.parse("[1e9999]") {
        Ok(array) => match json.array_get(array, 0) {
            Ok(item) => match json.as_float(item) {
                Ok(_) => "unexpected",
                Err(JsonError.Range(path)) => path,
                Err(_) => "wrong",
            },
            Err(_) => "array",
        },
        Err(_) => "parse",
    }
    io.print(float_overflow_path)
}
"#,
    );

    let expected = concat!(
        "Ada\n",
        "Lovelace\n",
        "42\n",
        "4\n",
        "bool-true\n",
        "bool-false\n",
        "null-ok\n",
        "not-null-ok\n",
        "float-ok\n",
        "/count\n",
        "/name\n",
        "0\n",
        "7\n",
        "/items/0\n",
        "/items/0\n",
        "/nested/0/1\n",
        "{\"name\":\"Ada\\nLovelace\",\"count\":42,\"items\":[true,false,null,2.5],\"empty\":[],\"nested\":[[7]]}\n",
        "/a\n",
        "/1\n",
        "/-1\n",
        "\n",
        "/0\n",
    );

    for environment in [&[][..], &[("SCATTO_GC_STRESS", "1")][..]] {
        let run = project.command_with_env(&["run"], environment);
        assert_eq!(
            run.status.code(),
            Some(0),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(run.stdout, expected.as_bytes());
        assert!(run.stderr.is_empty());
    }
}

#[test]
fn text_roots_survive_gc_stress_across_locals_and_allocations() {
    let project = TempProject::new("gc-stress");
    project.source(
        "\
import std.io

fn main() -> Unit effects [Console] {
    let mut last = \"start\"
    let mut index = 0
    while index < 32 {
        let item = \"héllo-🙂\"
        last = item
        index = index + 1
    }
    io.print(last)
    io.print_int(index)
}
",
    );

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, "héllo-🙂\n32\n".as_bytes());
    assert!(run.stderr.is_empty());
}

#[test]
fn nested_aggregate_text_roots_survive_gc_stress() {
    let project = TempProject::new("gc-nested-roots");
    project.source(
        "\
import std.io
import std.text as txt

struct Envelope {
    label: String,
    count: Int,
}

enum Slot {
    Empty,
    Full(Envelope),
}

fn build(index: Int) -> Slot {
    let envelope = Envelope { label: \"héllo-🙂\", count: index }
    return Slot.Full(envelope)
}

fn main() -> Unit effects [Console] {
    let mut last = \"start\"
    let mut index = 0
    while index < 24 {
        let slot = build(index)
        last = match slot {
            Slot.Full(value) => value.label,
            Slot.Empty => \"empty\",
        }
        index = index + 1
    }
    io.print(last)
    io.print_int(txt.char_count(last))
}
",
    );

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, "héllo-🙂\n7\n".as_bytes());
    assert!(run.stderr.is_empty());
}

#[test]
fn recursive_text_roots_and_early_returns_survive_gc_stress() {
    let project = TempProject::new("gc-recursive-roots");
    project.source(
        "\
import std.io
import std.text as txt

fn descend(index: Int) -> String {
    if index <= 0 {
        return \"done\"
    }
    let _current = \"wave-🙂\"
    return descend(index - 1)
}

fn main() -> Unit effects [Console] {
    let value = descend(20)
    io.print(value)
    io.print_int(txt.char_count(value))
}
",
    );

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, "done\n4\n".as_bytes());
    assert!(run.stderr.is_empty());
}

#[test]
fn checked_numeric_program_builds_runs_and_prints_through_the_cli() {
    let project = TempProject::new("checked-numeric");
    project.source(
        "\
import std.io
import std.num

fn score(value: Result<Int, NumericError>) -> Int {
    return match value {
        Ok(result) => result,
        Err(NumericError.Overflow) => 1,
        Err(NumericError.DivisionByZero) => 1,
        Err(_) => 0,
    }
}

fn main() -> Unit effects [Console] {
    let overflow = score(num.checked_add(9223372036854775807, 1))
    let division = score(num.checked_div(1, 0))
    let converted = match num.to_i32(42) {
        Ok(_) => 40,
        Err(_) => 0,
    }
    io.print_int(overflow + division + converted)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stderr.is_empty());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn generic_program_builds_runs_and_prints_through_the_cli() {
    let project = TempProject::new("generics");
    project.source(
        "\
import std.io

struct Box<T> {
    value: T,
}

enum Maybe<T> {
    None,
    Some(T),
}

fn unwrap<T>(box: Box<T>) -> T {
    return box.value
}

fn choose<T>(value: Maybe<T>, fallback: T) -> T {
    return match value {
        Maybe.Some(item) => item,
        Maybe.None => fallback,
    }
}

fn main() -> Unit effects [Console] {
    let box: Box<Int> = Box { value: choose(Maybe.Some(20), 0) }
    io.print_int(unwrap(box) + 22)
}
",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(build.stdout.is_empty());
    assert!(build.stderr.is_empty());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn effect_denial_blocks_build_and_run() {
    let project = TempProject::new("effect");
    project.source("import std.io\n\nfn main() -> Unit {\n    io.print_int(1)\n}\n");

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(check.stderr.is_empty());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], false);
    assert_eq!(report["diagnostics"][0]["code"], "E3001");

    let build = project.command(&["build"]);
    assert_eq!(build.status.code(), Some(1));
    assert!(build.stdout.is_empty());
    assert!(String::from_utf8_lossy(&build.stderr).contains("E3001"));
    assert!(!project.root.join("dist/program").exists());
}

#[test]
fn typed_holes_are_reported_by_check_and_block_build() {
    let project = TempProject::new("typed-hole");
    project.source("fn main() -> Int {\n    return ??calculate\n}\n");

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(check.stderr.is_empty());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], false);
    assert!(report.get("holes").is_none());
    assert_eq!(report["diagnostics"][0]["code"], "E5001");
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("calculate"))
    );

    let build = project.command(&["build"]);
    assert_eq!(build.status.code(), Some(1));
    assert!(build.stdout.is_empty());
    assert!(String::from_utf8_lossy(&build.stderr).contains("E5001"));
    assert!(!project.root.join("dist/program").exists());
}

#[test]
fn check_schema_v2_exposes_the_typed_hole_inventory() {
    let project = TempProject::new("typed-hole-v2");
    project.source(
        "pub fn answer() -> Int {\n    return 42\n}\n\nfn main() -> Int {\n    let base = 10\n    let _ = base\n    return ??calculate\n}\n",
    );

    let check = project.command(&["check", "--json", "--schema-version", "2"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(check.stderr.is_empty());
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    validate_diagnostics_v2_schema(&report);
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["success"], false);
    assert_eq!(report["holes"].as_array().unwrap().len(), 1);
    assert_eq!(report["holes"][0]["id"], "main#0");
    assert_eq!(report["holes"][0]["name"], "calculate");
    assert_eq!(report["holes"][0]["expected_type"], "I64");
    assert_eq!(report["holes"][0]["span"]["path"], "src/main.sctt");
    assert_eq!(report["holes"][0]["analysis_complete"], true);
    assert_eq!(report["holes_truncated"], false);
    assert_eq!(report["diagnostics"][0]["code"], "E5001");
}

#[test]
fn inspect_hole_is_revision_bound_and_candidate_paginated() {
    let project = TempProject::new("typed-hole-inspect");
    project.source(
        "pub fn answer() -> Int {\n    return 42\n}\n\nfn helper(value: Int) -> Int {\n    return value\n}\n\nfn main() -> Int {\n    let base = 10\n    let _ = base\n    return ??calculate\n}\n",
    );
    let check = project.command(&["check", "--json", "--schema-version", "2"]);
    assert_eq!(check.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    let revision = report["revision"].as_str().unwrap();

    let first = project.command(&[
        "inspect-hole",
        "main#0",
        "--json",
        "--revision",
        revision,
        "--limit",
        "1",
    ]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    validate_inspect_hole_schema(&first);
    assert_eq!(first["schema_version"], 1);
    assert_eq!(first["revision"], revision);
    assert_eq!(first["hole"]["id"], "main#0");
    assert_eq!(first["function"]["id"], "main::main");
    assert_eq!(first["bindings"][0]["name"], "base");
    assert_eq!(first["bindings"][0]["type"], "I64");
    assert_eq!(first["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(first["candidates"][0]["id"], "main::answer");
    assert_eq!(first["truncated"], true);
    let next_page = first["next_page"].as_str().unwrap();

    let second = project.command(&[
        "inspect-hole",
        "main#0",
        "--json",
        "--revision",
        revision,
        "--page",
        next_page,
        "--limit",
        "10",
    ]);
    assert_eq!(
        second.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second["candidates"][0]["id"], "main::helper");
    assert_eq!(second["candidates"][1]["id"], "main::main");
    assert_eq!(second["truncated"], false);
    assert!(second["next_page"].is_null());

    project.source("fn main() -> Int {\n    return ??calculate\n}\n");
    let stale = project.command(&["inspect-hole", "main#0", "--json", "--revision", revision]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("stale revision"),
        "{}",
        String::from_utf8_lossy(&stale.stderr)
    );
}

#[test]
fn semantic_queries_report_checked_context_references_and_impact() {
    let project = TempProject::new("semantic-queries");
    project.write(
        "src/util.sctt",
        "/// Adds one.\npub fn inc(value: Int) -> Int {\n    return value + 1\n}\n\npub fn call_inc(value: Int) -> Int {\n    return inc(value)\n}\n",
    );
    project.source("import util as util\n\nfn main() -> Int {\n    return util.call_inc(41)\n}\n");

    let context = project.command(&["context", "--json", "--limit", "1"]);
    assert_eq!(
        context.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&context.stderr)
    );
    let context: Value = serde_json::from_slice(&context.stdout).unwrap();
    validate_context_schema(&context);
    assert_eq!(context["schema_version"], 1);
    assert_eq!(context["analysis_complete"], true);
    assert_eq!(context["truncated"], true);
    let revision = context["revision"].as_str().unwrap();
    let next_page = context["next_page"].as_str().unwrap();

    let continuation = project.command(&[
        "context",
        "--json",
        "--limit",
        "10",
        "--revision",
        revision,
        "--page",
        next_page,
    ]);
    assert_eq!(
        continuation.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&continuation.stderr)
    );
    let continuation: Value = serde_json::from_slice(&continuation.stdout).unwrap();
    validate_context_schema(&continuation);
    assert_eq!(continuation["truncated"], false);

    let inspect = project.command(&["inspect", "util.inc", "--json", "--revision", revision]);
    assert_eq!(
        inspect.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let inspect: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    validate_inspect_symbol_schema(&inspect);
    assert_eq!(inspect["symbol"]["name"], "inc");
    assert_eq!(inspect["symbol"]["kind"], "function");
    assert_eq!(inspect["symbol"]["docs"], "Adds one.");
    assert_eq!(inspect["direct_references"].as_array().unwrap().len(), 1);
    assert_eq!(
        inspect["direct_references"][0]["source_symbol"],
        "temp_project::util::fn::call_inc"
    );
    assert_eq!(inspect["direct_references"][0]["kind"], "call");

    let references = project.command(&["references", "util.inc", "--json"]);
    assert_eq!(
        references.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&references.stderr)
    );
    let references: Value = serde_json::from_slice(&references.stdout).unwrap();
    validate_references_schema(&references);
    assert_eq!(references["references"].as_array().unwrap().len(), 1);

    let impact = project.command(&["impact", "util.inc", "--json"]);
    assert_eq!(
        impact.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&impact.stderr)
    );
    let impact: Value = serde_json::from_slice(&impact.stdout).unwrap();
    validate_impact_schema(&impact);
    assert_eq!(impact["direct"][0]["name"], "call_inc");
    assert_eq!(impact["transitive"][0]["name"], "main");
    assert_eq!(impact["confidence"], "definite");

    let stale = project.command(&["context", "--json", "--revision", "stale"]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stderr).contains("stale revision"));

    let missing = project.command(&["inspect", "util.missing", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("was not found"));
}

const VERIFIED_RECIPE_TARGET: bool = cfg!(any(
    all(target_arch = "aarch64", target_os = "macos"),
    all(
        target_arch = "x86_64",
        target_os = "linux",
        target_env = "gnu"
    )
));

#[test]
fn bundled_recipe_programs_compile_and_run_offline() {
    let output = scatto(&["recipes", "search", "", "--limit", "50", "--json"]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/recipe-result.schema.json",
        &report,
        "recipe catalog",
    );
    assert_eq!(report["truncated"], false);
    let entries = report["recipes"].as_array().unwrap();
    for id in [
        "cli/arguments",
        "compress/gzip-round-trip",
        "files/atomic-write",
        "html/css-select",
        "map/insertion-order",
        "json/typed-round-trip",
        "http/get-timeout",
        "http/post-json",
        "sqlite/parameterized-query",
        "sqlite/prepared-statements",
        "sqlite/transactions",
        "task/deadline",
        "task/try-join",
    ] {
        assert!(entries.iter().any(|entry| entry["id"] == id), "{id}");
    }

    for recipe in entries {
        let id = recipe["id"].as_str().unwrap();
        assert!(recipe.get("project").is_none());
        let shown = scatto(&["recipes", "show", id, "--json"]);
        assert!(shown.status.success());
        assert!(shown.stderr.is_empty());
        let shown: Value = serde_json::from_slice(&shown.stdout).unwrap();
        validate_schema(
            "../../schemas/extensions/recipe-result.schema.json",
            &shown,
            id,
        );
        let row = &shown["recipes"][0];
        let files = &row["project"];
        assert_eq!(
            row["verification"]["current_target_verified"],
            VERIFIED_RECIPE_TARGET
        );
        let arguments = files["run_arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|argument| argument.as_str().unwrap())
            .collect::<Vec<_>>();
        let project = TempProject::new(id.rsplit('/').next().unwrap());
        project.write("scatto.toml", files["manifest"].as_str().unwrap());
        let source = files["source"].as_str().unwrap();
        project.source(source);
        let checked = project.command(&["check", "--offline"]);
        assert!(
            checked.status.success(),
            "{id}: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
        let network_recipe = match id {
            "http/get-timeout" => Some((
                "crates/scatto-conformance/tests/native_http.rs#bundled_http_recipe_handles_success_and_timeout",
                "https://example.com/",
            )),
            "http/post-json" => Some((
                "crates/scatto-conformance/tests/native_http.rs#native_typed_json_post_round_trips_under_gc_stress",
                "https://example.invalid/json/round-trip",
            )),
            _ => None,
        };
        if let Some((fixture, url)) = network_recipe {
            assert_eq!(
                row["dependencies"],
                serde_json::json!(["scatto-net-adapter"])
            );
            assert_eq!(row["verification"]["fixture"], fixture);
            assert_eq!(
                arguments,
                ["run", "--allow", "network", "--allow", "env", "--", url]
            );
            if let Some(adapter) = std::env::var_os("SCATTO_NET_ADAPTER_ARCHIVE") {
                let run = project.command_with_os_env(
                    &arguments[..5],
                    &[("SCATTO_NET_ADAPTER_ARCHIVE", adapter)],
                );
                assert!(run.status.success(), "{run:?}");
                assert!(run.stderr.is_empty(), "{run:?}");
                assert_eq!(run.stdout, b"usage: pass an HTTPS URL\n");
            }
            continue;
        }
        assert_eq!(
            row["verification"]["fixture"],
            "crates/scatto-cli/tests/cli.rs#bundled_recipe_programs_compile_and_run_offline"
        );
        let mut environment = vec![("SCATTO_GC_STRESS", "1".into())];
        let mut runs = 1;
        let expected_dependencies: &[&str] = match id {
            "sqlite/parameterized-query" | "sqlite/prepared-statements" | "sqlite/transactions" => {
                fs::create_dir(project.root.join("data")).unwrap();
                environment.push((
                    "SCATTO_SQLITE_ADAPTER_ARCHIVE",
                    sqlite_adapter_archive().as_os_str().to_owned(),
                ));
                runs = 2;
                &["scatto-sqlite-adapter"]
            }
            "compress/gzip-round-trip" => {
                let archive = native_runtime::build_workspace_archive(
                    "scatto-compress-adapter",
                    "libscatto_compress_adapter.a",
                    false,
                );
                environment.push(("SCATTO_COMPRESS_ADAPTER_ARCHIVE", archive.into_os_string()));
                assert_eq!(arguments, ["run"]);
                &["scatto-compress-adapter"]
            }
            "files/atomic-write" => {
                assert_eq!(
                    arguments,
                    [
                        "run",
                        "--allow",
                        "filesystem_read",
                        "--allow",
                        "filesystem_write"
                    ]
                );
                project.write("data/status.txt", "a longer previous status");
                let denied = project.command(&["run", "--allow", "filesystem_read"]);
                assert_eq!(denied.status.code(), Some(1), "{denied:?}");
                assert!(denied.stdout.is_empty(), "{denied:?}");
                let diagnostic = String::from_utf8_lossy(&denied.stderr);
                assert!(diagnostic.contains("E3002"), "{diagnostic}");
                assert!(diagnostic.contains("filesystem_write"), "{diagnostic}");
                let main = source.find("fn main()").unwrap() + "fn ".len();
                let span = format!("src/main.sctt:bytes {main}..{}", main + "main".len());
                assert!(diagnostic.contains(&span), "{diagnostic}");
                assert_eq!(
                    fs::read(project.root.join("data/status.txt")).unwrap(),
                    b"a longer previous status"
                );
                &[]
            }
            "cli/arguments" => {
                assert_eq!(arguments, ["run", "--allow", "env", "--", "héllo"]);
                for (extra, expected) in [(&[][..], "world\n"), (&["--", "", "second"][..], "\n")] {
                    let mut args = vec!["run", "--allow", "env"];
                    args.extend_from_slice(extra);
                    let run = project.command_with_env(&args, &[("SCATTO_GC_STRESS", "1")]);
                    assert!(run.status.success(), "{run:?}");
                    assert!(run.stderr.is_empty(), "{run:?}");
                    assert_eq!(run.stdout, expected.as_bytes());
                }
                &[]
            }
            _ => {
                assert_eq!(arguments, ["run"]);
                &[]
            }
        };
        assert_eq!(
            row["dependencies"],
            serde_json::json!(expected_dependencies)
        );
        for _ in 0..runs {
            let run = project.command_with_os_env(&arguments, &environment);
            assert!(
                run.status.success(),
                "{id}: {}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert!(run.stderr.is_empty(), "{id}");
            assert_eq!(
                run.stdout,
                files["expected_stdout"].as_str().unwrap().as_bytes(),
                "{id}"
            );
        }
        match id {
            "files/atomic-write" => {
                assert_eq!(
                    fs::read(project.root.join("data/status.txt")).unwrap(),
                    b"status=ready"
                );
            }
            "sqlite/parameterized-query" => {
                assert!(project.root.join("data/scores.sqlite").is_file());
            }
            "sqlite/prepared-statements" => {
                assert!(project.root.join("data/prepared-demo.sqlite").is_file());
            }
            "sqlite/transactions" => {
                assert!(project.root.join("data/transaction-demo.sqlite").is_file());
            }
            _ => {}
        }
    }
}

#[test]
fn mcp_stdio_exposes_only_implemented_read_only_tools() {
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::transport::TokioChildProcess;

    let project = TempProject::new("mcp-stdio");
    project.write(
        "src/util.sctt",
        "/// Adds one.\npub fn inc(value: Int) -> Int {\n    return value + 1\n}\n",
    );
    project.source(
        "import util as util\n\nfn main() -> Int {\n    return util.inc(41)\n}\n\nfn incomplete() -> Int {\n    return ??calculate\n}\n",
    );
    let cache = project.root.join("home/cache");
    fs::create_dir_all(&cache).unwrap();

    let cli_doctor = project.command(&["doctor", "--json"]);
    assert_eq!(
        cli_doctor.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&cli_doctor.stderr)
    );
    let cli_doctor_value: Value = serde_json::from_slice(&cli_doctor.stdout).unwrap();
    validate_doctor_schema(&cli_doctor_value);
    let cli_doctor_verbose = project.command(&["doctor", "--json", "--verbose"]);
    assert_eq!(cli_doctor_verbose.status.code(), Some(0));
    let cli_doctor_verbose_value: Value =
        serde_json::from_slice(&cli_doctor_verbose.stdout).unwrap();
    assert_eq!(cli_doctor_verbose_value, cli_doctor_value);

    let cli_audit = project.command(&["audit", "--json"]);
    assert_eq!(
        cli_audit.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&cli_audit.stderr)
    );
    let cli_audit_value: Value = serde_json::from_slice(&cli_audit.stdout).unwrap();
    validate_audit_schema(&cli_audit_value);
    let cli_audit_strict = project.command(&["audit", "--strict", "--json"]);
    assert_eq!(cli_audit_strict.status.code(), Some(1));
    let cli_audit_strict_value: Value = serde_json::from_slice(&cli_audit_strict.stdout).unwrap();
    validate_audit_schema(&cli_audit_strict_value);
    assert_eq!(cli_audit_strict_value["overall"], "fail");
    let ask_queries = [
        "E2017",
        "diagnostic",
        "quasar winch \u{1b}[31m",
        "ripulisci riga log",
    ];
    let cli_answers = ask_queries.map(|query| {
        let output = project.command(&["ask", query]);
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    });
    let before = tree_fingerprint(&project.root);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_scatto"));
        command
            .arg("mcp")
            .current_dir(&project.root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SCATTO_HOME", project.root.join("home"))
            .env("TMPDIR", project.root.join("tmp"))
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("LANG", "C");
        let transport = TokioChildProcess::new(command).unwrap();
        let client = tokio::time::timeout(std::time::Duration::from_secs(10), ().serve(transport))
            .await
            .expect("MCP client startup timed out")
            .expect("MCP client must connect");

        let tools = client.list_all_tools().await.unwrap();
        let mut names = tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(
            names,
            [
                "scatto_ask",
                "scatto_audit",
                "scatto_check",
                "scatto_context",
                "scatto_doctor",
                "scatto_explain",
                "scatto_impact",
                "scatto_inspect",
                "scatto_inspect_hole",
                "scatto_propose_fix",
                "scatto_recipe",
                "scatto_references",
                "scatto_schema",
                "scatto_search",
                "scatto_test_plan",
            ]
        );

        let arguments = serde_json::from_value(serde_json::json!({"symbol": "util.inc"})).unwrap();
        let result = client
            .call_tool(CallToolRequestParams::new("scatto_inspect").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(false));
        assert_eq!(
            result
                .structured_content
                .as_ref()
                .and_then(|value| value["symbol"]["docs"].as_str()),
            Some("Adds one.")
        );

        let arguments = serde_json::from_value(serde_json::json!({"limit": 1})).unwrap();
        let context = client
            .call_tool(CallToolRequestParams::new("scatto_context").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(context.is_error, Some(false));
        assert_eq!(
            context
                .structured_content
                .as_ref()
                .and_then(|value| value["schema_version"].as_u64()),
            Some(1)
        );
        assert_eq!(
            context
                .structured_content
                .as_ref()
                .and_then(|value| value["truncated"].as_bool()),
            Some(true)
        );

        let arguments = serde_json::from_value(serde_json::json!({"symbol": "util.inc"})).unwrap();
        let references = client
            .call_tool(CallToolRequestParams::new("scatto_references").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(references.is_error, Some(false));
        assert_eq!(
            references
                .structured_content
                .as_ref()
                .and_then(|value| value["references"].as_array().map(Vec::len)),
            Some(1)
        );

        let arguments = serde_json::from_value(serde_json::json!({"symbol": "util.inc"})).unwrap();
        let impact = client
            .call_tool(CallToolRequestParams::new("scatto_impact").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(impact.is_error, Some(false));
        assert_eq!(
            impact
                .structured_content
                .as_ref()
                .and_then(|value| value["direct"][0]["name"].as_str()),
            Some("main")
        );

        let arguments = serde_json::from_value(serde_json::json!({"hole": "main#0"})).unwrap();
        let hole = client
            .call_tool(CallToolRequestParams::new("scatto_inspect_hole").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(hole.is_error, Some(false));
        assert_eq!(
            hole.structured_content
                .as_ref()
                .and_then(|value| value["hole"]["name"].as_str()),
            Some("calculate")
        );

        let arguments = serde_json::from_value(serde_json::json!({"schema_version": 2})).unwrap();
        let check = client
            .call_tool(CallToolRequestParams::new("scatto_check").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(check.is_error, Some(false));
        assert_eq!(
            check
                .structured_content
                .as_ref()
                .and_then(|value| value["holes"].as_array().map(Vec::len)),
            Some(1)
        );
        assert_eq!(
            check
                .structured_content
                .as_ref()
                .and_then(|value| value["success"].as_bool()),
            Some(false)
        );
        let current_revision = check
            .structured_content
            .as_ref()
            .and_then(|value| value["revision"].as_str())
            .expect("check report revision")
            .to_owned();

        let arguments = serde_json::from_value(serde_json::json!({})).unwrap();
        let fixes = client
            .call_tool(CallToolRequestParams::new("scatto_propose_fix").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(fixes.is_error, Some(false));
        assert_eq!(
            fixes
                .structured_content
                .as_ref()
                .and_then(|value| value["dry_run"].as_bool()),
            Some(true)
        );

        let arguments =
            serde_json::from_value(serde_json::json!({"changed": ["src/util.sctt"]})).unwrap();
        let plan = client
            .call_tool(CallToolRequestParams::new("scatto_test_plan").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(plan.is_error, Some(false));
        assert_eq!(
            plan.structured_content
                .as_ref()
                .and_then(|value| value["tests"].as_array().map(Vec::len)),
            Some(0)
        );
        assert_eq!(
            plan.structured_content
                .as_ref()
                .and_then(|value| value["schema_version"].as_u64()),
            Some(1)
        );

        let arguments = serde_json::from_value(serde_json::json!({
            "query": "diagnostic",
            "revision": current_revision,
        }))
        .unwrap();
        let search = client
            .call_tool(CallToolRequestParams::new("scatto_search").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(search.is_error, Some(false));
        let search_value = search
            .structured_content
            .as_ref()
            .expect("search structured content");
        validate_unified_search_schema(search_value);
        assert_eq!(search_value["query"], "diagnostic");
        assert_eq!(search_value["revision"], current_revision);
        assert_eq!(search_value["results"].as_array().map(Vec::len), Some(10));
        assert_eq!(search_value["truncated"], true);

        let query = "text/cleanup";
        let cli = project.command(&["search", query, "--json"]);
        assert!(cli.status.success());
        let cli: Value = serde_json::from_slice(&cli.stdout).unwrap();
        let arguments = serde_json::from_value(serde_json::json!({
            "query": query,
            "revision": current_revision,
        }))
        .unwrap();
        let search = client
            .call_tool(CallToolRequestParams::new("scatto_search").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(search.is_error, Some(false));
        assert_eq!(search.structured_content.as_ref().unwrap(), &cli);

        for (index, (query, expected)) in ask_queries.into_iter().zip(cli_answers).enumerate() {
            let arguments = serde_json::from_value(serde_json::json!({
                "query": query,
                "revision": current_revision,
            }))
            .unwrap();
            let ask = client
                .call_tool(CallToolRequestParams::new("scatto_ask").with_arguments(arguments))
                .await
                .unwrap();
            assert_eq!(ask.is_error, Some(false));
            let value = ask
                .structured_content
                .as_ref()
                .expect("ask structured content");
            validate_schema(
                "../../schemas/extensions/ask-result.schema.json",
                value,
                "MCP ask",
            );
            assert_eq!(value["revision"], current_revision);
            assert_eq!(value["answer"], expected);
            assert!(!value["answer"].as_str().unwrap().contains('\u{1b}'));
            match index {
                0 => assert!(expected.contains("next: scatto explain E2017")),
                1 => {
                    assert_eq!(value["truncated"], true);
                    assert_eq!(
                        expected
                            .lines()
                            .filter(|line| line.starts_with("   source: "))
                            .count(),
                        5
                    );
                }
                2 => assert!(expected.starts_with("ask: no verified answer\n")),
                _ => assert_eq!(
                    expected.contains("next: scatto recipes show text/cleanup"),
                    VERIFIED_RECIPE_TARGET
                ),
            }
        }

        for (request, args, expected_id, includes_project) in [
            (
                serde_json::json!({"query": "TOML", "limit": 1}),
                &["recipes", "search", "TOML", "--limit", "1", "--json"][..],
                Some("config/toml-defaults"),
                false,
            ),
            (
                serde_json::json!({"id": "text/cleanup"}),
                &["recipes", "show", "text/cleanup", "--json"][..],
                Some("text/cleanup"),
                true,
            ),
            (
                serde_json::json!({"id": "sqlite/transactions"}),
                &["recipes", "show", "sqlite/transactions", "--json"][..],
                Some("sqlite/transactions"),
                true,
            ),
            (
                serde_json::json!({"id": "http/post-json"}),
                &["recipes", "show", "http/post-json", "--json"][..],
                Some("http/post-json"),
                true,
            ),
            (
                serde_json::json!({"query": "quasar winch"}),
                &["recipes", "search", "quasar winch", "--json"][..],
                None,
                false,
            ),
            (
                serde_json::json!({"id": "../../missing"}),
                &["recipes", "show", "../../missing", "--json"][..],
                None,
                false,
            ),
        ] {
            let expected = project.command(args);
            assert!(expected.status.success());
            let expected: Value = serde_json::from_slice(&expected.stdout).unwrap();
            let arguments = serde_json::from_value(request).unwrap();
            let result = client
                .call_tool(CallToolRequestParams::new("scatto_recipe").with_arguments(arguments))
                .await
                .unwrap();
            assert_eq!(result.is_error, Some(false));
            let value = result.structured_content.as_ref().unwrap();
            assert_eq!(value, &expected);
            validate_schema(
                "../../schemas/extensions/recipe-result.schema.json",
                value,
                "MCP recipe",
            );
            let entries = value["recipes"].as_array().unwrap();
            assert_eq!(
                entries.first().and_then(|row| row["id"].as_str()),
                expected_id
            );
            assert_eq!(
                entries.first().and_then(|row| row.get("project")).is_some(),
                includes_project
            );
            if expected_id == Some("config/toml-defaults") {
                assert_eq!(value["truncated"], true);
            }
        }

        let arguments = serde_json::from_value(serde_json::json!({"code": "E6003"})).unwrap();
        let explain = client
            .call_tool(CallToolRequestParams::new("scatto_explain").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(explain.is_error, Some(false));
        let explain_value = explain
            .structured_content
            .as_ref()
            .expect("explain structured content");
        validate_schema(
            "../../schemas/extensions/explain.schema.json",
            explain_value,
            "MCP diagnostic explanation",
        );
        assert_eq!(explain_value["code"], "E6003");

        let arguments =
            serde_json::from_value(serde_json::json!({"command": ["cli", "search"]})).unwrap();
        let schema = client
            .call_tool(CallToolRequestParams::new("scatto_schema").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(schema.is_error, Some(false));
        let schema_value = schema
            .structured_content
            .as_ref()
            .expect("schema structured content");
        validate_schema(
            "../../schemas/extensions/cli-schema.schema.json",
            schema_value,
            "MCP command schema",
        );
        assert_eq!(schema_value["command"], "scatto cli search");

        let arguments =
            serde_json::from_value(serde_json::json!({"command": "cli search"})).unwrap();
        let schema_line = client
            .call_tool(CallToolRequestParams::new("scatto_schema").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(schema_line.is_error, Some(false));
        assert_eq!(schema_line.structured_content.as_ref(), Some(schema_value));

        let arguments = serde_json::from_value(serde_json::json!({})).unwrap();
        let doctor = client
            .call_tool(CallToolRequestParams::new("scatto_doctor").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(doctor.is_error, Some(false));
        let doctor_value = doctor
            .structured_content
            .as_ref()
            .expect("doctor structured content");
        validate_doctor_schema(doctor_value);
        assert_eq!(doctor_value, &cli_doctor_value);
        assert_eq!(
            doctor_value["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|check| check["id"] == "toolchain.sdk")
                .map(|check| check["status"].as_str()),
            Some(Some("unsupported"))
        );

        let arguments = serde_json::from_value(serde_json::json!({
            "root": project.root.to_str().unwrap(),
            "verbose": true,
        }))
        .unwrap();
        let doctor_verbose = client
            .call_tool(CallToolRequestParams::new("scatto_doctor").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(doctor_verbose.is_error, Some(false));
        assert_eq!(
            doctor_verbose.structured_content.as_ref(),
            Some(&cli_doctor_verbose_value)
        );

        let arguments = serde_json::from_value(serde_json::json!({})).unwrap();
        let audit = client
            .call_tool(CallToolRequestParams::new("scatto_audit").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(audit.is_error, Some(false));
        let audit_value = audit
            .structured_content
            .as_ref()
            .expect("audit structured content");
        validate_audit_schema(audit_value);
        assert_eq!(audit_value, &cli_audit_value);
        assert_eq!(audit_value["rule_version"], 2);
        assert_eq!(audit_value["coverage"]["status"], "incomplete");

        let arguments = serde_json::from_value(serde_json::json!({
            "root": project.root.to_str().unwrap(),
            "strict": true,
        }))
        .unwrap();
        let audit_strict = client
            .call_tool(CallToolRequestParams::new("scatto_audit").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(audit_strict.is_error, Some(false));
        assert_eq!(
            audit_strict.structured_content.as_ref(),
            Some(&cli_audit_strict_value)
        );

        let arguments = serde_json::from_value(serde_json::json!({})).unwrap();
        let doctor_repeated = client
            .call_tool(CallToolRequestParams::new("scatto_doctor").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(
            doctor_repeated.structured_content.as_ref(),
            Some(&cli_doctor_value)
        );
        let arguments = serde_json::from_value(serde_json::json!({})).unwrap();
        let audit_repeated = client
            .call_tool(CallToolRequestParams::new("scatto_audit").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(
            audit_repeated.structured_content.as_ref(),
            Some(&cli_audit_value)
        );

        for (tool, arguments, expected) in [
            (
                "scatto_search",
                serde_json::json!({"query": "diagnostic", "limit": 0}),
                "limit must be between 1 and 50",
            ),
            (
                "scatto_search",
                serde_json::json!({"query": "diagnostic", "limit": 51}),
                "limit must be between 1 and 50",
            ),
            (
                "scatto_search",
                serde_json::json!({"query": "q".repeat(4097)}),
                "the maximum is 4096",
            ),
            (
                "scatto_search",
                serde_json::json!({"query": "diagnostic", "revision": "stale"}),
                "stale revision",
            ),
            (
                "scatto_ask",
                serde_json::json!({"query": "é".repeat(2049)}),
                "the maximum is 4096",
            ),
            (
                "scatto_ask",
                serde_json::json!({"query": "diagnostic", "revision": "stale"}),
                "stale revision",
            ),
            (
                "scatto_ask",
                serde_json::json!({"query": "diagnostic", "root": "/"}),
                "outside the server scope",
            ),
            (
                "scatto_recipe",
                serde_json::json!({"query": "TOML", "root": "/"}),
                "outside the server scope",
            ),
            (
                "scatto_recipe",
                serde_json::json!({"query": "toml", "id": "config/toml-defaults"}),
                "provide exactly one of query or id",
            ),
            (
                "scatto_recipe",
                serde_json::json!({"id": "text/cleanup", "limit": 1}),
                "limit is only available with query",
            ),
            (
                "scatto_recipe",
                serde_json::json!({"query": "é".repeat(2049)}),
                "the maximum is 4096",
            ),
            (
                "scatto_recipe",
                serde_json::json!({"query": "toml", "limit": 51}),
                "limit must be between 1 and 50",
            ),
            (
                "scatto_explain",
                serde_json::json!({"code": "e6003"}),
                "diagnostic code must be E followed by exactly four ASCII digits",
            ),
            (
                "scatto_schema",
                serde_json::json!({"command": ["not-a-command"]}),
                "unknown command schema",
            ),
        ] {
            let arguments = serde_json::from_value(arguments).unwrap();
            let error = client
                .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
                .await
                .expect("tool error response");
            assert_eq!(error.is_error, Some(true), "tool {tool}");
            assert!(
                serde_json::to_string(&error).unwrap().contains(expected),
                "tool {tool} did not report {expected:?}"
            );
        }

        let outside = serde_json::from_value(serde_json::json!({
            "symbol": "util.inc",
            "root": "/"
        }))
        .unwrap();
        let error = client
            .call_tool(CallToolRequestParams::new("scatto_inspect").with_arguments(outside))
            .await
            .expect("tool error response");
        assert_eq!(error.is_error, Some(true));
        assert!(
            serde_json::to_string(&error)
                .unwrap()
                .contains("outside the server scope")
        );

        let outside_search = serde_json::from_value(serde_json::json!({
            "query": "diagnostic",
            "root": "/"
        }))
        .unwrap();
        let error = client
            .call_tool(CallToolRequestParams::new("scatto_search").with_arguments(outside_search))
            .await
            .expect("tool error response");
        assert_eq!(error.is_error, Some(true));
        assert!(
            serde_json::to_string(&error)
                .unwrap()
                .contains("outside the server scope")
        );

        for tool in ["scatto_doctor", "scatto_audit"] {
            let arguments = serde_json::from_value(serde_json::json!({"root": "/"})).unwrap();
            let error = client
                .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
                .await
                .expect("tool error response");
            assert_eq!(error.is_error, Some(true), "tool {tool}");
            assert!(
                serde_json::to_string(&error)
                    .unwrap()
                    .contains("outside the server scope"),
                "tool {tool} accepted an out-of-scope root"
            );
        }

        client.cancel().await.unwrap();
    });

    assert_eq!(before, tree_fingerprint(&project.root));
    assert_eq!(
        fs::read_dir(&cache).unwrap().count(),
        0,
        "doctor and audit must not create cache entries"
    );
}

#[test]
fn typed_holes_prevent_execution_of_an_existing_artifact() {
    let project = TempProject::new("typed-hole-stale");
    project.source(HELLO);
    let build = project.command(&["build"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    project.source("fn main() -> Int {\n    return ??calculate\n}\n");
    let run = project.command(&["run"]);
    assert_eq!(run.status.code(), Some(1));
    assert!(run.stdout.is_empty());
    assert!(String::from_utf8_lossy(&run.stderr).contains("E5001"));
}

#[test]
fn restricted_run_requires_manifest_request_and_operator_grant() {
    let project = TempProject::new("permission");
    project.source(
        "import std.io\n\nfn may_use_network() -> Unit effects [Network] {\n    return\n}\n\nfn main() -> Unit effects [Console, Network] {\n    io.print_int(7)\n    may_use_network()\n}\n",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(check.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["success"], true);

    let build = project.command(&["build"]);
    assert_eq!(build.status.code(), Some(0));

    let missing_request = project.command(&["run"]);
    assert_eq!(missing_request.status.code(), Some(1));
    assert!(missing_request.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&missing_request.stderr);
    assert!(stderr.contains("E3002"), "{stderr}");
    assert!(stderr.contains("manifest does not request `network`"));

    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork = [\"https://api.example.com:443\"]\n",
    );
    let missing_grant = project.command(&["run", "--restricted"]);
    assert_eq!(missing_grant.status.code(), Some(1));
    assert!(missing_grant.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&missing_grant.stderr);
    assert!(stderr.contains("E3002"));
    assert!(
        stderr.contains("operator did not grant `network`"),
        "{stderr}"
    );

    let granted = project.command(&[
        "run",
        "--restricted",
        "--allow",
        "network",
        "--",
        "--ignored-program-argument",
    ]);
    assert_eq!(
        granted.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&granted.stderr)
    );
    assert_eq!(granted.stdout, b"7\n");
    assert!(granted.stderr.is_empty());
}

#[test]
fn native_file_resources_use_repeatable_scoped_cleanup() {
    let project = TempProject::new("file-resources");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./input.txt\"]\n",
    );
    project.write("input.txt", "data");
    project.source(
        "import std.io\n\
         import std.fs\n\
         \n\
         fn finish(file: ReadFile, code: Int) -> Int effects [FileRead] {\n\
             fs.close_read(file)\n\
             return code\n\
         }\n\
         \n\
         fn read_ok() -> Int effects [FileRead] {\n\
             return match fs.open(\"input.txt\") {\n\
                 Ok(file) => match fs.read_chunk(file, 4) {\n\
                     Ok(_) => finish(file, 42),\n\
                     Err(_) => finish(file, 1),\n\
                 },\n\
                 Err(_) => 7,\n\
             }\n\
         }\n\
         \n\
         fn read_with_using() -> Result<Int, FsError> effects [FileRead] {\n\
             using file = fs.open(\"input.txt\")?\n\
             let _chunk = fs.read_chunk(file, 4)?\n\
             return Ok(42)\n\
         }\n\
         \n\
         fn using_status() -> Int effects [FileRead] {\n\
             return match read_with_using() {\n\
                 Ok(value) => value,\n\
                 Err(_) => 90,\n\
             }\n\
         }\n\
         \n\
         fn limit_failure() -> Result<Int, FsError> effects [FileRead] {\n\
             using file = fs.open(\"input.txt\")?\n\
             let _chunk = fs.read_chunk(file, -1)?\n\
             return Ok(1)\n\
         }\n\
         \n\
         fn limit_status() -> Int effects [FileRead] {\n\
             return match limit_failure() {\n\
                 Ok(_) => 91,\n\
                 Err(_) => 0,\n\
             }\n\
         }\n\
         \n\
         fn stress_cleanup(limit: Int) -> Int effects [FileRead] {\n\
             let mut index = 0\n\
             while index < limit {\n\
                 let _status = limit_status()\n\
                 index = index + 1\n\
             }\n\
             return read_ok()\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, FileRead] {\n\
             io.print_int(read_ok() + using_status() + stress_cleanup(4100))\n\
         }\n",
    );

    let check = project.command(&["check", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );

    let ungranted = project.command(&["run"]);
    assert_eq!(ungranted.status.code(), Some(1));
    assert!(ungranted.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&ungranted.stderr);
    assert!(stderr.contains("E3002"), "{stderr}");
    assert!(
        stderr.contains("operator did not grant `filesystem_read`"),
        "{stderr}"
    );

    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
    );
    let unrequested = project.command(&["run", "--allow", "filesystem_read"]);
    assert_eq!(unrequested.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&unrequested.stderr);
    assert!(stderr.contains("E3002"), "{stderr}");
    assert!(
        stderr.contains("manifest does not request `filesystem_read`"),
        "{stderr}"
    );

    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./input.txt\"]\n",
    );
    let run = project.command_with_env(
        &["run", "--allow", "filesystem_read"],
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"126\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn native_file_reads_are_limited_to_manifest_roots() {
    let project = TempProject::new("file-root-policy");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./input.txt\"]\n",
    );
    project.write("input.txt", "allowed");
    project.write("other.txt", "not allowed");
    project.source(
        "import std.io\n\
         import std.fs\n\
         \n\
         fn finish(file: ReadFile, value: Int) -> Int effects [FileRead] {\n\
             fs.close_read(file)\n\
             return value\n\
         }\n\
         \n\
         fn can_open(path: String) -> Int effects [FileRead] {\n\
             return match fs.open(path) {\n\
                 Ok(file) => finish(file, 1),\n\
                 Err(_) => 0,\n\
             }\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, FileRead] {\n\
             io.print_int(can_open(\"input.txt\") * 10 + can_open(\"other.txt\"))\n\
         }\n",
    );

    let run = project.command(&["run", "--allow", "filesystem_read"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"10\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn native_whole_file_reads_are_bounded_and_enforce_manifest_roots() {
    let project = TempProject::new("whole-file-read");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./input.txt\"]\n",
    );
    project.write("input.txt", "allowed");
    project.write("other.txt", "not allowed");
    project.source(
        "import std.io\n\
         import std.fs\n\
         import std.text\n\
         \n\
         fn text_length(bytes: Bytes) -> Int {\n\
             return match text.from_utf8(bytes) {\n\
                 Ok(value) => text.char_count(value),\n\
                 Err(_) => -1,\n\
             }\n\
         }\n\
         \n\
         fn read_length(path: String, limit: Int) -> Int effects [FileRead] {\n\
             return match fs.read(path, limit) {\n\
                 Ok(bytes) => text_length(bytes),\n\
                 Err(_) => 0,\n\
             }\n\
         }\n\
         \n\
         fn limit_status() -> Int effects [FileRead] {\n\
             return match fs.read(\"input.txt\", -1) {\n\
                 Ok(_) => 9,\n\
                 Err(FsError.Limit) => 1,\n\
                 Err(_) => 2,\n\
             }\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, FileRead] {\n\
             io.print_int(read_length(\"input.txt\", 16))\n\
             io.print_int(read_length(\"input.txt\", 3))\n\
             io.print_int(read_length(\"other.txt\", 16))\n\
             io.print_int(limit_status())\n\
         }\n",
    );

    let run = project.command_with_env(
        &["run", "--allow", "filesystem_read"],
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"7\n3\n0\n1\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn array_slice_preserves_values_and_managed_references_under_gc_stress() {
    let project = TempProject::new("array-slice");
    project.source(include_str!("fixtures/array-slice/src/main.sctt"));
    for args in [&["run"][..], &["run", "--release"][..]] {
        let output = project.command_with_env(args, &[("SCATTO_GC_STRESS", "1")]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "0\n1\n0\n99\n99\n99\n99\n3\n1\ncaff\nè\n"
        );
    }
}

#[test]
fn array_reverse_preserves_original_order_and_managed_elements() {
    let project = TempProject::new("array-reverse");
    project.source(include_str!("fixtures/array-reverse/src/main.sctt"));
    let output = project.command_with_env(&["run", "--release"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "0\n42\nprima\nseconda\nterza\n1\nterza\nè\nseconda\nprima\n"
    );
}

#[test]
fn array_concat_joins_immutable_arrays_and_preserves_managed_values() {
    let project = TempProject::new("array-concat");
    project.source(include_str!("fixtures/array-concat/src/main.sctt"));
    let output = project.command_with_env(&["run", "--release"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "1\n1\n1\nprima\nè\nseconda\n€\nprima\nè\nseconda\n€\n"
    );
}

#[test]
fn map_values_preserves_insertion_order_and_managed_values() {
    let project = TempProject::new("map-values");
    project.source(include_str!("fixtures/map-values/src/main.sctt"));
    let output = project.command_with_env(&["run", "--release"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "0\nprima\n2\naggiornata\n€\nseconda\nè\n"
    );
}

#[test]
fn map_entries_preserves_pairs_order_and_managed_references() {
    let project = TempProject::new("map-entries");
    project.source(include_str!("fixtures/map-entries/src/main.sctt"));
    let output = project.command_with_env(&["run", "--release"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "0\nprima\n1\n0\ntemporary key\naggiornata\n€\nlater\nseconda\nè\n"
    );
}

#[test]
fn array_contains_reuses_equality_and_evaluates_operands_once() {
    let project = TempProject::new("array-contains");
    project.source(include_str!("fixtures/array-contains/src/main.sctt"));
    let output = project.command_with_env(&["run", "--release"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "array\nneedle\n10\n1\n11\n0\n12\n0\n13\n0\n14\n1\n6\n1\n"
    );
}

#[test]
fn be03_iteration_walks_map_snapshots_and_signed_ranges() {
    let project = TempProject::new("be03-iteration");
    project.source(include_str!("fixtures/be03-iteration/src/main.sctt"));
    let output = project.command_with_env(&["run", "--release"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "9\nupdated\n5\nthird\ntrue\n-2\n2\n-2\n-1\n1\n9223372036854775806\n-9223372036854775808\n-9223372036854775808\n"
    );
}

#[test]
fn regex_builtins_execute_natively_under_gc_stress() {
    let project = TempProject::new("regex-native");
    project.source(include_str!("fixtures/regex/src/main.sctt"));
    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).unwrap(),
        "match\nrè42\nno match\n$1/$1\néz $1x$1\nx$1$1y\n$1 $1 abba _ab\néab abé ($1) áab ab́ 🦀$1\n\n-a-é-\ninvalid pattern\nregex-ok\n"
    );
}

#[test]
fn html_nodes_retain_their_document_during_native_gc_stress() {
    let project = TempProject::new("html-native");
    project.source(include_str!("fixtures/html/src/main.sctt"));
    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        run.stdout,
        b"2\nRoma & Milano\n/one\nno title\nTorino\n\nno title\n1\nhtml-ok\n"
    );
}

#[test]
fn charset_decoding_builds_and_runs_natively() {
    let project = TempProject::new("decode-charset");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./cp1252.bin\", \"./bom.bin\", \"./utf16.bin\"]\n",
    );
    fs::write(project.root.join("cp1252.bin"), b"\x80\x93\xe8\x94").unwrap();
    fs::write(project.root.join("bom.bin"), b"\xef\xbb\xbfcaf\xc3\xa9").unwrap();
    fs::write(project.root.join("utf16.bin"), b"\xfe\xff\xd8\x3d\xde\x00").unwrap();
    project.source(include_str!("fixtures/charset/src/main.sctt"));

    let run = project.command_with_env(
        &["run", "--allow", "filesystem_read"],
        &[("SCATTO_GC_STRESS", "1")],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).unwrap(),
        "€“è”\ncafé\n😀\ninvalid\nunknown\n"
    );
    assert!(run.stderr.is_empty());
}

#[test]
fn native_atomic_write_replaces_a_file_under_write_roots() {
    let project = TempProject::new("atomic-write");
    std::fs::create_dir_all(project.root.join("data")).unwrap();
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
    );
    project.source(
        "import std.io\n\
         import std.fs\n\
         import std.text\n\
         \n\
         fn write_status() -> Int effects [FileWrite] {\n\
             return match fs.write_atomic(\"data/output.txt\", text.to_utf8(\"atomic\")) {\n\
                 Ok(_) => 1,\n\
                 Err(_) => 0,\n\
             }\n\
         }\n\
         \n\
         fn read_length() -> Int effects [FileRead] {\n\
             return match fs.read(\"data/output.txt\", 16) {\n\
                 Ok(bytes) => match text.from_utf8(bytes) {\n\
                     Ok(value) => text.char_count(value),\n\
                     Err(_) => -1,\n\
                 },\n\
                 Err(_) => -1,\n\
             }\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, FileRead, FileWrite] {\n\
             io.print_int(write_status() * 10 + read_length())\n\
         }\n",
    );

    let run = project.command(&[
        "run",
        "--allow",
        "filesystem_read",
        "--allow",
        "filesystem_write",
    ]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"16\n");
    assert!(run.stderr.is_empty());
    assert_eq!(
        std::fs::read(project.root.join("data/output.txt")).unwrap(),
        b"atomic"
    );
}

#[test]
fn native_time_builtins_are_monotonic_and_epoch_based() {
    let project = TempProject::new("time");
    project.source(
        "import std.io\n\
         import std.time\n\
         \n\
         fn monotonic_order() -> Int effects [Clock] {\n\
             let first = time.monotonic_ms()\n\
             let second = time.monotonic_ms()\n\
             if second >= first {\n\
                 return 1\n\
             }\n\
             return 0\n\
         }\n\
         \n\
         fn wall_clock_valid() -> Int effects [Clock] {\n\
             if time.unix_ms() > 0 {\n\
                 return 1\n\
             }\n\
             return 0\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, Clock] {\n\
             io.print_int(monotonic_order())\n\
             io.print_int(wall_clock_valid())\n\
         }\n",
    );

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"1\n1\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn native_secure_random_returns_managed_bytes_and_closed_limits() {
    let project = TempProject::new("random");
    project.source(
        "import std.io\n\
         import std.random\n\
         \n\
         fn outcome(length: Int) -> Int effects [Random] {\n\
             return match random.secure_bytes(length) {\n\
                 Ok(_) => 0,\n\
                 Err(RandomError.Limit) => 1,\n\
                 Err(RandomError.Unavailable) => 2,\n\
             }\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, Random] {\n\
             io.print_int(outcome(0))\n\
             io.print_int(outcome(32))\n\
             io.print_int(outcome(-1))\n\
             io.print_int(outcome(67108865))\n\
         }\n",
    );

    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"0\n0\n1\n1\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn native_environment_lookup_is_exactly_allowlisted() {
    let project = TempProject::new("environment");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nenv = [\"APP_MODE\", \"MISSING_VALUE\"]\n",
    );
    project.source(
        "import std.io\n\
         import std.env\n\
         \n\
         fn classify(name: String) -> Int effects [Env] {\n\
             return match env.get(name) {\n\
                 Ok(Some(_)) => 1,\n\
                 Ok(None) => 2,\n\
                 Err(EnvError.Denied) => 3,\n\
             }\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, Env] {\n\
             io.print_int(classify(\"APP_MODE\"))\n\
             io.print_int(classify(\"MISSING_VALUE\"))\n\
             io.print_int(classify(\"SECRET\"))\n\
         }\n",
    );

    let run = project.command_with_env(
        &["run", "--allow", "env"],
        &[
            ("APP_MODE", "production"),
            ("SECRET", "must-not-be-visible"),
            ("SCATTO_GC_STRESS", "1"),
        ],
    );
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"1\n2\n3\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn native_environment_args_are_ordered_and_do_not_expose_the_internal_marker() {
    let project = TempProject::new("environment-args");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nargs = true\n",
    );
    project.source(
        "import std.array\n\
         import std.env\n\
         import std.io\n\
         \n\
         fn print_at(args: Array<String>, index: Int) -> Unit effects [Console] {\n\
             return match array.get(args, index) {\n\
                 Some(value) => io.print(value),\n\
                 None => io.print_int(-1),\n\
             }\n\
         }\n\
         \n\
         fn marker() -> Int effects [Env] {\n\
             return match env.get(\"SCATTO_ENV_ARGS_ALLOWED\") {\n\
                 Ok(Some(_)) => 1,\n\
                 Ok(None) => 2,\n\
                 Err(EnvError.Denied) => 3,\n\
             }\n\
         }\n\
         \n\
         fn main() -> Unit effects [Console, Env] {\n\
             let args = env.args()\n\
             io.print_int(array.len(args))\n\
             print_at(args, 0)\n\
             print_at(args, 1)\n\
             io.print_int(marker())\n\
         }\n",
    );

    let run = project.command(&["run", "--allow", "env", "--", "alpha", "héllo"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, "2\nalpha\nhéllo\n3\n".as_bytes());
    assert!(run.stderr.is_empty());

    let denied = project.command(&["run", "--", "alpha"]);
    assert_ne!(denied.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("operator did not grant `env`"),
        "{}",
        String::from_utf8_lossy(&denied.stderr)
    );
}

#[test]
fn environment_names_do_not_authorize_arguments() {
    let project = TempProject::new("environment-args-request");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nenv = [\"APP_MODE\"]\n",
    );
    project.source(
        "import std.env\n\
         \n\
         fn arguments() -> Array<String> effects [Env] {\n\
             return env.args()\n\
         }\n\
         \n\
         fn main() -> Unit effects [Env] {\n\
             let _args = arguments()\n\
         }\n",
    );

    let run = project.command(&["run", "--allow", "env"]);
    assert_ne!(run.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&run.stderr)
            .contains("calls `env.args()` but the manifest does not request process arguments"),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_authorized_environment_value_fails_before_launch() {
    use std::os::unix::ffi::OsStringExt;

    let project = TempProject::new("environment-non-utf8");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nenv = [\"BAD_ENV\"]\n",
    );
    project.source(
        "import std.env\n\
         \n\
         fn main() -> Unit effects [Env] {\n\
             let _value = env.get(\"BAD_ENV\")\n\
         }\n",
    );
    let bad = std::ffi::OsString::from_vec(vec![b'x', 0xff]);

    let run = project.command_with_os_env(&["run", "--allow", "env"], &[("BAD_ENV", bad)]);

    assert_eq!(run.status.code(), Some(70));
    assert!(run.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&run.stderr)
            .contains("authorized environment value must be valid UTF-8")
    );
}

#[test]
fn doctor_json_reports_stable_checks_without_mutating_the_cache() {
    let project = TempProject::new("doctor");
    project.source(HELLO);
    let cache = project.root.join("home/cache");
    std::fs::create_dir_all(&cache).unwrap();

    let archive = doctor_archive_fixture(&project);
    let doctor = project.command_with_runtime(&["doctor", "--json"], &archive);

    assert_eq!(
        doctor.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    assert!(doctor.stderr.is_empty());
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(report["schema"], 1);
    assert_eq!(report["overall"], "ok");
    assert_eq!(report["compiler"]["version"], "0.3.0");
    assert_eq!(report["compiler"]["abi"], "0.63.0");
    let checks = report["checks"].as_array().unwrap();
    let ids = checks
        .iter()
        .map(|check| check["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            "compiler.identity",
            "toolchain.runtime",
            "toolchain.linker",
            "toolchain.sdk",
            "state.cache",
            "project.manifest",
        ]
    );
    assert_eq!(checks[3]["status"], "unsupported");
    assert_eq!(checks[5]["status"], "ok");
    assert_eq!(
        std::fs::read_dir(&cache).unwrap().count(),
        0,
        "doctor must not create cache entries"
    );
    let repeated = project.command_with_runtime(&["doctor", "--json"], &archive);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(doctor.stdout, repeated.stdout);
}

#[test]
fn doctor_reports_a_missing_linker_as_an_error() {
    let project = TempProject::new("doctor-linker");
    project.source(HELLO);
    std::fs::create_dir_all(project.root.join("home/cache")).unwrap();
    let missing = project.root.join("missing-cc");

    let doctor =
        project.command_with_env(&["doctor", "--json"], &[("CC", missing.to_str().unwrap())]);

    assert_eq!(doctor.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(report["overall"], "error");
    let linker = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "toolchain.linker")
        .unwrap();
    assert_eq!(linker["status"], "error");
    assert!(linker["evidence"].as_str().unwrap().contains("missing-cc"));
}

#[test]
fn doctor_reports_an_invalid_cache_root_as_an_error() {
    let project = TempProject::new("doctor-cache");
    project.source(HELLO);
    std::fs::create_dir_all(project.root.join("home")).unwrap();
    std::fs::write(project.root.join("home/cache"), b"not-a-directory").unwrap();

    let doctor = project.command(&["doctor", "--json"]);

    assert_eq!(doctor.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(report["overall"], "error");
    let cache = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "state.cache")
        .unwrap();
    assert_eq!(cache["status"], "error");
}

#[test]
fn doctor_reports_a_missing_cache_root_as_a_non_failing_warning() {
    let project = TempProject::new("doctor-missing-cache");
    project.source(HELLO);
    std::fs::create_dir_all(project.root.join("home")).unwrap();

    let doctor = project.command(&["doctor", "--json"]);

    assert_eq!(
        doctor.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(report["overall"], "warning");
    let cache = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "state.cache")
        .unwrap();
    assert_eq!(cache["status"], "warning");
    assert!(!project.root.join("home/cache").exists());
}

#[test]
fn doctor_verbose_human_output_includes_evidence() {
    let project = TempProject::new("doctor-verbose");
    project.source(HELLO);
    std::fs::create_dir_all(project.root.join("home/cache")).unwrap();

    let archive = doctor_archive_fixture(&project);
    let doctor = project.command_with_runtime(&["doctor", "--verbose"], &archive);

    assert_eq!(
        doctor.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    assert!(doctor.stderr.is_empty());
    let text = String::from_utf8(doctor.stdout).unwrap();
    assert!(text.contains("doctor: ok"));
    assert!(text.contains("compiler.identity"));
    assert!(text.contains("evidence:"));
    assert!(text.contains("repair: none"));
}

#[test]
fn doctor_outside_a_project_reports_manifest_not_run() {
    let project = TempProject::new("doctor-no-project");
    std::fs::remove_file(project.root.join("scatto.toml")).unwrap();
    std::fs::create_dir_all(project.root.join("home/cache")).unwrap();

    let archive = doctor_archive_fixture(&project);
    let doctor = project.command_with_runtime(&["doctor", "--json"], &archive);

    assert_eq!(doctor.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(report["overall"], "ok");
    let manifest = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "project.manifest")
        .unwrap();
    assert_eq!(manifest["status"], "not_run");
}

fn doctor_archive_fixture(project: &TempProject) -> PathBuf {
    // The readability and hash checks don't link the archive. Keep the
    // fixture size independent of dependencies and build debug settings.
    let archive = project.root.join("libfixture.a");
    fs::write(&archive, b"!<arch>\n").expect("empty static archive fixture");
    archive
}

#[test]
fn doctor_warns_and_skips_hashing_an_oversized_runtime_archive() {
    let project = TempProject::new("doctor-large-runtime");
    project.source(HELLO);
    fs::create_dir_all(project.root.join("home/cache")).unwrap();
    let archive = doctor_archive_fixture(&project);
    fs::OpenOptions::new()
        .write(true)
        .open(&archive)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();

    let doctor = project.command_with_runtime(&["doctor", "--json"], &archive);
    assert_eq!(doctor.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(report["overall"], "warning");
    let runtime = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "toolchain.runtime")
        .unwrap();
    assert_eq!(runtime["status"], "warning");
    assert!(
        runtime["evidence"]
            .as_str()
            .unwrap()
            .contains("hash skipped above")
    );
}

#[test]
fn audit_json_is_deterministic_read_only_and_reports_incomplete_coverage() {
    let project = TempProject::new("audit");
    project.source(HELLO);
    let cache = project.root.join("home/cache");
    fs::create_dir_all(&cache).unwrap();

    let audit = project.command(&["audit", "--json"]);

    assert_eq!(
        audit.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&audit.stderr)
    );
    assert!(audit.stderr.is_empty());
    let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&report);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["rule_version"], 2);
    assert_eq!(report["offline"], true);
    assert_eq!(report["strict"], false);
    assert_eq!(report["overall"], "pass");
    assert_eq!(report["findings"].as_array().unwrap().len(), 0);
    assert_eq!(report["coverage"]["status"], "incomplete");
    assert_eq!(
        fs::read_dir(&cache).unwrap().count(),
        0,
        "audit must not create cache entries"
    );

    let repeated = project.command(&["audit", "--json"]);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(audit.stdout, repeated.stdout);
}

#[test]
fn audit_strict_fails_explicit_incomplete_coverage() {
    let project = TempProject::new("audit-strict");
    project.source(HELLO);

    let audit = project.command(&["audit", "--strict", "--json"]);

    assert_eq!(audit.status.code(), Some(1));
    assert!(audit.stderr.is_empty());
    let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&report);
    assert_eq!(report["strict"], true);
    assert_eq!(report["overall"], "fail");
    assert_eq!(report["coverage"]["status"], "incomplete");
}

#[test]
fn audit_reports_a_dependency_lock_missing() {
    let project = TempProject::new("audit-lock");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[dependencies]\n\"scatto-labs/math\" = \"^0.1.0\"\n",
    );
    project.source(HELLO);

    let audit = project.command(&["audit", "--json"]);

    assert_eq!(audit.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&report);
    assert_eq!(report["overall"], "fail");
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["rule"] == "lock.missing")
    );
}

#[test]
fn audit_rejects_a_malicious_registry_archive_offline() {
    let project = TempProject::new("audit-archive");
    project.source(HELLO);
    let registry = add_malicious_registry_package(&project.root, "unsafe", "0.1.0");
    let add = project.command_with_env(
        &["add", "scatto-labs/unsafe@0.1.0"],
        &[("SCATTO_REGISTRY", registry.to_str().unwrap())],
    );
    assert_eq!(
        add.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );

    let audit = project.command_with_env(
        &["audit", "--json"],
        &[("SCATTO_REGISTRY", registry.to_str().unwrap())],
    );

    assert_eq!(audit.status.code(), Some(1));
    assert!(audit.stderr.is_empty());
    let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&report);
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["rule"] == "registry.archive_unsafe")
    );
}

#[test]
fn audit_detects_cached_archive_hash_corruption_without_repairing_it() {
    let project = TempProject::new("audit-cache");
    project.source(HELLO);
    let registry = add_registry_package(
        &project.root,
        "math",
        "0.1.0",
        "fn answer() -> Int {\n    return 42\n}\n",
    );
    let registry_value = registry.to_str().unwrap();
    let add = project.command_with_env(
        &["add", "scatto-labs/math@0.1.0"],
        &[("SCATTO_REGISTRY", registry_value)],
    );
    assert_eq!(
        add.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    let fetch = project.command_with_env(&["fetch"], &[("SCATTO_REGISTRY", registry_value)]);
    assert_eq!(
        fetch.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&fetch.stderr)
    );

    let archives = project.root.join("home/packages/archives");
    let cached = fs::read_dir(&archives)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&cached, b"tampered").unwrap();

    let audit =
        project.command_with_env(&["audit", "--json"], &[("SCATTO_REGISTRY", registry_value)]);

    assert_eq!(audit.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&report);
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["rule"] == "cache.corrupt")
    );
    assert_eq!(fs::read(cached).unwrap(), b"tampered");
}

#[cfg(unix)]
#[test]
fn audit_rejects_a_permission_root_that_escapes_through_a_symlink() {
    use std::os::unix::fs::symlink;

    let project = TempProject::new("audit-permission-escape");
    project.source(HELLO);
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./shared\"]\n",
    );
    let outside = project
        .root
        .parent()
        .unwrap()
        .join(format!("outside-{}", std::process::id()));
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, project.root.join("shared")).unwrap();

    let audit = project.command(&["audit", "--json"]);

    assert_eq!(audit.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&audit.stdout).unwrap();
    validate_audit_schema(&report);
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["rule"] == "permissions.root_escape")
    );

    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn doc_json_builds_a_deterministic_public_api_index() {
    let project = TempProject::new("doc-json");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_LIBRARY);

    let doc = project.command(&["doc", "--json"]);

    assert_eq!(
        doc.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&doc.stderr)
    );
    assert!(doc.stderr.is_empty());
    let api: Value = serde_json::from_slice(&doc.stdout).unwrap();
    validate_public_api_schema(&api);
    assert_eq!(api["schema_version"], 1);
    assert_eq!(api["package"], "temp_project");
    assert_eq!(api["modules"][0]["path"], "lib");
    let module = &api["modules"][0];
    let function_names = module["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|function| function["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(function_names, ["identity", "show"]);
    let type_names = module["types"]
        .as_array()
        .unwrap()
        .iter()
        .map(|declaration| declaration["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(type_names, ["Greeting", "Status"]);
    let show = module["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|function| function["name"] == "show")
        .unwrap();
    assert_eq!(show["effects"], serde_json::json!(["Console"]));
    assert!(
        show["signature"]
            .as_str()
            .unwrap()
            .contains("effects [Console]")
    );
    assert_eq!(show["docs"], "Prints a value.");
    let identity = module["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|function| function["name"] == "identity")
        .unwrap();
    assert!(
        identity["signature"]
            .as_str()
            .unwrap()
            .contains("identity<T>")
    );
    let greeting = module["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|declaration| declaration["name"] == "Greeting")
        .unwrap();
    assert_eq!(greeting["private_fields_omitted"], 1);
    assert_eq!(greeting["fields"][0]["name"], "text");
    assert_eq!(greeting["fields"][0]["docs"], "Text content.");
    assert!(
        !api.to_string().contains("hidden()"),
        "private functions must not appear in the public API index"
    );

    let repeated = project.command(&["doc", "--json"]);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(doc.stdout, repeated.stdout);
}

#[test]
fn doc_markdown_and_html_escape_public_docs() {
    let project = TempProject::new("doc-render");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_LIBRARY);

    let markdown = project.command(&["doc"]);
    assert_eq!(markdown.status.code(), Some(0));
    assert!(markdown.stderr.is_empty());
    let markdown = String::from_utf8(markdown.stdout).unwrap();
    assert!(markdown.contains("# temp_project"));
    assert!(markdown.contains("<a id=\"temp-project-lib-struct-greeting\"></a>"));
    assert!(markdown.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!markdown.contains("<script>alert(1)</script>"));
    assert!(markdown.contains("Private fields omitted: 1"));
    assert!(!markdown.contains("hidden()"));

    let html = project.command(&["doc", "--format", "html"]);
    assert_eq!(html.status.code(), Some(0));
    assert!(html.stderr.is_empty());
    let html = String::from_utf8(html.stdout).unwrap();
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("#F97316"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)</script>"));
}

#[test]
fn doc_output_writes_reproducible_index_and_search_files() {
    let project = TempProject::new("doc-output");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_LIBRARY);
    let output = project.root.join("docs/api");

    let first = project.command(&[
        "doc",
        "--format",
        "markdown",
        "--output",
        output.to_str().unwrap(),
    ]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(first.stdout.is_empty());
    let index = fs::read(output.join("index.md")).unwrap();
    let search = fs::read(output.join("search.json")).unwrap();
    let search_value: Value = serde_json::from_slice(&search).unwrap();
    validate_doc_search_schema(&search_value);
    let text = String::from_utf8(index.clone()).unwrap();
    assert!(text.contains("[src/lib.sctt:"));
    assert!(text.contains("](<../../src/lib.sctt#L"));

    let second = project.command(&[
        "doc",
        "--format",
        "markdown",
        "--output",
        output.to_str().unwrap(),
    ]);
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(index, fs::read(output.join("index.md")).unwrap());
    assert_eq!(search, fs::read(output.join("search.json")).unwrap());

    let json_output = project.root.join("docs/json");
    let json = project.command(&[
        "doc",
        "--format",
        "json",
        "--output",
        json_output.to_str().unwrap(),
    ]);
    assert_eq!(json.status.code(), Some(0));
    let api: Value =
        serde_json::from_slice(&fs::read(json_output.join("index.json")).unwrap()).unwrap();
    validate_public_api_schema(&api);
}

#[cfg(unix)]
#[test]
fn doc_output_rejects_a_symlink_without_writing_through_it() {
    use std::os::unix::fs::symlink;

    let project = TempProject::new("doc-output-symlink");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_LIBRARY);
    let outside = project.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let output = project.root.join("docs-link");
    symlink(&outside, &output).unwrap();

    let doc = project.command(&[
        "doc",
        "--output",
        output.to_str().expect("temporary path is UTF-8"),
    ]);

    assert_eq!(doc.status.code(), Some(2));
    assert!(doc.stdout.is_empty());
    assert!(String::from_utf8_lossy(&doc.stderr).contains("not a real directory"));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn doc_check_reports_missing_public_documentation_advisories() {
    let project = TempProject::new("doc-check");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_CHECK_LIBRARY);
    project.write("docs/guide.md", "# Guide\n");

    let human = project.command(&["doc", "--check"]);
    assert_eq!(human.status.code(), Some(0));
    assert!(human.stderr.is_empty());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("missing documentation for function"));
    assert!(text.contains("missing_function"));
    assert!(text.contains("::field::unknown"));
    assert!(text.contains("::variant::Bad"));
    assert!(!text.contains("hidden"));
    assert!(text.contains("broken documentation reference `docs/missing.md`"));
    assert!(text.contains("8 public items, 5 documented, 3 missing, 1 broken, advisory"));
    assert!(text.contains("documentation check: warning"));

    let json = project.command(&["doc", "--check", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    assert!(json.stderr.is_empty());
    let report: Value = serde_json::from_slice(&json.stdout).unwrap();
    validate_doc_check_schema(&report);
    assert_eq!(report["status"], "warning");
    assert_eq!(report["strict"], false);
    assert_eq!(report["public_items"], 8);
    assert_eq!(report["documented"], 5);
    assert_eq!(report["missing"].as_array().unwrap().len(), 3);
    assert_eq!(report["broken_references"].as_array().unwrap().len(), 1);
    assert_eq!(report["broken_references"][0]["target"], "docs/missing.md");
    assert_eq!(report["coverage"]["broken_references"], "complete");

    let repeated = project.command(&["doc", "--check", "--json"]);
    assert_eq!(json.stdout, repeated.stdout);
}

#[test]
fn doc_check_strict_fails_for_missing_docs_and_passes_when_clean() {
    let project = TempProject::new("doc-check-strict");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_CHECK_LIBRARY);
    project.write("docs/guide.md", "# Guide\n");

    let strict = project.command(&["doc", "--check", "--strict", "--json"]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(strict.stderr.is_empty());
    let report: Value = serde_json::from_slice(&strict.stdout).unwrap();
    validate_doc_check_schema(&report);
    assert_eq!(report["status"], "fail");
    assert_eq!(report["strict"], true);

    project.write("src/lib.sctt", DOC_LIBRARY);
    let clean = project.command(&["doc", "--check", "--strict", "--json"]);
    assert_eq!(clean.status.code(), Some(0));
    assert!(clean.stderr.is_empty());
    let report: Value = serde_json::from_slice(&clean.stdout).unwrap();
    validate_doc_check_schema(&report);
    assert_eq!(report["status"], "pass");
    assert_eq!(report["missing"].as_array().unwrap().len(), 0);
    assert_eq!(report["public_items"], report["documented"]);
}

#[test]
fn doc_check_resolves_local_markdown_references_and_reports_broken_targets() {
    let project = TempProject::new("doc-check-references");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_REFERENCES_LIBRARY);
    project.write("docs/guide.md", "# Guide\n");
    project.write("docs/with space.md", "# Encoded\n");
    project.write("docs/root.md", "# Root\n");

    let human = project.command(&["doc", "--check"]);
    assert_eq!(human.status.code(), Some(0));
    assert!(human.stderr.is_empty());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("broken documentation reference `../docs/missing.md`"));
    assert!(text.contains("broken documentation reference `../../outside.md`"));
    assert!(!text.contains("example.com"));
    assert!(text.contains("1 public items, 1 documented, 0 missing, 2 broken, advisory"));

    let json = project.command(&["doc", "--check", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&json.stdout).unwrap();
    validate_doc_check_schema(&report);
    assert_eq!(report["status"], "warning");
    assert_eq!(report["broken_references"].as_array().unwrap().len(), 2);
    assert_eq!(
        report["broken_references"][0]["reason"],
        "reference target does not exist"
    );
    assert_eq!(
        report["broken_references"][1]["reason"],
        "reference escapes the project root"
    );

    let strict = project.command(&["doc", "--check", "--strict", "--json"]);
    assert_eq!(strict.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&strict.stdout).unwrap();
    validate_doc_check_schema(&report);
    assert_eq!(report["status"], "fail");
    assert_eq!(report["missing"].as_array().unwrap().len(), 0);
    assert_eq!(report["broken_references"].as_array().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn doc_check_rejects_a_reference_that_escapes_through_a_symlink() {
    use std::os::unix::fs::symlink;

    let project = TempProject::new("doc-check-reference-symlink");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    let outside = TempProject::new("doc-check-reference-outside");
    symlink(&outside.root, project.root.join("linked")).unwrap();
    project.write(
        "src/lib.sctt",
        "/// See [secret](../linked/missing.md).\npub fn references() -> Int {\n    return 1\n}\n",
    );

    let json = project.command(&["doc", "--check", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&json.stdout).unwrap();
    validate_doc_check_schema(&report);
    assert_eq!(
        report["broken_references"][0]["reason"],
        "reference resolves outside the project root"
    );
}

#[test]
fn doc_rejects_conflicting_or_invalid_options() {
    let project = TempProject::new("doc-invalid");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", DOC_LIBRARY);

    for args in [
        vec!["doc", "--json", "--format", "markdown"],
        vec!["doc", "--format", "pdf"],
        vec!["doc", "--output"],
        vec!["doc", "--check", "--format", "json"],
        vec!["doc", "--check", "--output", "docs"],
        vec!["doc", "--strict"],
    ] {
        let output = project.command(&args);
        assert_eq!(output.status.code(), Some(2), "args {args:?}");
        assert!(output.stdout.is_empty(), "args {args:?}");
        assert!(!output.stderr.is_empty(), "args {args:?}");
    }
}

#[test]
fn doc_json_reports_checked_source_errors_as_diagnostics() {
    let project = TempProject::new("doc-errors");
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
    );
    project.write("src/lib.sctt", "pub fn broken() -> Int {\n}\n");

    for args in [&["doc", "--json"][..], &["doc", "--check", "--json"][..]] {
        let doc = project.command(args);

        assert_eq!(doc.status.code(), Some(1), "args {args:?}");
        assert!(doc.stderr.is_empty(), "args {args:?}");
        let report: Value = serde_json::from_slice(&doc.stdout).unwrap();
        assert_eq!(report["success"], false, "args {args:?}");
        assert!(
            !report["diagnostics"].as_array().unwrap().is_empty(),
            "args {args:?}"
        );
    }
}

#[test]
fn cli_search_json_uses_the_live_registry_and_schema() {
    let output = scatto(&["cli", "search", "grant filesystem access", "--json"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_cli_search_schema(&report);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["scope"], "cli");
    assert_eq!(report["source"], "running_executable");
    assert_eq!(report["status"], "ok");
    let results = report["results"].as_array().unwrap();
    assert_eq!(results[0]["id"], "cli.run");
    assert_eq!(results[0]["usage"], "scatto run [OPTIONS] [ARGS]...");
    let arguments = results[0]["arguments"].as_array().unwrap();
    let allow = arguments
        .iter()
        .find(|argument| argument["long"] == "--allow")
        .unwrap();
    assert_eq!(allow["value_name"], "CAPABILITY");
    assert_eq!(allow["multiple"], true);
    assert!(
        arguments
            .iter()
            .any(|argument| argument["long"] == "--restricted")
    );

    let version = scatto(&["cli", "search", "show compiler version", "--json"]);
    assert_eq!(version.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&version.stdout).unwrap();
    assert_eq!(report["results"][0]["id"], "cli.root");
    let arguments = report["results"][0]["arguments"].as_array().unwrap();
    assert!(
        arguments
            .iter()
            .any(|argument| argument["long"] == "--version")
    );
    assert!(
        arguments
            .iter()
            .any(|argument| argument["long"] == "--json")
    );

    let repeated = scatto(&["cli", "search", "grant filesystem access", "--json"]);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(output.stdout, repeated.stdout);
}

#[test]
fn command_schema_json_reports_live_arguments_and_side_effects() {
    let output = scatto(&["schema", "run", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["scope"], "cli");
    assert_eq!(report["source"], "running_executable");
    assert_eq!(report["command"], "scatto run");
    assert_eq!(report["availability"], "available");
    let effects = report["side_effects"].as_array().unwrap();
    assert!(
        effects
            .iter()
            .any(|effect| effect.as_str() == Some("executes"))
    );
    let arguments = report["arguments"].as_array().unwrap();
    let allow = arguments
        .iter()
        .find(|argument| argument["long"] == "--allow")
        .unwrap();
    assert_eq!(allow["value_name"], "CAPABILITY");
    assert_eq!(allow["multiple"], true);

    let nested = scatto(&["schema", "cli", "search", "--json"]);
    assert_eq!(nested.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&nested.stdout).unwrap();
    assert_eq!(report["command"], "scatto cli search");
}

#[test]
fn command_schema_rejects_unknown_commands() {
    let output = scatto(&["schema", "not-a-command"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unknown command schema"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn explain_reports_stable_diagnostic_metadata_and_schema() {
    let human = scatto(&["explain", "E0001"]);
    assert_eq!(human.status.code(), Some(0));
    assert!(human.stderr.is_empty());
    assert_eq!(
        String::from_utf8(human.stdout).unwrap(),
        "E0001\ncondition: invalid UTF-8/token\nexpected repair: replace invalid input\n"
    );

    let output = scatto(&["explain", "E6003", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/explain.schema.json",
        &report,
        "diagnostic explanation",
    );
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["code"], "E6003");
    assert_eq!(report["condition"], "missing/invalid executable entry");
    assert_eq!(
        report["expected_repair"],
        "define one parameterless `fn main() -> Unit` in `src/main.sctt`"
    );

    let repeated = scatto(&["explain", "E6003", "--json"]);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(output.stdout, repeated.stdout);

    let schema_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/extensions/explain.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(schema_path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut invalid = report;
    invalid["unexpected"] = Value::Bool(true);
    assert!(!validator.is_valid(&invalid));
}

#[test]
fn explain_rejects_malformed_and_unknown_codes_without_json() {
    for code in [
        "E9999",
        "e0001",
        "E000",
        "E00001",
        "X0001",
        "E00A1",
        "\u{e9}0001",
    ] {
        let output = scatto(&["explain", code, "--json"]);
        assert_eq!(output.status.code(), Some(2), "code {code:?}");
        assert!(output.stdout.is_empty(), "code {code:?}");
        assert!(!output.stderr.is_empty(), "code {code:?}");
    }

    let unknown = scatto(&["explain", "E9999"]);
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("unknown diagnostic code"),
        "{}",
        String::from_utf8_lossy(&unknown.stderr)
    );

    for args in [vec!["explain"], vec!["explain", "E0001", "--unknown"]] {
        let output = scatto(&args);
        assert_eq!(output.status.code(), Some(2), "args {args:?}");
        assert!(output.stdout.is_empty(), "args {args:?}");
        assert!(!output.stderr.is_empty(), "args {args:?}");
    }

    let oversized = format!("E{}", "0".repeat(8_192));
    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["explain"])
        .arg(oversized)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.len() < 512);
    assert!(!String::from_utf8_lossy(&output.stderr).contains('0'));
}

#[test]
fn explain_runs_without_a_project_and_writes_nothing() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = target_root().join("tmp").join(format!(
        "cli-explain-read-only-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&directory).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["explain", "E2017", "--json"])
        .current_dir(&directory)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        fs::read_dir(&directory).unwrap().count(),
        0,
        "explain must not create project or index files"
    );
    fs::remove_dir(directory).unwrap();
}

#[test]
fn skills_show_and_markdown_export_share_versioned_bounded_guide() {
    let show = scatto(&["skills", "show"]);
    assert_eq!(show.status.code(), Some(0));
    assert!(show.stderr.is_empty());
    let guide = String::from_utf8(show.stdout.clone()).unwrap();
    assert!(guide.starts_with("# Scatto agent workflow guide v1\n"));
    assert!(guide.is_ascii());
    assert!(guide.len() <= 4_096);
    assert!(!guide.contains('\u{2192}'));
    for command in [
        "scatto cli search \"TASK\" --json --limit 10",
        "scatto schema COMMAND --json",
        "scatto inspect MODULE.SYMBOL --json",
        "scatto check --json",
        "scatto explain CODE",
        "scatto fix --safe --dry-run --json",
        "scatto test --affected --changed PATH --plan",
        "scatto test --affected --changed PATH",
        "scatto test\n",
    ] {
        assert!(guide.contains(command), "missing guide command {command:?}");
    }

    let exported = scatto(&["skills", "export", "--format", "markdown"]);
    assert_eq!(exported.status.code(), Some(0));
    assert!(exported.stderr.is_empty());
    assert_eq!(exported.stdout, show.stdout);

    for args in [
        vec!["skills"],
        vec!["skills", "show", "--unknown"],
        vec!["skills", "export"],
        vec!["skills", "export", "--format", "json"],
    ] {
        let output = scatto(&args);
        assert_eq!(output.status.code(), Some(2), "args {args:?}");
        assert!(output.stdout.is_empty(), "args {args:?}");
        assert!(!output.stderr.is_empty(), "args {args:?}");
    }
}

#[test]
fn skills_export_writes_only_the_explicit_output() {
    let project = TempProject::new("skills-output");
    let output = project.root.join("guide.md");
    fs::write(&output, b"old contents").unwrap();

    let exported = project.command(&[
        "skills",
        "export",
        "--format",
        "markdown",
        "--output",
        output.to_str().unwrap(),
    ]);
    assert_eq!(
        exported.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    assert!(exported.stdout.is_empty());
    assert!(exported.stderr.is_empty());
    let guide = fs::read_to_string(&output).unwrap();
    assert!(guide.starts_with("# Scatto agent workflow guide v1\n"));
    let leftovers = fs::read_dir(&project.root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".scatto-skills-")
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn skills_export_refuses_agents_markdown_and_parent_traversal() {
    let project = TempProject::new("skills-refuse");
    let agents = project.root.join("AGENTS.md");
    fs::write(&agents, b"owner instructions").unwrap();
    fs::create_dir(project.root.join("docs")).unwrap();

    for path in ["AGENTS.md", "agents.md", "docs/AGENTS.md"] {
        let output =
            project.command(&["skills", "export", "--format", "markdown", "--output", path]);
        assert_eq!(output.status.code(), Some(2), "path {path}");
        assert!(output.stdout.is_empty(), "path {path}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("AGENTS.md"),
            "path {path}"
        );
    }
    assert_eq!(fs::read(&agents).unwrap(), b"owner instructions");

    let directory = project.root.join("guide-directory");
    fs::create_dir(&directory).unwrap();
    let output = project.command(&[
        "skills",
        "export",
        "--format",
        "markdown",
        "--output",
        directory.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(directory.is_dir());

    fs::create_dir(project.root.join("nested")).unwrap();
    let traversal = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args([
            "skills",
            "export",
            "--format",
            "markdown",
            "--output",
            "../escaped.md",
        ])
        .current_dir(project.root.join("nested"))
        .output()
        .unwrap();
    assert_eq!(traversal.status.code(), Some(2));
    assert!(traversal.stdout.is_empty());
    assert!(!project.root.join("escaped.md").exists());
}

#[cfg(unix)]
#[test]
fn skills_export_refuses_a_symlink_destination() {
    use std::os::unix::fs::symlink;

    let project = TempProject::new("skills-symlink");
    let outside = project.root.join("outside.md");
    fs::write(&outside, b"outside contents").unwrap();
    let destination = project.root.join("guide-link.md");
    symlink(&outside, &destination).unwrap();

    let output = project.command(&[
        "skills",
        "export",
        "--format",
        "markdown",
        "--output",
        destination.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("symlink"));
    assert_eq!(fs::read(&outside).unwrap(), b"outside contents");
    assert!(
        fs::symlink_metadata(&destination)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn skills_show_and_stdout_export_do_not_write_implicitly() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = target_root().join("tmp").join(format!(
        "cli-skills-read-only-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&directory).unwrap();

    for args in [
        &["skills", "show"][..],
        &["skills", "export", "--format", "markdown"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(args)
            .current_dir(&directory)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "args {args:?}");
        assert!(output.stderr.is_empty(), "args {args:?}");
        assert_eq!(
            fs::read_dir(&directory).unwrap().count(),
            0,
            "args {args:?} must not write implicit project or index files"
        );
    }
    fs::remove_dir(directory).unwrap();
}

#[test]
fn cli_search_ranks_commands_deterministically_and_reports_no_match() {
    let tests = scatto(&["cli", "search", "run only affected tests", "--json"]);
    assert_eq!(tests.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&tests.stdout).unwrap();
    assert_eq!(report["results"][0]["id"], "cli.test");
    assert!(
        report["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|result| result["id"] == "cli.run")
    );

    let diagnostics = scatto(&["cli", "search", "diagnostica la toolchain", "--json"]);
    assert_eq!(diagnostics.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&diagnostics.stdout).unwrap();
    assert_eq!(report["results"][0]["id"], "cli.doctor");

    let no_match = scatto(&["cli", "search", "quantum teleport", "--json"]);
    assert_eq!(no_match.status.code(), Some(0));
    assert!(no_match.stderr.is_empty());
    let report: Value = serde_json::from_slice(&no_match.stdout).unwrap();
    assert_eq!(report["status"], "no_match");
    assert_eq!(report["results"].as_array().unwrap().len(), 0);
}

#[test]
fn cli_search_limit_and_query_validation_are_bounded() {
    let limited = scatto(&["cli", "search", "run", "--json", "--limit", "1"]);
    assert_eq!(limited.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&limited.stdout).unwrap();
    assert_eq!(report["results"].as_array().unwrap().len(), 1);
    assert_eq!(report["truncated"], true);

    for limit in ["0", "51", "invalid"] {
        let invalid = scatto(&["cli", "search", "run", "--limit", limit]);
        assert_eq!(invalid.status.code(), Some(2), "limit {limit}");
        assert!(invalid.stdout.is_empty());
        assert!(!invalid.stderr.is_empty());
    }

    let oversized = "x".repeat(4097);
    let invalid = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["cli", "search", &oversized])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("maximum is 4096"));
}

#[test]
fn unified_search_combines_live_commands_and_checked_public_api() {
    let project = TempProject::new("unified-search");
    project.source(
        "/// Builds a greeting for the supplied name.\npub fn build_greeting(name: String) -> String {\n    return name\n}\n\nfn main() -> Unit {}\n",
    );

    let output = project.command(&["search", "build a greeting", "--json", "--limit", "50"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["status"], "ok");
    assert!(!report["revision"].is_null());
    let results = report["results"].as_array().unwrap();
    let api = results
        .iter()
        .find(|result| result["id"] == "temp_project::main::fn::build_greeting")
        .unwrap();
    assert_eq!(api["kind"], "api");
    assert_eq!(api["availability"], "available");
    assert_eq!(api["version"], "0.1.0");
    assert_eq!(
        api["signature"],
        "pub fn build_greeting(name: String) -> String"
    );
    assert_eq!(api["summary"], "Builds a greeting for the supplied name.");
    assert_eq!(api["verified_fixture"], Value::Null);
    assert!(
        api["source_ref"]
            .as_str()
            .unwrap()
            .starts_with("src/main.sctt:")
    );
    assert!(
        results
            .iter()
            .any(|result| result["kind"] == "command" && result["id"] == "cli.build")
    );
    let docs = project.command(&["doc", "--json"]);
    assert_eq!(docs.status.code(), Some(0));
    let docs: Value = serde_json::from_slice(&docs.stdout).unwrap();
    assert_eq!(report["revision"], docs["revision"]);

    let repeated = project.command(&["search", "build a greeting", "--json", "--limit", "50"]);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(output.stdout, repeated.stdout);
}

#[test]
fn unified_search_and_ask_cite_only_matching_verified_recipes() {
    let project = TempProject::new("recipe-retrieval");
    let outside = project.root.join("outside");
    fs::create_dir(&outside).unwrap();

    for (query, id) in [
        ("command line arguments", "cli/arguments"),
        ("how do I make a CLI with arguments?", "cli/arguments"),
        (
            "come leggo gli argomenti da riga di comando?",
            "cli/arguments",
        ),
        ("leggi primo argomento", "cli/arguments"),
        ("gzip compression", "compress/gzip-round-trip"),
        (
            "comprimi e decomprimi gzip con limite",
            "compress/gzip-round-trip",
        ),
        ("atomic file write", "files/atomic-write"),
        (
            "scrivi e rileggi un file in modo atomico",
            "files/atomic-write",
        ),
        ("HTML CSS selectors", "html/css-select"),
        ("estrai link da html con selettori css", "html/css-select"),
        ("toml defaults", "config/toml-defaults"),
        (
            "valida toml e applica valori predefiniti",
            "config/toml-defaults",
        ),
        ("attesa con ritardo configurato", "task/configured-delay"),
        ("TASK/CONFIGURED-DELAY", "task/configured-delay"),
        ("ripulisci riga log", "text/cleanup"),
        ("typed json", "json/typed-round-trip"),
        ("json tipizzato", "json/typed-round-trip"),
        (
            "decodifica e codifica json tipizzato",
            "json/typed-round-trip",
        ),
        ("http timeout", "http/get-timeout"),
        ("invia una richiesta https con timeout", "http/get-timeout"),
        (
            "scrivi e interroga sqlite con parametri",
            "sqlite/parameterized-query",
        ),
        ("parameterized sqlite query", "sqlite/parameterized-query"),
        ("map insertion order", "map/insertion-order"),
        (
            "itera una mappa in ordine di inserimento",
            "map/insertion-order",
        ),
        ("sqlite commit rollback", "sqlite/transactions"),
        (
            "gestisci commit e rollback delle transazioni sqlite",
            "sqlite/transactions",
        ),
        ("task timeout", "task/deadline"),
        ("http typed json post", "http/post-json"),
        ("invia json tipizzato con post https", "http/post-json"),
        ("sqlite prepared statements", "sqlite/prepared-statements"),
        (
            "riusa statement preparati in sqlite",
            "sqlite/prepared-statements",
        ),
        ("task try join", "task/try-join"),
        ("unisci due task con errore", "task/try-join"),
        ("imposta una scadenza per un task", "task/deadline"),
    ] {
        let report = project.command_at(
            &outside,
            &["search", query, "--json", "--limit", "1"],
            runtime_archive(),
        );
        assert!(report.status.success());
        let report: Value = serde_json::from_slice(&report.stdout).unwrap();
        validate_unified_search_schema(&report);
        assert_eq!(report["revision"], Value::Null);

        let ask = project.command_at(&outside, &["ask", query], runtime_archive());
        assert!(ask.status.success());
        let ask = String::from_utf8(ask.stdout).unwrap();
        let result = &report["results"][0];
        if VERIFIED_RECIPE_TARGET {
            let shown = project.command_at(
                &outside,
                &["recipes", "show", id, "--json"],
                runtime_archive(),
            );
            assert!(shown.status.success());
            let shown: Value = serde_json::from_slice(&shown.stdout).unwrap();
            let recipe = &shown["recipes"][0];
            assert_eq!(report["status"], "ok");
            assert_eq!(result["id"], format!("recipe:{id}"), "query {query:?}");
            assert_eq!(result["kind"], "recipe");
            assert_eq!(result["availability"], "available");
            assert_eq!(result["version"], shown["compiler_version"]);
            for field in ["title", "source_ref", "effects"] {
                assert_eq!(result[field], recipe[field]);
            }
            assert_eq!(
                result["verified_fixture"],
                recipe["verification"]["fixture"]
            );
            assert!(ask.contains(&format!(
                "1. [recipe] {}",
                recipe["title"].as_str().unwrap()
            )));
            assert!(ask.contains(&format!("next: scatto recipes show {id}")));
            assert!(ask.contains(result["verified_fixture"].as_str().unwrap()));
        } else {
            assert_ne!(result["kind"], "recipe");
            assert!(!ask.contains("[recipe]"));
        }
    }

    for query in ["toml quasar", ""] {
        let report = project.command_at(
            &outside,
            &["search", query, "--json", "--limit", "50"],
            runtime_archive(),
        );
        assert!(report.status.success());
        let report: Value = serde_json::from_slice(&report.stdout).unwrap();
        validate_unified_search_schema(&report);
        assert!(
            report["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|result| result["kind"] != "recipe")
        );
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn unified_search_exposes_registered_diagnostic_with_schema_contract() {
    let project = TempProject::new("unified-search-diagnostics");
    let no_project_directory = project.root.join("outside-project");
    fs::create_dir(&no_project_directory).unwrap();
    let output = project.command_at(
        &no_project_directory,
        &["search", "E2017", "--json", "--limit", "50"],
        runtime_archive(),
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["status"], "ok");
    let results = report["results"].as_array().unwrap();
    let diagnostic = results
        .iter()
        .find(|result| result["id"] == "diagnostic:E2017")
        .unwrap();
    let spec = DIAGNOSTIC_REGISTRY
        .iter()
        .find(|spec| spec.code.as_str() == "E2017")
        .unwrap();
    assert_eq!(diagnostic["kind"], "diagnostic");
    assert_eq!(diagnostic["title"], "E2017");
    assert_eq!(diagnostic["summary"], spec.condition);
    assert_eq!(
        diagnostic["source_ref"],
        "docs/02-types-and-checks.md#diagnostic-registry-initial-codes-reserved"
    );
    assert_eq!(diagnostic["availability"], "available");
    assert_eq!(diagnostic["signature"], Value::Null);
    assert_eq!(diagnostic["effects"], serde_json::json!([]));
    assert_eq!(diagnostic["verified_fixture"], Value::Null);
    assert!(
        diagnostic["version"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    assert!(
        !report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| {
                warning
                    .as_str()
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("diagnostic")
            })
    );
    let mut invalid = report.clone();
    let invalid_diagnostic = invalid["results"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|result| result["id"] == "diagnostic:E2017")
        .unwrap();
    invalid_diagnostic["source_ref"] = Value::String("docs/old-diagnostic-table.md".to_owned());
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/search-result.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(schema_path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(!validator.is_valid(&invalid));
}

#[test]
fn unified_search_is_cli_only_without_a_project_and_returns_no_match() {
    let project = TempProject::new("unified-search-no-project");
    let no_project_directory = project.root.join("outside-project");
    fs::create_dir(&no_project_directory).unwrap();
    let output = project.command_at(
        &no_project_directory,
        &["search", "run a program", "--json"],
        runtime_archive(),
    );
    assert_eq!(output.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["revision"], Value::Null);
    assert_eq!(report["status"], "ok");
    assert!(
        report["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|result| result["kind"] == "command" && result["id"] == "cli.run")
    );
    assert!(
        report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning
                .as_str()
                .unwrap()
                .contains("not a Scatto project root"))
    );

    let no_match = project.command_at(
        &no_project_directory,
        &["search", "quasar winch", "--json"],
        runtime_archive(),
    );
    assert_eq!(no_match.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&no_match.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["status"], "no_match");
    assert!(report["results"].as_array().unwrap().is_empty());
}

#[test]
fn unified_search_marks_an_uncheckable_project_incomplete() {
    let project = TempProject::new("unified-search-invalid-project");
    project.source("pub fn broken( -> Int { }\n");
    let output = project.command(&["search", "run a program", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["status"], "incomplete");
    assert!(!report["revision"].is_null());
    assert!(
        report["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|result| result["kind"] == "command")
    );
}

#[test]
fn discovery_cites_the_checked_installed_dependency_in_cli_and_mcp() {
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::transport::TokioChildProcess;

    const QUERY: &str = "polar ledger";
    const DEPENDENCY: &str = "math::math.lib::fn::read_ledger";
    const PRIVATE: &str = "polar_secret_helper";
    const SOURCE_REF: &str = "package:scatto-labs/math@0.2.3/src/lib.sctt:2";
    let project = TempProject::new("discovery-installed-dependency");
    project.source("fn main() -> Unit {}\n");
    project.write(
        "src/math/local.sctt",
        "/// Local polar ledger.\npub fn ledger() -> Int {\n    return 17\n}\n",
    );
    let registry = add_registry_package_with_files(
        &project.root,
        "math",
        "0.2.3",
        "/// Decode a polar ledger.\npub fn read_ledger() -> Int {\n    return 42\n}\n\n\
         /// A polar ledger private helper.\nfn polar_secret_helper() -> Int {\n    return 0\n}\n",
        &[(
            "src/model/row.sctt",
            b"/// A polar ledger row.\npub struct LedgerRow {\n    pub amount: Int,\n}\n",
        )],
    );
    let registry_env = [("SCATTO_REGISTRY", registry.to_str().unwrap())];
    for args in [&["add", "scatto-labs/math@^0.2.0"][..], &["fetch"][..]] {
        let output = project.command_with_env(args, &registry_env);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    let check = project.command(&["check", "--json"]);
    assert!(check.status.success(), "{check:?}");
    let checked_report: Value = serde_json::from_slice(&check.stdout).unwrap();
    let revision = &checked_report["revision"];
    let search = project.command(&["search", QUERY, "--json"]);
    assert!(search.status.success(), "{search:?}");
    let report: Value = serde_json::from_slice(&search.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["status"], "ok");
    assert_eq!(&report["revision"], revision);
    let hits = report["results"].as_array().unwrap();
    let dependency = hits
        .iter()
        .find(|hit| hit["id"] == DEPENDENCY)
        .unwrap_or_else(|| panic!("missing locked dependency in {report}"));
    assert_eq!(dependency["kind"], "api");
    assert_eq!(dependency["signature"], "pub fn read_ledger() -> I64");
    assert_eq!(dependency["summary"], "Decode a polar ledger.");
    assert_eq!(dependency["version"], "0.2.3");
    assert_eq!(dependency["availability"], "available");
    assert_eq!(dependency["source_ref"], SOURCE_REF);
    let declaration = hits
        .iter()
        .find(|hit| hit["id"] == "math::math.model.row::struct::LedgerRow")
        .expect("public type in a nested package module");
    assert_eq!(declaration["version"], "0.2.3");
    assert_eq!(
        declaration["source_ref"],
        "package:scatto-labs/math@0.2.3/src/model/row.sctt:2"
    );
    let local = hits
        .iter()
        .find(|hit| hit["id"] == "temp_project::math.local::fn::ledger")
        .expect("local file in the same module namespace");
    assert_eq!(local["version"], "0.1.0");
    assert_eq!(local["source_ref"], "src/math/local.sctt:2");
    let private = project.command(&["search", PRIVATE, "--json"]);
    let private: Value = serde_json::from_slice(&private.stdout).unwrap();
    assert_eq!(private["status"], "no_match");

    let inspect = project.command(&["inspect", DEPENDENCY, "--json"]);
    assert!(inspect.status.success(), "{inspect:?}");
    let inspect: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(&inspect["revision"], revision);
    assert_eq!(inspect["symbol"]["id"], DEPENDENCY);
    let ask = project.command(&["ask", QUERY]);
    assert!(ask.status.success(), "{ask:?}");
    let ask = String::from_utf8(ask.stdout).unwrap();
    assert!(ask.contains(SOURCE_REF), "{ask}");
    assert!(
        ask.contains(&format!("scatto inspect {DEPENDENCY}")),
        "{ask}"
    );
    let doc = project.command(&["doc", "--json"]);
    assert!(doc.status.success(), "{doc:?}");
    let doc = String::from_utf8(doc.stdout).unwrap();
    assert!(doc.contains("math.local"), "{doc}");
    assert!(!doc.contains(DEPENDENCY), "{doc}");

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_scatto"));
        command
            .arg("mcp")
            .current_dir(&project.root)
            .env("SCATTO_HOME", project.root.join("home"))
            .env_remove("SCATTO_REGISTRY");
        let client = ().serve(TokioChildProcess::new(command).unwrap()).await.unwrap();
        let request = |name| {
            CallToolRequestParams::new(name).with_arguments(
                serde_json::from_value(serde_json::json!({"query": QUERY, "revision": revision}))
                    .unwrap(),
            )
        };
        let search = client.call_tool(request("scatto_search")).await.unwrap();
        assert_eq!(search.is_error, Some(false), "{search:?}");
        assert_eq!(search.structured_content.as_ref().unwrap(), &report);
        let answer = client.call_tool(request("scatto_ask")).await.unwrap();
        assert_eq!(answer.is_error, Some(false), "{answer:?}");
        assert_eq!(answer.structured_content.unwrap()["answer"], ask);

        let removed = project.command(&["remove", "scatto-labs/math"]);
        assert!(removed.status.success(), "{removed:?}");
        for tool in ["scatto_search", "scatto_ask"] {
            let stale = client.call_tool(request(tool)).await.unwrap();
            assert_eq!(stale.is_error, Some(true), "{stale:?}");
            assert!(format!("{stale:?}").contains("stale revision"), "{stale:?}");
        }
        client.cancel().await.unwrap();
    });

    let search = project.command(&["search", QUERY, "--json"]);
    let after_remove: Value = serde_json::from_slice(&search.stdout).unwrap();
    assert_ne!(&after_remove["revision"], revision);
    assert!(
        after_remove["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|hit| hit["id"] != DEPENDENCY),
        "{after_remove}"
    );
}

#[test]
fn unified_search_leaves_unfetched_and_corrupt_package_cache_entries_alone() {
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::transport::TokioChildProcess;

    let project = TempProject::new("search-read-only-packages");
    project.source(HELLO);
    let registry = add_registry_package(
        &project.root,
        "math",
        "0.1.0",
        "pub fn answer() -> Int {\n    return 42\n}\n",
    );
    let registry_env = [("SCATTO_REGISTRY", registry.to_str().unwrap())];
    assert!(
        project
            .command_with_env(&["add", "scatto-labs/math@0.1.0"], &registry_env)
            .status
            .success()
    );
    let lock = scatto_package::Lockfile::load(&project.root).unwrap();
    let cache_root = project.root.join("home/packages");
    assert!(!cache_root.exists());

    let assert_incomplete = |reason: &str| {
        let search = project.command(&["search", "answer", "--json"]);
        assert!(search.status.success());
        let report: Value = serde_json::from_slice(&search.stdout).unwrap();
        validate_unified_search_schema(&report);
        assert_eq!(report["status"], "incomplete");
        assert_eq!(report["revision"], Value::Null);
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning.as_str().unwrap().contains(reason)),
            "{report}"
        );
        assert!(
            report["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|result| result["kind"] != "api")
        );
    };
    assert_incomplete("run `scatto fetch`");
    assert!(!cache_root.exists(), "search created the package cache");

    let fetch = project.command_with_env(&["fetch"], &registry_env);
    assert!(fetch.status.success(), "{:?}", fetch);
    let cache = scatto_package::PackageCache::open_read_only(&cache_root).unwrap();
    let installed = cache.inspect_locked(&lock.packages()[0]).unwrap();
    let source = installed.root().join("src/lib.sctt");
    let edited = b"pub fn answer() -> Int {\n    return 7\n}\n";
    fs::write(&source, edited).unwrap();

    assert_incomplete("tree digest does not match");
    let ask = project.command(&["ask", "answer"]);
    assert!(
        String::from_utf8(ask.stdout)
            .unwrap()
            .contains("status: incomplete")
    );
    let inspect = project.command(&["inspect", "math::math.lib::fn::answer", "--json"]);
    assert!(
        String::from_utf8(inspect.stderr)
            .unwrap()
            .contains("tree digest does not match")
    );
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_scatto"));
            command
                .arg("mcp")
                .current_dir(&project.root)
                .env("SCATTO_HOME", project.root.join("home"));
            let client = ().serve(TokioChildProcess::new(command).unwrap()).await.unwrap();
            for (name, args) in [
                ("scatto_check", serde_json::json!({})),
                (
                    "scatto_inspect_hole",
                    serde_json::json!({"hole": "missing"}),
                ),
            ] {
                let result = client
                    .call_tool(
                        CallToolRequestParams::new(name)
                            .with_arguments(serde_json::from_value(args).unwrap()),
                    )
                    .await
                    .unwrap();
                assert_eq!(result.is_error, Some(true), "{result:?}");
                assert!(
                    format!("{result:?}").contains("tree digest does not match"),
                    "{result:?}"
                );
            }
            client.cancel().await.unwrap();
        });
    assert_eq!(fs::read(&source).unwrap(), edited);

    let check = project.command(&["check", "--locked", "--offline"]);
    assert_eq!(check.status.code(), Some(3));
    assert!(
        !source.exists(),
        "check still evicts an invalid package tree"
    );
}

#[test]
fn unified_search_limit_and_query_bytes_are_bounded() {
    let project = TempProject::new("unified-search-bounds");
    project.source(
        "/// Builds a greeting for the supplied name.\npub fn build_greeting(name: String) -> String {\n    return name\n}\n\nfn main() -> Unit {}\n",
    );
    let limited = project.command(&["search", "build a greeting", "--json", "--limit", "1"]);
    assert_eq!(limited.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&limited.stdout).unwrap();
    validate_unified_search_schema(&report);
    assert_eq!(report["results"].as_array().unwrap().len(), 1);
    assert_eq!(report["truncated"], true);
    assert!(report["next_cursor"].as_str().is_some());

    for limit in ["0", "51", "invalid"] {
        let invalid = project.command(&["search", "build", "--limit", limit]);
        assert_eq!(invalid.status.code(), Some(2), "limit {limit}");
        assert!(invalid.stdout.is_empty());
    }

    let oversized = "é".repeat(2_049);
    let invalid = project.command(&["search", &oversized]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("maximum is 4096"));
}

#[test]
fn unified_search_cursor_pages_are_stable_and_context_bound() {
    let project = TempProject::new("unified-search-pagination");
    let source = "/// Build a greeting for a name.\npub fn build_greeting(name: String) -> String { return name }\n\
                  /// Build a greeting with a suffix.\npub fn build_greeting_with_suffix(name: String) -> String { return name }\n\
                  fn main() -> Unit {}\n";
    project.source(source);

    let full = project.command(&["search", "build greeting", "--json", "--limit", "50"]);
    assert_eq!(
        full.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&full.stderr)
    );
    let full: Value = serde_json::from_slice(&full.stdout).unwrap();
    validate_unified_search_schema(&full);
    let expected_ids = full["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|result| result["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(expected_ids.len() >= 2);

    let first = project.command(&["search", "build greeting", "--json", "--limit", "1"]);
    assert_eq!(first.status.code(), Some(0));
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    validate_unified_search_schema(&first);
    assert_eq!(first["truncated"], true);
    let first_cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let mut actual_ids = first["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|result| result["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let mut cursor = Some(first_cursor.clone());

    for _ in 0..50 {
        let Some(token) = cursor.take() else {
            break;
        };
        let page = project.command(&[
            "search",
            "build greeting",
            "--json",
            "--limit",
            "1",
            "--cursor",
            token.as_str(),
        ]);
        assert_eq!(
            page.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&page.stderr)
        );
        let page: Value = serde_json::from_slice(&page.stdout).unwrap();
        validate_unified_search_schema(&page);
        let results = page["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        actual_ids.push(results[0]["id"].as_str().unwrap().to_owned());
        cursor = page["next_cursor"].as_str().map(str::to_owned);
    }
    assert!(cursor.is_none(), "pagination did not reach the final page");
    assert_eq!(actual_ids, expected_ids);
    assert!(first_cursor.starts_with("v1.1."));
    let tampered_cursor = first_cursor.replacen("v1.1.", "v1.2.", 1);

    for args in [
        vec![
            "search",
            "different query",
            "--json",
            "--limit",
            "1",
            "--cursor",
            first_cursor.as_str(),
        ],
        vec![
            "search",
            "build greeting",
            "--json",
            "--limit",
            "1",
            "--cursor",
            tampered_cursor.as_str(),
        ],
        vec![
            "search",
            "build greeting",
            "--json",
            "--limit",
            "2",
            "--cursor",
            first_cursor.as_str(),
        ],
        vec![
            "search",
            "build greeting",
            "--json",
            "--limit",
            "1",
            "--cursor",
            "invalid",
        ],
    ] {
        let invalid = project.command(&args);
        assert_eq!(invalid.status.code(), Some(2));
        assert!(invalid.stdout.is_empty());
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("search cursor"));
    }

    let without_json = project.command(&[
        "search",
        "build greeting",
        "--limit",
        "1",
        "--cursor",
        first_cursor.as_str(),
    ]);
    assert_eq!(without_json.status.code(), Some(2));
    assert!(without_json.stdout.is_empty());

    project.source(&format!("{source}\n// revision changed\n"));
    let stale = project.command(&[
        "search",
        "build greeting",
        "--json",
        "--limit",
        "1",
        "--cursor",
        first_cursor.as_str(),
    ]);
    assert_eq!(stale.status.code(), Some(2));
    assert!(stale.stdout.is_empty());
}

#[test]
fn unified_search_passes_the_60_query_relevance_gate() {
    #[derive(serde::Deserialize)]
    struct Case {
        split: String,
        query: String,
        expected_id: String,
        expected_kind: String,
    }

    let project = TempProject::new("search-relevance-gate");
    project.source(
        "/// Parse configuration text and return settings.\npub fn parse_config(_input: String) -> Int { return 1 }\n\
         /// Serialize packet bytes to wire format.\npub fn encode_packet(_input: Int) -> Int { return 2 }\n\
         /// Decode wire bytes into packet fields.\npub fn decode_packet(_input: Int) -> Int { return 3 }\n\
         /// Calculate exponential backoff wait time.\npub fn retry_delay(_input: Int) -> Int { return 4 }\n\
         /// Validate a hostname before connecting.\npub fn validate_hostname(_input: Int) -> Int { return 5 }\n\
         /// Hash a password with salt.\npub fn hash_password(_input: Int) -> Int { return 6 }\n\
         /// Compare semantic version components.\npub fn compare_versions(_input: Int) -> Int { return 7 }\n\
         /// Retry an operation after temporary failure.\npub fn retry_operation(_input: Int) -> Int { return 8 }\n\
         /// Convert timestamp to UTC date.\npub fn utc_timestamp(_input: Int) -> Int { return 9 }\n\
         /// Parse request headers.\npub fn parse_headers(_input: Int) -> Int { return 10 }\n\
         /// Redact secret token from logs.\npub fn redact_token(_input: Int) -> Int { return 11 }\n\
         /// Truncate message to safe display width.\npub fn truncate_message(_input: Int) -> Int { return 12 }\n\
         /// Normalize a filesystem path.\npub fn normalize_path(_input: Int) -> Int { return 13 }\n\
         /// Cache eviction mode and expiration policy.\npub type CachePolicy = distinct Int\n\
         /// Queue policy for bounded concurrent work.\npub type QueuePolicy = distinct Int\n\
         fn main() -> Unit {}\n",
    );

    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/search-relevance-60.json"))
        .expect("60-query relevance fixture is valid JSON");
    assert_eq!(cases.len(), 60);
    let development = cases
        .iter()
        .filter(|case| case.split == "development")
        .count();
    let heldout = cases.iter().filter(|case| case.split == "heldout").count();
    assert_eq!((development, heldout), (15, 45));

    let mut correct = 0;
    let mut heldout_correct = 0;
    let mut heldout_total = 0;
    let mut group_counts = std::collections::BTreeMap::<String, (usize, usize)>::new();
    let mut failures = Vec::new();
    for case in &cases {
        let group = format!("{}/{}", case.split, case.expected_kind);
        let counts = group_counts.entry(group).or_default();
        counts.1 += 1;
        let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(["search", &case.query, "--json", "--limit", "50"])
            .current_dir(&project.root)
            .output()
            .expect("scatto search starts");
        assert_eq!(
            output.status.code(),
            Some(0),
            "query {:?}: {}",
            case.query,
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).expect("search JSON parses");
        validate_unified_search_schema(&report);
        let top = report["results"].as_array().unwrap().first();
        let matched = top.is_some_and(|item| {
            item["id"] == case.expected_id && item["kind"] == case.expected_kind
        });
        if matched {
            correct += 1;
            counts.0 += 1;
            if case.split == "heldout" {
                heldout_correct += 1;
            }
        } else {
            failures.push(format!(
                "{} query {:?}: expected {} [{}], got {}",
                case.split,
                case.query,
                case.expected_id,
                case.expected_kind,
                top.map(|item| format!("{} [{}]", item["id"], item["kind"]))
                    .unwrap_or_else(|| "no result".to_owned())
            ));
        }
        if case.split == "heldout" {
            heldout_total += 1;
        }
    }

    assert!(
        correct >= 54
            && heldout_correct >= 41
            && group_counts
                .iter()
                .filter(|(group, _)| group.starts_with("heldout/"))
                .all(|(_, (matched, total))| matched * 100 >= total * 80),
        "relevance gate requires >=90% overall, >=90% heldout, and >=80% for each heldout source kind; got {correct}/60 overall, {heldout_correct}/{heldout_total} heldout, groups {group_counts:?}. Failures:\n{}",
        failures.join("\n")
    );
    println!(
        "relevance counts: overall {correct}/60, heldout {heldout_correct}/{heldout_total}, groups {group_counts:?}"
    );
}

#[test]
fn ask_lists_verified_command_matches_with_a_schema_follow_up() {
    let output = scatto(&["ask", "grant filesystem access"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("ask: verified local evidence\nstatus: ok\nmatches:\n"));
    assert!(stdout.contains("[command] scatto run"));
    assert!(stdout.contains("source: cli:cli.run"));
    assert!(stdout.contains("next: scatto schema run"));
}

#[test]
fn ask_lists_verified_diagnostic_matches_with_an_explain_follow_up() {
    let project = TempProject::new("ask-diagnostic");
    let no_project_directory = project.root.join("outside-project");
    fs::create_dir(&no_project_directory).unwrap();

    let output = project.command_at(&no_project_directory, &["ask", "E2017"], runtime_archive());
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("[diagnostic] E2017"));
    assert!(stdout.contains(
        "source: docs/02-types-and-checks.md#diagnostic-registry-initial-codes-reserved"
    ));
    assert!(stdout.contains("next: scatto explain E2017"));
}

#[test]
fn ask_lists_verified_public_api_matches_with_an_inspect_follow_up() {
    let project = TempProject::new("ask-api");
    project.source(
        "/// Builds a greeting for the supplied name.\npub fn build_greeting(name: String) -> String {\n    return name\n}\n\nfn main() -> Unit {}\n",
    );
    let mut before = fs::read_dir(&project.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    before.sort();

    let output = project.command(&["ask", "main::build_greeting"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("[api] main::build_greeting"));
    assert!(stdout.contains("summary: Builds a greeting for the supplied name."));
    assert!(stdout.contains("source: src/main.sctt:2"));
    assert!(stdout.contains("next: scatto inspect temp_project::main::fn::build_greeting"));
    let mut after = fs::read_dir(&project.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    after.sort();
    assert_eq!(
        before, after,
        "ask must not create project artifacts when indexing public APIs"
    );
}

#[test]
fn ask_reports_no_verified_answer_and_is_deterministic() {
    let output = scatto(&["ask", "quasar winch \u{1b}[31m"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("ask: no verified answer\nstatus: no_match\n"));
    assert!(stdout.contains("related matches: none"));
    assert!(stdout.contains("warnings:"));
    assert!(!stdout.contains('\u{1b}'));

    let repeated = scatto(&["ask", "quasar winch \u{1b}[31m"]);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(output.stdout, repeated.stdout);
}

#[test]
fn ask_query_bounds_and_no_project_are_read_only() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = target_root()
        .join("tmp")
        .join(format!("cli-ask-read-only-{}-{unique}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["ask", "run a program"])
        .current_dir(&directory)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("[command] scatto run"));
    assert!(stdout.contains("not a Scatto project root"));
    assert_eq!(
        fs::read_dir(&directory).unwrap().count(),
        0,
        "ask must not create project, index or cache files"
    );

    let accepted = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .arg("ask")
        .arg("é".repeat(2_048))
        .current_dir(&directory)
        .output()
        .unwrap();
    assert_eq!(accepted.status.code(), Some(0));
    assert!(!accepted.stdout.is_empty());
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);

    let oversized = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .arg("ask")
        .arg("é".repeat(2_049))
        .current_dir(&directory)
        .output()
        .unwrap();
    assert_eq!(oversized.status.code(), Some(2));
    assert!(oversized.stdout.is_empty());
    assert!(String::from_utf8_lossy(&oversized.stderr).contains("maximum is 4096"));
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);

    for args in [&["ask"][..], &["ask", "run", "--json"][..]] {
        let invalid = Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(args)
            .current_dir(&directory)
            .output()
            .unwrap();
        assert_eq!(invalid.status.code(), Some(2), "args {args:?}");
        assert!(invalid.stdout.is_empty(), "args {args:?}");
    }
    fs::remove_dir(directory).unwrap();
}

fn validate_unified_search_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/search-result.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "unified search report does not match schema: {value:#}"
    );
}

fn validate_cli_search_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/cli-search.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    validator.validate(value).unwrap();
}

fn validate_diagnostics_v2_schema(value: &Value) {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/diagnostics-v2.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "diagnostics v2 report does not match schema: {value:#}"
    );
}

fn validate_inspect_hole_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/inspect-hole.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "inspect-hole report does not match schema: {value:#}"
    );
}

fn validate_context_schema(value: &Value) {
    validate_schema("../../schemas/context.schema.json", value, "context");
}

fn validate_inspect_symbol_schema(value: &Value) {
    validate_schema("../../schemas/inspect.schema.json", value, "inspect");
}

fn validate_references_schema(value: &Value) {
    validate_schema("../../schemas/references.schema.json", value, "references");
}

fn validate_impact_schema(value: &Value) {
    validate_schema("../../schemas/impact.schema.json", value, "impact");
}

fn validate_schema(relative_schema: &str, value: &Value, label: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative_schema);
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "{label} report does not match schema: {value:#}"
    );
}

fn validate_audit_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/audit-report.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "audit report does not match schema: {value:#}"
    );
}

fn validate_doctor_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/doctor-report.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "doctor report does not match schema: {value:#}"
    );
}

fn validate_public_api_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/public-api.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "public API index does not match schema: {value:#}"
    );
}

fn validate_doc_search_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/doc-search.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "documentation search index does not match schema: {value:#}"
    );
}

fn validate_doc_check_schema(value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/doc-check.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(value),
        "documentation check report does not match schema: {value:#}"
    );
}

#[test]
fn go_importer_artifact_schemas_accept_the_v2_migration_contract() {
    let hash = "a".repeat(64);
    let manifest = serde_json::json!({
        "schema": 1,
        "source_language": "go",
        "importer": {"name": "scatto-go-importer", "version": "0.11.0", "protocol": 2},
        "snapshot_hash": hash,
        "modules": [{"path": "go.mod", "module_path": "example.test/app", "go_version": "1.26", "sha256": "b".repeat(64)}],
        "license_files": [{"path": "LICENSE", "sha256": "c".repeat(64)}]
    });
    validate_schema(
        "../../schemas/extensions/go-importer-manifest.schema.json",
        &manifest,
        "Go importer manifest",
    );

    let inventory = serde_json::json!({
        "schema": 1,
        "snapshot_hash": hash,
        "analysis": "go_syntax_only",
        "files": [{
            "path": "main.go",
            "sha256": "d".repeat(64),
            "package": "main",
            "test": false,
            "generated": false,
            "build_constraints": ["go:build darwin"],
            "imports": [{"path": "unsafe"}],
            "declarations": [{
                "name": "Run", "kind": "function", "exported": true,
                "start_byte": 20, "end_byte": 50, "signature": "func()"
            }],
            "has_unsafe": true,
            "uses_cgo": false
        }],
        "special_files": [{"path": "native.c", "kind": "c_source", "sha256": "e".repeat(64)}],
        "diagnostics": [{"path": "bad.go", "kind": "parse_error", "message": "unexpected token"}]
    });
    validate_schema(
        "../../schemas/extensions/go-importer-inventory.schema.json",
        &inventory,
        "Go importer inventory",
    );

    let migration_ir = serde_json::json!({
        "schema": 1,
        "snapshot_hash": hash,
        "analysis": "partial_go_types_v1",
        "go_toolchain": "go1.26.1",
        "resolved_packages": 1,
        "blocked_packages": 0,
        "rewrite_candidates": 1,
        "conversion_order": ["example.test/app"],
        "packages": [{
            "import_path": "example.test/app",
            "directory": "",
            "name": "legacy",
            "status": "resolved",
            "reasons": [],
            "diagnostics": [],
            "depends_on": [],
            "symbols": [{
                "id": "adult.go#function:IsAdult@13",
                "source_path": "adult.go",
                "kind": "function",
                "name": "IsAdult",
                "exported": true,
                "start_byte": 13,
                "end_byte": 65,
                "status": "rewrite_candidate",
                "go_type": "func(age int64) bool",
                "rewrite_candidate": {
                "rule_id": "GO-008",
                    "target_name": "is_adult",
                    "target_source": "pub fn is_adult(age: Int) -> Bool {\n    return age >= 18\n}"
                }
            }]
        }]
    });
    validate_schema(
        "../../schemas/extensions/go-importer-migration-ir.schema.json",
        &migration_ir,
        "Go migration IR",
    );

    let summary = serde_json::json!({
        "schema": 2,
        "status": "scanned",
        "snapshot_hash": hash,
        "files": 1,
        "symbols": 1,
        "blocked_files": 0,
        "resolved_packages": 1,
        "blocked_packages": 0,
        "rewrite_candidates": 1
    });
    validate_schema(
        "../../schemas/extensions/go-importer-summary.schema.json",
        &summary,
        "Go importer summary",
    );
}

#[test]
fn rewrite_scan_schema_reports_output_and_helper_effects() {
    let output = scatto(&["schema", "rewrite", "scan", "--json"]);
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).expect("command schema JSON");
    assert_eq!(value["command"], "scatto rewrite scan");
    assert!(
        value["side_effects"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("writes_artifacts"))
    );
    assert!(
        value["side_effects"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("executes_importer"))
    );
    let args = value["arguments"].as_array().expect("command args");
    assert!(args.iter().any(|arg| arg["name"] == "source"));
    assert!(args.iter().any(|arg| arg["long"] == "--from"));
    assert!(args.iter().any(|arg| arg["long"] == "--out"));
}

#[test]
fn rewrite_plan_cli_reads_the_three_artifacts_and_emits_the_versioned_plan() {
    let root = target_root().join("tmp").join(format!(
        "go-plan-cli-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let hash = "a".repeat(64);
    fs::write(root.join("manifest.json"), serde_json::to_vec(&serde_json::json!({
        "schema":1, "source_language":"go", "importer":{"name":"scatto-go-importer", "version":"0.11.0", "protocol":2},
        "snapshot_hash":hash, "modules":[{"path":"go.mod", "module_path":"example.test/leaf", "sha256":"b".repeat(64)}], "license_files":[]
    })).unwrap()).unwrap();
    fs::write(
        root.join("inventory.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema":1, "analysis":"go_syntax_only", "snapshot_hash":hash
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(root.join("migration-ir.json"), serde_json::to_vec(&serde_json::json!({
        "schema":1, "analysis":"partial_go_types_v1", "snapshot_hash":hash, "go_toolchain":"go1.26.1",
        "resolved_packages":1, "blocked_packages":0, "rewrite_candidates":1,
        "conversion_order":["example.test/leaf"],
        "packages":[{"import_path":"example.test/leaf", "directory":"", "name":"leaf", "status":"resolved", "reasons":[], "diagnostics":[], "depends_on":[], "symbols":[{"name":"Less", "source_path":"compare.go", "rewrite_candidate":{"rule_id":"GO-010", "target_name":"less", "target_source":"pub fn less(left: Int, right: Int) -> Bool { return left < right }"}}]}]
    })).unwrap()).unwrap();

    let output = scatto(&["rewrite", "plan", root.to_str().unwrap(), "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-migration-plan.schema.json",
        &report,
        "Go migration plan",
    );
    assert_eq!(report["conversion_order"][0], "example.test/leaf");
    assert_eq!(report["rewrite_candidates"].as_array().unwrap().len(), 1);
    assert_eq!(report["rewrite_candidates"][0]["rule_id"], "GO-010");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 3, "plan is read-only");
    fs::remove_dir_all(root).unwrap();
}

fn write_migration_report_fixture(root: &Path, inventory_hash: &str) {
    let hash = "a".repeat(64);
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("manifest.json"), serde_json::to_vec(&serde_json::json!({
        "schema":1, "source_language":"go", "importer":{"name":"scatto-go-importer", "protocol":2},
        "snapshot_hash":hash
    })).unwrap()).unwrap();
    fs::write(
        root.join("inventory.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema":1, "analysis":"go_syntax_only", "snapshot_hash":inventory_hash
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(root.join("migration-ir.json"), serde_json::to_vec(&serde_json::json!({
        "schema":1, "analysis":"partial_go_types_v1", "snapshot_hash":hash,
        "conversion_order":["example.test/app"],
        "packages":[{"import_path":"example.test/app", "directory":".", "name":"app", "status":"resolved", "reasons":[], "diagnostics":[], "depends_on":[], "symbols":[
            {"name":"Less", "source_path":"app.go", "status":"rewrite_candidate", "rewrite_candidate":{"rule_id":"GO-010", "target_name":"less", "target_source":"pub fn less(left: Int, right: Int) -> Bool { return left < right }"}},
            {"name":"Later", "source_path":"app.go", "status":"manual", "reason":"unsupported call"}
        ]}]
    })).unwrap()).unwrap();
}

#[test]
fn rewrite_report_cli_is_read_only_and_reports_symbol_reasons_and_candidates() {
    let root = target_root().join("tmp").join(format!(
        "go-report-cli-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    write_migration_report_fixture(&root, &"a".repeat(64));
    let output = scatto(&["rewrite", "report", root.to_str().unwrap(), "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-migration-report.schema.json",
        &report,
        "Go migration report",
    );
    assert_eq!(
        report["packages"][0]["symbols"][0]["rewrite_candidate"]["rule_id"],
        "GO-010"
    );
    assert_eq!(
        report["packages"][0]["symbols"][1]["reason"],
        "unsupported call"
    );
    assert_eq!(
        fs::read_dir(&root).unwrap().count(),
        3,
        "report must not write migration artifacts"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rewrite_report_cli_rejects_stale_snapshot_artifacts() {
    let root = target_root().join("tmp").join(format!(
        "go-report-stale-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    write_migration_report_fixture(&root, &"b".repeat(64));
    let output = scatto(&["rewrite", "report", root.to_str().unwrap(), "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("different source snapshots"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn go_conversion_report_schema_keeps_conversion_equivalence_unverified() {
    let report = serde_json::json!({
        "schema": 2,
        "status": "converted_candidate",
        "source_language": "go",
        "source_module": "example.test/app",
        "snapshot_hash": "a".repeat(64),
        "mode": "deterministic",
        "target_package": "go_migration",
        "type_checked": true,
        "equivalence": "unverified",
        "source_modified": false,
        "copied_license_files": ["LICENSE"],
        "converted_symbols": [
            {"source_path":"adult.go", "start_byte":12, "end_byte":55, "symbol":"IsAdult", "rule_id":"GO-008", "target_path":"src/converted.sctt", "target_start_byte":0, "target_end_byte":40, "target_name":"is_adult", "status":"type_checked_equivalence_unverified"},
            {"source_path":"compare.go", "start_byte":12, "end_byte":60, "symbol":"Less", "rule_id":"GO-010", "target_path":"src/converted.sctt", "target_start_byte":42, "target_end_byte":91, "target_name":"less", "status":"type_checked_equivalence_unverified"}
        ],
        "skipped_symbols": [{"source_path":"adult.go", "symbol":"Add", "status":"manual", "reason":"no deterministic rewrite rule matched"}],
        "limitations": ["behavior equivalence was not tested"]
    });
    validate_schema(
        "../../schemas/extensions/go-conversion-report.schema.json",
        &report,
        "Go conversion report",
    );
    assert_eq!(report["schema"], 2);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/extensions/go-conversion-report.schema.json");
    let schema: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let mut missing_target_span = report.clone();
    missing_target_span["converted_symbols"][0]
        .as_object_mut()
        .unwrap()
        .remove("target_end_byte");
    assert!(
        !jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&missing_target_span)
    );
    let mut overclaim = report;
    overclaim["equivalence"] = serde_json::json!("verified");
    assert!(
        !jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&overclaim)
    );
}

#[test]
fn go008_preview_source_is_accepted_by_the_scatto_checker() {
    let project = TempProject::new("go008-preview");
    project.source(
        "pub fn is_adult(age: Int) -> Bool {\n    return age >= 18\n}\n\nfn main() -> Unit {}\n",
    );

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert!(check.stdout.is_empty());
    assert!(check.stderr.is_empty());
}

#[test]
fn go010_convert_cli_writes_and_type_checks_integer_predicate_library() {
    let project = TempProject::new("go010-convert");
    let source_root = project.root.join("go");
    fs::create_dir(&source_root).unwrap();
    fs::write(
        source_root.join("go.mod"),
        "module example.test/app\n\ngo 1.26.1\n",
    )
    .unwrap();
    let go_source = "package app\n\nfunc Ready(value bool) bool { return value }\n\nfunc Complex(left, right, third, fourth bool) bool { return (left && !(right || !left)) || (third && fourth) }\n\nfunc AlwaysReady() bool { return true }\n\nfunc Identity(value int64) int64 { return value }\n\nfunc Less(left, right int64) bool { return left < right }\n";
    fs::write(source_root.join("app.go"), go_source).unwrap();
    fs::write(source_root.join("LICENSE"), "MIT\n").unwrap();

    let importer_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/scatto-go-importer");
    let importer = project.root.join(if cfg!(windows) {
        "scatto-go-importer.exe"
    } else {
        "scatto-go-importer"
    });
    let go_cache = target_root().join("tmp").join("go010-go-cache");
    fs::create_dir_all(&go_cache).unwrap();
    let build_importer = Command::new("go")
        .arg("build")
        .arg("-o")
        .arg(&importer)
        .arg(".")
        .current_dir(importer_dir)
        .env("GOCACHE", &go_cache)
        .output()
        .expect("Go must be available to build the integration-test importer");
    assert!(
        build_importer.status.success(),
        "Go importer build failed:\n{}",
        String::from_utf8_lossy(&build_importer.stderr)
    );

    let source = source_root.to_str().unwrap();
    let importer_path = importer.to_str().unwrap();
    let migration = project.root.join("migration");
    let migration_path = migration.to_str().unwrap();
    let scan = project.command_with_env(
        &[
            "rewrite",
            "scan",
            source,
            "--from",
            "go",
            "--out",
            migration_path,
        ],
        &[("SCATTO_GO_IMPORTER", importer_path)],
    );
    assert_eq!(
        scan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&scan.stderr)
    );
    let migration_ir: Value =
        serde_json::from_slice(&fs::read(migration.join("migration-ir.json")).unwrap()).unwrap();
    assert_eq!(
        migration_ir["packages"][0]["symbols"][0]["rewrite_candidate"]["rule_id"],
        "GO-009"
    );
    assert_eq!(
        migration_ir["packages"][0]["symbols"][1]["rewrite_candidate"]["rule_id"],
        "GO-009"
    );
    assert_eq!(
        migration_ir["packages"][0]["symbols"][2]["rewrite_candidate"]["rule_id"],
        "GO-011"
    );
    assert_eq!(
        migration_ir["packages"][0]["symbols"][3]["rewrite_candidate"]["rule_id"],
        "GO-012"
    );
    assert_eq!(
        migration_ir["packages"][0]["symbols"][4]["rewrite_candidate"]["rule_id"],
        "GO-010"
    );

    let output = project.root.join("converted");
    let output_path = output.to_str().unwrap();
    let convert = project.command_with_env(
        &[
            "rewrite",
            "convert",
            migration_path,
            "--module",
            "example.test/app",
            "--source",
            source,
            "--out",
            output_path,
            "--mode",
            "deterministic",
            "--json",
        ],
        &[("SCATTO_GO_IMPORTER", importer_path)],
    );
    assert_eq!(
        convert.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&convert.stderr)
    );
    let report: Value = serde_json::from_slice(&convert.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-conversion-report.schema.json",
        &report,
        "Go conversion report",
    );
    assert_eq!(report["type_checked"], true);
    assert_eq!(report["schema"], 2);
    assert_eq!(
        report["converted_symbols"]
            .as_array()
            .unwrap()
            .iter()
            .map(|symbol| symbol["rule_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["GO-009", "GO-009", "GO-011", "GO-012", "GO-010"]
    );
    assert_eq!(
        report["converted_symbols"][0]["target_path"],
        "src/converted.sctt"
    );
    let converted_source = fs::read(output.join("src/converted.sctt")).unwrap();
    assert_eq!(
        converted_source,
        b"pub fn ready(value: Bool) -> Bool {\n    return value\n}\n\npub fn complex(left: Bool, right: Bool, third: Bool, fourth: Bool) -> Bool {\n    return ((left && !(right || !left)) || (third && fourth))\n}\n\npub fn always_ready() -> Bool {\n    return true\n}\n\npub fn identity(value: Int) -> Int {\n    return value\n}\n\npub fn less(left: Int, right: Int) -> Bool {\n    return left < right\n}\n"
    );
    let mut previous_end = 0;
    for symbol in report["converted_symbols"].as_array().unwrap() {
        let start = symbol["target_start_byte"].as_u64().unwrap() as usize;
        let end = symbol["target_end_byte"].as_u64().unwrap() as usize;
        assert!(start >= previous_end && start < end && end <= converted_source.len());
        let mapped = std::str::from_utf8(&converted_source[start..end]).unwrap();
        let target_name = symbol["target_name"].as_str().unwrap();
        assert!(mapped.starts_with(&format!("pub fn {target_name}(")));
        assert!(!mapped.contains("\n\n"));
        previous_end = end;
    }
    assert_eq!(fs::read(output.join("LICENSE")).unwrap(), b"MIT\n");
    assert_eq!(
        fs::read(source_root.join("app.go")).unwrap(),
        go_source.as_bytes()
    );

    let check = project.command_at(&output, &["check"], runtime_archive());
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn go013_constant_int64_functions_convert_and_verify_at_signed_boundaries() {
    let project = TempProject::new("go013-constants");
    let source_root = project.root.join("go");
    fs::create_dir(&source_root).unwrap();
    fs::write(
        source_root.join("go.mod"),
        "module example.test/constants\n\ngo 1.26.1\n",
    )
    .unwrap();
    let go_source = "package constants\n\nconst named int64 = 64\n\nfunc Limit() int64 { return 64 }\nfunc Minimum() int64 { return -9223372036854775808 }\nfunc Maximum() int64 { return 9223372036854775807 }\nfunc Named() int64 { return named }\nfunc Arithmetic() int64 { return 40 + 2 }\nfunc Hexadecimal() int64 { return 0x2a }\nfunc UnaryPlus() int64 { return +42 }\nfunc WithParameter(value bool) int64 { return 64 }\n";
    fs::write(source_root.join("constants.go"), go_source).unwrap();
    fs::write(source_root.join("LICENSE"), "MIT\n").unwrap();

    let importer_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/scatto-go-importer");
    let importer = project.root.join(if cfg!(windows) {
        "scatto-go-importer.exe"
    } else {
        "scatto-go-importer"
    });
    let go_cache = target_root().join("tmp").join("go013-go-cache");
    fs::create_dir_all(&go_cache).unwrap();
    let build_importer = Command::new("go")
        .args(["build", "-o"])
        .arg(&importer)
        .arg(".")
        .current_dir(importer_dir)
        .env("GOCACHE", &go_cache)
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off")
        .output()
        .expect("Go must be available to build the fixture importer");
    assert!(
        build_importer.status.success(),
        "Go importer build failed:\n{}",
        String::from_utf8_lossy(&build_importer.stderr)
    );

    let source = source_root.to_str().unwrap();
    let importer_path = importer.to_str().unwrap();
    let migration = project.root.join("migration");
    let migration_path = migration.to_str().unwrap();
    let go_cache_path = go_cache.to_str().unwrap();
    let importer_env = [
        ("SCATTO_GO_IMPORTER", importer_path),
        ("GOCACHE", go_cache_path),
        ("GOTOOLCHAIN", "local"),
        ("GOPROXY", "off"),
        ("GOSUMDB", "off"),
    ];
    let scan = project.command_with_env(
        &[
            "rewrite",
            "scan",
            source,
            "--from",
            "go",
            "--out",
            migration_path,
        ],
        &importer_env,
    );
    assert_eq!(
        scan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&scan.stderr)
    );
    let ir: Value =
        serde_json::from_slice(&fs::read(migration.join("migration-ir.json")).unwrap()).unwrap();
    validate_schema(
        "../../schemas/extensions/go-importer-migration-ir.schema.json",
        &ir,
        "GO-002 migration IR",
    );
    assert_eq!(ir["rewrite_candidates"], 3);
    for symbol in ir["packages"][0]["symbols"].as_array().unwrap() {
        match symbol["name"].as_str().unwrap() {
            "Limit" | "Minimum" | "Maximum" => {
                assert_eq!(symbol["rewrite_candidate"]["rule_id"], "GO-013");
            }
            "Named" | "Arithmetic" | "Hexadecimal" | "UnaryPlus" | "WithParameter" => {
                assert_eq!(symbol["status"], "manual");
            }
            _ => {}
        }
    }

    let converted = project.root.join("converted");
    let converted_path = converted.to_str().unwrap();
    let convert = project.command_with_env(
        &[
            "rewrite",
            "convert",
            migration_path,
            "--module",
            "example.test/constants",
            "--source",
            source,
            "--out",
            converted_path,
            "--mode",
            "deterministic",
            "--json",
        ],
        &importer_env,
    );
    assert_eq!(
        convert.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&convert.stderr)
    );
    let conversion: Value = serde_json::from_slice(&convert.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-conversion-report.schema.json",
        &conversion,
        "GO-013 conversion report",
    );
    assert_eq!(
        conversion["converted_symbols"]
            .as_array()
            .unwrap()
            .iter()
            .map(|symbol| symbol["rule_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["GO-013", "GO-013", "GO-013"]
    );

    let converted_source = fs::read_to_string(converted.join("src/converted.sctt")).unwrap();
    assert!(converted_source.contains("pub fn limit() -> Int {\n    return 64\n}"));
    assert!(
        converted_source.contains("pub fn minimum() -> Int {\n    return -9223372036854775808\n}")
    );
    assert!(
        converted_source.contains("pub fn maximum() -> Int {\n    return 9223372036854775807\n}")
    );

    let host_path = std::env::var("PATH").expect("test runner PATH must be present");
    let verify_env = [
        ("SCATTO_GO_IMPORTER", importer_path),
        ("PATH", host_path.as_str()),
    ];
    let verify = project.command_with_env(
        &[
            "rewrite",
            "verify",
            migration_path,
            "--module",
            "example.test/constants",
            "--source",
            source,
            "--converted",
            converted_path,
            "--approve-execution",
            "--offline",
            "--json",
        ],
        &verify_env,
    );
    assert_eq!(
        verify.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&verify.stderr)
    );
    let report: Value = serde_json::from_slice(&verify.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &report,
        "GO-013 verification report",
    );
    assert_eq!(report["fixture_count"], 3);
    assert!(report["symbols"].as_array().unwrap().iter().all(|symbol| {
        symbol["rule_id"] == "GO-013"
            && symbol["status"] == "fixtures_passed"
            && symbol["cases"][0]["matched"] == true
    }));
    assert!(report["symbols"].as_array().unwrap().iter().any(|symbol| {
        symbol["symbol"] == "Minimum"
            && symbol["cases"][0]["source_result"] == i64::MIN
            && symbol["cases"][0]["target_result"] == i64::MIN
    }));
    assert!(report["symbols"].as_array().unwrap().iter().any(|symbol| {
        symbol["symbol"] == "Maximum"
            && symbol["cases"][0]["source_result"] == i64::MAX
            && symbol["cases"][0]["target_result"] == i64::MAX
    }));
}

#[test]
fn go002_closed_sentinel_errors_convert_to_a_tagged_result() {
    let project = TempProject::new("go002-sentinel");
    let source_root = project.root.join("go");
    fs::create_dir_all(&source_root).unwrap();
    fs::write(
        source_root.join("go.mod"),
        "module example.test/go002\n\ngo 1.26.1\n",
    )
    .unwrap();
    fs::write(
        source_root.join("validate.go"),
        "package validate\nimport \"errors\"\nvar errUnderage = errors.New(\"underage:\\nminimum é\")\nvar errAtMost = errors.New(\"at most\")\nvar errOver = errors.New(\"over\")\nvar errAtLeast = errors.New(\"at least\")\nvar errExactly = errors.New(\"exactly\")\nvar errNotExactly = errors.New(\"not exactly\")\nfunc ValidateLt(age int64) (int64, error) { if age < 18 { return 0, errUnderage }; return age, nil }\nfunc ValidateLe(age int64) (int64, error) { if age <= 18 { return 0, errAtMost }; return age, nil }\nfunc ValidateGt(age int64) (int64, error) { if age > 18 { return 0, errOver }; return age, nil }\nfunc ValidateGe(age int64) (int64, error) { if age >= 18 { return 0, errAtLeast }; return age, nil }\nfunc ValidateEq(age int64) (int64, error) { if age == 18 { return 0, errExactly }; return age, nil }\nfunc ValidateNe(age int64) (int64, error) { if age != 18 { return 0, errNotExactly }; return age, nil }\nfunc Wrapped(age int64) (int64, error) { if age < 18 { return 0, errors.New(\"wrapped\") }; return age, nil }\n",
    )
    .unwrap();

    let importer_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/scatto-go-importer");
    let importer = project.root.join(if cfg!(windows) {
        "scatto-go-importer.exe"
    } else {
        "scatto-go-importer"
    });
    let go_cache = std::env::var_os("GOCACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| target_root().join("tmp").join("go002-go-cache"));
    fs::create_dir_all(&go_cache).unwrap();
    let build_importer = Command::new("go")
        .args(["build", "-o"])
        .arg(&importer)
        .arg(".")
        .current_dir(importer_dir)
        .env("GOCACHE", &go_cache)
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off")
        .output()
        .expect("Go must be available to build the GO-002 integration importer");
    assert!(
        build_importer.status.success(),
        "Go importer build failed:\n{}",
        String::from_utf8_lossy(&build_importer.stderr)
    );

    let migration = project.root.join("migration");
    let source = source_root.to_str().unwrap();
    let migration_path = migration.to_str().unwrap();
    let importer_path = importer.to_str().unwrap();
    let go_cache_path = go_cache.to_str().unwrap();
    let host_path = std::env::var("PATH").expect("test runner PATH must be present");
    let importer_env = [
        ("SCATTO_GO_IMPORTER", importer_path),
        ("GOCACHE", go_cache_path),
        ("PATH", host_path.as_str()),
        ("GOTOOLCHAIN", "local"),
        ("GOPROXY", "off"),
        ("GOSUMDB", "off"),
    ];
    let scan = project.command_with_env(
        &[
            "rewrite",
            "scan",
            source,
            "--from",
            "go",
            "--out",
            migration_path,
        ],
        &importer_env,
    );
    assert_eq!(
        scan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&scan.stderr)
    );
    let ir: Value =
        serde_json::from_slice(&fs::read(migration.join("migration-ir.json")).unwrap()).unwrap();
    let symbols = ir["packages"][0]["symbols"].as_array().unwrap();
    let go002_symbols = [
        "ValidateLt",
        "ValidateLe",
        "ValidateGt",
        "ValidateGe",
        "ValidateEq",
        "ValidateNe",
    ];
    for symbol in go002_symbols {
        assert!(
            symbols.iter().any(|entry| {
                entry["name"] == symbol && entry["rewrite_candidate"]["rule_id"] == "GO-002"
            }),
            "workspace scan omitted GO-002 candidate {symbol}: {ir}"
        );
    }
    assert!(
        symbols
            .iter()
            .any(|symbol| { symbol["name"] == "Wrapped" && symbol["status"] == "manual" })
    );

    let plan = project.command(&["rewrite", "plan", migration_path, "--json"]);
    assert_eq!(
        plan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let plan: Value = serde_json::from_slice(&plan.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-migration-plan.schema.json",
        &plan,
        "GO-002 migration plan",
    );
    assert_eq!(plan["rewrite_candidates"].as_array().unwrap().len(), 6);

    let readiness = project.command(&["rewrite", "report", migration_path, "--json"]);
    assert_eq!(
        readiness.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&readiness.stderr)
    );
    let readiness: Value = serde_json::from_slice(&readiness.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-migration-report.schema.json",
        &readiness,
        "GO-002 migration report",
    );

    let converted = project.root.join("converted");
    let convert = project.command_with_env(
        &[
            "rewrite",
            "convert",
            migration_path,
            "--module",
            "example.test/go002",
            "--source",
            source,
            "--out",
            converted.to_str().unwrap(),
            "--mode",
            "deterministic",
            "--json",
        ],
        &importer_env,
    );
    assert_eq!(
        convert.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&convert.stderr)
    );
    let report: Value = serde_json::from_slice(&convert.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-conversion-report.schema.json",
        &report,
        "GO-002 conversion report",
    );
    assert_eq!(report["equivalence"], "unverified");
    assert_eq!(report["converted_symbols"].as_array().unwrap().len(), 6);
    assert!(
        report["converted_symbols"]
            .as_array()
            .unwrap()
            .iter()
            .all(|symbol| symbol["rule_id"] == "GO-002")
    );
    assert_eq!(report["skipped_symbols"][0]["symbol"], "Wrapped");
    let target = fs::read_to_string(converted.join("src/converted.sctt")).unwrap();
    assert!(
        target.contains("Result < Int, ValidateLtError >"),
        "{target}"
    );
    assert!(
        target.contains("ValidateLtError.ErrUnderage(\"underage:\\nminimum é\")"),
        "{target}"
    );
    assert!(
        target.contains("pub enum ValidateLtError {ErrUnderage(String),}"),
        "{target}"
    );

    let fixtures_path = project.root.join("go002-fixtures.json");
    let fixtures_document = serde_json::json!({
        "schema": 1,
        "fixtures": [
            {"symbol": "ValidateLt", "cases": [
                {"id": "negative", "inputs": [17], "expected": {"kind": "error", "tag": "ErrUnderage", "message": "underage:\nminimum é"}},
                {"id": "valid", "inputs": [22], "expected": {"kind": "ok", "value": 22}}
            ]},
            {"symbol": "ValidateLe", "cases": [{"id": "at-threshold", "inputs": [18], "expected": {"kind": "error", "tag": "ErrAtMost", "message": "at most"}}]},
            {"symbol": "ValidateGt", "cases": [{"id": "above", "inputs": [19], "expected": {"kind": "error", "tag": "ErrOver", "message": "over"}}]},
            {"symbol": "ValidateGe", "cases": [{"id": "equal", "inputs": [18], "expected": {"kind": "error", "tag": "ErrAtLeast", "message": "at least"}}]},
            {"symbol": "ValidateEq", "cases": [{"id": "equal", "inputs": [18], "expected": {"kind": "error", "tag": "ErrExactly", "message": "exactly"}}]},
            {"symbol": "ValidateNe", "cases": [{"id": "different", "inputs": [17], "expected": {"kind": "error", "tag": "ErrNotExactly", "message": "not exactly"}}]}
        ]
    });
    validate_schema(
        "../../schemas/extensions/go-verification-fixtures.schema.json",
        &fixtures_document,
        "GO-002 verification fixtures",
    );
    fs::write(
        &fixtures_path,
        serde_json::to_vec(&fixtures_document).unwrap(),
    )
    .unwrap();
    let verify = project.command_with_env(
        &[
            "rewrite",
            "verify",
            migration_path,
            "--module",
            "example.test/go002",
            "--source",
            source,
            "--converted",
            converted.to_str().unwrap(),
            "--approve-execution",
            "--offline",
            "--fixtures",
            fixtures_path.to_str().unwrap(),
            "--json",
        ],
        &importer_env,
    );
    assert_eq!(
        verify.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&verify.stdout),
        String::from_utf8_lossy(&verify.stderr)
    );
    let verification: Value = serde_json::from_slice(&verify.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &verification,
        "GO-002 verification report",
    );
    assert_eq!(verification["status"], "fixture_passed");
    let cases = verification["symbols"][0]["cases"].as_array().unwrap();
    assert_eq!(verification["symbols"].as_array().unwrap().len(), 6);
    assert_eq!(cases.len(), 7);
    assert!(cases.iter().all(|case| case["matched"] == true));
    assert!(cases.iter().any(|case| {
        case["source_result"] == serde_json::json!({"kind":"error", "tag":"ErrUnderage", "message":"underage:\nminimum é", "message_matches":true})
    }));
    assert!(cases.iter().any(|case| {
        case["source_result"] == serde_json::json!({"kind":"ok", "value":22})
            && case["kind"] == "custom"
    }));
    for (symbol, tag) in [
        ("ValidateLt", "ErrUnderage"),
        ("ValidateLe", "ErrAtMost"),
        ("ValidateGt", "ErrOver"),
        ("ValidateGe", "ErrAtLeast"),
        ("ValidateEq", "ErrExactly"),
        ("ValidateNe", "ErrNotExactly"),
    ] {
        assert!(
            verification["symbols"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| {
                    entry["symbol"] == symbol
                        && entry["cases"].as_array().unwrap().iter().any(|case| {
                            case["source_result"]["kind"] == "error"
                                && case["source_result"]["tag"] == tag
                                && case["matched"] == true
                        })
                }),
            "missing verified error fixture for {symbol} / {tag}"
        );
    }

    let mut invalid_fixtures = fixtures_document.clone();
    invalid_fixtures["fixtures"][0]["cases"][0]["expected"]["tag"] =
        serde_json::json!("ErrDifferent");
    let invalid_fixtures_path = project.root.join("go002-invalid-fixtures.json");
    fs::write(
        &invalid_fixtures_path,
        serde_json::to_vec(&invalid_fixtures).unwrap(),
    )
    .unwrap();
    let invalid_verify = project.command_with_env(
        &[
            "rewrite",
            "verify",
            migration_path,
            "--module",
            "example.test/go002",
            "--source",
            source,
            "--converted",
            converted.to_str().unwrap(),
            "--approve-execution",
            "--offline",
            "--fixtures",
            invalid_fixtures_path.to_str().unwrap(),
        ],
        &importer_env,
    );
    assert_eq!(
        invalid_verify.status.code(),
        Some(2),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&invalid_verify.stdout),
        String::from_utf8_lossy(&invalid_verify.stderr)
    );
    assert!(
        String::from_utf8_lossy(&invalid_verify.stderr)
            .contains("custom expected error must match the candidate sentinel tag and message")
    );
}

#[test]
fn go_workspace_scan_resolves_selected_local_modules_offline() {
    let project = TempProject::new("go-workspace-scan");
    let source_root = project.root.join("go");
    fs::create_dir_all(source_root.join("app")).unwrap();
    fs::create_dir_all(source_root.join("shared")).unwrap();
    fs::write(
        source_root.join("go.work"),
        "go 1.26.1\nuse (\n ./app\n ./shared\n)\n",
    )
    .unwrap();
    fs::write(
        source_root.join("app/go.mod"),
        "module example.test/app\n\ngo 1.26.1\nrequire example.test/shared v0.0.0\n",
    )
    .unwrap();
    fs::write(
        source_root.join("app/app.go"),
        "package app\nimport shared \"example.test/shared\"\nfunc Value() int64 { return shared.Value() }\nfunc Identity(value int64) int64 { return value }\n",
    )
    .unwrap();
    fs::write(
        source_root.join("shared/go.mod"),
        "module example.test/shared\n\ngo 1.26.1\n",
    )
    .unwrap();
    fs::write(
        source_root.join("shared/shared.go"),
        "package shared\nfunc Value() int64 { return 7 }\n",
    )
    .unwrap();

    let importer_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/scatto-go-importer");
    let importer = project.root.join(if cfg!(windows) {
        "scatto-go-importer.exe"
    } else {
        "scatto-go-importer"
    });
    let go_cache = target_root().join("tmp").join("go-workspace-cache");
    fs::create_dir_all(&go_cache).unwrap();
    let build_importer = Command::new("go")
        .args(["build", "-o"])
        .arg(&importer)
        .arg(".")
        .current_dir(importer_dir)
        .env("GOCACHE", go_cache)
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off")
        .output()
        .expect("Go must be available to build the workspace integration-test importer");
    assert!(
        build_importer.status.success(),
        "Go importer build failed:\n{}",
        String::from_utf8_lossy(&build_importer.stderr)
    );

    let migration = project.root.join("migration");
    let source = source_root.to_str().unwrap();
    let migration_path = migration.to_str().unwrap();
    let importer_path = importer.to_str().unwrap();
    let scan = project.command_with_env(
        &[
            "rewrite",
            "scan",
            source,
            "--from",
            "go",
            "--out",
            migration_path,
        ],
        &[
            ("SCATTO_GO_IMPORTER", importer_path),
            ("GOTOOLCHAIN", "local"),
            ("GOPROXY", "off"),
            ("GOSUMDB", "off"),
        ],
    );
    assert_eq!(
        scan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&scan.stderr)
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(migration.join("manifest.json")).unwrap()).unwrap();
    validate_schema(
        "../../schemas/extensions/go-importer-manifest.schema.json",
        &manifest,
        "Go workspace manifest",
    );
    let ir: Value =
        serde_json::from_slice(&fs::read(migration.join("migration-ir.json")).unwrap()).unwrap();
    validate_schema(
        "../../schemas/extensions/go-importer-migration-ir.schema.json",
        &ir,
        "Go workspace migration IR",
    );
    assert_eq!(ir["resolved_packages"], 2);
    assert_eq!(ir["blocked_packages"], 0);
    assert_eq!(
        ir["conversion_order"],
        serde_json::json!(["example.test/shared", "example.test/app"])
    );
    let inventory: Value =
        serde_json::from_slice(&fs::read(migration.join("inventory.json")).unwrap()).unwrap();
    validate_schema(
        "../../schemas/extensions/go-importer-inventory.schema.json",
        &inventory,
        "Go workspace inventory",
    );
    let workspace_files = inventory["special_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["path"] == "go.work" && file["kind"] == "go_workspace")
        .count();
    assert_eq!(workspace_files, 1);

    let plan = project.command(&["rewrite", "plan", migration_path, "--json"]);
    assert_eq!(
        plan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let plan: Value = serde_json::from_slice(&plan.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-migration-plan.schema.json",
        &plan,
        "Go workspace migration plan",
    );
    assert_eq!(
        plan["conversion_order"],
        serde_json::json!(["example.test/shared", "example.test/app"])
    );

    let report = project.command(&["rewrite", "report", migration_path, "--json"]);
    assert_eq!(
        report.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-migration-report.schema.json",
        &report,
        "Go workspace migration report",
    );

    let converted = project.root.join("converted");
    let convert = project.command_with_env(
        &[
            "rewrite",
            "convert",
            migration_path,
            "--module",
            "example.test/app",
            "--source",
            source,
            "--out",
            converted.to_str().unwrap(),
            "--mode",
            "deterministic",
            "--json",
        ],
        &[
            ("SCATTO_GO_IMPORTER", importer_path),
            ("GOTOOLCHAIN", "local"),
            ("GOPROXY", "off"),
            ("GOSUMDB", "off"),
        ],
    );
    assert_eq!(
        convert.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&convert.stderr)
    );
    let conversion: Value = serde_json::from_slice(&convert.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-conversion-report.schema.json",
        &conversion,
        "Go workspace conversion report",
    );
    assert_eq!(conversion["converted_symbols"].as_array().unwrap().len(), 1);
    assert!(converted.join("src/converted.sctt").is_file());

    let host_path = std::env::var("PATH").expect("test runner PATH must be present");
    let verify = project.command_with_env(
        &[
            "rewrite",
            "verify",
            migration_path,
            "--module",
            "example.test/app",
            "--source",
            source,
            "--converted",
            converted.to_str().unwrap(),
            "--approve-execution",
            "--offline",
            "--json",
        ],
        &[
            ("SCATTO_GO_IMPORTER", importer_path),
            ("GOTOOLCHAIN", "local"),
            ("GOPROXY", "off"),
            ("GOSUMDB", "off"),
            ("PATH", host_path.as_str()),
        ],
    );
    assert_eq!(
        verify.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&verify.stderr)
    );
    let verification: Value = serde_json::from_slice(&verify.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &verification,
        "Go workspace verification report",
    );
    assert_eq!(verification["status"], "fixture_passed");
    assert_eq!(verification["fixture_count"], 5);
    assert_eq!(verification["symbols"][0]["rule_id"], "GO-012");

    fs::write(
        source_root.join("go.work"),
        "go 1.26.1\n// snapshot revision\nuse (\n ./app\n ./shared\n)\n",
    )
    .unwrap();
    let revised_migration = project.root.join("migration-revised");
    let revised_scan = project.command_with_env(
        &[
            "rewrite",
            "scan",
            source,
            "--from",
            "go",
            "--out",
            revised_migration.to_str().unwrap(),
        ],
        &[
            ("SCATTO_GO_IMPORTER", importer_path),
            ("GOTOOLCHAIN", "local"),
            ("GOPROXY", "off"),
            ("GOSUMDB", "off"),
        ],
    );
    assert_eq!(
        revised_scan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&revised_scan.stderr)
    );
    let revised_manifest: Value =
        serde_json::from_slice(&fs::read(revised_migration.join("manifest.json")).unwrap())
            .unwrap();
    assert_ne!(manifest["snapshot_hash"], revised_manifest["snapshot_hash"]);
}

#[test]
fn rewrite_verify_compares_only_generated_pure_candidates_on_bounded_fixtures() {
    let project = TempProject::new("rewrite-verify");
    let source_root = project.root.join("go");
    fs::create_dir(&source_root).unwrap();
    fs::write(
        source_root.join("go.mod"),
        "module example.test/verify\n\ngo 1.26.1\n",
    )
    .unwrap();
    let go_source = "package verify\n\nfunc IsAdult(age int64) bool { return age >= 18 }\nfunc ready(value bool) bool { return value }\nfunc Complex(left, right, third, fourth bool) bool { return (left && !(right || !left)) || (third && fourth) }\nfunc AlwaysReady() bool { return true }\nfunc Identity(value int64) int64 { return value }\nfunc Less(left, right int64) bool { return left < right }\n";
    fs::write(source_root.join("verify.go"), go_source).unwrap();
    fs::write(source_root.join("LICENSE"), "MIT\n").unwrap();

    let importer_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/scatto-go-importer");
    let importer = project.root.join(if cfg!(windows) {
        "scatto-go-importer.exe"
    } else {
        "scatto-go-importer"
    });
    let go_cache = target_root().join("tmp").join("verify-go-cache");
    fs::create_dir_all(&go_cache).unwrap();
    let build_importer = Command::new("go")
        .arg("build")
        .arg("-o")
        .arg(&importer)
        .arg(".")
        .current_dir(importer_dir)
        .env("GOCACHE", &go_cache)
        .env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off")
        .output()
        .expect("Go must be available to build the fixture importer");
    assert!(
        build_importer.status.success(),
        "Go importer build failed:\n{}",
        String::from_utf8_lossy(&build_importer.stderr)
    );

    let source = source_root.to_str().unwrap();
    let importer_path = importer.to_str().unwrap();
    let migration = project.root.join("migration");
    let migration_path = migration.to_str().unwrap();
    let scan = project.command_with_env(
        &[
            "rewrite",
            "scan",
            source,
            "--from",
            "go",
            "--out",
            migration_path,
        ],
        &[("SCATTO_GO_IMPORTER", importer_path)],
    );
    assert_eq!(
        scan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&scan.stderr)
    );

    let converted = project.root.join("converted");
    let converted_path = converted.to_str().unwrap();
    let conversion = project.command_with_env(
        &[
            "rewrite",
            "convert",
            migration_path,
            "--module",
            "example.test/verify",
            "--source",
            source,
            "--out",
            converted_path,
            "--mode",
            "deterministic",
            "--json",
        ],
        &[("SCATTO_GO_IMPORTER", importer_path)],
    );
    assert_eq!(
        conversion.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&conversion.stderr)
    );
    let converted_source_before = fs::read(converted.join("src/converted.sctt")).unwrap();
    let host_path = std::env::var("PATH").expect("test runner PATH must be present");
    let verify_args = [
        "rewrite",
        "verify",
        migration_path,
        "--module",
        "example.test/verify",
        "--source",
        source,
        "--converted",
        converted_path,
        "--approve-execution",
        "--offline",
        "--json",
    ];
    let verify_env = [
        ("SCATTO_GO_IMPORTER", importer_path),
        ("PATH", host_path.as_str()),
    ];
    let verify = project.command_with_env(&verify_args, &verify_env);
    assert_eq!(
        verify.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&verify.stderr)
    );
    let report: Value = serde_json::from_slice(&verify.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &report,
        "Go fixture verification report",
    );
    assert_eq!(report["status"], "fixture_passed");
    assert_eq!(report["execution_approved"], true);
    assert_eq!(report["offline"], true);
    assert_eq!(report["source_project_tests"], "not_run");
    assert_eq!(report["source_compilation"], "passed");
    assert_eq!(report["target_type_check"], "passed");
    assert_eq!(report["target_compilation"], "passed");
    assert_eq!(report["source_execution"], "passed");
    assert_eq!(report["target_execution"], "passed");
    assert_eq!(report["fixture_count"], 57);
    assert_eq!(
        report["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .map(|symbol| symbol["rule_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["GO-008", "GO-009", "GO-009", "GO-011", "GO-012", "GO-010"]
    );
    assert!(report["symbols"].as_array().unwrap().iter().all(|symbol| {
        symbol["status"] == "fixtures_passed"
            && symbol["cases"]
                .as_array()
                .unwrap()
                .iter()
                .all(|case| case["matched"] == true)
    }));

    let conversion_report_path = converted.join("migration-report.json");
    let original_conversion_report = fs::read(&conversion_report_path).unwrap();
    let mut tampered_source_map: Value =
        serde_json::from_slice(&original_conversion_report).unwrap();
    tampered_source_map["converted_symbols"][0]["target_start_byte"] = serde_json::json!(1);
    fs::write(
        &conversion_report_path,
        serde_json::to_vec(&tampered_source_map).unwrap(),
    )
    .unwrap();
    let rejected_source_map = project.command_with_env(&verify_args, &verify_env);
    assert_eq!(rejected_source_map.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rejected_source_map.stderr).contains("generated source map"));
    fs::write(&conversion_report_path, original_conversion_report).unwrap();

    let custom_fixtures = serde_json::json!({
        "schema": 1,
        "fixtures": [
            {"symbol":"IsAdult", "cases":[{"id":"below_boundary", "inputs":[17], "expected":false}]},
            {"symbol":"ready", "cases":[{"id":"false_value", "inputs":[false], "expected":false}]},
            {"symbol":"Complex", "cases":[{"id":"nested_four_way", "inputs":[false, false, true, true], "expected":true}]},
            {"symbol":"AlwaysReady", "cases":[{"id":"constant_true", "inputs":[], "expected":true}]},
            {"symbol":"Identity", "cases":[{"id":"integer_min", "inputs":[i64::MIN], "expected":i64::MIN}]},
            {"symbol":"Less", "cases":[{"id":"signed_extrema", "inputs":[i64::MIN, i64::MAX], "expected":true}]}
        ]
    });
    validate_schema(
        "../../schemas/extensions/go-verification-fixtures.schema.json",
        &custom_fixtures,
        "Go custom verification fixtures",
    );
    let fixtures_path = project.root.join("custom-fixtures.json");
    fs::write(
        &fixtures_path,
        serde_json::to_vec(&custom_fixtures).unwrap(),
    )
    .unwrap();
    let fixtures_path = fixtures_path.to_str().unwrap();
    let mut custom_args = verify_args.to_vec();
    custom_args.extend(["--fixtures", fixtures_path]);
    let custom_verify = project.command_with_env(&custom_args, &verify_env);
    assert_eq!(
        custom_verify.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&custom_verify.stderr)
    );
    let custom_report: Value = serde_json::from_slice(&custom_verify.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &custom_report,
        "Go custom fixture verification report",
    );
    assert_eq!(custom_report["status"], "fixture_passed");
    assert_eq!(custom_report["fixture_count"], 63);
    assert_eq!(custom_report["automatic_fixture_count"], 57);
    assert_eq!(custom_report["custom_fixture_count"], 6);
    let custom_cases = custom_report["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|symbol| symbol["cases"].as_array().unwrap())
        .filter(|case| case["kind"] == "custom")
        .collect::<Vec<_>>();
    assert_eq!(custom_cases.len(), 6);
    assert!(custom_cases.iter().all(|case| case["matched"] == true));
    assert!(custom_cases.iter().any(|case| {
        case["id"] == "custom-is_adult-below_boundary"
            && case["inputs"] == serde_json::json!(["17"])
            && case["expected_result"] == false
    }));
    assert!(custom_cases.iter().any(|case| {
        case["id"] == "custom-ready-false_value"
            && case["inputs"] == serde_json::json!(["false"])
            && case["expected_result"] == false
    }));
    assert!(custom_cases.iter().any(|case| {
        case["id"] == "custom-complex-nested_four_way"
            && case["inputs"] == serde_json::json!(["false", "false", "true", "true"])
            && case["expected_result"] == true
    }));
    assert!(custom_cases.iter().any(|case| {
        case["id"] == "custom-always_ready-constant_true"
            && case["inputs"].as_array().unwrap().is_empty()
            && case["expected_result"] == true
    }));
    assert!(custom_cases.iter().any(|case| {
        case["id"] == "custom-identity-integer_min"
            && case["inputs"] == serde_json::json!([i64::MIN.to_string()])
            && case["expected_result"] == i64::MIN
            && case["source_result"] == i64::MIN
            && case["target_result"] == i64::MIN
    }));
    assert!(custom_cases.iter().any(|case| {
        case["id"] == "custom-less-signed_extrema"
            && case["inputs"] == serde_json::json!([i64::MIN.to_string(), i64::MAX.to_string()])
            && case["expected_result"] == true
    }));

    let incorrect_expectation = serde_json::json!({
        "schema": 1,
        "fixtures": [{
            "symbol": "ready",
            "cases": [{"id": "wrong_oracle", "inputs": [false], "expected": true}]
        }]
    });
    fs::write(
        fixtures_path,
        serde_json::to_vec(&incorrect_expectation).unwrap(),
    )
    .unwrap();
    let mismatch = project.command_with_env(&custom_args, &verify_env);
    assert_eq!(mismatch.status.code(), Some(1));
    let mismatch_report: Value = serde_json::from_slice(&mismatch.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &mismatch_report,
        "Go expected-result mismatch report",
    );
    assert_eq!(mismatch_report["status"], "fixture_failed");
    assert_eq!(
        mismatch_report["symbols"][1]["cases"][2]["source_result"],
        false
    );
    assert_eq!(
        mismatch_report["symbols"][1]["cases"][2]["target_result"],
        false
    );
    assert_eq!(
        mismatch_report["symbols"][1]["cases"][2]["expected_result"],
        true
    );
    assert_eq!(mismatch_report["symbols"][1]["cases"][2]["matched"], false);

    let unsafe_custom_fixtures = serde_json::json!({
        "schema": 1,
        "fixtures": [{"symbol":"ready", "cases":[{"id":"bad\\nlabel", "inputs":[false]}]}]
    });
    fs::write(
        fixtures_path,
        serde_json::to_vec(&unsafe_custom_fixtures).unwrap(),
    )
    .unwrap();
    let invalid_custom = project.command_with_env(&custom_args, &verify_env);
    assert_eq!(invalid_custom.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid_custom.stderr).contains("custom case id"));

    let mistyped_custom_fixtures = serde_json::json!({
        "schema": 1,
        "fixtures": [{"symbol":"IsAdult", "cases":[{"id":"wrong_type", "inputs":[true]}]}]
    });
    fs::write(
        fixtures_path,
        serde_json::to_vec(&mistyped_custom_fixtures).unwrap(),
    )
    .unwrap();
    let mistyped_custom = project.command_with_env(&custom_args, &verify_env);
    assert_eq!(mistyped_custom.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&mistyped_custom.stderr).contains("signed 64-bit JSON integer")
    );

    fs::write(fixtures_path, serde_json::to_vec(&custom_fixtures).unwrap()).unwrap();

    assert_eq!(
        fs::read(source_root.join("verify.go")).unwrap(),
        go_source.as_bytes()
    );
    assert_eq!(
        fs::read(converted.join("src/converted.sctt")).unwrap(),
        converted_source_before
    );
    assert_eq!(fs::read_dir(&migration).unwrap().count(), 3);

    let no_go_path = project.root.join("empty-path");
    fs::create_dir(&no_go_path).unwrap();
    let no_go_path = no_go_path.to_str().unwrap();
    let no_go = project.command_with_env(
        &custom_args,
        &[("SCATTO_GO_IMPORTER", importer_path), ("PATH", no_go_path)],
    );
    assert_eq!(no_go.status.code(), Some(1));
    let failure_report: Value = serde_json::from_slice(&no_go.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/go-verification-report.schema.json",
        &failure_report,
        "Go fixture compilation failure report",
    );
    assert_eq!(failure_report["status"], "source_compile_failed");
    assert_eq!(failure_report["source_compilation"], "failed");
    assert_eq!(failure_report["target_type_check"], "not_run");
    assert_eq!(failure_report["fixture_count"], 0);
    assert_eq!(failure_report["candidate_count"], 6);
    assert_eq!(failure_report["automatic_fixture_count"], 57);
    assert_eq!(failure_report["custom_fixture_count"], 6);
    assert_eq!(failure_report["planned_fixture_count"], 63);
    assert_eq!(failure_report["error"]["stage"], "source_compilation");
    assert!(failure_report["symbols"].as_array().unwrap().is_empty());

    let mut tampered_target = converted_source_before.clone();
    tampered_target.push(b'\n');
    fs::write(converted.join("src/converted.sctt"), tampered_target).unwrap();
    let tampered = project.command_with_env(&verify_args, &verify_env);
    assert_eq!(tampered.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&tampered.stderr).contains("converted source differs"));
    fs::write(
        converted.join("src/converted.sctt"),
        &converted_source_before,
    )
    .unwrap();

    fs::write(
        source_root.join("verify.go"),
        format!("{go_source}// changed after conversion\n"),
    )
    .unwrap();
    let stale = project.command_with_env(&verify_args, &verify_env);
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stderr).contains("source changed since scan"));
    assert!(!fs::read_dir(&project.root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".scatto-verify-")
    }));
}

#[test]
fn unknown_run_permission_is_a_usage_error() {
    let project = TempProject::new("permission-unknown");
    project.source(HELLO);

    let run = project.command(&["run", "--allow", "shell"]);

    assert_eq!(run.status.code(), Some(2));
    assert!(run.stdout.is_empty());
    assert!(String::from_utf8_lossy(&run.stderr).contains("unknown permission `shell`"));
}

#[test]
fn network_listen_is_a_known_run_permission() {
    let project = TempProject::new("permission-listen");
    project.source(HELLO);

    let run = project.command(&["run", "--allow", "network_listen"]);

    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn native_effect_fails_closed_without_an_audited_adapter() {
    let project = TempProject::new("permission-native");
    project.source(
        "fn native_effect() -> Unit effects [Native] {\n    native_effect()\n}\n\nfn main() -> Unit effects [Native] {\n    native_effect()\n}\n",
    );

    let build = project.command(&["build"]);
    assert_eq!(build.status.code(), Some(0));

    let run = project.command(&["run"]);

    assert_eq!(run.status.code(), Some(1));
    assert!(run.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("E3002"));
    assert!(stderr.contains("no approved restricted adapter exists"));
}

#[test]
fn missing_runtime_archive_is_a_configuration_error() {
    let project = TempProject::new("runtime-missing");
    project.source(HELLO);
    let missing = project.root.join("missing-runtime.a");

    let build = project.command_with_runtime(&["build"], &missing);

    assert_eq!(build.status.code(), Some(2));
    assert!(build.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(stderr.contains("SCATTO_RUNTIME_ARCHIVE"));
    assert!(stderr.contains("does not name a file"));
}

#[test]
fn linker_failure_is_an_internal_error() {
    let project = TempProject::new("linker-missing");
    project.source(HELLO);
    let missing = project.root.join("missing-linker");

    let build = project.command_with_cc(&["build"], &missing);

    assert_eq!(build.status.code(), Some(70));
    assert!(build.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(stderr.contains("cannot start linker"));
    assert!(!project.root.join("dist/program").exists());
}

#[test]
fn failed_rebuild_never_executes_the_stale_artifact() {
    let project = TempProject::new("stale");
    project.source(HELLO);
    let first = project.command(&["run"]);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(first.stdout, b"42\n");

    project.source("import std.io\n\nfn main() -> Unit {\n    io.print_int(99)\n}\n");
    let failed = project.command(&["run"]);

    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty(), "stale artifact must not execute");
    assert!(String::from_utf8_lossy(&failed.stderr).contains("E3001"));
    assert!(project.root.join("dist/program").is_file());
}

#[test]
fn missing_main_reports_e6003() {
    let project = TempProject::new("entry");
    project.source("fn helper() -> Unit {\n}\n");

    let build = project.command(&["build"]);

    assert_eq!(build.status.code(), Some(1));
    assert!(build.stdout.is_empty());
    assert!(String::from_utf8_lossy(&build.stderr).contains("E6003"));
}

#[test]
fn legacy_source_extension_is_not_a_cli_entry_point() {
    let project = TempProject::new("legacy-extension");
    project.write("src/main.scatto", HELLO);

    let check = project.command(&["check"]);

    assert_eq!(check.status.code(), Some(2));
    assert!(check.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&check.stderr);
    assert!(stderr.contains("src/main.sctt"), "{stderr}");
}

#[test]
fn release_build_produces_a_runnable_artifact() {
    let project = TempProject::new("release");
    project.source(HELLO);

    let build = project.command(&["build", "--release"]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(project.root.join("dist/program"))
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn m5_1_distinct_int_example_checks_and_runs_natively() {
    let project = TempProject::new("m5-1-distinct-int");
    project.source(include_str!("../../../examples/user_id.sctt"));

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert!(check.stdout.is_empty());
    assert!(check.stderr.is_empty());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn m5_1_distinct_scalar_underlyings_check_and_run_natively() {
    let project = TempProject::new("m5-1-distinct-scalars");
    project.source(
        "\
import std.io
import std.map as map

type Enabled = distinct Bool
type Port = distinct I32

fn main() -> Unit effects [Console] {
    let enabled = Enabled(true)
    let port = Port(443)
    let ports = map.empty<Port, Int>()
    let filled = map.insert(ports, port, 42)
    let found = map.get(filled, Port(443))
    if enabled == Enabled(true) {
        let _status = match found {
            Some(value) => io.print_int(value),
            None => io.print_int(0),
        }
    } else {
        io.print_int(0)
    }
}
",
    );

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert!(check.stdout.is_empty());
    assert!(check.stderr.is_empty());

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn m5_1_distinct_managed_underlyings_survive_gc_stress() {
    let project = TempProject::new("m5-1-distinct-managed");
    project.source(
        "\
import std.io
import std.map as map
import std.text as txt

type Name = distinct String
type Token = distinct Bytes

fn main() -> Unit effects [Console] {
    let name = Name(\"agent\")
    let token = Token(txt.to_utf8(\"token\"))
    let names = map.empty<Name, Int>()
    let filled = map.insert(names, name, 42)
    let tokens = map.empty<Token, Int>()
    let _tokens = map.insert(tokens, token, 7)
    let found = map.get(filled, Name(\"agent\"))
    let _status = match found {
        Some(value) => io.print_int(value),
        None => io.print_int(0),
    }
}
",
    );

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn m5_1_distinct_managed_values_survive_calls_aggregates_and_gc() {
    let project = TempProject::new("m5-1-distinct-managed-aggregate");
    project.source(
        "\
import std.io
import std.map as map
import std.text as txt

type Name = distinct String
struct User { name: Name, }

fn identity(value: Name) -> Name {
    return value
}

fn maybe(value: Name) -> Option<Name> {
    return Some(value)
}

fn noise(seed: Int) -> Int {
    let empty = map.empty<Int, Int>()
    let filled = map.insert(empty, seed, seed)
    let _found = map.get(filled, seed)
    return seed
}

fn main() -> Unit effects [Console] {
    let user = User { name: identity(Name(\"agent\")) }
    let _first = noise(1)
    let maybe_name = maybe(user.name)
    let _second = noise(2)
    let length = match maybe_name {
        Some(value) => txt.char_count(value.value),
        None => 0,
    }
    io.print_int(length)
}
",
    );

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let run = project.command_with_env(&["run"], &[("SCATTO_GC_STRESS", "1")]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"5\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn m5_1_transparent_aliases_check_and_run_natively() {
    let project = TempProject::new("m5-1-transparent-aliases");
    project.source(
        "\
import std.io
import std.map as map

type UserId = Int
type Alias = UserId
type Id = distinct Int
type AccountId = Id

struct User {
    id: UserId,
}

fn identity(value: UserId) -> UserId {
    return value
}

fn main() -> Unit effects [Console] {
    let user = User { id: identity(41) }
    let _account: AccountId = Id(1)
    let values = map.empty<Alias, Int>()
    let filled = map.insert(values, user.id, 1)
    let status = match map.get(filled, 41) {
        Some(value) => value,
        None => 0,
    }
    io.print_int(user.id + status)
}
",
    );

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn m5_1_refined_try_from_checks_values_at_runtime() {
    let project = TempProject::new("m5-1-refined-try-from");
    project.source(
        "\
import std.io

type Port = Int where self in 0..=65535

fn main() -> Unit effects [Console] {
    let valid = match Port.try_from(80) {
        Ok(value) => value.value,
        Err(_) => 0,
    }
    let invalid = match Port.try_from(-1) {
        Ok(value) => value.value,
        Err(_) => 0,
    }
    io.print_int(valid + invalid)
}
",
    );

    let check = project.command(&["check"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"80\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn format_check_and_write_are_project_wide() {
    let project = TempProject::new("format");
    let messy = "import   std.io\nfn main()->Unit effects [Console]{\n io.print_int( 42 )\n}\n";
    project.source(messy);
    project.write("tests/extra.sctt", "fn test_extra()->Unit{\n}\n");

    let check = project.command(&["fmt", "--check"]);
    assert_eq!(check.status.code(), Some(1));
    assert_eq!(check.stdout, b"src/main.sctt\ntests/extra.sctt\n");
    assert!(check.stderr.is_empty());
    assert_eq!(
        fs::read_to_string(project.root.join("src/main.sctt")).unwrap(),
        messy
    );

    let format = project.command(&["fmt"]);
    assert_eq!(format.status.code(), Some(0));
    assert!(format.stdout.is_empty());
    assert!(format.stderr.is_empty());
    assert_eq!(
        fs::read_to_string(project.root.join("src/main.sctt")).unwrap(),
        "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(42)\n}\n"
    );
    assert_eq!(
        fs::read_to_string(project.root.join("tests/extra.sctt")).unwrap(),
        "fn test_extra() -> Unit {\n}\n"
    );

    let clean = project.command(&["fmt", "--check"]);
    assert_eq!(clean.status.code(), Some(0));
    assert!(clean.stdout.is_empty());
    assert!(clean.stderr.is_empty());
}

#[test]
fn test_command_executes_assertions_in_separate_processes() {
    let project = TempProject::new("tests-pass");
    project.source(HELLO);
    project.write(
        "src/math.sctt",
        "pub fn answer() -> Int {\n    return 42\n}\n",
    );
    project.write(
        "tests/smoke.sctt",
        "import math\nimport std.test\n\nfn test_smoke() -> Unit {\n    test.assert_eq_int(42, math.answer())\n    test.assert_bool(true)\n}\n",
    );

    let tests = project.command(&["test"]);

    assert_eq!(
        tests.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&tests.stderr)
    );
    assert_eq!(
        tests.stdout,
        b"test tests.smoke::test_smoke ... ok\n1 tests passed\n"
    );
    assert!(tests.stderr.is_empty());
    assert!(!project.root.join(".scatto/test").exists());
}

#[test]
fn propose_fix_is_a_bounded_dry_run_with_exact_source_hash() {
    let project = TempProject::new("proposed-fix");
    let source = "import std.io\n\nfn main() -> Unit {\n}\n";
    project.source(source);

    let output = project.command(&["fix", "--safe", "--dry-run", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/proposed-fix.schema.json",
        &report,
        "proposed-fix",
    );
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["analysis_complete"], false);
    assert_eq!(report["diagnostics"][0]["code"], "E2013");
    assert_eq!(report["edits"].as_array().unwrap().len(), 1);
    assert_eq!(report["edits"][0]["path"], "src/main.sctt");
    assert_eq!(report["edits"][0]["start_byte"], 0);
    assert_eq!(report["edits"][0]["end_byte"], 14);
    assert_eq!(report["edits"][0]["replacement"], "");
    assert_eq!(report["edits"][0]["applicability"], "safe");
    assert_eq!(
        fs::read_to_string(project.root.join("src/main.sctt")).unwrap(),
        source
    );

    let stale = project.command(&[
        "fix",
        "--safe",
        "--dry-run",
        "--json",
        "--revision",
        "stale",
    ]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stderr).contains("stale revision"));
}

#[test]
fn test_plan_selects_transitive_tests_and_affected_runner_executes_only_them() {
    let project = TempProject::new("test-plan");
    project.source(HELLO);
    project.write(
        "src/math.sctt",
        "pub fn answer() -> Int {\n    return 42\n}\n\npub fn unrelated() -> Int {\n    return 7\n}\n",
    );
    project.write(
        "tests/smoke.sctt",
        "import math\nimport std.test\n\nfn test_answer() -> Unit {\n    test.assert_eq_int(42, math.answer())\n}\n",
    );
    project.write(
        "tests/other.sctt",
        "import std.test\n\nfn test_unrelated() -> Unit {\n    test.assert_bool(true)\n}\n",
    );

    let plan = project.command(&["test-plan", "--json", "--changed", "src/math.sctt"]);
    assert_eq!(
        plan.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let report: Value = serde_json::from_slice(&plan.stdout).unwrap();
    validate_schema(
        "../../schemas/extensions/test-plan.schema.json",
        &report,
        "test-plan",
    );
    assert_eq!(report["full_suite"], false);
    assert_eq!(report["changed"], serde_json::json!(["src/math.sctt"]));
    assert_eq!(report["tests"].as_array().unwrap().len(), 1);
    assert_eq!(report["tests"][0]["id"], "tests.smoke::test_answer");

    let run = project.command(&["test", "--affected", "--changed", "src/math.sctt"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        run.stdout,
        b"test tests.smoke::test_answer ... ok\n1 tests passed\n"
    );
}

#[test]
fn test_plan_falls_back_to_the_full_suite_for_manifest_changes() {
    let project = TempProject::new("test-plan-fallback");
    project.source(HELLO);
    project.write(
        "tests/smoke.sctt",
        "import std.test\n\nfn test_smoke() -> Unit {\n    test.assert_bool(true)\n}\n",
    );

    let plan = project.command(&["test-plan", "--json", "--changed", "scatto.toml"]);
    assert_eq!(plan.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(report["full_suite"], true);
    assert_eq!(report["tests"].as_array().unwrap().len(), 1);
    assert_eq!(report["tests"][0]["id"], "tests.smoke::test_smoke");
}

#[test]
fn test_runner_denies_external_effects_without_an_operator_grant() {
    let project = TempProject::new("tests-permission");
    project.source(HELLO);
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork = [\"https://api.example.com:443\"]\n",
    );
    project.write(
        "tests/network.sctt",
        "fn network_effect() -> Unit effects [Network] {\n    return\n}\n\nfn test_denied() -> Unit effects [Network] {\n    network_effect()\n}\n",
    );

    let tests = project.command(&["test"]);

    assert_eq!(tests.status.code(), Some(1));
    assert!(tests.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&tests.stderr);
    assert!(stderr.contains("E3002"), "{stderr}");
    assert!(
        stderr.contains("operator did not grant `network`"),
        "{stderr}"
    );
    assert!(!project.root.join(".scatto/test").exists());
}

#[test]
fn assertion_failure_is_reported_and_no_tests_is_successful() {
    let project = TempProject::new("tests-fail");
    project.source(HELLO);
    project.write(
        "tests/fail.sctt",
        "import std.test\n\nfn test_failure() -> Unit {\n    test.assert_eq_int(42, 7)\n}\n",
    );

    let failed = project.command(&["test"]);

    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    let stderr = String::from_utf8(failed.stderr).unwrap();
    assert!(stderr.contains("test tests.fail::test_failure ... FAILED (exit 1)"));
    assert!(stderr.contains("  stdout: \"\""));
    assert!(stderr.contains("expected 42, found 7\\n"));
    assert!(stderr.contains("0 passed; 1 failed"));

    fs::remove_dir_all(project.root.join("tests")).unwrap();
    let empty = project.command(&["test"]);
    assert_eq!(empty.status.code(), Some(0));
    assert_eq!(empty.stdout, b"no tests found\n");
    assert!(empty.stderr.is_empty());
}

#[test]
fn test_timeout_comes_from_the_manifest_and_kills_the_test() {
    let project = TempProject::new("tests-timeout");
    project.source(HELLO);
    project.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[test]\ntimeout_ms = 100\n",
    );
    project.write(
        "tests/hang.sctt",
        "fn test_hang() -> Unit {\n    while true {\n    }\n}\n",
    );

    let failed = project.command(&["test"]);

    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    let stderr = String::from_utf8(failed.stderr).unwrap();
    assert!(stderr.contains("test tests.hang::test_hang ... FAILED (timed out after 100 ms)"));
    assert!(stderr.contains("0 passed; 1 failed"));
}

#[test]
fn new_creates_a_project_that_checks_formats_tests_and_runs() {
    let workspace = TempProject::new("new");
    let created = workspace.command(&["new", "hello"]);
    assert_eq!(created.status.code(), Some(0));
    assert_eq!(created.stdout, b"created hello\n");
    assert!(created.stderr.is_empty());

    let project = workspace.root.join("hello");
    for args in [&["check"][..], &["fmt", "--check"][..]] {
        let output = workspace.command_at(&project, args, runtime_archive());
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let tests = workspace.command_at(&project, &["test"], runtime_archive());
    assert_eq!(
        tests.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&tests.stderr)
    );
    assert_eq!(
        tests.stdout,
        b"test tests.smoke::test_smoke ... ok\n1 tests passed\n"
    );
    let run = workspace.command_at(&project, &["run"], runtime_archive());
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn new_and_manifest_errors_are_actionable() {
    let workspace = TempProject::new("new-errors");
    let invalid = workspace.command(&["new", "Bad-Name"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("package.name"));

    fs::create_dir_all(workspace.root.join("existing")).unwrap();
    fs::write(workspace.root.join("existing/keep"), "data").unwrap();
    let existing = workspace.command(&["new", "existing"]);
    assert_eq!(existing.status.code(), Some(2));
    assert_eq!(
        fs::read_to_string(workspace.root.join("existing/keep")).unwrap(),
        "data"
    );

    workspace.write(
        "scatto.toml",
        "[package]\nname = \"temp_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n[unknown]\nx = \"1\"\n",
    );
    let check = workspace.command(&["check"]);
    assert_eq!(check.status.code(), Some(2));
    assert!(check.stdout.is_empty());
    assert!(String::from_utf8_lossy(&check.stderr).contains("unknown field"));
}

#[test]
fn path_program_builds_and_runs_all_posix_operations() {
    let project = TempProject::new("path");
    project.source(
        "\
import std.io
import std.path

fn text_result(result: Result<String, PathError>) -> String {
    return match result {
        Ok(value) => value,
        Err(_) => \"error\",
    }
}

fn option_result(result: Result<Option<String>, PathError>) -> String {
    return match result {
        Ok(Some(value)) => value,
        Ok(None) => \"none\",
        Err(_) => \"error\",
    }
}

fn bool_result(result: Result<Bool, PathError>) -> String {
    return match result {
        Ok(true) => \"true\",
        Ok(false) => \"false\",
        Err(_) => \"error\",
    }
}

fn error_result(result: Result<String, PathError>) -> String {
    return match result {
        Ok(_) => \"ok\",
        Err(PathError.Invalid) => \"invalid\",
        Err(PathError.TooLong) => \"too_long\",
    }
}

fn main() -> Unit effects [Console] {
    io.print(text_result(path.normalize(\"a/../b\")))
    io.print(text_result(path.join(\"/a/b\", \"../c\")))
    io.print(option_result(path.parent(\"a/b\")))
    io.print(option_result(path.file_name(\"a/b.txt\")))
    io.print(option_result(path.extension(\"a/b.txt\")))
    io.print(option_result(path.stem(\"a/b.txt\")))
    io.print(bool_result(path.is_absolute(\"/a\")))
    io.print(option_result(path.parent(\"/\")))
    io.print(error_result(path.normalize(\"\")))
}
",
    );

    let run = project.command(&["run"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        run.stdout,
        b"b\n/a/c\na\nb.txt\ntxt\nb\ntrue\nnone\ninvalid\n"
    );
    assert!(run.stderr.is_empty());
}
