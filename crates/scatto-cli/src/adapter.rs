use std::io::{self, Write};
use std::path::Path;

use scatto_build::{NativeAdapterBridge, validate_native_adapter_manifest};

use crate::{EXIT_DIAGNOSTIC, EXIT_USAGE};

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
    writeln!(
        stdout,
        "validated adapter {}@{} ({bridge}, target {}, format/symbols verified, sha256 {})",
        manifest.id, manifest.version, manifest.target, manifest.sha256
    )?;
    Ok(0)
}
