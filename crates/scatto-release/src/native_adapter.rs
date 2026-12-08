//! Replay a pinned C ABI package with the extracted compiler and an empty cache.

use std::fs;
use std::path::Path;

use serde_json::json;

use crate::{
    ArchiveEntry, ReleaseError, clean_command, create_directory, read_component, require_success,
    sha256, sha256_file, write_archive,
};

const PACKAGE: &str = "scatto-labs/release-native-fixture";
const VERSION: &str = "0.1.0";
const MANIFEST: &str = "adapter.json";
const ARTIFACT: &str = "libadapter.a";
const REPORT: &str = "abi-probe.json";
const BUILD: &[&str] = &["build", "--locked", "--offline"];

pub(super) fn smoke(compiler: &Path, target: &str, work_dir: &Path) -> Result<(), ReleaseError> {
    let project = work_dir.join("native-adapter-project");
    let source_registry = work_dir.join("native-adapter-source-registry");
    let exported_registry = work_dir.join("native-adapter-exported-registry");
    let publisher_home = work_dir.join("native-adapter-publisher-home");
    let receiver_home = work_dir.join("native-adapter-receiver-home");
    let absent_registry = work_dir.join("native-adapter-no-registry");
    create_directory(&project.join("src"))?;
    let path = project.join("scatto.toml");
    fs::write(
        &path,
        "[package]\nname = \"native_adapter_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
    )
    .map_err(|error| ReleaseError::io("write native adapter smoke manifest", &path, error))?;
    let path = project.join("src/main.sctt");
    fs::write(
        &path,
        "import release_native_fixture.lib as fixture\nimport std.io\n\nfn main() -> Unit effects [Console] {\n    io.print_int(fixture.answer())\n}\n",
    )
    .map_err(|error| ReleaseError::io("write native adapter smoke source", &path, error))?;
    create_fixture_registry(&source_registry, target, work_dir)?;

    let invoke = |home: &Path, registry: &Path, args: &[&str]| {
        clean_command(compiler, &project, work_dir, args)
            .env("SCATTO_HOME", home)
            .env("SCATTO_REGISTRY", registry)
            .output()
            .map_err(|error| {
                ReleaseError::io("execute packaged native adapter smoke", compiler, error)
            })
    };
    let publish = |args: &[&str]| invoke(&publisher_home, &source_registry, args);
    require_success(
        &publish(&["add", &format!("{PACKAGE}@{VERSION}")])?,
        "packaged native adapter add",
    )?;
    require_success(&publish(&["fetch"])?, "packaged native adapter fetch")?;
    require_success(
        &publish(&[
            "adapter",
            "pin",
            "--package",
            PACKAGE,
            "--manifest",
            MANIFEST,
            "--target",
            target,
            "--bridge-abi",
            "1",
        ])?,
        "packaged native adapter pin",
    )?;
    let lock_path = project.join("scatto.lock");
    let lock = read_component(&lock_path)?;
    require_success(
        &publish(&[
            "adapter",
            "export-registry",
            "--out",
            "../native-adapter-exported-registry",
        ])?,
        "packaged native adapter export",
    )?;

    let rejected = invoke(&receiver_home, &absent_registry, BUILD)?;
    let diagnostic = String::from_utf8_lossy(&rejected.stderr);
    if rejected.status.code() != Some(3)
        || !diagnostic.contains(&format!(
            "package `{PACKAGE}` version `{VERSION}` is not present in the verified cache"
        ))
    {
        return Err(ReleaseError::new(format!(
            "packaged offline build did not reject the missing package: {}: {diagnostic}",
            rejected.status
        )));
    }

    require_success(
        &invoke(&receiver_home, &exported_registry, &["fetch"])?,
        "packaged exported native adapter fetch",
    )?;
    require_success(
        &invoke(&receiver_home, &absent_registry, BUILD)?,
        "packaged locked offline native adapter build",
    )?;
    if read_component(&lock_path)? != lock {
        return Err(ReleaseError::new(
            "native adapter smoke changed the lockfile",
        ));
    }

    let program = project.join("dist/program");
    let output = clean_command(&program, &project, work_dir, &[])
        .output()
        .map_err(|error| {
            ReleaseError::io("execute native adapter smoke program", &program, error)
        })?;
    require_success(&output, "packaged native adapter program")?;
    if output.stdout != b"42\n" || !output.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "unexpected native adapter smoke output: stdout={:?}, stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn create_fixture_registry(
    registry: &Path,
    target: &str,
    work_dir: &Path,
) -> Result<(), ReleaseError> {
    create_directory(&registry.join("archives"))?;
    let fixture = work_dir.join("native-adapter-c-fixture");
    create_directory(&fixture)?;
    for (name, source) in [
        (
            "adapter.c",
            "#include <stdint.h>\nint32_t scatto_release_fixture(int32_t value) { return value / 2; }\n",
        ),
        (
            "probe.c",
            "#include <stdint.h>\nextern int32_t scatto_release_fixture(int32_t value);\nint main(void) { return scatto_release_fixture(84) != 42; }\n",
        ),
    ] {
        let path = fixture.join(name);
        fs::write(&path, source)
            .map_err(|error| ReleaseError::io("write C ABI smoke fixture", &path, error))?;
    }
    for (tool, args) in [
        (
            "cc",
            &["-std=c11", "-Werror", "-c", "adapter.c", "-o", "adapter.o"][..],
        ),
        ("ar", &["crs", ARTIFACT, "adapter.o"][..]),
        (
            "cc",
            &["-std=c11", "-Werror", "probe.c", ARTIFACT, "-o", "probe"][..],
        ),
    ] {
        let output = clean_command(Path::new(tool), &fixture, work_dir, args)
            .output()
            .map_err(|error| ReleaseError::io("start C ABI smoke tool", Path::new(tool), error))?;
        require_success(&output, &format!("C ABI smoke tool {tool} {args:?}"))?;
    }
    let probe = fixture.join("probe");
    let output = clean_command(&probe, &fixture, work_dir, &[])
        .output()
        .map_err(|error| ReleaseError::io("execute C ABI smoke probe", &probe, error))?;
    require_success(&output, "C ABI smoke probe")?;

    let artifact = read_component(&fixture.join(ARTIFACT))?;
    let artifact_sha256 = sha256(&artifact);
    let manifest = json!({
        "schema": 1,
        "id": "release-native-fixture",
        "version": VERSION,
        "bridge": "c-abi",
        "bridge_abi": 1,
        "target": target,
        "artifact": ARTIFACT,
        "abi_probe": REPORT,
        "sha256": artifact_sha256,
        "license": "MIT",
        "effects": ["Native"],
        "permissions": ["native.library"],
        "symbols": [{
            "name": "scatto_release_fixture",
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
    let report = json!({
        "schema": 1,
        "target": target,
        "bridge_abi": 1,
        "manifest_sha256": sha256(manifest.as_bytes()),
        "artifact_sha256": artifact_sha256,
        "probe_sha256": sha256_file(&probe)?,
    })
    .to_string();
    let entries = [
        ("scatto.toml", b"[package]\nname = \"release_native_fixture\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n".to_vec()),
        ("src/lib.sctt", b"pub fn answer() -> Int {\n    return 42\n}\n".to_vec()),
        (MANIFEST, manifest.into_bytes()),
        (REPORT, report.into_bytes()),
        (ARTIFACT, artifact),
    ]
    .map(|(name, data)| ArchiveEntry {
        name: name.to_owned(),
        data,
        mode: 0o644,
        directory: false,
    });
    let relative_archive = "archives/release-native-fixture-0.1.0.tar.gz";
    let archive = registry.join(relative_archive);
    write_archive(&archive, &entries)?;
    let digest = sha256_file(&archive)?;
    let index = registry.join("index.toml");
    fs::write(
        &index,
        format!(
            "schema = 1\n\n[[package]]\nname = \"{PACKAGE}\"\nversion = \"{VERSION}\"\narchive = \"{relative_archive}\"\nsha256 = \"{digest}\"\n"
        ),
    )
    .map_err(|error| ReleaseError::io("write native adapter smoke registry index", &index, error))
}
