use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use scatto_build::{
    CBindingBundleAction, CBindingProbeOptions, Project, analyze_c_binding,
    process_c_binding_bundle, validate_locked_adapter, verify_c_binding_probe,
};
use scatto_package::{
    LockedNativeAdapter, LockedNativeAdapterBridge, Lockfile, PackageCache, PackageError,
    default_package_cache_root,
};
use serde::Serialize;

use crate::{
    ARG_APPROVE_EXECUTION, ARG_FROM, ARG_HEADER, ARG_JSON, ARG_MANIFEST, ARG_PLAN, ARG_POLICY,
    ARG_TARGET, COMMAND_VERIFY, EXIT_DIAGNOSTIC, EXIT_USAGE, metadata,
};

const ARG_PROBE: &str = "probe";
const ARG_PROBE_SHA256: &str = "probe-sha256";

pub(crate) fn c_header_command(name: &'static str, about: &'static str) -> Command {
    Command::new(name)
        .about(about)
        .arg(
            Arg::new(ARG_FROM)
                .long(ARG_FROM)
                .required(true)
                .value_parser(["c"]),
        )
        .arg(
            Arg::new(ARG_HEADER)
                .long(ARG_HEADER)
                .required(true)
                .value_name("FILE")
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(
            Arg::new(ARG_TARGET)
                .long(ARG_TARGET)
                .value_name("TRIPLE")
                .help("Target triple (defaults to the compiler target)"),
        )
}

pub(crate) fn analyze_header(
    matches: &ArgMatches,
    policy: Option<&Path>,
    json: bool,
    output: &mut impl Write,
) -> io::Result<u8> {
    let Some(header) = matches.get_one::<PathBuf>(ARG_HEADER) else {
        return Ok(EXIT_USAGE);
    };
    let target = matches
        .get_one::<String>(ARG_TARGET)
        .map_or(metadata::TARGET, String::as_str);
    let report = analyze_c_binding(header, target, policy);
    if json {
        serde_json::to_writer(&mut *output, &report)?;
        writeln!(output)?;
    } else {
        report.write_human(output)?;
    }
    Ok(if report.success() { 0 } else { EXIT_DIAGNOSTIC })
}

pub(crate) fn c_bundle_command(
    name: &'static str,
    about: &'static str,
    directory: &'static str,
    directory_label: &'static str,
) -> Command {
    let path_arg = |name, value_name| {
        Arg::new(name)
            .long(name)
            .required(true)
            .value_name(value_name)
            .value_parser(clap::value_parser!(PathBuf))
    };
    Command::new(name)
        .about(about)
        .arg(path_arg(ARG_PLAN, "JSON"))
        .arg(path_arg(ARG_HEADER, "FILE"))
        .arg(path_arg(ARG_POLICY, "TOML"))
        .arg(path_arg(directory, directory_label))
        .arg(
            Arg::new(ARG_JSON)
                .long(ARG_JSON)
                .action(ArgAction::SetTrue)
                .help("Write the versioned binding bundle report"),
        )
}

pub(crate) fn c_bundle_verify_command(directory: &'static str) -> Command {
    c_bundle_command(
        COMMAND_VERIFY,
        "Check generated binding files and optionally run a native ABI probe",
        directory,
        "DIR",
    )
    .arg(
        Arg::new(ARG_PROBE)
            .long(ARG_PROBE)
            .value_name("EXECUTABLE")
            .value_parser(clap::value_parser!(PathBuf))
            .requires_all([ARG_MANIFEST, ARG_APPROVE_EXECUTION])
            .help("Run the reviewed host probe linked to the adapter archive"),
    )
    .arg(
        Arg::new(ARG_MANIFEST)
            .long(ARG_MANIFEST)
            .value_name("FILE")
            .value_parser(clap::value_parser!(PathBuf))
            .requires(ARG_PROBE)
            .help("Adapter manifest inside the generated package directory"),
    )
    .arg(
        Arg::new(ARG_PROBE_SHA256)
            .long(ARG_PROBE_SHA256)
            .value_name("SHA256")
            .requires(ARG_PROBE)
            .help("Expected probe digest when the manifest has no ABI report"),
    )
    .arg(
        Arg::new(ARG_APPROVE_EXECUTION)
            .long(ARG_APPROVE_EXECUTION)
            .action(ArgAction::SetTrue)
            .requires(ARG_PROBE)
            .help("Approve running the specified ABI probe with the caller's OS permissions"),
    )
}

pub(crate) fn bundle(
    matches: &ArgMatches,
    action: CBindingBundleAction,
    directory: &str,
    output: &mut impl Write,
) -> io::Result<u8> {
    let (Some(plan), Some(header), Some(policy), Some(directory)) = (
        matches.get_one::<PathBuf>(ARG_PLAN),
        matches.get_one::<PathBuf>(ARG_HEADER),
        matches.get_one::<PathBuf>(ARG_POLICY),
        matches.get_one::<PathBuf>(directory),
    ) else {
        return Ok(EXIT_USAGE);
    };
    let report = if matches!(action, CBindingBundleAction::Verify)
        && let Some(executable) = matches.get_one::<PathBuf>(ARG_PROBE)
    {
        let Some(manifest) = matches.get_one::<PathBuf>(ARG_MANIFEST) else {
            return Ok(EXIT_USAGE);
        };
        verify_c_binding_probe(
            plan,
            header,
            policy,
            directory,
            CBindingProbeOptions {
                manifest,
                executable,
                executable_sha256: matches
                    .get_one::<String>(ARG_PROBE_SHA256)
                    .map(String::as_str),
                approved: matches.get_flag(ARG_APPROVE_EXECUTION),
            },
        )
    } else {
        process_c_binding_bundle(action, plan, header, policy, directory)
    };
    if matches.get_flag(ARG_JSON) {
        serde_json::to_writer(&mut *output, &report)?;
        writeln!(output)?;
    } else {
        report.write_human(output)?;
    }
    Ok(if report.success() { 0 } else { EXIT_DIAGNOSTIC })
}

#[derive(Serialize)]
struct Diagnostic {
    code: &'static str,
    message: String,
}

impl Diagnostic {
    fn new(code: &'static str, message: impl ToString) -> Self {
        Self {
            code,
            message: message.to_string(),
        }
    }
}

#[derive(Serialize)]
struct PinCheck<'a> {
    id: &'a str,
    package: &'a str,
    version: String,
    target: &'static str,
    bridge: &'static str,
    bridge_abi: Option<u32>,
    protocol: Option<&'static str>,
    manifest: &'a str,
    artifact_sha256: &'a str,
    archive_sha256: &'a str,
    abi_probe: Option<String>,
    diagnostic: Option<Diagnostic>,
}

#[derive(Serialize)]
struct DoctorReport<'a> {
    schema_version: u32,
    compiler_target: &'static str,
    ok: bool,
    diagnostic: Option<Diagnostic>,
    adapters: Vec<PinCheck<'a>>,
}

pub(crate) fn doctor(
    project: &Project,
    json: bool,
    require_probe: bool,
    output: &mut impl Write,
) -> io::Result<u8> {
    let dependencies = project.manifest().dependencies();
    let mut report = DoctorReport {
        schema_version: 1,
        compiler_target: metadata::TARGET,
        ok: true,
        diagnostic: None,
        adapters: Vec::new(),
    };
    let lock = match Lockfile::load(project.root()) {
        Ok(lock) => lock,
        Err(PackageError::LockMissing(_)) if dependencies.is_empty() => {
            return report.write(json, output);
        }
        Err(error) => {
            let code = match error {
                PackageError::LockMissing(_) => "bind.lock_missing",
                _ => "bind.lock_invalid",
            };
            report.ok = false;
            report.diagnostic = Some(Diagnostic::new(code, error));
            return report.write(json, output);
        }
    };
    if let Err(error) = lock.matches_manifest(dependencies) {
        report.ok = false;
        report.diagnostic = Some(Diagnostic::new("bind.lock_stale", error));
        return report.write(json, output);
    }

    if !lock.adapters().is_empty() {
        let cache = PackageCache::open_read_only(default_package_cache_root());
        for pin in lock.adapters() {
            let (bridge, bridge_abi, protocol) = match pin.bridge {
                LockedNativeAdapterBridge::CAbi { abi } => ("c-abi", Some(abi), None),
                LockedNativeAdapterBridge::Process { protocol } => {
                    ("process", None, Some(protocol.as_str()))
                }
            };
            let (abi_probe, diagnostic) = match inspect_pin(&lock, pin, &cache, require_probe) {
                Ok(probe) => (probe, None),
                Err(diagnostic) => {
                    report.ok = false;
                    (None, Some(diagnostic))
                }
            };
            report.adapters.push(PinCheck {
                id: &pin.id,
                package: pin.package.as_str(),
                version: pin.version.to_string(),
                target: pin.target.as_str(),
                bridge,
                bridge_abi,
                protocol,
                manifest: &pin.manifest,
                artifact_sha256: &pin.artifact_sha256,
                archive_sha256: &pin.archive_sha256,
                abi_probe,
                diagnostic,
            });
        }
    }
    report.write(json, output)
}

fn inspect_pin(
    lock: &Lockfile,
    pin: &LockedNativeAdapter,
    cache: &Result<PackageCache, PackageError>,
    require_probe: bool,
) -> Result<Option<String>, Diagnostic> {
    if pin.target.as_str() != metadata::TARGET {
        return Err(Diagnostic::new(
            "bind.target_mismatch",
            format!(
                "pinned target {} differs from compiler target {}",
                pin.target.as_str(),
                metadata::TARGET
            ),
        ));
    }
    let cache = cache.as_ref().map_err(|error| {
        Diagnostic::new(
            "bind.cache_unavailable",
            format!("{error}. Run `scatto fetch`."),
        )
    })?;
    let package = lock.package(&pin.package).ok_or_else(|| {
        Diagnostic::new(
            "bind.lock_invalid",
            "pinned package is absent from the lock",
        )
    })?;
    let installed = cache.inspect_locked(package).map_err(|error| {
        let code = match error {
            PackageError::PackageNotFetched { .. } => "bind.package_missing",
            _ => "bind.cache_invalid",
        };
        Diagnostic::new(code, error)
    })?;
    let adapter = validate_locked_adapter(pin, installed.root(), metadata::TARGET)
        .map_err(|error| Diagnostic::new("bind.adapter_invalid", error))?;
    if require_probe
        && matches!(pin.bridge, LockedNativeAdapterBridge::CAbi { .. })
        && adapter.abi_probe.is_none()
    {
        return Err(Diagnostic::new(
            "bind.probe_required",
            "pin a reviewed C-ABI package that declares a matching ABI probe report",
        ));
    }
    Ok(adapter.abi_probe)
}

impl DoctorReport<'_> {
    fn write(&self, json: bool, output: &mut impl Write) -> io::Result<u8> {
        if json {
            serde_json::to_writer(&mut *output, self)?;
            writeln!(output)?;
        } else {
            let status = if self.ok { "ok" } else { "error" };
            writeln!(
                output,
                "bind doctor: {status} ({} pinned adapters for {})",
                self.adapters.len(),
                self.compiler_target
            )?;
            if let Some(diagnostic) = &self.diagnostic {
                writeln!(output, "{}: {}", diagnostic.code, diagnostic.message)?;
            }
            for pin in &self.adapters {
                let bridge = match pin.bridge_abi {
                    Some(abi) => format!("C ABI {abi}"),
                    None => pin.protocol.unwrap_or(pin.bridge).to_owned(),
                };
                writeln!(
                    output,
                    "{}@{} ({}, {bridge})",
                    pin.package, pin.version, pin.target
                )?;
                writeln!(output, "  artifact SHA-256 {}", pin.artifact_sha256)?;
                writeln!(output, "  archive SHA-256 {}", pin.archive_sha256)?;
                if let Some(diagnostic) = &pin.diagnostic {
                    writeln!(output, "  {}: {}", diagnostic.code, diagnostic.message)?;
                } else if let Some(probe) = &pin.abi_probe {
                    writeln!(output, "  ABI probe report matched at {probe}")?;
                }
            }
        }
        Ok(if self.ok { 0 } else { EXIT_DIAGNOSTIC })
    }
}
