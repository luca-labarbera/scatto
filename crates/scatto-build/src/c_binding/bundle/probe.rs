use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::adapter_manifest::{
    MAX_NATIVE_ADAPTER_ARTIFACT_BYTES, sha256_bytes, valid_sha256, validate_native_adapter,
    validate_native_executable,
};
use crate::packages::native_adapter_host_target;
use crate::process::{run_silent_with_timeout, run_with_timeout};
use crate::project::create_private_directory;

use super::super::{BindingDiagnostic, ByteSpan, read_bytes};
use super::Bundle;

const STEP_TIMEOUT: Duration = Duration::from_secs(5);

pub struct CBindingProbeOptions<'a> {
    pub manifest: &'a Path,
    pub executable: &'a Path,
    pub executable_sha256: Option<&'a str>,
    pub approved: bool,
}

#[derive(Serialize)]
pub(super) struct NativeProbeReport {
    schema: u32,
    pub(super) target: String,
    pub(super) bridge_abi: u32,
    manifest_sha256: String,
    artifact_sha256: String,
    pub(super) probe_sha256: String,
}

pub(super) fn verify(
    bundle: &Bundle,
    directory: &Path,
    options: CBindingProbeOptions<'_>,
) -> Result<NativeProbeReport, BindingDiagnostic> {
    let target = bundle.target.to_string();
    if Some(target.as_str()) != native_adapter_host_target() {
        return Err(probe_error(
            "bind.probe_target",
            format!("cannot run a probe for {target} on this host"),
        ));
    }
    let bridge_abi = bundle.manifest_draft["bridge_abi"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value != 0)
        .ok_or_else(|| {
            probe_error(
                "bind.probe_manifest",
                "the plan is missing its C ABI version",
            )
        })?;
    let validated = validate_native_adapter(options.manifest, directory, &target, Some(bridge_abi))
        .map_err(|error| {
            BindingDiagnostic::new("bind.probe_manifest", error.to_string(), "manifest", None)
        })?;
    match_manifest(&validated.manifest_bytes, &bundle.manifest_draft)?;

    let expected = options
        .executable_sha256
        .or(validated.probe_sha256.as_deref())
        .ok_or_else(|| {
            probe_error(
                "bind.probe_hash_required",
                "supply --probe-sha256 or a matching ABI report that pins the executable",
            )
        })?;
    if !valid_sha256(expected) {
        return Err(probe_error(
            "bind.probe_hash",
            "the approved SHA-256 must contain 64 lowercase hexadecimal characters",
        ));
    }
    if validated
        .probe_sha256
        .as_deref()
        .is_some_and(|digest| digest != expected)
    {
        return Err(probe_error(
            "bind.probe_hash",
            "the approved SHA-256 differs from the ABI report",
        ));
    }
    let bytes = read_bytes(
        options.executable,
        "probe",
        MAX_NATIVE_ADAPTER_ARTIFACT_BYTES,
    )?;
    let actual = sha256_bytes(&bytes);
    if actual != expected {
        return Err(probe_error(
            "bind.probe_hash",
            "the probe executable differs from its approved SHA-256",
        ));
    }
    validate_native_executable(options.executable, &bytes, bundle.target)
        .map_err(|error| probe_error("bind.probe_executable", error.to_string()))?;

    let scratch = ProbeDirectory::create()
        .map_err(|error| probe_error("bind.probe_stage", error.to_string()))?;
    check_signatures(bundle, &scratch.0, &target)?;
    let executable = scratch.0.join("probe");
    stage_executable(&executable, &bytes)
        .map_err(|error| probe_error("bind.probe_stage", error.to_string()))?;
    let mut command = Command::new(executable);
    command.current_dir(&scratch.0).env_clear();
    let (status, timed_out) = run_silent_with_timeout(command, STEP_TIMEOUT)
        .map_err(|error| probe_error("bind.probe_launch", error.to_string()))?;
    if timed_out {
        return Err(probe_error(
            "bind.probe_timeout",
            "the native ABI probe exceeded five seconds",
        ));
    }
    if !status.success() {
        return Err(probe_error(
            "bind.probe_failed",
            format!("the native ABI probe returned {status}"),
        ));
    }
    Ok(NativeProbeReport {
        schema: 1,
        target,
        bridge_abi,
        manifest_sha256: sha256_bytes(&validated.manifest_bytes),
        artifact_sha256: validated.manifest.sha256,
        probe_sha256: actual,
    })
}

fn match_manifest(bytes: &[u8], draft: &Value) -> Result<(), BindingDiagnostic> {
    let mismatch = || {
        BindingDiagnostic::new(
            "bind.probe_plan_mismatch",
            "the adapter metadata and symbols must match the generated manifest draft",
            "manifest",
            Some(ByteSpan {
                start: 0,
                end: bytes.len(),
            }),
        )
    };
    let manifest: Value = serde_json::from_slice(bytes).map_err(|_| mismatch())?;
    let fields = draft.as_object().ok_or_else(mismatch)?;
    let matches = fields.iter().all(|(field, planned)| {
        let actual = &manifest[field];
        match field.as_str() {
            "effects" | "permissions" | "symbols" => actual
                .as_array()
                .zip(planned.as_array())
                .is_some_and(|(actual, planned)| {
                    actual.len() == planned.len()
                        && planned.iter().all(|item| actual.contains(item))
                }),
            _ => actual == planned,
        }
    });
    if matches { Ok(()) } else { Err(mismatch()) }
}

fn check_signatures(
    bundle: &Bundle,
    scratch: &Path,
    target: &str,
) -> Result<(), BindingDiagnostic> {
    for file in bundle
        .files
        .iter()
        .filter(|file| matches!(file.path, "abi-check.c" | "upstream.h"))
    {
        fs::write(scratch.join(file.path), &file.contents)
            .map_err(|error| probe_error("bind.probe_stage", error.to_string()))?;
    }
    let mut command = Command::new("/usr/bin/clang");
    command
        .current_dir(scratch)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .args([
            "--no-default-config",
            "-std=c17",
            "-fsyntax-only",
            "-fno-color-diagnostics",
            "-fno-modules",
            "-target",
            target,
            "abi-check.c",
        ]);
    let output = run_with_timeout(command, STEP_TIMEOUT)
        .map_err(|error| probe_error("bind.probe_compiler", error.to_string()))?;
    if output.timed_out {
        return Err(probe_error(
            "bind.probe_timeout",
            "the ABI signature check exceeded five seconds",
        ));
    }
    if !output.status.success() {
        return Err(probe_error(
            "bind.probe_signature",
            format!(
                "abi-check.c failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(())
}

fn stage_executable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o700);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)
}

struct ProbeDirectory(PathBuf);

impl ProbeDirectory {
    fn create() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir().canonicalize()?;
        for _ in 0..32 {
            let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!("scatto-abi-probe-{}-{nonce}", std::process::id()));
            match create_private_directory(&candidate) {
                Ok(()) => return Ok(Self(candidate)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "cannot reserve a native ABI probe directory",
        ))
    }
}

impl Drop for ProbeDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn probe_error(code: &'static str, message: impl Into<String>) -> BindingDiagnostic {
    BindingDiagnostic::new(code, message, "probe", None)
}
