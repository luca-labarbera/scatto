use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::typescript::GENERATED_MARKER;
use crate::{Contract, contract_hash, emit_typescript, json};

pub const TYPESCRIPT_SOURCE_FILE: &str = "sdk.ts";
pub const TYPESCRIPT_MANIFEST_FILE: &str = "scatto-contract-manifest.json";

const GENERATOR: &str = "scatto-contract/typescript";
const MAX_MANIFEST_BYTES: usize = 4 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct TypeScriptBundle {
    pub source: String,
    pub manifest: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BundleState {
    Fresh,
    Stale,
    UnownedOrModified,
}

impl TypeScriptBundle {
    /// Compares a candidate bundle without reading or modifying the filesystem.
    /// A stale bundle is internally consistent but differs from this generation.
    pub fn state(&self, source: &[u8], manifest: &[u8]) -> BundleState {
        if source == self.source.as_bytes() && manifest == self.manifest.as_bytes() {
            return BundleState::Fresh;
        }
        if manifest.len() > MAX_MANIFEST_BYTES || !source.starts_with(GENERATED_MARKER.as_bytes()) {
            return BundleState::UnownedOrModified;
        }
        let Ok(document) = json::parse(manifest) else {
            return BundleState::UnownedOrModified;
        };
        let Ok(manifest) = serde_json::from_value::<Manifest>(document) else {
            return BundleState::UnownedOrModified;
        };
        if manifest.schema_version == 1
            && manifest.generator == GENERATOR
            && valid_hash(&manifest.contract_sha256)
            && manifest.files.sdk == format!("{:x}", Sha256::digest(source))
        {
            BundleState::Stale
        } else {
            BundleState::UnownedOrModified
        }
    }
}

pub fn emit_typescript_bundle(contract: &Contract) -> TypeScriptBundle {
    let source = emit_typescript(contract);
    let manifest = Manifest {
        schema_version: 1,
        generator: GENERATOR.to_owned(),
        contract_sha256: contract_hash(contract),
        files: Files {
            sdk: format!("{:x}", Sha256::digest(&source)),
        },
    };
    let manifest = serde_json::to_string_pretty(&manifest).expect("manifest is JSON serializable");
    TypeScriptBundle {
        source,
        manifest: manifest + "\n",
    }
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    generator: String,
    contract_sha256: String,
    files: Files,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Files {
    #[serde(rename = "sdk.ts")]
    sdk: String,
}
