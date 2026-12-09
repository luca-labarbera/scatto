//! C header inspection, binding plans and reviewable scalar facades.

mod bundle;
mod header;

pub use bundle::{
    CBindingBundleAction, CBindingBundleReport, CBindingProbeOptions, process_c_binding_bundle,
    verify_c_binding_probe,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{OpenOptions, symlink_metadata};
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use toml::Spanned;

use crate::adapter_manifest::{
    MAX_NATIVE_ADAPTER_SYMBOLS, NativeAdapterTarget, valid_symbol_name, validate_adapter_identity,
    validate_effects, validate_permissions,
};

const MAX_SOURCE_BYTES: u64 = 64 * 1024;
const SCALAR_TYPES: [(&str, &str); 10] = [
    ("int8_t", "i8"),
    ("uint8_t", "u8"),
    ("int16_t", "i16"),
    ("uint16_t", "u16"),
    ("int32_t", "i32"),
    ("uint32_t", "u32"),
    ("int64_t", "i64"),
    ("uint64_t", "u64"),
    ("float", "f32"),
    ("double", "f64"),
];

#[derive(Clone, Copy, Serialize)]
pub(super) struct ByteSpan {
    start: usize,
    end: usize,
}

impl ByteSpan {
    fn at(start: usize) -> Self {
        Self {
            start,
            end: start + 1,
        }
    }

    fn whole(text: &str) -> Self {
        Self {
            start: 0,
            end: text.len(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct BindingDiagnostic {
    code: &'static str,
    message: String,
    source: &'static str,
    span: Option<ByteSpan>,
}

impl BindingDiagnostic {
    fn new(
        code: &'static str,
        message: impl Into<String>,
        source: &'static str,
        span: Option<ByteSpan>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            source,
            span,
        }
    }
}

#[derive(PartialEq, Eq, Serialize)]
pub(super) struct CSignature {
    parameters: Vec<&'static str>,
    result: &'static str,
}

impl CSignature {
    fn render(&self) -> String {
        format!("({}) -> {}", self.parameters.join(", "), self.result)
    }
}

#[derive(Serialize)]
pub(super) struct CDeclaration {
    name: Option<String>,
    kind: String,
    span: ByteSpan,
    signature: Option<CSignature>,
    diagnostic: Option<BindingDiagnostic>,
}

#[derive(Serialize)]
pub struct CBindingReport {
    schema_version: u32,
    mode: &'static str,
    target: String,
    header_sha256: Option<String>,
    policy_sha256: Option<String>,
    declarations: Vec<CDeclaration>,
    manifest_draft: Option<Value>,
    diagnostics: Vec<BindingDiagnostic>,
    ok: bool,
}

impl CBindingReport {
    pub fn success(&self) -> bool {
        self.ok
    }

    pub fn write_human(&self, output: &mut impl std::io::Write) -> std::io::Result<()> {
        writeln!(output, "bind {} for {}", self.mode, self.target)?;
        if let Some(hash) = &self.header_sha256 {
            writeln!(output, "header SHA-256 {hash}")?;
        }
        for declaration in &self.declarations {
            let name = declaration.name.as_deref().unwrap_or(&declaration.kind);
            if let Some(signature) = &declaration.signature {
                writeln!(output, "{name} {}", signature.render())?;
            } else if let Some(diagnostic) = &declaration.diagnostic {
                writeln!(
                    output,
                    "{name} [{}] {}",
                    diagnostic.code, diagnostic.message
                )?;
            }
        }
        for diagnostic in &self.diagnostics {
            writeln!(
                output,
                "{} [{}] {}",
                diagnostic.source, diagnostic.code, diagnostic.message
            )?;
        }
        Ok(())
    }
}

/// Inventories C declarations and optionally drafts the explicitly selected
/// symbols. The only external tool is the local syntax-only Clang frontend.
pub fn analyze_c_binding(header: &Path, target: &str, policy: Option<&Path>) -> CBindingReport {
    analyze_with_snapshot(header, target, policy).0
}

fn analyze_with_snapshot(
    header: &Path,
    target: &str,
    policy: Option<&Path>,
) -> (CBindingReport, Option<String>) {
    let mut report = CBindingReport {
        schema_version: 1,
        mode: if policy.is_some() { "plan" } else { "inspect" },
        target: target.to_owned(),
        header_sha256: None,
        policy_sha256: None,
        declarations: Vec::new(),
        manifest_draft: None,
        diagnostics: Vec::new(),
        ok: false,
    };
    let snapshot = match prepare_report(&mut report, header, target, policy) {
        Ok(snapshot) => {
            report.ok = true;
            Some(snapshot)
        }
        Err(diagnostic) => {
            report.diagnostics.push(diagnostic);
            None
        }
    };
    (report, snapshot)
}

fn prepare_report(
    report: &mut CBindingReport,
    header: &Path,
    target: &str,
    policy: Option<&Path>,
) -> Result<String, BindingDiagnostic> {
    let target = NativeAdapterTarget::parse(target).ok_or_else(|| {
        BindingDiagnostic::new(
            "bind.target",
            "choose aarch64-apple-darwin or x86_64-unknown-linux-gnu",
            "command",
            None,
        )
    })?;
    let source = read_text(header, "header", MAX_SOURCE_BYTES)?;
    report.header_sha256 = Some(digest(&source));
    report.declarations = header::inspect(&source, target)?;
    if let Some(policy) = policy {
        let source = read_text(policy, "policy", MAX_SOURCE_BYTES)?;
        report.policy_sha256 = Some(digest(&source));
        report.manifest_draft = Some(draft(&source, target, &report.declarations)?);
    }
    Ok(source)
}

fn read_text(path: &Path, kind: &'static str, limit: u64) -> Result<String, BindingDiagnostic> {
    String::from_utf8(read_bytes(path, kind, limit)?).map_err(|error| {
        let start = error.utf8_error().valid_up_to();
        BindingDiagnostic::new(
            "bind.input_utf8",
            "use UTF-8 input",
            kind,
            Some(ByteSpan::at(start)),
        )
    })
}

fn read_bytes(path: &Path, kind: &'static str, limit: u64) -> Result<Vec<u8>, BindingDiagnostic> {
    let report = |code, message| BindingDiagnostic::new(code, message, kind, None);
    let metadata = symlink_metadata(path).map_err(|error| {
        report(
            "bind.input",
            format!("cannot inspect {}: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(report(
            "bind.input",
            format!("{} must be a regular non-symlink file", path.display()),
        ));
    }
    let limit_error = || {
        report(
            "bind.input_limit",
            format!("the input exceeds {limit} bytes"),
        )
    };
    if metadata.len() > limit {
        return Err(limit_error());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|error| {
        report(
            "bind.input",
            format!("cannot open {}: {error}", path.display()),
        )
    })?;
    let metadata = file.metadata().map_err(|error| {
        report(
            "bind.input",
            format!("cannot inspect {}: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(report(
            "bind.input",
            format!("{} must be a regular file", path.display()),
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            report(
                "bind.input",
                format!("cannot read {}: {error}", path.display()),
            )
        })?;
    if bytes.len() as u64 > limit {
        return Err(limit_error());
    }
    Ok(bytes)
}

fn digest(source: &str) -> String {
    format!("{:x}", Sha256::digest(source.as_bytes()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema: u32,
    id: String,
    version: String,
    bridge_abi: u32,
    license: String,
    effects: Vec<String>,
    permissions: Vec<String>,
    symbols: BTreeMap<String, Spanned<SymbolPolicy>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SymbolPolicy {
    threading: Threading,
    may_block: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Threading {
    CallerThread,
    SerializedWorker,
}

fn draft(
    source: &str,
    target: NativeAdapterTarget,
    declarations: &[CDeclaration],
) -> Result<Value, BindingDiagnostic> {
    let invalid = |message| {
        BindingDiagnostic::new(
            "bind.policy_invalid",
            message,
            "policy",
            Some(ByteSpan::whole(source)),
        )
    };
    let policy: Policy = toml::from_str(source).map_err(|error| {
        let span = error.span().map(|range| ByteSpan {
            start: range.start,
            end: range.end,
        });
        BindingDiagnostic::new("bind.policy_invalid", error.message(), "policy", span)
    })?;
    if policy.schema != 1 || policy.bridge_abi == 0 {
        return Err(invalid(
            "policy schema must be 1 and bridge_abi must be positive".to_owned(),
        ));
    }
    if policy.symbols.is_empty() || policy.symbols.len() > MAX_NATIVE_ADAPTER_SYMBOLS {
        return Err(invalid("select between one and 512 symbols".to_owned()));
    }
    let version = validate_adapter_identity(&policy.id, &policy.version, &policy.license)
        .map_err(|error| invalid(error.to_string()))?;
    let effects = validate_effects(policy.effects).map_err(|error| invalid(error.to_string()))?;
    let permissions =
        validate_permissions(policy.permissions).map_err(|error| invalid(error.to_string()))?;

    let mut inventory = BTreeMap::new();
    let mut blocked = BTreeSet::new();
    for declaration in declarations {
        if declaration.kind != "FunctionDecl" {
            continue;
        }
        if let Some(name) = declaration.name.as_deref() {
            let signature = declaration.signature.as_ref();
            if let Some(previous) = inventory.insert(name, signature)
                && previous != signature
            {
                blocked.insert(name);
            }
        }
    }
    let mut symbols = Vec::with_capacity(policy.symbols.len());
    for (name, entry) in policy.symbols {
        let span = entry.span();
        let error = |code, message| {
            BindingDiagnostic::new(
                code,
                message,
                "policy",
                Some(ByteSpan {
                    start: span.start,
                    end: span.end,
                }),
            )
        };
        if !valid_symbol_name(&name) {
            return Err(error(
                "bind.policy_invalid",
                format!("invalid C symbol name {name:?}"),
            ));
        }
        if blocked.contains(name.as_str()) {
            return Err(error(
                "bind.symbol_unsupported",
                format!("symbol {name} has incompatible declarations"),
            ));
        }
        let signature = match inventory.get(name.as_str()) {
            Some(Some(signature)) => signature,
            Some(None) => {
                return Err(error(
                    "bind.symbol_unsupported",
                    format!("symbol {name} requires a reviewed wrapper"),
                ));
            }
            None => {
                return Err(error(
                    "bind.symbol_missing",
                    format!("symbol {name} is absent from the header"),
                ));
            }
        };
        let threading = entry.into_inner();
        symbols.push(json!({
            "name": name,
            "signature": signature.render(),
            "ownership": {
                "parameters": vec!["value"; signature.parameters.len()],
                "result": if signature.result == "void" { "unit" } else { "value" },
            },
            "error_convention": "none",
            "error_tags": [],
            "threading": threading.threading,
            "may_block": threading.may_block,
            "max_input_bytes": 0,
            "max_output_bytes": 0,
        }));
    }
    Ok(json!({
        "schema": 1,
        "id": policy.id,
        "version": version.to_string(),
        "bridge": "c-abi",
        "bridge_abi": policy.bridge_abi,
        "target": target.to_string(),
        "license": policy.license,
        "effects": effects.iter().map(|effect| effect.name()).collect::<Vec<_>>(),
        "permissions": permissions,
        "symbols": symbols,
    }))
}
