//! Offline validation for versioned native adapter package manifests.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use object::read::archive::ArchiveFile;
use object::read::elf::{Dyn, ProgramHeader};
use object::read::{Object, ObjectSymbol};
use object::{Architecture, BinaryFormat, ObjectKind, elf};
use scatto_effects::Effect;
use semver::Version;
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

pub const MAX_NATIVE_ADAPTER_MANIFEST_SCHEMA: u32 = 1;
const MAX_ABI_PROBE_BYTES: u64 = 4096;
pub const MAX_NATIVE_ADAPTER_MANIFEST_BYTES: u64 = 1024 * 1024;
pub const MAX_NATIVE_ADAPTER_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_NATIVE_ADAPTER_IO_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_NATIVE_ADAPTER_DEPENDENCIES: usize = 128;
pub const MAX_NATIVE_ADAPTER_PERMISSIONS: usize = 128;
pub const MAX_NATIVE_ADAPTER_SYMBOLS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAdapterTarget {
    Aarch64AppleDarwin,
    X86_64UnknownLinuxGnu,
}

impl NativeAdapterTarget {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "aarch64-apple-darwin" => Some(Self::Aarch64AppleDarwin),
            "x86_64-unknown-linux-gnu" => Some(Self::X86_64UnknownLinuxGnu),
            _ => None,
        }
    }
}

impl fmt::Display for NativeAdapterTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Aarch64AppleDarwin => "aarch64-apple-darwin",
            Self::X86_64UnknownLinuxGnu => "x86_64-unknown-linux-gnu",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAdapterProtocol {
    LengthPrefixedJsonV1,
    JsonLinesV1,
    BytesV1,
}

impl NativeAdapterProtocol {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "length-prefixed-json-v1" => Some(Self::LengthPrefixedJsonV1),
            "json-lines-v1" => Some(Self::JsonLinesV1),
            "bytes-v1" => Some(Self::BytesV1),
            _ => None,
        }
    }
}

impl fmt::Display for NativeAdapterProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::LengthPrefixedJsonV1 => "length-prefixed-json-v1",
            Self::JsonLinesV1 => "json-lines-v1",
            Self::BytesV1 => "bytes-v1",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAdapterManifest {
    pub schema: u32,
    pub id: String,
    pub version: Version,
    pub bridge: NativeAdapterBridge,
    pub target: NativeAdapterTarget,
    /// Path exactly as declared in the manifest.
    pub artifact: String,
    /// Canonical artifact path after containment and digest validation.
    pub artifact_path: PathBuf,
    pub sha256: String,
    /// Package-relative path to the checked probe report, when declared.
    pub abi_probe: Option<String>,
    pub license: String,
    pub dependencies: Vec<NativeAdapterDependency>,
    pub effects: Vec<Effect>,
    /// Runtime capability names plus the adapter-specific `process.exec` gate.
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAdapterBridge {
    CAbi {
        abi: u32,
        symbols: Vec<NativeAdapterSymbol>,
    },
    Process {
        process: NativeAdapterProcessSpec,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAdapterDependency {
    pub id: String,
    pub version: Version,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAdapterSymbol {
    pub name: String,
    pub signature: String,
    pub ownership_parameters: Vec<String>,
    pub ownership_result: String,
    pub error_convention: String,
    pub error_tags: Vec<String>,
    pub threading: String,
    pub may_block: bool,
    pub max_input_bytes: u64,
    pub max_output_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAdapterProcessSpec {
    pub protocol: NativeAdapterProtocol,
    pub max_stdin_bytes: u64,
    pub max_stdout_bytes: u64,
    pub max_stderr_bytes: u64,
    pub timeout_ms: u64,
}

#[derive(Debug)]
pub enum NativeAdapterManifestError {
    ManifestIo { path: PathBuf, source: io::Error },
    ManifestNotRegular(PathBuf),
    ManifestTooLarge { path: PathBuf, limit: u64 },
    InvalidJson(serde_json::Error),
    ArtifactIo { path: PathBuf, source: io::Error },
    ArtifactNotRegular(PathBuf),
    ArtifactTooLarge { path: PathBuf, limit: u64 },
    ArtifactNotExecutable(PathBuf),
    UnsafeArtifactPath(PathBuf),
    ArtifactDigestMismatch { expected: String, actual: String },
    ArtifactFormat { path: PathBuf, reason: String },
    Validation(NativeAdapterManifestValidationError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAdapterManifestValidationError {
    UnsupportedSchema(u32),
    InvalidField { field: &'static str, reason: String },
    UnsupportedTarget(String),
    TargetMismatch { expected: String, actual: String },
    UnsupportedBridge(String),
    BridgeAbiRequired,
    BridgeAbiUnexpected,
    BridgeAbiMismatch { expected: u32, actual: u32 },
}

impl fmt::Display for NativeAdapterManifestValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSchema(schema) => write!(
                formatter,
                "unsupported native adapter manifest schema {schema}; supported schema is {MAX_NATIVE_ADAPTER_MANIFEST_SCHEMA}"
            ),
            Self::InvalidField { field, reason } => {
                write!(
                    formatter,
                    "invalid native adapter field `{field}`: {reason}"
                )
            }
            Self::UnsupportedTarget(target) => {
                write!(formatter, "unsupported native adapter target `{target}`")
            }
            Self::TargetMismatch { expected, actual } => write!(
                formatter,
                "native adapter target `{actual}` does not match requested target `{expected}`"
            ),
            Self::UnsupportedBridge(bridge) => {
                write!(formatter, "unsupported native adapter bridge `{bridge}`")
            }
            Self::BridgeAbiRequired => {
                formatter.write_str("C-ABI validation requires an expected --bridge-abi")
            }
            Self::BridgeAbiUnexpected => {
                formatter.write_str("process adapters must not specify --bridge-abi")
            }
            Self::BridgeAbiMismatch { expected, actual } => write!(
                formatter,
                "native adapter bridge ABI {actual} does not match expected ABI {expected}"
            ),
        }
    }
}

impl fmt::Display for NativeAdapterManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManifestIo { path, source } => {
                write!(
                    formatter,
                    "cannot read manifest {}: {source}",
                    path.display()
                )
            }
            Self::ManifestNotRegular(path) => write!(
                formatter,
                "native adapter manifest is not a regular file: {}",
                path.display()
            ),
            Self::ManifestTooLarge { path, limit } => write!(
                formatter,
                "native adapter manifest exceeds the {limit}-byte limit: {}",
                path.display()
            ),
            Self::InvalidJson(source) => {
                write!(formatter, "invalid native adapter manifest: {source}")
            }
            Self::ArtifactIo { path, source } => {
                write!(
                    formatter,
                    "cannot read artifact {}: {source}",
                    path.display()
                )
            }
            Self::ArtifactNotRegular(path) => write!(
                formatter,
                "native adapter artifact is not a regular file: {}",
                path.display()
            ),
            Self::ArtifactTooLarge { path, limit } => write!(
                formatter,
                "native adapter artifact exceeds the {limit}-byte limit: {}",
                path.display()
            ),
            Self::ArtifactNotExecutable(path) => write!(
                formatter,
                "process adapter artifact is not executable: {}",
                path.display()
            ),
            Self::UnsafeArtifactPath(path) => write!(
                formatter,
                "native adapter path is absolute, traverses a symlink, or escapes the package: {}",
                path.display()
            ),
            Self::ArtifactDigestMismatch { expected, actual } => write!(
                formatter,
                "native adapter artifact SHA-256 mismatch: expected {expected}, found {actual}"
            ),
            Self::ArtifactFormat { path, reason } => write!(
                formatter,
                "native adapter artifact has an invalid or incompatible object format at {}: {reason}",
                path.display()
            ),
            Self::Validation(error) => error.fmt(formatter),
        }
    }
}

impl Error for NativeAdapterManifestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ManifestIo { source, .. } | Self::ArtifactIo { source, .. } => Some(source),
            Self::InvalidJson(source) => Some(source),
            Self::Validation(source) => Some(source),
            _ => None,
        }
    }
}

impl Error for NativeAdapterManifestValidationError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    schema: u32,
    id: String,
    version: String,
    bridge: String,
    #[serde(default, deserialize_with = "deserialize_present")]
    bridge_abi: Option<u32>,
    target: String,
    artifact: String,
    sha256: String,
    #[serde(default, deserialize_with = "deserialize_present")]
    abi_probe: Option<String>,
    license: String,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
    effects: Vec<String>,
    permissions: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    symbols: Option<Vec<RawSymbol>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    process: Option<RawProcess>,
}

// Omitted fields use the default. An explicit field must have its declared type.
fn deserialize_present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDependency {
    id: String,
    version: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSymbol {
    name: String,
    signature: String,
    ownership: RawOwnership,
    error_convention: String,
    error_tags: Vec<String>,
    threading: String,
    may_block: bool,
    max_input_bytes: u64,
    max_output_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOwnership {
    parameters: Vec<String>,
    result: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProcess {
    protocol: String,
    max_stdin_bytes: u64,
    max_stdout_bytes: u64,
    max_stderr_bytes: u64,
    timeout_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAbiProbe {
    schema: u32,
    target: String,
    bridge_abi: u32,
    manifest_sha256: String,
    artifact_sha256: String,
    probe_sha256: String,
}

pub(crate) struct ValidatedNativeAdapter {
    pub manifest: NativeAdapterManifest,
    pub manifest_bytes: Vec<u8>,
    pub probe_sha256: Option<String>,
}

/// Parse, validate and hash a native adapter package without loading or
/// executing its artifact.
pub fn validate_native_adapter_manifest(
    manifest_path: &Path,
    artifact_root: &Path,
    expected_target: &str,
    expected_bridge_abi: Option<u32>,
) -> Result<NativeAdapterManifest, NativeAdapterManifestError> {
    validate_native_adapter(
        manifest_path,
        artifact_root,
        expected_target,
        expected_bridge_abi,
    )
    .map(|validated| validated.manifest)
}

pub(crate) fn validate_native_adapter(
    manifest_path: &Path,
    artifact_root: &Path,
    expected_target: &str,
    expected_bridge_abi: Option<u32>,
) -> Result<ValidatedNativeAdapter, NativeAdapterManifestError> {
    let root_metadata = fs::symlink_metadata(artifact_root).map_err(|source| {
        NativeAdapterManifestError::ArtifactIo {
            path: artifact_root.to_path_buf(),
            source,
        }
    })?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(NativeAdapterManifestError::UnsafeArtifactPath(
            artifact_root.to_path_buf(),
        ));
    }
    let root =
        artifact_root
            .canonicalize()
            .map_err(|source| NativeAdapterManifestError::ArtifactIo {
                path: artifact_root.to_path_buf(),
                source,
            })?;
    let manifest_file = contained_regular_file(
        &root,
        manifest_path,
        MAX_NATIVE_ADAPTER_MANIFEST_BYTES,
        true,
    )?;
    let manifest_bytes = read_bounded(&manifest_file, MAX_NATIVE_ADAPTER_MANIFEST_BYTES)?;
    let raw: RawManifest =
        serde_json::from_slice(&manifest_bytes).map_err(NativeAdapterManifestError::InvalidJson)?;

    let manifest = validate_metadata(raw, expected_target, expected_bridge_abi)?;
    let artifact_path =
        contained_relative_file(&root, &manifest.artifact, MAX_NATIVE_ADAPTER_ARTIFACT_BYTES)?;
    let artifact_bytes = read_artifact_bounded(&artifact_path)?;
    let actual_digest = sha256_bytes(&artifact_bytes);
    if actual_digest != manifest.sha256 {
        return Err(NativeAdapterManifestError::ArtifactDigestMismatch {
            expected: manifest.sha256,
            actual: actual_digest,
        });
    }
    let probe_sha256 = match &manifest.bridge {
        NativeAdapterBridge::CAbi { abi, symbols } => {
            validate_c_abi_archive(&artifact_path, &artifact_bytes, manifest.target, symbols)?;
            manifest
                .abi_probe
                .as_deref()
                .map(|report| validate_abi_probe(&root, report, &manifest, *abi, &manifest_bytes))
                .transpose()?
        }
        NativeAdapterBridge::Process { .. } => {
            require_executable(&artifact_path)?;
            validate_native_executable(&artifact_path, &artifact_bytes, manifest.target)?;
            None
        }
    };
    Ok(ValidatedNativeAdapter {
        manifest: NativeAdapterManifest {
            artifact_path,
            ..manifest
        },
        manifest_bytes,
        probe_sha256,
    })
}

fn validate_abi_probe(
    root: &Path,
    report: &str,
    manifest: &NativeAdapterManifest,
    abi: u32,
    manifest_bytes: &[u8],
) -> Result<String, NativeAdapterManifestError> {
    let path = contained_relative_file(root, report, MAX_ABI_PROBE_BYTES)
        .map_err(|error| invalid("abi_probe", &error.to_string()))?;
    let bytes = read_bounded(&path, MAX_ABI_PROBE_BYTES)
        .map_err(|error| invalid("abi_probe", &error.to_string()))?;
    let evidence: RawAbiProbe =
        serde_json::from_slice(&bytes).map_err(|error| invalid("abi_probe", &error.to_string()))?;
    if evidence.schema != 1 {
        return Err(invalid("abi_probe.schema", "must be 1"));
    }
    if NativeAdapterTarget::parse(&evidence.target) != Some(manifest.target) {
        return Err(invalid("abi_probe.target", "does not match the manifest"));
    }
    if evidence.bridge_abi != abi {
        return Err(invalid(
            "abi_probe.bridge_abi",
            "does not match the manifest",
        ));
    }
    if evidence.manifest_sha256 != sha256_bytes(manifest_bytes) {
        return Err(invalid(
            "abi_probe.manifest_sha256",
            "does not match the manifest bytes",
        ));
    }
    if evidence.artifact_sha256 != manifest.sha256 {
        return Err(invalid(
            "abi_probe.artifact_sha256",
            "does not match the adapter archive",
        ));
    }
    if !valid_sha256(&evidence.probe_sha256) {
        return Err(invalid(
            "abi_probe.probe_sha256",
            "must be 64 lowercase hexadecimal characters",
        ));
    }
    Ok(evidence.probe_sha256)
}

fn validate_c_abi_archive(
    path: &Path,
    bytes: &[u8],
    target: NativeAdapterTarget,
    declared_symbols: &[NativeAdapterSymbol],
) -> Result<(), NativeAdapterManifestError> {
    let archive = ArchiveFile::parse(bytes).map_err(|error| artifact_format(path, error))?;
    if archive.is_thin() {
        return Err(artifact_format(
            path,
            "thin archives are not self-contained",
        ));
    }

    let (expected_format, expected_architecture) = target_object_properties(target);
    let mut found_symbols = BTreeSet::new();
    let mut member_count = 0_usize;
    for member in archive.members() {
        let member = member.map_err(|error| artifact_format(path, error))?;
        let member_name = String::from_utf8_lossy(member.name());
        let object_bytes = member
            .data(bytes)
            .map_err(|error| artifact_format(path, error))?;
        let object = object::File::parse(object_bytes).map_err(|error| {
            artifact_format(path, format!("archive member {member_name:?}: {error}"))
        })?;
        if object.kind() != ObjectKind::Relocatable
            || object.format() != expected_format
            || object.architecture() != expected_architecture
        {
            return Err(artifact_format(
                path,
                format!(
                    "archive member {member_name:?} is {:?}/{:?}/{:?}; expected relocatable {expected_format:?}/{expected_architecture:?}",
                    object.kind(),
                    object.format(),
                    object.architecture()
                ),
            ));
        }
        member_count += 1;
        for symbol in object.symbols() {
            if !symbol.is_global() || !symbol.is_definition() {
                continue;
            }
            let Ok(name) = symbol.name() else {
                continue;
            };
            found_symbols.insert(name.to_owned());
            if object.format() == BinaryFormat::MachO
                && let Some(name) = name.strip_prefix('_')
            {
                found_symbols.insert(name.to_owned());
            }
        }
    }
    if member_count == 0 {
        return Err(artifact_format(path, "archive contains no object members"));
    }
    if let Some(missing) = declared_symbols
        .iter()
        .find(|symbol| !found_symbols.contains(&symbol.name))
    {
        return Err(artifact_format(
            path,
            format!(
                "declared C-ABI symbol {:?} is not a global definition",
                missing.name
            ),
        ));
    }
    Ok(())
}

pub(crate) fn validate_native_executable(
    path: &Path,
    bytes: &[u8],
    target: NativeAdapterTarget,
) -> Result<(), NativeAdapterManifestError> {
    let binary = object::File::parse(bytes).map_err(|error| {
        artifact_format(path, format!("not a supported executable object: {error}"))
    })?;
    let (expected_format, expected_architecture) = target_object_properties(target);
    if binary.format() != expected_format
        || binary.architecture() != expected_architecture
        || (binary.kind() != ObjectKind::Executable && !is_elf_pie(&binary))
    {
        return Err(artifact_format(
            path,
            format!(
                "process binary is {:?}/{:?}/{:?}; expected executable {expected_format:?}/{expected_architecture:?}",
                binary.kind(),
                binary.format(),
                binary.architecture()
            ),
        ));
    }
    Ok(())
}

fn is_elf_pie(binary: &object::File<'_>) -> bool {
    let object::File::Elf64(file) = binary else {
        return false;
    };
    if file.kind() != ObjectKind::Dynamic || file.entry() == 0 || !file.is_little_endian() {
        return false;
    }
    let endian = file.endian();
    let headers = file.elf_program_headers();
    let executable_entry = headers.iter().any(|header| {
        header.p_type(endian) == elf::PT_LOAD
            && header.p_flags(endian).0 & elf::PF_X.0 != 0
            && matches!(
                header.data_range(endian, file.data(), file.entry(), 1),
                Ok(Some(_))
            )
    });
    executable_entry
        && headers
            .iter()
            .filter_map(|header| header.dynamic(endian, file.data()).ok().flatten())
            .any(|entries| {
                entries
                    .iter()
                    .take_while(|entry| entry.tag(endian) != elf::DT_NULL)
                    .any(|entry| {
                        entry.tag(endian) == elf::DT_FLAGS_1
                            && entry.val(endian) & elf::DF_1_PIE.0 != 0
                    })
            })
}

fn target_object_properties(target: NativeAdapterTarget) -> (BinaryFormat, Architecture) {
    match target {
        NativeAdapterTarget::Aarch64AppleDarwin => (BinaryFormat::MachO, Architecture::Aarch64),
        NativeAdapterTarget::X86_64UnknownLinuxGnu => (BinaryFormat::Elf, Architecture::X86_64),
    }
}

fn read_artifact_bounded(path: &Path) -> Result<Vec<u8>, NativeAdapterManifestError> {
    let mut file = File::open(path).map_err(|source| NativeAdapterManifestError::ArtifactIo {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_NATIVE_ADAPTER_ARTIFACT_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|source| NativeAdapterManifestError::ArtifactIo {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > MAX_NATIVE_ADAPTER_ARTIFACT_BYTES {
        return Err(NativeAdapterManifestError::ArtifactTooLarge {
            path: path.to_path_buf(),
            limit: MAX_NATIVE_ADAPTER_ARTIFACT_BYTES,
        });
    }
    Ok(bytes)
}

fn artifact_format(path: &Path, reason: impl fmt::Display) -> NativeAdapterManifestError {
    NativeAdapterManifestError::ArtifactFormat {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    }
}

fn validate_metadata(
    raw: RawManifest,
    expected_target: &str,
    expected_bridge_abi: Option<u32>,
) -> Result<NativeAdapterManifest, NativeAdapterManifestError> {
    if raw.schema != MAX_NATIVE_ADAPTER_MANIFEST_SCHEMA {
        return Err(validation(
            NativeAdapterManifestValidationError::UnsupportedSchema(raw.schema),
        ));
    }
    let version = validate_adapter_identity(&raw.id, &raw.version, &raw.license)?;
    let target = NativeAdapterTarget::parse(&raw.target).ok_or_else(|| {
        NativeAdapterManifestError::Validation(
            NativeAdapterManifestValidationError::UnsupportedTarget(raw.target.clone()),
        )
    })?;
    let expected_target = NativeAdapterTarget::parse(expected_target).ok_or_else(|| {
        NativeAdapterManifestError::Validation(
            NativeAdapterManifestValidationError::UnsupportedTarget(expected_target.to_owned()),
        )
    })?;
    if target != expected_target {
        return Err(NativeAdapterManifestError::Validation(
            NativeAdapterManifestValidationError::TargetMismatch {
                expected: expected_target.to_string(),
                actual: target.to_string(),
            },
        ));
    }
    if !valid_sha256(&raw.sha256) {
        return Err(invalid(
            "sha256",
            "must be 64 lowercase hexadecimal characters",
        ));
    }
    let dependencies = validate_dependencies(raw.dependencies, &raw.id)?;
    let effects = validate_effects(raw.effects)?;
    let permissions = validate_permissions(raw.permissions)?;
    let bridge = match raw.bridge.as_str() {
        "c-abi" => {
            let abi = raw
                .bridge_abi
                .ok_or_else(|| invalid("bridge_abi", "is required for the c-abi bridge"))?;
            let expected = expected_bridge_abi.ok_or(NativeAdapterManifestError::Validation(
                NativeAdapterManifestValidationError::BridgeAbiRequired,
            ))?;
            if abi == 0 || abi != expected {
                return Err(NativeAdapterManifestError::Validation(
                    NativeAdapterManifestValidationError::BridgeAbiMismatch {
                        expected,
                        actual: abi,
                    },
                ));
            }
            if raw.process.is_some() {
                return Err(invalid("process", "is not allowed with the c-abi bridge"));
            }
            let symbols = validate_symbols(
                raw.symbols
                    .ok_or_else(|| invalid("symbols", "is required for the c-abi bridge"))?,
            )?;
            NativeAdapterBridge::CAbi { abi, symbols }
        }
        "process" => {
            if expected_bridge_abi.is_some() {
                return Err(NativeAdapterManifestError::Validation(
                    NativeAdapterManifestValidationError::BridgeAbiUnexpected,
                ));
            }
            if raw.bridge_abi.is_some() || raw.symbols.is_some() {
                return Err(invalid(
                    "bridge_abi/symbols",
                    "must be omitted for the process bridge",
                ));
            }
            if raw.abi_probe.is_some() {
                return Err(invalid(
                    "abi_probe",
                    "must be omitted for the process bridge",
                ));
            }
            let process = validate_process(
                raw.process
                    .ok_or_else(|| invalid("process", "is required for the process bridge"))?,
            )?;
            if !effects.contains(&Effect::Process) {
                return Err(invalid("effects", "process adapters must declare Process"));
            }
            if !permissions
                .iter()
                .any(|permission| permission == "process.exec")
            {
                return Err(invalid(
                    "permissions",
                    "process adapters must request process.exec",
                ));
            }
            NativeAdapterBridge::Process { process }
        }
        bridge => {
            return Err(NativeAdapterManifestError::Validation(
                NativeAdapterManifestValidationError::UnsupportedBridge(bridge.to_owned()),
            ));
        }
    };

    Ok(NativeAdapterManifest {
        schema: raw.schema,
        id: raw.id,
        version,
        bridge,
        target,
        artifact: raw.artifact,
        artifact_path: PathBuf::new(),
        sha256: raw.sha256,
        abi_probe: raw.abi_probe,
        license: raw.license,
        dependencies,
        effects,
        permissions,
    })
}

pub(crate) fn validate_adapter_identity(
    id: &str,
    version: &str,
    license: &str,
) -> Result<Version, NativeAdapterManifestError> {
    if !valid_identifier(id) {
        return Err(invalid("id", "must be a lowercase hyphenated identifier"));
    }
    if version.len() > 80 {
        return Err(invalid("version", "exceeds 80 bytes"));
    }
    let version =
        Version::parse(version).map_err(|error| invalid("version", &error.to_string()))?;
    if license.is_empty() || license.len() > 512 {
        return Err(invalid(
            "license",
            "must be a non-empty expression of at most 512 bytes",
        ));
    }
    Ok(version)
}

fn validate_dependencies(
    dependencies: Vec<RawDependency>,
    adapter_id: &str,
) -> Result<Vec<NativeAdapterDependency>, NativeAdapterManifestError> {
    if dependencies.len() > MAX_NATIVE_ADAPTER_DEPENDENCIES {
        return Err(invalid("dependencies", "too many entries"));
    }
    let mut ids = BTreeSet::new();
    dependencies
        .into_iter()
        .map(|dependency| {
            if !valid_identifier(&dependency.id) || dependency.id == adapter_id {
                return Err(invalid("dependencies.id", "invalid or self-referencing id"));
            }
            if !ids.insert(dependency.id.clone()) {
                return Err(invalid("dependencies", "duplicate dependency id"));
            }
            if dependency.version.len() > 80 {
                return Err(invalid("dependencies.version", "exceeds 80 bytes"));
            }
            let version = Version::parse(&dependency.version)
                .map_err(|error| invalid("dependencies.version", &error.to_string()))?;
            if !valid_sha256(&dependency.sha256) {
                return Err(invalid(
                    "dependencies.sha256",
                    "must be 64 lowercase hexadecimal characters",
                ));
            }
            Ok(NativeAdapterDependency {
                id: dependency.id,
                version,
                sha256: dependency.sha256,
            })
        })
        .collect()
}

pub(crate) fn validate_effects(
    effects: Vec<String>,
) -> Result<Vec<Effect>, NativeAdapterManifestError> {
    if effects.len() > Effect::ALL.len() {
        return Err(invalid("effects", "contains too many entries"));
    }
    let mut seen = BTreeSet::new();
    effects
        .into_iter()
        .map(|value| {
            let effect = Effect::from_name(&value)
                .ok_or_else(|| invalid("effects", "contains an unknown effect"))?;
            if !seen.insert(effect) {
                return Err(invalid("effects", "contains a duplicate effect"));
            }
            Ok(effect)
        })
        .collect()
}

pub(crate) fn validate_permissions(
    permissions: Vec<String>,
) -> Result<Vec<String>, NativeAdapterManifestError> {
    if permissions.len() > MAX_NATIVE_ADAPTER_PERMISSIONS {
        return Err(invalid("permissions", "contains too many entries"));
    }
    let mut seen = BTreeSet::new();
    for permission in &permissions {
        let valid = valid_permission(permission);
        if !valid || !seen.insert(permission.as_str()) {
            return Err(invalid(
                "permissions",
                "contains an unknown or duplicate permission",
            ));
        }
    }
    Ok(permissions)
}

fn validate_symbols(
    symbols: Vec<RawSymbol>,
) -> Result<Vec<NativeAdapterSymbol>, NativeAdapterManifestError> {
    if symbols.is_empty() || symbols.len() > MAX_NATIVE_ADAPTER_SYMBOLS {
        return Err(invalid("symbols", "must contain 1 to 512 entries"));
    }
    let mut names = BTreeSet::new();
    symbols
        .into_iter()
        .map(|symbol| {
            if !valid_symbol_name(&symbol.name) || !names.insert(symbol.name.clone()) {
                return Err(invalid("symbols.name", "invalid or duplicate symbol name"));
            }
            if symbol.signature.is_empty() || symbol.signature.len() > 512 {
                return Err(invalid("symbols.signature", "must contain 1 to 512 bytes"));
            }
            if symbol.ownership.parameters.len() > 64
                || symbol.ownership.parameters.iter().any(|mode| {
                    !matches!(
                        mode.as_str(),
                        "value" | "copy-in" | "borrow-handle" | "consume-handle"
                    )
                })
                || !matches!(
                    symbol.ownership.result.as_str(),
                    "unit" | "value" | "copy-out" | "new-handle"
                )
            {
                return Err(invalid("symbols.ownership", "contains an unsupported mode"));
            }
            if !matches!(
                symbol.error_convention.as_str(),
                "none" | "status32" | "tagged-result"
            ) {
                return Err(invalid("symbols.error_convention", "is unsupported"));
            }
            if symbol.error_tags.len() > 64 {
                return Err(invalid("symbols.error_tags", "contains too many tags"));
            }
            let mut tags = BTreeSet::new();
            if symbol
                .error_tags
                .iter()
                .any(|tag| !valid_error_tag(tag) || !tags.insert(tag.as_str()))
                || (symbol.error_convention == "none" && !symbol.error_tags.is_empty())
                || (symbol.error_convention != "none" && symbol.error_tags.is_empty())
            {
                return Err(invalid("symbols.error_tags", "contains invalid tags"));
            }
            if !matches!(
                symbol.threading.as_str(),
                "caller-thread" | "serialized-worker"
            ) {
                return Err(invalid("symbols.threading", "is unsupported"));
            }
            if symbol.max_input_bytes > MAX_NATIVE_ADAPTER_IO_BYTES
                || symbol.max_output_bytes > MAX_NATIVE_ADAPTER_IO_BYTES
            {
                return Err(invalid("symbols", "declared byte limit exceeds 64 MiB"));
            }
            Ok(NativeAdapterSymbol {
                name: symbol.name,
                signature: symbol.signature,
                ownership_parameters: symbol.ownership.parameters,
                ownership_result: symbol.ownership.result,
                error_convention: symbol.error_convention,
                error_tags: symbol.error_tags,
                threading: symbol.threading,
                may_block: symbol.may_block,
                max_input_bytes: symbol.max_input_bytes,
                max_output_bytes: symbol.max_output_bytes,
            })
        })
        .collect()
}

fn validate_process(
    process: RawProcess,
) -> Result<NativeAdapterProcessSpec, NativeAdapterManifestError> {
    let protocol = NativeAdapterProtocol::parse(&process.protocol)
        .ok_or_else(|| invalid("process.protocol", "is unsupported"))?;
    if process.max_stdin_bytes > 1_073_741_824
        || process.max_stdout_bytes > 1_073_741_824
        || process.max_stderr_bytes > 16_777_216
        || process.timeout_ms == 0
        || process.timeout_ms > 86_400_000
    {
        return Err(invalid(
            "process",
            "declared limits are outside supported bounds",
        ));
    }
    Ok(NativeAdapterProcessSpec {
        protocol,
        max_stdin_bytes: process.max_stdin_bytes,
        max_stdout_bytes: process.max_stdout_bytes,
        max_stderr_bytes: process.max_stderr_bytes,
        timeout_ms: process.timeout_ms,
    })
}

fn contained_regular_file(
    root: &Path,
    path: &Path,
    max_bytes: u64,
    is_manifest: bool,
) -> Result<PathBuf, NativeAdapterManifestError> {
    let relative = if path.is_absolute() {
        path.strip_prefix(root)
            .map_err(|_| NativeAdapterManifestError::UnsafeArtifactPath(path.to_path_buf()))?
    } else {
        path
    };
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(NativeAdapterManifestError::UnsafeArtifactPath(
            path.to_path_buf(),
        ));
    }
    let mut candidate = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            unreachable!("components were checked above")
        };
        candidate.push(name);
        let metadata = fs::symlink_metadata(&candidate).map_err(|source| {
            NativeAdapterManifestError::ArtifactIo {
                path: candidate.clone(),
                source,
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(NativeAdapterManifestError::UnsafeArtifactPath(
                candidate.clone(),
            ));
        }
        if components.peek().is_some() {
            if !metadata.is_dir() {
                return Err(NativeAdapterManifestError::UnsafeArtifactPath(
                    candidate.clone(),
                ));
            }
        } else {
            if !metadata.is_file() {
                return Err(if is_manifest {
                    NativeAdapterManifestError::ManifestNotRegular(candidate)
                } else {
                    NativeAdapterManifestError::ArtifactNotRegular(candidate)
                });
            }
            if metadata.len() > max_bytes {
                return Err(if is_manifest {
                    NativeAdapterManifestError::ManifestTooLarge {
                        path: candidate,
                        limit: max_bytes,
                    }
                } else {
                    NativeAdapterManifestError::ArtifactTooLarge {
                        path: candidate,
                        limit: max_bytes,
                    }
                });
            }
        }
    }
    let canonical =
        candidate
            .canonicalize()
            .map_err(|source| NativeAdapterManifestError::ArtifactIo {
                path: candidate.clone(),
                source,
            })?;
    if !canonical.starts_with(root) {
        return Err(NativeAdapterManifestError::UnsafeArtifactPath(canonical));
    }
    Ok(canonical)
}

fn contained_relative_file(
    root: &Path,
    artifact: &str,
    limit: u64,
) -> Result<PathBuf, NativeAdapterManifestError> {
    if artifact.is_empty()
        || artifact.len() > 240
        || artifact.contains('\\')
        || artifact
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
        || !artifact
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._/-".contains(&byte))
    {
        return Err(NativeAdapterManifestError::UnsafeArtifactPath(
            PathBuf::from(artifact),
        ));
    }
    let path = Path::new(artifact);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(NativeAdapterManifestError::UnsafeArtifactPath(
            path.to_path_buf(),
        ));
    }
    contained_regular_file(root, path, limit, false)
}

fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, NativeAdapterManifestError> {
    let mut file = File::open(path).map_err(|source| NativeAdapterManifestError::ManifestIo {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|source| NativeAdapterManifestError::ManifestIo {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(NativeAdapterManifestError::ManifestTooLarge {
            path: path.to_path_buf(),
            limit: max_bytes,
        });
    }
    Ok(bytes)
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn valid_identifier(value: &str) -> bool {
    if value.is_empty() || value.len() > 80 {
        return false;
    }
    let mut segments = value.split('-');
    let Some(first) = segments.next() else {
        return false;
    };
    !first.is_empty()
        && first.as_bytes()[0].is_ascii_lowercase()
        && first
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && segments.all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

pub(crate) fn valid_symbol_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && value.len() <= 96
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn valid_error_tag(value: &str) -> bool {
    value.len() <= 64 && valid_symbol_name(value)
}

fn valid_permission(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && value.len() <= 80
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        })
}

#[cfg(unix)]
fn require_executable(path: &Path) -> Result<(), NativeAdapterManifestError> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::metadata(path).map_err(|source| NativeAdapterManifestError::ArtifactIo {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.permissions().mode() & 0o111 == 0 {
        return Err(NativeAdapterManifestError::ArtifactNotExecutable(
            path.to_path_buf(),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn require_executable(path: &Path) -> Result<(), NativeAdapterManifestError> {
    Err(NativeAdapterManifestError::ArtifactNotExecutable(
        path.to_path_buf(),
    ))
}

pub(crate) fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn invalid(field: &'static str, reason: &str) -> NativeAdapterManifestError {
    NativeAdapterManifestError::Validation(NativeAdapterManifestValidationError::InvalidField {
        field,
        reason: reason.to_owned(),
    })
}

fn validation(error: NativeAdapterManifestValidationError) -> NativeAdapterManifestError {
    NativeAdapterManifestError::Validation(error)
}
