//! Portable, local ServiceContract files. Parsing and generation perform no I/O.
#![forbid(unsafe_code)]

mod artifacts;
pub mod bridge;
mod compatibility;
mod json;
mod model;
mod openapi;
pub mod output;
mod typescript;
mod validation;

use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use artifacts::{
    BundleState, TYPESCRIPT_MANIFEST_FILE, TYPESCRIPT_SOURCE_FILE, TypeScriptBundle,
    emit_typescript_bundle,
};
pub use compatibility::{Change, Compatibility, Diff, diff};
use model::Service;

pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
pub const MAX_DEPTH: usize = 32;
pub const SCHEMA: &str =
    include_str!("../../../docs/backend-production-track/contracts/contract-v1.schema.json");

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Diagnostic {
    pub pointer: String,
    pub code: &'static str,
    pub message: String,
}

impl Diagnostic {
    fn new(pointer: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            code,
            message: message.into(),
        }
    }
}

/// Versioned diagnostic envelope for contract validation and local I/O errors.
#[derive(Debug, Serialize)]
pub struct ValidationReport<'a> {
    schema_version: u32,
    success: bool,
    diagnostics: &'a [Diagnostic],
}

impl<'a> ValidationReport<'a> {
    pub fn new(diagnostics: &'a [Diagnostic]) -> Self {
        Self {
            schema_version: 1,
            success: diagnostics.is_empty(),
            diagnostics,
        }
    }
}

/// A validated and normalized contract. References and collection bounds have
/// already been checked whenever a generator receives this value.
#[derive(Debug)]
pub struct Contract {
    service: Service,
    canonical: String,
}

pub fn parse_and_validate(input: &[u8]) -> Result<Contract, Vec<Diagnostic>> {
    if input.len() > MAX_DOCUMENT_BYTES {
        return Err(vec![Diagnostic::new(
            "",
            "BE0101",
            "contract exceeds 1 MiB",
        )]);
    }

    let document = json::parse(input).map_err(|error| vec![error])?;
    let mut diagnostics: Vec<_> = validator()
        .iter_errors(&document)
        .map(|error| {
            Diagnostic::new(
                error.instance_path().to_string(),
                "BE0104",
                format!(
                    "value violates contract schema keyword {}",
                    error.kind().keyword()
                ),
            )
        })
        .take(128)
        .collect();
    if !diagnostics.is_empty() {
        diagnostics.sort();
        return Err(diagnostics);
    }

    let mut service: Service = serde_json::from_value(document)
        .map_err(|error| vec![Diagnostic::new("", "BE0199", error.to_string())])?;
    validation::validate(&service)?;
    service.normalize();
    let value = serde_json::to_value(&service).expect("contract contains only JSON values");
    let canonical = serde_json::to_string(&sorted(value)).expect("JSON values are serializable");
    Ok(Contract { service, canonical })
}

fn validator() -> &'static jsonschema::Validator {
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    VALIDATOR.get_or_init(|| {
        let schema: Value = serde_json::from_str(SCHEMA).expect("embedded contract JSON Schema");
        jsonschema::validator_for(&schema).expect("embedded contract schema compiles offline")
    })
}

// Explicit sorting keeps the wire identity stable even if a different workspace
// consumer enables serde_json's preserve_order feature.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<_> = object.into_iter().collect();
            entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        value => value,
    }
}

pub fn canonical_json(contract: &Contract) -> &str {
    &contract.canonical
}

pub fn contract_hash(contract: &Contract) -> String {
    format!("{:x}", Sha256::digest(contract.canonical.as_bytes()))
}

pub fn emit_openapi(contract: &Contract) -> String {
    let document = openapi::document(&contract.service);
    serde_json::to_string_pretty(&sorted(document)).expect("OpenAPI values are serializable") + "\n"
}

pub fn emit_typescript(contract: &Contract) -> String {
    typescript::emit(&contract.service, &contract.canonical)
}
