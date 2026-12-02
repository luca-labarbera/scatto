use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use scatto_contracts::output::{
    SdkOutputState, inspect_typescript, publish_openapi, publish_typescript,
};
use scatto_contracts::{
    BundleState, Compatibility, MAX_DOCUMENT_BYTES, SCHEMA, ValidationReport, canonical_json,
    contract_hash, diff, emit_openapi, emit_typescript, emit_typescript_bundle, parse_and_validate,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const EXAMPLE: &str =
    include_str!("../../../docs/backend-production-track/contracts/example.service.json");

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

#[test]
fn manifest_distinguishes_fresh_stale_and_edited_source() {
    let contract = parse_and_validate(EXAMPLE.as_bytes()).unwrap();
    let old = emit_typescript_bundle(&contract);
    let mut data = example();
    data["version"] = json!("2.0.0");
    let contract = parse_and_validate(&serde_json::to_vec(&data).unwrap()).unwrap();
    let new = emit_typescript_bundle(&contract);
    assert_eq!(
        new.state(new.source.as_bytes(), new.manifest.as_bytes()),
        BundleState::Fresh
    );
    assert_eq!(
        new.state(old.source.as_bytes(), old.manifest.as_bytes()),
        BundleState::Stale
    );
    assert_eq!(
        new.state(new.source.as_bytes(), old.manifest.as_bytes()),
        BundleState::UnownedOrModified
    );
    assert_eq!(
        new.state(new.source.as_bytes(), b"{}"),
        BundleState::UnownedOrModified
    );
    let manifest: Value = serde_json::from_str(&new.manifest).unwrap();
    let schema = serde_json::from_str(include_str!(
        "../../../docs/backend-production-track/contracts/typescript-manifest-v1.schema.json"
    ))
    .unwrap();
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&manifest)
    );
    assert_eq!(manifest["contract_sha256"], contract_hash(&contract));
    assert_eq!(
        manifest["files"]["sdk.ts"],
        format!("{:x}", Sha256::digest(&new.source))
    );
}

#[test]
fn validation_reports_obey_the_versioned_envelope() {
    let schema = serde_json::from_str(include_str!(
        "../../../docs/backend-production-track/contracts/validation-v1.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let success = serde_json::to_value(ValidationReport::new(&[])).unwrap();
    assert_eq!(
        success,
        json!({"schema_version": 1, "success": true, "diagnostics": []})
    );
    assert!(validator.is_valid(&success));
    let diagnostics = parse_and_validate(br#"{"a/b~": 0, "a/b~": 1}"#).unwrap_err();
    let failure = serde_json::to_value(ValidationReport::new(&diagnostics)).unwrap();
    assert_eq!(
        failure,
        json!({"schema_version": 1, "success": false, "diagnostics": [
            {"pointer": "/a~1b~0", "code": "BE0103", "message": "duplicate JSON member"}
        ]})
    );
    assert!(validator.is_valid(&failure));
}

fn rejects(original: &Value, code: &str, pointer: &str) {
    let diagnostics = parse_and_validate(&serde_json::to_vec(original).unwrap()).unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == code && d.pointer == pointer),
        "expected {code} at {pointer}, received {diagnostics:?}"
    );
}

#[test]
fn validates_schema_and_canonicalizes_collections() {
    let schema = serde_json::from_str(SCHEMA).unwrap();
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&example())
    );
    let contract = parse_and_validate(EXAMPLE.as_bytes()).unwrap();
    let mut reordered = example();
    let types = reordered["types"].as_array_mut().unwrap();
    types.reverse();
    for named in types {
        if let Some(fields) = named.get_mut("fields").and_then(Value::as_array_mut) {
            fields.reverse();
        }
        if let Some(variants) = named.get_mut("variants").and_then(Value::as_array_mut) {
            variants.reverse();
        }
    }
    let ops = reordered["operations"].as_array_mut().unwrap();
    ops.reverse();
    for op in ops {
        op["responses"].as_array_mut().unwrap().reverse();
    }
    let transformed = parse_and_validate(&serde_json::to_vec(&reordered).unwrap()).unwrap();
    assert_eq!(canonical_json(&contract), canonical_json(&transformed));
    assert_eq!(contract_hash(&contract), contract_hash(&transformed));
    assert_eq!(emit_openapi(&contract), emit_openapi(&transformed));
    assert_eq!(emit_typescript(&contract), emit_typescript(&transformed));
    assert_eq!(contract_hash(&contract).len(), 64);
    let openapi_hash = format!("{:x}", Sha256::digest(emit_openapi(&contract)));
    let sdk_hash = format!("{:x}", Sha256::digest(emit_typescript(&contract)));
    assert_eq!(
        openapi_hash,
        "0352b6802d6bb734591d8088c10af8ada6a11b37305810a9b4aa9acc89dbb492"
    );
    assert_eq!(
        sdk_hash,
        "a1618071ac67dfe0c98118ba1352361601c2c6263419a5d8d2d0bccc53ce859a"
    );
}

#[test]
fn rejects_invalid_json_and_schema_at_the_boundary() {
    let duplicate = br#"{"nested":{"a/b~c":0,"a\u002fb~c":1}}"#;
    for (data, code, pointer) in [
        (duplicate.as_slice(), "BE0103", "/nested/a~1b~0c"),
        (b"1e400".as_slice(), "BE0102", ""),
        (&[255], "BE0102", ""),
        (b"{} {}".as_slice(), "BE0102", ""),
        (&vec![b' '; MAX_DOCUMENT_BYTES + 1], "BE0101", ""),
    ] {
        let diagnostics = parse_and_validate(data).unwrap_err();
        assert_eq!(
            (diagnostics[0].code, diagnostics[0].pointer.as_str()),
            (code, pointer)
        );
    }
    let mut data = example();
    data["types"][3]["variants"][0]["value"] = Value::Null;
    rejects(&data, "BE0104", "/types/3");
    let mut data = example();
    data["version"] = json!("1.01.0");
    rejects(&data, "BE0105", "/version");
    let mut data = example();
    data["types"][0]["name"] = json!("X\n");
    rejects(&data, "BE0104", "/types/0");
    let fractional = EXAMPLE.replace(
        "\"schema_version\": 1",
        "\"schema_version\": 1.00000000000000001",
    );
    let diagnostics = parse_and_validate(fractional.as_bytes()).unwrap_err();
    assert_eq!(
        (diagnostics[0].code, diagnostics[0].pointer.as_str()),
        ("BE0104", "/schema_version")
    );
    let integral = EXAMPLE.replace("\"schema_version\": 1", "\"schema_version\": 0.10e1");
    assert!(parse_and_validate(integral.as_bytes()).is_ok());
    let huge = format!("{}0{}", "[".repeat(40), "]".repeat(40));
    assert_eq!(
        parse_and_validate(huge.as_bytes()).unwrap_err()[0].code,
        "BE0101"
    );
}

#[test]
fn rejects_invalid_references_constraints_and_inputs() {
    let mut data = example();
    data["types"][1]["fields"][0]["type"]["name"] = json!("Missing");
    rejects(&data, "BE0108", "/types/1/fields/0/type/name");
    data["types"][1]["fields"][0]["type"]["name"] = json!("Project");
    rejects(&data, "BE0109", "/types/1/fields/0/type/name");
    let mut data = example();
    data["types"][0]["constraints"]["max_int"] = json!("9223372036854775808");
    rejects(&data, "BE0107", "/types/0/constraints");
    let mut data = example();
    data["types"][1]["name"] = json!("ProjectId");
    rejects(&data, "BE0106", "/types/1/name");
    let mut data = example();
    data["operations"][1]["id"] = data["operations"][0]["id"].clone();
    rejects(&data, "BE0106", "/operations/1/id");
    let mut data = example();
    data["operations"][2]["parameters"][0]["required"] = json!(false);
    rejects(&data, "BE0111", "/operations/2/parameters/0");
    let mut data = example();
    data["operations"][3]["responses"][0]["body"] = json!({"kind":"bool"});
    rejects(&data, "BE0112", "/operations/3/responses/0/body");
}

#[test]
fn rejects_recursive_and_overdeep_named_graphs() {
    let base = json!({
        "schema_version": 1, "service": "Graph", "version": "1.0.0",
        "types": [],
        "operations": [{
            "id": "get", "method": "GET", "path": "/", "security": "public",
            "parameters": [], "body": null,
            "responses": [{"status": 200, "body": {"kind": "ref", "name": "Node0"}}]
        }]
    });
    let node = |index: usize, target: &str| {
        json!({
            "name": format!("Node{index}"), "kind": "record",
            "fields": [{"name": "next", "type": {"kind": "ref", "name": target}}]
        })
    };
    let mut cycle = base.clone();
    cycle["types"] = json!([node(0, "Node1"), node(1, "Node0")]);
    let diagnostics = parse_and_validate(&serde_json::to_vec(&cycle).unwrap()).unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|item| { item.code == "BE0109" && item.message == "cyclic type reference" })
    );

    let mut chain = base;
    let mut nodes: Vec<_> = (0..35)
        .map(|index| node(index, &format!("Node{}", index + 1)))
        .collect();
    nodes.push(json!({"name": "Node35", "kind": "scalar", "base": "string", "constraints": {}}));
    chain["types"] = json!(nodes);
    let diagnostics = parse_and_validate(&serde_json::to_vec(&chain).unwrap()).unwrap_err();
    assert!(
        diagnostics.iter().any(|item| {
            item.code == "BE0109" && item.message == "expanded type exceeds depth 32"
        })
    );
}

#[test]
fn detects_ambiguous_routes_and_groups_cross_method_templates() {
    let mut data = example();
    let mut op = data["operations"][2].clone();
    op["id"] = json!("getProjectAgain");
    op["path"] = json!("/projects/{key}");
    op["parameters"][0]["name"] = json!("key");
    data["operations"].as_array_mut().unwrap().push(op);
    rejects(&data, "BE0110", "/operations/4/path");
    data["operations"][4]["method"] = json!("PUT");
    let validated = parse_and_validate(&serde_json::to_vec(&data).unwrap()).unwrap();
    let output: Value = serde_json::from_str(&emit_openapi(&validated)).unwrap();
    let paths = output["paths"].as_object().unwrap();
    assert_eq!(paths.len(), 2);
    assert_eq!(
        paths["/projects/{id}"]["put"]["parameters"][0]["name"],
        "id"
    );
    assert_eq!(
        paths["/projects/{id}"]["put"]["parameters"][0]["x-scatto-parameter-name"],
        "key"
    );
    data["operations"][4]["method"] = json!("GET");
    data["operations"][4]["path"] = json!("/projects/current");
    data["operations"][4]["parameters"] = json!([]);
    assert!(parse_and_validate(&serde_json::to_vec(&data).unwrap()).is_ok());
}

fn sdk_contract_data() -> Value {
    let mut data = example();
    data["operations"][2]["responses"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "status": 400, "body": {"kind": "ref", "name": "Problem"}
        }));
    data["operations"].as_array_mut().unwrap().push(json!({
        "id": "echo", "method": "POST", "path": "/echo/{segment}", "security": "public",
        "parameters": [
            {"name": "segment", "location": "path", "required": true, "type": {"kind": "string"}},
            {"name": "text", "location": "query", "required": false, "type": {"kind": "string"}}
        ],
        "body": {"kind": "ref", "name": "Echo"},
        "responses": [{"status": 200, "body": {"kind": "ref", "name": "Echo"}}]
    }));
    data["types"].as_array_mut().unwrap().push(json!({
        "name": "Echo", "kind": "record", "fields": [
            {"name": "big", "type": {"kind": "i64"}},
            {"name": "bytes", "type": {"kind": "bytes"}},
            {"name": "labels", "type": {"kind": "map", "item": {"kind": "string"}}},
            {"name": "quantity", "type": {"kind": "i32"}},
            {"name": "value", "type": {"kind": "f64"}}
        ]
    }));
    data
}

fn sdk_contract() -> scatto_contracts::Contract {
    parse_and_validate(&serde_json::to_vec(&sdk_contract_data()).unwrap()).unwrap()
}

#[test]
#[ignore = "requires SCATTO_OAS_SCHEMA pointing to the official OpenAPI 3.1 schema"]
fn validates_generated_openapi() {
    let path = std::env::var_os("SCATTO_OAS_SCHEMA").expect("set SCATTO_OAS_SCHEMA");
    let schema = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let output = serde_json::from_str(&emit_openapi(&sdk_contract())).unwrap();
    let errors: Vec<_> = validator.iter_errors(&output).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

struct Scratch(PathBuf);

fn output_scratch(case: &str) -> Scratch {
    let path = std::env::temp_dir().join(format!("scatto-contract-{}-{case}", std::process::id()));
    fs::create_dir(&path).unwrap();
    Scratch(path)
}

fn assert_no_staging_files(path: &Path) {
    assert!(fs::read_dir(path).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".scatto-contract-")
    }));
}

#[test]
fn publishes_sdk_as_complete_bundle_and_preserves_existing_outputs() {
    let scratch = output_scratch("sdk-output");
    let path = scratch.0.join("sdk");
    let contract = parse_and_validate(EXAMPLE.as_bytes()).unwrap();
    let old = emit_typescript_bundle(&contract);
    assert_eq!(
        inspect_typescript(&path, &old).unwrap(),
        SdkOutputState::Missing
    );

    std::thread::scope(|scope| {
        let first = scope.spawn(|| publish_typescript(&path, &old));
        publish_typescript(&path, &old).unwrap();
        first.join().unwrap().unwrap();
    });
    assert_eq!(
        inspect_typescript(&path, &old).unwrap(),
        SdkOutputState::Fresh
    );

    let mut source = example();
    source["version"] = json!("2.0.0");
    let new_contract = parse_and_validate(&serde_json::to_vec(&source).unwrap()).unwrap();
    let new = emit_typescript_bundle(&new_contract);
    assert_eq!(
        inspect_typescript(&path, &new).unwrap(),
        SdkOutputState::Stale
    );
    assert_eq!(
        publish_typescript(&path, &new).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(path.join("sdk.ts")).unwrap(), old.source);

    let empty = scratch.0.join("empty");
    fs::create_dir(&empty).unwrap();
    publish_typescript(&empty, &new).unwrap();
    assert_eq!(
        inspect_typescript(&empty, &new).unwrap(),
        SdkOutputState::Fresh
    );
    let edited_source = empty.join("sdk.ts");
    fs::write(&edited_source, "edited source").unwrap();
    assert_eq!(
        inspect_typescript(&empty, &new).unwrap(),
        SdkOutputState::UnownedOrModified
    );
    assert_eq!(
        publish_typescript(&empty, &new).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(&edited_source).unwrap(), "edited source");

    let unowned = scratch.0.join("unowned");
    fs::create_dir(&unowned).unwrap();
    fs::write(unowned.join("unrelated.txt"), "keep").unwrap();
    assert_eq!(
        inspect_typescript(&unowned, &old).unwrap(),
        SdkOutputState::UnownedOrModified
    );
    assert_eq!(
        publish_typescript(&unowned, &old).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        fs::read_to_string(unowned.join("unrelated.txt")).unwrap(),
        "keep"
    );

    let alias = scratch.0.join("alias");
    symlink(&path, &alias).unwrap();
    assert_eq!(
        inspect_typescript(&alias, &old).unwrap(),
        SdkOutputState::UnownedOrModified
    );
    assert_eq!(
        publish_typescript(&alias, &old).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_no_staging_files(&scratch.0);
}

#[test]
fn publishes_openapi_without_overwriting_files_or_following_target_symlinks() {
    let scratch = output_scratch("openapi-output");
    let path = scratch.0.join("openapi.json");
    let contract = parse_and_validate(EXAMPLE.as_bytes()).unwrap();
    publish_openapi(&path, &contract).unwrap();
    publish_openapi(&path, &contract).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), emit_openapi(&contract));

    let alias = scratch.0.join("alias.json");
    symlink(&path, &alias).unwrap();
    assert_eq!(
        publish_openapi(&alias, &contract).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert!(fs::symlink_metadata(&alias).unwrap().is_symlink());

    fs::write(&path, "user content").unwrap();
    assert_eq!(
        publish_openapi(&path, &contract).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "user content");
    assert_no_staging_files(&scratch.0);
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires Node and SCATTO_TSC pointing to a TypeScript 5.9.3 tsc"]
fn generates_a_strict_typescript_sdk_and_exercises_real_http() {
    let tsc = std::env::var_os("SCATTO_TSC").expect("set SCATTO_TSC");
    let old_data = sdk_contract_data();
    let old_contract = parse_and_validate(&serde_json::to_vec(&old_data).unwrap()).unwrap();
    let mut additive = old_data.clone();
    let project = additive["types"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|ty| ty["name"] == "Project")
        .unwrap();
    project["fields"].as_array_mut().unwrap().push(json!({
        "name": "newField", "type": {"kind": "bool"}
    }));
    let list_projects = additive["operations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|op| op["id"] == "listProjects")
        .unwrap();
    list_projects["parameters"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name": "cursor", "location": "query", "required": false,
            "type": {"kind": "string"}
        }));
    let additive_contract = parse_and_validate(&serde_json::to_vec(&additive).unwrap()).unwrap();
    let additive_report = diff(&old_contract, &additive_contract);
    assert!(additive_report.passes_strict());
    assert!(additive_report.changes.iter().any(|change| {
        change.operation_id == "listProjects"
            && change.category == Compatibility::BackwardCompatible
            && change.reason == "optional parameter added"
    }));
    assert!(additive_report.changes.iter().any(|change| {
        change.operation_id == "getProject"
            && change.category == Compatibility::BackwardCompatible
            && change.reason == "new response values are accepted by the old decoder"
    }));

    let mut breaking = additive;
    let problem = breaking["types"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|ty| ty["name"] == "Problem")
        .unwrap();
    problem["variants"].as_array_mut().unwrap().push(json!({
        "tag": "FutureVariant"
    }));
    let breaking_contract = parse_and_validate(&serde_json::to_vec(&breaking).unwrap()).unwrap();
    let breaking_report = diff(&old_contract, &breaking_contract);
    assert!(!breaking_report.passes_strict());
    assert!(
        breaking_report.changes.iter().any(|change| {
            change.operation_id == "getProject"
                && change.pointer.ends_with("/responses/1/body")
                && change.category == Compatibility::Breaking
        }),
        "unexpected compatibility report: {:?}",
        breaking_report.changes
    );

    let root =
        Scratch(std::env::temp_dir().join(format!("scatto-be01-sdk-{}", std::process::id())));
    fs::create_dir(&root.0).unwrap();
    fs::write(root.0.join("sdk.ts"), emit_typescript(&old_contract)).unwrap();
    let minimal = parse_and_validate(
        br#"{
        "schema_version":1,"service":"Simple","version":"1.0.0","types":[],
        "operations":[{"id":"then","method":"GET","path":"/","security":"public",
            "parameters":[],"body":null,"responses":[{"status":204,"body":null}]}]
    }"#,
    )
    .unwrap();
    fs::write(root.0.join("minimal.ts"), emit_typescript(&minimal)).unwrap();
    fs::write(root.0.join("types.ts"), include_str!("types.ts")).unwrap();
    fs::write(root.0.join("loopback.cjs"), include_str!("loopback.cjs")).unwrap();
    let compiled = Command::new(tsc)
        .current_dir(&root.0)
        .args([
            "--strict",
            "--noUncheckedIndexedAccess",
            "--exactOptionalPropertyTypes",
            "--noUnusedLocals",
            "--target",
            "ES2022",
            "--lib",
            "ES2022,DOM",
            "--module",
            "commonjs",
            "sdk.ts",
            "types.ts",
            "minimal.ts",
        ])
        .status()
        .unwrap();
    assert!(compiled.success());
    assert!(
        Command::new("node")
            .current_dir(&root.0)
            .arg("loopback.cjs")
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore = "manual warm benchmark, run with --release --ignored --nocapture"]
fn portable_contract_benchmark() {
    let contract = parse_and_validate(EXAMPLE.as_bytes()).unwrap();
    let _: String = emit_openapi(&contract);
    let _: String = emit_typescript(&contract);
    let samples: Vec<_> = (0..200)
        .map(|_| {
            let start = Instant::now();
            let contract = parse_and_validate(std::hint::black_box(EXAMPLE.as_bytes())).unwrap();
            std::hint::black_box((
                contract_hash(&contract),
                emit_openapi(&contract),
                emit_typescript(&contract),
            ));
            start.elapsed().as_nanos()
        })
        .collect();
    let mut sorted = samples.clone();
    sorted.sort_unstable();
    println!(
        "{}",
        json!({
            "fixture_bytes": EXAMPLE.len(),
            "cache": "warm",
            "samples_ns": samples,
            "p50_ns": sorted[99],
            "p95_ns": sorted[189],
            "p99_ns": sorted[197],
        })
    );
}
