mod probe;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::adapter_manifest::{NativeAdapterTarget, valid_symbol_name};

use super::{
    BindingDiagnostic, ByteSpan, CSignature, SCALAR_TYPES, analyze_with_snapshot, digest, read_text,
};
pub use probe::CBindingProbeOptions;
use probe::NativeProbeReport;

const MAX_GENERATED_TEXT_BYTES: u64 = 2 * 1024 * 1024;
const GENERATED_SOURCE: &str = "generated";

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CBindingBundleAction {
    Generate,
    Verify,
}

#[derive(Serialize)]
struct GeneratedFileHash {
    path: &'static str,
    sha256: String,
}

#[derive(Serialize)]
pub struct CBindingBundleReport {
    schema_version: u32,
    action: CBindingBundleAction,
    target: Option<String>,
    files: Vec<GeneratedFileHash>,
    diagnostic: Option<BindingDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_probe: Option<NativeProbeReport>,
    ok: bool,
}

impl CBindingBundleReport {
    pub fn success(&self) -> bool {
        self.ok
    }

    pub fn write_human(&self, output: &mut impl Write) -> io::Result<()> {
        if let Some(diagnostic) = &self.diagnostic {
            return writeln!(
                output,
                "{} [{}] {}",
                diagnostic.source, diagnostic.code, diagnostic.message
            );
        }
        let verb = match self.action {
            CBindingBundleAction::Generate => "generated",
            CBindingBundleAction::Verify => "verified",
        };
        for file in &self.files {
            writeln!(output, "{verb} {} SHA-256 {}", file.path, file.sha256)?;
        }
        if let Some(probe) = &self.native_probe {
            writeln!(
                output,
                "native ABI probe passed for {} with bridge ABI {} (SHA-256 {})",
                probe.target, probe.bridge_abi, probe.probe_sha256
            )?;
        }
        Ok(())
    }
}

struct GeneratedFile {
    path: &'static str,
    contents: String,
}

struct Bundle {
    target: NativeAdapterTarget,
    manifest_draft: Value,
    files: Vec<GeneratedFile>,
}

/// Rebuilds the binding plan from explicit local inputs before generating
/// sources or comparing them with a previous generation.
pub fn process_c_binding_bundle(
    action: CBindingBundleAction,
    plan: &Path,
    header: &Path,
    policy: &Path,
    directory: &Path,
) -> CBindingBundleReport {
    let result = prepare_bundle(plan, header, policy).and_then(|bundle| {
        match action {
            CBindingBundleAction::Generate => write_bundle(directory, &bundle.files)?,
            CBindingBundleAction::Verify => verify_bundle(directory, &bundle.files)?,
        }
        Ok((bundle, None))
    });
    bundle_report(action, result)
}

/// Performs the ordinary bundle checks before running an explicitly
/// approved native ABI probe for the reviewed adapter archive.
pub fn verify_c_binding_probe(
    plan: &Path,
    header: &Path,
    policy: &Path,
    directory: &Path,
    options: CBindingProbeOptions<'_>,
) -> CBindingBundleReport {
    let result = if options.approved {
        prepare_bundle(plan, header, policy).and_then(|bundle| {
            verify_bundle(directory, &bundle.files)?;
            let report = probe::verify(&bundle, directory, options)?;
            Ok((bundle, Some(report)))
        })
    } else {
        Err(BindingDiagnostic::new(
            "bind.probe_not_approved",
            "native probes require --approve-execution",
            "command",
            None,
        ))
    };
    bundle_report(CBindingBundleAction::Verify, result)
}

fn bundle_report(
    action: CBindingBundleAction,
    result: Result<(Bundle, Option<NativeProbeReport>), BindingDiagnostic>,
) -> CBindingBundleReport {
    match result {
        Ok((bundle, native_probe)) => CBindingBundleReport {
            schema_version: 1,
            action,
            target: Some(bundle.target.to_string()),
            files: bundle
                .files
                .into_iter()
                .map(|file| GeneratedFileHash {
                    path: file.path,
                    sha256: digest(&file.contents),
                })
                .collect(),
            diagnostic: None,
            native_probe,
            ok: true,
        },
        Err(diagnostic) => CBindingBundleReport {
            schema_version: 1,
            action,
            target: None,
            files: Vec::new(),
            diagnostic: Some(diagnostic),
            native_probe: None,
            ok: false,
        },
    }
}

fn prepare_bundle(plan: &Path, header: &Path, policy: &Path) -> Result<Bundle, BindingDiagnostic> {
    let saved_text = read_text(plan, "plan", MAX_GENERATED_TEXT_BYTES)?;
    let plan_error = |code, message: &str| {
        BindingDiagnostic::new(code, message, "plan", Some(ByteSpan::whole(&saved_text)))
    };
    let saved: Value = serde_json::from_str(&saved_text)
        .map_err(|error| plan_error("bind.plan_invalid", &error.to_string()))?;
    let target = saved["target"]
        .as_str()
        .and_then(NativeAdapterTarget::parse)
        .filter(|_| saved["schema_version"] == 1 && saved["mode"] == "plan" && saved["ok"] == true)
        .ok_or_else(|| {
            plan_error(
                "bind.plan_invalid",
                "provide a successful v1 C binding plan",
            )
        })?;
    let (fresh, snapshot) = analyze_with_snapshot(header, &target.to_string(), Some(policy));
    let snapshot = match snapshot {
        Some(source) => source,
        None => {
            return Err(fresh.diagnostics.into_iter().next().unwrap_or_else(|| {
                plan_error("bind.plan_invalid", "cannot rebuild the binding plan")
            }));
        }
    };
    if saved["header_sha256"].as_str() != fresh.header_sha256.as_deref() {
        return Err(plan_error(
            "bind.plan_stale",
            "the header changed; rerun scatto bind plan",
        ));
    }
    if saved["policy_sha256"].as_str() != fresh.policy_sha256.as_deref() {
        return Err(plan_error(
            "bind.plan_stale",
            "the policy changed; rerun scatto bind plan",
        ));
    }
    let rebuilt = serde_json::to_value(&fresh)
        .map_err(|error| plan_error("bind.plan_invalid", &error.to_string()))?;
    if saved != rebuilt {
        return Err(plan_error(
            "bind.plan_mismatch",
            "the saved plan differs from the rebuilt plan",
        ));
    }

    let signatures: BTreeMap<_, _> = fresh
        .declarations
        .iter()
        .filter_map(|declaration| {
            declaration
                .name
                .as_deref()
                .zip(declaration.signature.as_ref())
        })
        .collect();
    let declared_names: BTreeSet<_> = fresh
        .declarations
        .iter()
        .filter_map(|declaration| declaration.name.as_deref())
        .collect();
    let mut draft = fresh.manifest_draft.ok_or_else(|| {
        plan_error(
            "bind.plan_invalid",
            "the rebuilt plan contains no manifest draft",
        )
    })?;
    let id = draft["id"]
        .as_str()
        .ok_or_else(|| {
            plan_error(
                "bind.plan_invalid",
                "the draft is missing its adapter identifier",
            )
        })?
        .replace('-', "_");
    let symbols = draft["symbols"]
        .as_array_mut()
        .ok_or_else(|| plan_error("bind.plan_invalid", "the draft is missing its symbols"))?;

    let mut interface = String::from("#pragma once\n#include <stdint.h>\n\n");
    let target_check = match target {
        NativeAdapterTarget::Aarch64AppleDarwin => {
            "defined(__APPLE__) && defined(__MACH__) && defined(__aarch64__)"
        }
        NativeAdapterTarget::X86_64UnknownLinuxGnu => "defined(__linux__) && defined(__x86_64__)",
    };
    let preamble = format!(
        "#if !({target_check})\n#error \"Scatto C binding target mismatch: {target}\"\n#endif\n\n_Static_assert(sizeof(float) == 4 && sizeof(double) == 8, \"Scatto C binding float widths differ\");\n\n"
    );
    let mut source = format!("#include \"adapter.h\"\n\n{preamble}");
    let mut signature_checks = format!(
        "/* Check this unit with -fsyntax-only. */\n#include <stdint.h>\n#include \"upstream.h\"\n\n{preamble}"
    );
    for symbol in symbols {
        let name = symbol["name"].as_str().ok_or_else(|| {
            plan_error("bind.plan_invalid", "a selected symbol is missing its name")
        })?;
        let signature = signatures.get(name).ok_or_else(|| {
            plan_error(
                "bind.plan_invalid",
                "a selected symbol has no supported prototype",
            )
        })?;
        let wrapper = format!("scatto_bind_{id}_{name}");
        if !valid_symbol_name(&wrapper) || declared_names.contains(wrapper.as_str()) {
            return Err(plan_error(
                "bind.generated_symbol",
                &format!(
                    "generated C symbol {wrapper} exceeds the symbol limit or conflicts with an existing declaration"
                ),
            ));
        }
        let Some(fragments) = forwarding_source(signature, name, &wrapper) else {
            return Err(plan_error(
                "bind.plan_invalid",
                "a selected signature is outside the scalar profile",
            ));
        };
        interface.push_str(&fragments.prototype);
        source.push_str(&fragments.definition);
        signature_checks.push_str(&fragments.signature_check);
        symbol["name"] = Value::String(wrapper);
    }
    let draft_text = serde_json::to_string_pretty(&draft)
        .map_err(|error| plan_error("bind.plan_invalid", &error.to_string()))?;
    Ok(Bundle {
        target,
        manifest_draft: draft,
        files: vec![
            GeneratedFile {
                path: "adapter.c",
                contents: source,
            },
            GeneratedFile {
                path: "adapter.h",
                contents: interface,
            },
            GeneratedFile {
                path: "adapter.draft.json",
                contents: format!("{draft_text}\n"),
            },
            GeneratedFile {
                path: "abi-check.c",
                contents: signature_checks,
            },
            GeneratedFile {
                path: "upstream.h",
                contents: snapshot,
            },
        ],
    })
}

struct CFragments {
    prototype: String,
    definition: String,
    signature_check: String,
}

fn forwarding_source(signature: &CSignature, name: &str, wrapper: &str) -> Option<CFragments> {
    let result = c_spelling(signature.result)?;
    let types = signature
        .parameters
        .iter()
        .map(|ty| c_spelling(ty))
        .collect::<Option<Vec<_>>>()?;
    let arguments: Vec<_> = (0..types.len())
        .map(|index| {
            let argument = format!("argument_{index}");
            if argument == name {
                format!("{argument}_value")
            } else {
                argument
            }
        })
        .collect();
    let return_statement = if result == "void" { "" } else { "return " };
    let type_list = if types.is_empty() {
        "void".to_owned()
    } else {
        types.join(", ")
    };
    let parameters = if types.is_empty() {
        "void".to_owned()
    } else {
        types
            .iter()
            .zip(&arguments)
            .map(|(ty, name)| format!("{ty} {name}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let prototype = format!("{result} {wrapper}({parameters})");
    let call = arguments.join(", ");
    let definition = format!(
        "extern {result} {name}({type_list});\n{prototype} {{\n    {return_statement}{name}({call});\n}}\n\n"
    );
    let signature_check = format!(
        "_Static_assert(_Generic(&{name}, {result} (*)({type_list}): 1, default: 0), \"Scatto C binding signature mismatch: {name}\");\n"
    );
    Some(CFragments {
        prototype: format!("{prototype};\n"),
        definition,
        signature_check,
    })
}

fn c_spelling(ty: &str) -> Option<&'static str> {
    if ty == "void" {
        return Some("void");
    }
    SCALAR_TYPES
        .iter()
        .find_map(|&(c, abi)| (ty == abi).then_some(c))
}

fn write_bundle(directory: &Path, files: &[GeneratedFile]) -> Result<(), BindingDiagnostic> {
    fs::create_dir(directory).map_err(|error| {
        generated_error(
            if error.kind() == io::ErrorKind::AlreadyExists {
                "bind.output_exists"
            } else {
                "bind.output_io"
            },
            format!("cannot create {}: {error}", directory.display()),
        )
    })?;
    let mut created = Vec::new();
    let result = files.iter().try_for_each(|file| {
        let path = directory.join(file.path);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        created.push(path);
        output.write_all(file.contents.as_bytes())?;
        output.sync_all()
    });
    if let Err(error) = result {
        for path in created {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(directory);
        return Err(generated_error(
            "bind.output_io",
            format!("cannot write C binding bundle: {error}"),
        ));
    }
    Ok(())
}

fn verify_bundle(directory: &Path, files: &[GeneratedFile]) -> Result<(), BindingDiagnostic> {
    let metadata = fs::symlink_metadata(directory).map_err(|error| {
        generated_error(
            "bind.generated_unreadable",
            format!("cannot inspect {}: {error}", directory.display()),
        )
    })?;
    if !metadata.is_dir() {
        return Err(generated_error(
            "bind.generated_unreadable",
            "the bundle must be a non-symlink directory",
        ));
    }
    for file in files {
        let actual = read_text(
            &directory.join(file.path),
            GENERATED_SOURCE,
            MAX_GENERATED_TEXT_BYTES,
        )
        .map_err(|diagnostic| generated_error("bind.generated_unreadable", diagnostic.message))?;
        if actual != file.contents {
            let start = actual
                .bytes()
                .zip(file.contents.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| actual.len().min(file.contents.len()));
            let span = ByteSpan {
                start,
                end: (start + 1).min(actual.len()),
            };
            return Err(BindingDiagnostic::new(
                "bind.generated_changed",
                format!("{} differs from the regenerated bundle", file.path),
                GENERATED_SOURCE,
                Some(span),
            ));
        }
    }
    Ok(())
}

fn generated_error(code: &'static str, message: impl Into<String>) -> BindingDiagnostic {
    BindingDiagnostic::new(code, message, GENERATED_SOURCE, None)
}
