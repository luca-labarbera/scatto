use std::io::{self, Write};
use std::path::Path;

use scatto_build::{NativeAdapterBridge, Project, registry_root, validate_native_adapter_manifest};
use scatto_package::{Lockfile, PackageId, Registry};

use crate::{EXIT_DIAGNOSTIC, EXIT_USAGE};

pub fn export_registry(
    project: &Project,
    destination: &Path,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let result = (|| {
        let lock = Lockfile::load(project.root())?;
        lock.matches_manifest(project.manifest().dependencies())?;
        Registry::open(registry_root())?.export_locked(&lock, destination)
    })();
    match result {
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

pub fn validate(
    manifest_path: Option<&str>,
    package_root: Option<&str>,
    target: Option<&str>,
    bridge_abi: Option<u32>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let (Some(manifest_path), Some(package_root), Some(target)) =
        (manifest_path, package_root, target)
    else {
        writeln!(
            stderr,
            "scatto: manifest, package root and target are required"
        )?;
        return Ok(EXIT_USAGE);
    };

    let manifest = match validate_native_adapter_manifest(
        Path::new(manifest_path),
        Path::new(package_root),
        target,
        bridge_abi,
    ) {
        Ok(manifest) => manifest,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_DIAGNOSTIC);
        }
    };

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
