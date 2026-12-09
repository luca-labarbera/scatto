use std::io::{self, Write};
use std::path::Path;

use scatto_build::{
    NativeAdapterBridge, Project, export_locked_registry, validate_native_adapter_manifest,
};
use scatto_package::PackageId;
use serde_json::json;

use crate::{EXIT_DIAGNOSTIC, EXIT_USAGE};

pub fn export_registry(
    project: &Project,
    destination: &Path,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    match export_locked_registry(project, destination) {
        Ok(count) => {
            writeln!(
                stdout,
                "exported {count} locked package(s) to {}",
                destination.display()
            )?;
            Ok(0)
        }
        Err(error) => crate::write_package_error(&error, stderr),
    }
}

pub(crate) struct ValidationOptions<'a> {
    pub manifest: Option<&'a Path>,
    pub package_root: Option<&'a Path>,
    pub target: Option<&'a str>,
    pub bridge_abi: Option<u32>,
    pub require_probe: bool,
    pub json: bool,
}

pub(crate) fn validate(
    options: ValidationOptions<'_>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let (Some(manifest_path), Some(package_root), Some(target)) =
        (options.manifest, options.package_root, options.target)
    else {
        writeln!(
            stderr,
            "scatto: manifest, package root and target are required"
        )?;
        return Ok(EXIT_USAGE);
    };

    let manifest = match validate_native_adapter_manifest(
        manifest_path,
        package_root,
        target,
        options.bridge_abi,
    ) {
        Ok(manifest) => manifest,
        Err(error) => {
            return validation_error(
                options.json,
                "adapter.invalid",
                &error.to_string(),
                stdout,
                stderr,
            );
        }
    };

    let c_abi = matches!(manifest.bridge, NativeAdapterBridge::CAbi { .. });
    if options.require_probe && (!c_abi || manifest.abi_probe.is_none()) {
        let (code, message) = if c_abi {
            (
                "adapter.probe_required",
                "the C-ABI adapter must declare a matching ABI probe report",
            )
        } else {
            (
                "adapter.probe_inapplicable",
                "ABI probe reports apply to C-ABI adapters",
            )
        };
        return validation_error(options.json, code, message, stdout, stderr);
    }

    if options.json {
        let (kind, abi, protocol) = match &manifest.bridge {
            NativeAdapterBridge::CAbi { abi, .. } => ("c-abi", Some(*abi), None),
            NativeAdapterBridge::Process { process } => {
                ("process", None, Some(process.protocol.to_string()))
            }
        };
        writeln!(
            stdout,
            "{}",
            json!({
                "schema_version": 1,
                "ok": true,
                "adapter": {
                    "id": manifest.id,
                    "version": manifest.version.to_string(),
                    "manifest_schema": manifest.schema,
                    "target": manifest.target.to_string(),
                    "bridge": kind,
                    "bridge_abi": abi,
                    "protocol": protocol,
                    "artifact": manifest.artifact,
                    "artifact_sha256": manifest.sha256,
                    "abi_probe": manifest.abi_probe,
                },
                "diagnostic": null,
            })
        )?;
        return Ok(0);
    }

    let bridge = match &manifest.bridge {
        NativeAdapterBridge::CAbi { abi, .. } => format!("C ABI {abi}"),
        NativeAdapterBridge::Process { .. } => "process protocol".to_owned(),
    };
    let probe = if manifest.abi_probe.is_some() {
        ", ABI probe report matched"
    } else {
        ""
    };
    writeln!(
        stdout,
        "validated adapter {}@{} ({bridge}, target {}, format/symbols verified, sha256 {}{probe})",
        manifest.id, manifest.version, manifest.target, manifest.sha256
    )?;
    Ok(0)
}

fn validation_error(
    json_output: bool,
    code: &str,
    message: &str,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    if json_output {
        writeln!(
            stdout,
            "{}",
            json!({
                "schema_version": 1,
                "ok": false,
                "adapter": null,
                "diagnostic": {"code": code, "message": message},
            })
        )?;
    } else {
        writeln!(stderr, "scatto: {message}")?;
    }
    Ok(EXIT_DIAGNOSTIC)
}

pub fn pin(
    project_root: &Path,
    package: Option<&str>,
    manifest_path: Option<&str>,
    target: Option<&str>,
    bridge_abi: Option<u32>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let (Some(package), Some(manifest_path), Some(target)) = (package, manifest_path, target)
    else {
        writeln!(
            stderr,
            "scatto: package, relative manifest path and target are required"
        )?;
        return Ok(EXIT_USAGE);
    };
    let package = match PackageId::parse(package) {
        Ok(package) => package,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(error.exit_code());
        }
    };

    let lock = match scatto_build::pin_native_adapter(
        project_root,
        &package,
        manifest_path,
        target,
        bridge_abi,
    ) {
        Ok(lock) => lock,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(error.exit_code());
        }
    };
    let Some(adapter) = lock
        .adapters()
        .iter()
        .find(|adapter| adapter.package == package)
    else {
        writeln!(
            stderr,
            "scatto: pin operation returned no adapter for package `{package}`"
        )?;
        return Ok(EXIT_DIAGNOSTIC);
    };
    let bridge = match &adapter.bridge {
        scatto_package::LockedNativeAdapterBridge::CAbi { abi } => format!("C ABI {abi}"),
        scatto_package::LockedNativeAdapterBridge::Process { protocol } => {
            format!("process protocol {}", protocol.as_str())
        }
    };
    writeln!(
        stdout,
        "pinned adapter {}@{} ({bridge}, target {}, sha256 {}) from package {}",
        adapter.id,
        adapter.version,
        adapter.target.as_str(),
        adapter.artifact_sha256,
        adapter.package
    )?;
    Ok(0)
}

pub fn unpin(
    project_root: &Path,
    package: Option<&str>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(package) = package else {
        writeln!(stderr, "scatto: package identity is required")?;
        return Ok(EXIT_USAGE);
    };
    let package = match PackageId::parse(package) {
        Ok(package) => package,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(error.exit_code());
        }
    };

    match scatto_build::unpin_native_adapter(project_root, &package) {
        Ok(_) => {
            writeln!(
                stdout,
                "removed native adapter pin for package {package}; package dependency remains in scatto.toml"
            )?;
            Ok(0)
        }
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            Ok(error.exit_code())
        }
    }
}
