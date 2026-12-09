use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::dependency::{DependencySpec, VersionRequirement};
use crate::error::PackageError;
use crate::id::{PackageId, validate_alias};
use crate::util::{atomic_write, read_bounded, valid_lower_sha256};

pub const LOCK_FILE_NAME: &str = "scatto.lock";
pub const LOCK_SCHEMA_VERSION: u32 = 2;
const LEGACY_LOCK_SCHEMA_VERSION: u32 = 1;
const MAX_LOCK_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct LockedPackage {
    package: PackageId,
    version: Version,
    alias: String,
    source: String,
    archive_sha256: String,
    dependencies: Vec<PackageId>,
    std: Option<String>,
    compiler: Option<String>,
}

impl LockedPackage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        package: PackageId,
        version: Version,
        alias: impl Into<String>,
        source: impl Into<String>,
        archive_sha256: impl Into<String>,
        mut dependencies: Vec<PackageId>,
        std: Option<String>,
        compiler: Option<String>,
    ) -> Result<Self, PackageError> {
        let alias = alias.into();
        validate_alias(&alias)?;
        if alias != package.default_alias() {
            return Err(PackageError::InvalidLock(format!(
                "package `{package}` must use default alias `{}`",
                package.default_alias()
            )));
        }
        let source = source.into();
        if source != "local" {
            return Err(PackageError::InvalidLock(format!(
                "unsupported package source `{source}`"
            )));
        }
        let archive_sha256 = archive_sha256.into();
        if !valid_lower_sha256(&archive_sha256) {
            return Err(PackageError::InvalidLock(format!(
                "package `{package}` has an invalid archive SHA-256"
            )));
        }
        dependencies.sort();
        dependencies.dedup();
        for constraint in [&std, &compiler].into_iter().flatten() {
            VersionRequirement::parse(constraint)?;
        }
        Ok(Self {
            package,
            version,
            alias,
            source,
            archive_sha256,
            dependencies,
            std,
            compiler,
        })
    }

    pub fn package(&self) -> &PackageId {
        &self.package
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn archive_sha256(&self) -> &str {
        &self.archive_sha256
    }

    pub fn dependencies(&self) -> &[PackageId] {
        &self.dependencies
    }

    pub fn std_constraint(&self) -> Option<&str> {
        self.std.as_deref()
    }

    pub fn compiler_constraint(&self) -> Option<&str> {
        self.compiler.as_deref()
    }
}

#[derive(Debug, Clone)]
pub struct Lockfile {
    packages: Vec<LockedPackage>,
    adapters: Vec<LockedNativeAdapter>,
}

impl Lockfile {
    pub fn new(packages: Vec<LockedPackage>) -> Result<Self, PackageError> {
        Self::new_with_adapters(packages, Vec::new())
    }

    pub fn new_with_adapters(
        mut packages: Vec<LockedPackage>,
        mut adapters: Vec<LockedNativeAdapter>,
    ) -> Result<Self, PackageError> {
        packages.sort_by(|left, right| left.package.cmp(&right.package));
        adapters.sort_by(|left, right| left.id.cmp(&right.id));
        let lock = Self { packages, adapters };
        lock.validate()?;
        Ok(lock)
    }

    pub fn packages(&self) -> &[LockedPackage] {
        &self.packages
    }

    pub fn adapters(&self) -> &[LockedNativeAdapter] {
        &self.adapters
    }

    pub fn adapter(&self, id: &str) -> Option<&LockedNativeAdapter> {
        self.adapters
            .binary_search_by(|candidate| candidate.id.as_str().cmp(id))
            .ok()
            .map(|index| &self.adapters[index])
    }

    pub fn package(&self, package: &PackageId) -> Option<&LockedPackage> {
        self.packages
            .binary_search_by(|candidate| candidate.package.cmp(package))
            .ok()
            .map(|index| &self.packages[index])
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty() && self.adapters.is_empty()
    }

    pub fn validate(&self) -> Result<(), PackageError> {
        let mut aliases = BTreeMap::<&str, &PackageId>::new();
        for pair in self.packages.windows(2) {
            if pair[0].package == pair[1].package {
                return Err(PackageError::InvalidLock(format!(
                    "duplicate package `{}`",
                    pair[0].package
                )));
            }
        }
        for package in &self.packages {
            if let Some(previous) = aliases.insert(package.alias(), &package.package)
                && previous != &package.package
            {
                return Err(PackageError::InvalidLock(format!(
                    "alias `{}` is shared by `{previous}` and `{}`",
                    package.alias(),
                    package.package
                )));
            }
        }
        for package in &self.packages {
            for dependency in &package.dependencies {
                if self.package(dependency).is_none() {
                    return Err(PackageError::InvalidLock(format!(
                        "package `{}` references missing dependency `{dependency}`",
                        package.package
                    )));
                }
            }
        }
        for pair in self.adapters.windows(2) {
            if pair[0].id == pair[1].id {
                return Err(PackageError::InvalidLock(format!(
                    "duplicate native adapter `{}`",
                    pair[0].id
                )));
            }
        }
        let mut adapter_packages = BTreeSet::new();
        for adapter in &self.adapters {
            adapter.validate()?;
            let Some(package) = self.package(&adapter.package) else {
                return Err(PackageError::InvalidLock(format!(
                    "native adapter `{}` refers to missing package `{}`",
                    adapter.id, adapter.package
                )));
            };
            if package.version() != &adapter.version
                || package.archive_sha256() != adapter.archive_sha256
            {
                return Err(PackageError::InvalidLock(format!(
                    "native adapter `{}` version or archive digest does not match package `{}`",
                    adapter.id, adapter.package
                )));
            }
            if !adapter_packages.insert(&adapter.package) {
                return Err(PackageError::InvalidLock(format!(
                    "multiple native adapters are attached to package `{}`",
                    adapter.package
                )));
            }
            for dependency in &adapter.dependencies {
                let Some(locked) = self.adapter(&dependency.id) else {
                    return Err(PackageError::InvalidLock(format!(
                        "native adapter `{}` references missing adapter dependency `{}`",
                        adapter.id, dependency.id
                    )));
                };
                if locked.version != dependency.version
                    || locked.artifact_sha256 != dependency.artifact_sha256
                {
                    return Err(PackageError::InvalidLock(format!(
                        "native adapter `{}` dependency `{}` does not match its locked version and artifact digest",
                        adapter.id, dependency.id
                    )));
                }
                if matches!(&adapter.bridge, LockedNativeAdapterBridge::CAbi { .. })
                    && matches!(&locked.bridge, LockedNativeAdapterBridge::Process { .. })
                {
                    return Err(PackageError::InvalidLock(format!(
                        "C-ABI adapter `{}` cannot link process adapter dependency `{}`",
                        adapter.id, dependency.id
                    )));
                }
            }
        }
        let mut dependent_counts = self
            .adapters
            .iter()
            .map(|adapter| (adapter.id.as_str(), 0_usize))
            .collect::<BTreeMap<_, _>>();
        for adapter in &self.adapters {
            for dependency in &adapter.dependencies {
                *dependent_counts
                    .get_mut(dependency.id.as_str())
                    .expect("adapter dependencies were validated above") += 1;
            }
        }
        let mut ready = dependent_counts
            .iter()
            .filter_map(|(id, count)| (*count == 0).then_some(*id))
            .collect::<BTreeSet<_>>();
        let mut visited = 0;
        while let Some(id) = ready.pop_first() {
            visited += 1;
            let adapter = self
                .adapter(id)
                .expect("adapter id came from the validated lock");
            for dependency in &adapter.dependencies {
                let count = dependent_counts
                    .get_mut(dependency.id.as_str())
                    .expect("adapter dependencies were validated above");
                *count -= 1;
                if *count == 0 {
                    ready.insert(dependency.id.as_str());
                }
            }
        }
        if visited != self.adapters.len() {
            return Err(PackageError::InvalidLock(
                "native adapter dependency graph contains a cycle".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn matches_manifest(&self, dependencies: &[DependencySpec]) -> Result<(), PackageError> {
        self.validate()?;
        let mut reachable = BTreeSet::new();
        let mut pending = Vec::new();
        for dependency in dependencies {
            let Some(locked) = self.package(dependency.package()) else {
                return Err(PackageError::LockStale(format!(
                    "direct dependency `{}` is missing",
                    dependency.package()
                )));
            };
            if !dependency.requirement().matches(locked.version()) {
                return Err(PackageError::LockStale(format!(
                    "`{}` is locked at `{}` but requires `{}`",
                    dependency.package(),
                    locked.version(),
                    dependency.requirement()
                )));
            }
            if dependency.alias() != locked.alias() {
                return Err(PackageError::LockStale(format!(
                    "`{}` alias changed from `{}` to `{}`",
                    dependency.package(),
                    locked.alias(),
                    dependency.alias()
                )));
            }
            if reachable.insert(dependency.package().clone()) {
                pending.push(dependency.package().clone());
            }
        }
        while let Some(package) = pending.pop() {
            let locked = self
                .package(&package)
                .ok_or_else(|| PackageError::InvalidLock(format!("missing `{package}`")))?;
            for dependency in locked.dependencies() {
                if reachable.insert(dependency.clone()) {
                    pending.push(dependency.clone());
                }
            }
        }
        if reachable.len() != self.packages.len() {
            let extras = self
                .packages
                .iter()
                .filter(|package| !reachable.contains(package.package()))
                .map(|package| package.package.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(PackageError::LockStale(format!(
                "unreachable package entries: {extras}"
            )));
        }
        for adapter in &self.adapters {
            if !dependencies
                .iter()
                .any(|dependency| dependency.package() == &adapter.package)
            {
                return Err(PackageError::LockStale(format!(
                    "native adapter `{}` package `{}` is not a direct project dependency",
                    adapter.id, adapter.package
                )));
            }
        }
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String, PackageError> {
        let value = RawLock {
            schema: if self.adapters.is_empty() {
                LEGACY_LOCK_SCHEMA_VERSION
            } else {
                LOCK_SCHEMA_VERSION
            },
            package: self
                .packages
                .iter()
                .map(|package| RawLockedPackage {
                    name: package.package.to_string(),
                    version: package.version.to_string(),
                    alias: package.alias.clone(),
                    source: package.source.clone(),
                    archive_sha256: package.archive_sha256.clone(),
                    dependencies: package
                        .dependencies
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                    std: package.std.clone(),
                    compiler: package.compiler.clone(),
                })
                .collect(),
            adapter: self
                .adapters
                .iter()
                .map(|adapter| RawLockedNativeAdapter {
                    id: adapter.id.clone(),
                    package: adapter.package.to_string(),
                    manifest: adapter.manifest.clone(),
                    version: adapter.version.to_string(),
                    target: adapter.target.as_str().to_owned(),
                    bridge: adapter.bridge.kind().to_owned(),
                    bridge_abi: adapter.bridge.abi(),
                    protocol: adapter.bridge.protocol().map(str::to_owned),
                    artifact_sha256: adapter.artifact_sha256.clone(),
                    archive_sha256: adapter.archive_sha256.clone(),
                    dependencies: adapter
                        .dependencies
                        .iter()
                        .map(|dependency| RawLockedNativeAdapterDependency {
                            id: dependency.id.clone(),
                            version: dependency.version.to_string(),
                            artifact_sha256: dependency.artifact_sha256.clone(),
                        })
                        .collect(),
                    license: adapter.license.clone(),
                    effects: adapter.effects.clone(),
                    permissions: adapter.permissions.clone(),
                })
                .collect(),
        };
        toml::to_string_pretty(&value).map_err(|error| PackageError::InvalidLock(error.to_string()))
    }

    pub fn parse(text: &str) -> Result<Self, PackageError> {
        let raw: RawLock =
            toml::from_str(text).map_err(|error| PackageError::InvalidLock(error.to_string()))?;
        if !matches!(raw.schema, LEGACY_LOCK_SCHEMA_VERSION | LOCK_SCHEMA_VERSION) {
            return Err(PackageError::InvalidLock(format!(
                "unsupported schema {}",
                raw.schema
            )));
        }
        if raw.schema == LEGACY_LOCK_SCHEMA_VERSION && !raw.adapter.is_empty() {
            return Err(PackageError::InvalidLock(
                "native adapter entries require lock schema 2".to_owned(),
            ));
        }
        let mut packages = Vec::with_capacity(raw.package.len());
        for package in raw.package {
            let name = PackageId::parse(package.name)?;
            let version = Version::parse(&package.version)
                .map_err(|_| PackageError::InvalidVersion(package.version.clone()))?;
            let dependencies = package
                .dependencies
                .into_iter()
                .map(PackageId::parse)
                .collect::<Result<Vec<_>, _>>()?;
            packages.push(LockedPackage::new(
                name,
                version,
                package.alias,
                package.source,
                package.archive_sha256,
                dependencies,
                package.std,
                package.compiler,
            )?);
        }
        let mut adapters = Vec::with_capacity(raw.adapter.len());
        for adapter in raw.adapter {
            let version = Version::parse(&adapter.version)
                .map_err(|_| PackageError::InvalidVersion(adapter.version.clone()))?;
            let bridge = match (
                adapter.bridge.as_str(),
                adapter.bridge_abi,
                adapter.protocol,
            ) {
                ("c-abi", Some(abi), None) => LockedNativeAdapterBridge::c_abi(abi)?,
                ("process", None, Some(protocol)) => LockedNativeAdapterBridge::process(&protocol)?,
                ("c-abi", None, _) => {
                    return Err(PackageError::InvalidLock(format!(
                        "native adapter `{}` requires bridge_abi for c-abi",
                        adapter.id
                    )));
                }
                ("process", Some(_), _) | ("process", None, None) => {
                    return Err(PackageError::InvalidLock(format!(
                        "native adapter `{}` requires protocol and forbids bridge_abi for process",
                        adapter.id
                    )));
                }
                (bridge, _, _) => {
                    return Err(PackageError::InvalidLock(format!(
                        "native adapter `{}` has unsupported bridge `{bridge}` or conflicting bridge fields",
                        adapter.id
                    )));
                }
            };
            let dependencies = adapter
                .dependencies
                .into_iter()
                .map(|dependency| {
                    let version = Version::parse(&dependency.version)
                        .map_err(|_| PackageError::InvalidVersion(dependency.version.clone()))?;
                    Ok(LockedNativeAdapterDependency {
                        id: dependency.id,
                        version,
                        artifact_sha256: dependency.artifact_sha256,
                    })
                })
                .collect::<Result<Vec<_>, PackageError>>()?;
            adapters.push(LockedNativeAdapter::new(
                PackageId::parse(adapter.package)?,
                adapter.id,
                adapter.manifest,
                version,
                LockedNativeAdapterTarget::parse(&adapter.target)?,
                bridge,
                adapter.artifact_sha256,
                adapter.archive_sha256,
                dependencies,
                adapter.license,
                adapter.effects,
                adapter.permissions,
            )?);
        }
        Self::new_with_adapters(packages, adapters)
    }

    pub fn load(root: &Path) -> Result<Self, PackageError> {
        let path = root.join(LOCK_FILE_NAME);
        let text = read_bounded(&path, MAX_LOCK_BYTES, "lock file").map_err(|error| {
            if matches!(&error, PackageError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound) {
                PackageError::LockMissing(path)
            } else {
                error
            }
        })?;
        Self::parse(&text)
    }

    pub fn write(&self, root: &Path) -> Result<PathBuf, PackageError> {
        let path = root.join(LOCK_FILE_NAME);
        atomic_write(&path, self.to_toml()?.as_bytes())?;
        Ok(path)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLock {
    schema: u32,
    #[serde(default, rename = "package")]
    package: Vec<RawLockedPackage>,
    #[serde(default, rename = "adapter", skip_serializing_if = "Vec::is_empty")]
    adapter: Vec<RawLockedNativeAdapter>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLockedPackage {
    name: String,
    version: String,
    alias: String,
    source: String,
    archive_sha256: String,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    std: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    compiler: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLockedNativeAdapter {
    id: String,
    package: String,
    manifest: String,
    version: String,
    target: String,
    bridge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bridge_abi: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
    artifact_sha256: String,
    archive_sha256: String,
    #[serde(default)]
    dependencies: Vec<RawLockedNativeAdapterDependency>,
    license: String,
    #[serde(default)]
    effects: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLockedNativeAdapterDependency {
    id: String,
    version: String,
    artifact_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockedNativeAdapterTarget {
    Aarch64AppleDarwin,
    X86_64UnknownLinuxGnu,
}

impl LockedNativeAdapterTarget {
    fn parse(value: &str) -> Result<Self, PackageError> {
        match value {
            "aarch64-apple-darwin" => Ok(Self::Aarch64AppleDarwin),
            "x86_64-unknown-linux-gnu" => Ok(Self::X86_64UnknownLinuxGnu),
            _ => Err(PackageError::InvalidLock(format!(
                "unsupported native adapter target `{value}`"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aarch64AppleDarwin => "aarch64-apple-darwin",
            Self::X86_64UnknownLinuxGnu => "x86_64-unknown-linux-gnu",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockedNativeAdapterProtocol {
    LengthPrefixedJsonV1,
    JsonLinesV1,
    BytesV1,
}

impl LockedNativeAdapterProtocol {
    fn parse(value: &str) -> Result<Self, PackageError> {
        match value {
            "length-prefixed-json-v1" => Ok(Self::LengthPrefixedJsonV1),
            "json-lines-v1" => Ok(Self::JsonLinesV1),
            "bytes-v1" => Ok(Self::BytesV1),
            _ => Err(PackageError::InvalidLock(format!(
                "unsupported native adapter process protocol `{value}`"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LengthPrefixedJsonV1 => "length-prefixed-json-v1",
            Self::JsonLinesV1 => "json-lines-v1",
            Self::BytesV1 => "bytes-v1",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockedNativeAdapterBridge {
    CAbi {
        abi: u32,
    },
    Process {
        protocol: LockedNativeAdapterProtocol,
    },
}

impl LockedNativeAdapterBridge {
    pub fn c_abi(abi: u32) -> Result<Self, PackageError> {
        if abi == 0 {
            return Err(PackageError::InvalidLock(
                "native adapter C-ABI version must be non-zero".to_owned(),
            ));
        }
        Ok(Self::CAbi { abi })
    }

    pub fn process(protocol: &str) -> Result<Self, PackageError> {
        Ok(Self::Process {
            protocol: LockedNativeAdapterProtocol::parse(protocol)?,
        })
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::CAbi { .. } => "c-abi",
            Self::Process { .. } => "process",
        }
    }

    fn abi(&self) -> Option<u32> {
        match self {
            Self::CAbi { abi } => Some(*abi),
            Self::Process { .. } => None,
        }
    }

    fn protocol(&self) -> Option<&'static str> {
        match self {
            Self::CAbi { .. } => None,
            Self::Process { protocol } => Some(protocol.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedNativeAdapterDependency {
    pub id: String,
    pub version: Version,
    pub artifact_sha256: String,
}

impl LockedNativeAdapterDependency {
    pub fn new(
        id: impl Into<String>,
        version: Version,
        artifact_sha256: impl Into<String>,
    ) -> Result<Self, PackageError> {
        let dependency = Self {
            id: id.into(),
            version,
            artifact_sha256: artifact_sha256.into(),
        };
        validate_adapter_id(&dependency.id)?;
        if !valid_lower_sha256(&dependency.artifact_sha256) {
            return Err(PackageError::InvalidLock(format!(
                "native adapter dependency `{}` has an invalid artifact SHA-256",
                dependency.id
            )));
        }
        Ok(dependency)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedNativeAdapter {
    pub id: String,
    pub package: PackageId,
    pub manifest: String,
    pub version: Version,
    pub target: LockedNativeAdapterTarget,
    pub bridge: LockedNativeAdapterBridge,
    pub artifact_sha256: String,
    pub archive_sha256: String,
    pub dependencies: Vec<LockedNativeAdapterDependency>,
    pub license: String,
    pub effects: Vec<String>,
    pub permissions: Vec<String>,
}

impl LockedNativeAdapter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        package: PackageId,
        id: impl Into<String>,
        manifest: impl Into<String>,
        version: Version,
        target: LockedNativeAdapterTarget,
        bridge: LockedNativeAdapterBridge,
        artifact_sha256: impl Into<String>,
        archive_sha256: impl Into<String>,
        mut dependencies: Vec<LockedNativeAdapterDependency>,
        license: impl Into<String>,
        mut effects: Vec<String>,
        mut permissions: Vec<String>,
    ) -> Result<Self, PackageError> {
        let adapter = Self {
            id: id.into(),
            package,
            manifest: manifest.into(),
            version,
            target,
            bridge,
            artifact_sha256: artifact_sha256.into(),
            archive_sha256: archive_sha256.into(),
            dependencies: {
                dependencies.sort_by(|left, right| left.id.cmp(&right.id));
                dependencies
            },
            license: license.into(),
            effects: {
                effects.sort();
                effects
            },
            permissions: {
                permissions.sort();
                permissions
            },
        };
        adapter.validate()?;
        Ok(adapter)
    }

    fn validate(&self) -> Result<(), PackageError> {
        validate_adapter_id(&self.id)?;
        if !valid_package_relative_path(&self.manifest) {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` has an unsafe manifest path",
                self.id
            )));
        }
        if self.version.to_string().len() > 80 {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` version exceeds 80 bytes",
                self.id
            )));
        }
        if !valid_lower_sha256(&self.artifact_sha256) {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` has an invalid artifact SHA-256",
                self.id
            )));
        }
        if !valid_lower_sha256(&self.archive_sha256) {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` has an invalid package archive SHA-256",
                self.id
            )));
        }
        if self.license.is_empty() || self.license.len() > 512 {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` has an invalid license expression",
                self.id
            )));
        }
        if self.dependencies.len() > 128 || self.effects.len() > 12 || self.permissions.len() > 128
        {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` metadata exceeds its entry limit",
                self.id
            )));
        }
        for pair in self.dependencies.windows(2) {
            if pair[0].id == pair[1].id || pair[0].id == self.id {
                return Err(PackageError::InvalidLock(format!(
                    "native adapter `{}` has a duplicate or self dependency",
                    self.id
                )));
            }
        }
        if self
            .dependencies
            .last()
            .is_some_and(|item| item.id == self.id)
        {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` depends on itself",
                self.id
            )));
        }
        for dependency in &self.dependencies {
            validate_adapter_id(&dependency.id)?;
            if dependency.id == self.id {
                return Err(PackageError::InvalidLock(format!(
                    "native adapter `{}` depends on itself",
                    self.id
                )));
            }
            if dependency.version.to_string().len() > 80 {
                return Err(PackageError::InvalidLock(format!(
                    "native adapter `{}` dependency `{}` version exceeds 80 bytes",
                    self.id, dependency.id
                )));
            }
            if !valid_lower_sha256(&dependency.artifact_sha256) {
                return Err(PackageError::InvalidLock(format!(
                    "native adapter `{}` dependency `{}` has an invalid artifact SHA-256",
                    self.id, dependency.id
                )));
            }
        }
        if self.effects.iter().any(|effect| !valid_effect(effect))
            || has_duplicate_entries(&self.effects)
        {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` has unknown or duplicate effects",
                self.id
            )));
        }
        if self
            .permissions
            .iter()
            .any(|permission| !valid_permission(permission))
            || has_duplicate_entries(&self.permissions)
        {
            return Err(PackageError::InvalidLock(format!(
                "native adapter `{}` has invalid or duplicate permissions",
                self.id
            )));
        }
        if matches!(self.bridge, LockedNativeAdapterBridge::Process { .. })
            && (!self.effects.iter().any(|effect| effect == "Process")
                || !self
                    .permissions
                    .iter()
                    .any(|permission| permission == "process.exec"))
        {
            return Err(PackageError::InvalidLock(format!(
                "process adapter `{}` must declare Process and process.exec",
                self.id
            )));
        }
        Ok(())
    }
}

fn validate_adapter_id(id: &str) -> Result<(), PackageError> {
    let mut segments = id.split('-');
    let valid = id.len() <= 80
        && segments.next().is_some_and(|first| {
            !first.is_empty()
                && first.as_bytes()[0].is_ascii_lowercase()
                && first
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
        && segments.all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        });
    if valid {
        Ok(())
    } else {
        Err(PackageError::InvalidLock(format!(
            "invalid native adapter id `{id}`"
        )))
    }
}

fn valid_package_relative_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 240
        && !path.contains('\\')
        && path
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._/-".contains(&byte))
}

fn valid_effect(value: &str) -> bool {
    matches!(
        value,
        "Console"
            | "Network"
            | "FileRead"
            | "FileWrite"
            | "Database"
            | "Process"
            | "Clock"
            | "Random"
            | "Env"
            | "Trap"
            | "Native"
            | "Task"
    )
}

fn valid_permission(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && value.len() <= 80
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        })
}

fn has_duplicate_entries(values: &[String]) -> bool {
    values.windows(2).any(|pair| pair[0] == pair[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, version: &str, deps: &[&str]) -> LockedPackage {
        LockedPackage::new(
            PackageId::parse(name).unwrap(),
            Version::parse(version).unwrap(),
            PackageId::parse(name).unwrap().default_alias(),
            "local",
            "a".repeat(64),
            deps.iter()
                .map(|dependency| PackageId::parse(*dependency).unwrap())
                .collect(),
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn lock_round_trip_is_canonical_and_sorted() {
        let lock = Lockfile::new(vec![
            package("scope/zeta", "1.0.0", &[]),
            package("scope/alpha", "2.0.0", &[]),
        ])
        .unwrap();
        let first = lock.to_toml().unwrap();
        let second = Lockfile::parse(&first).unwrap().to_toml().unwrap();
        assert_eq!(first, second);
        assert!(first.find("scope/alpha").unwrap() < first.find("scope/zeta").unwrap());
    }

    #[test]
    fn stale_and_unreachable_locks_are_rejected() {
        let dependency = DependencySpec::new(
            PackageId::parse("scope/alpha").unwrap(),
            VersionRequirement::parse("^1.0.0").unwrap(),
            None,
        )
        .unwrap();
        let stale = Lockfile::new(vec![package("scope/alpha", "0.9.0", &[])]).unwrap();
        assert!(matches!(
            stale.matches_manifest(std::slice::from_ref(&dependency)),
            Err(PackageError::LockStale(_))
        ));

        let extra = Lockfile::new(vec![
            package("scope/alpha", "1.0.0", &[]),
            package("scope/extra", "1.0.0", &[]),
        ])
        .unwrap();
        assert!(matches!(
            extra.matches_manifest(&[dependency]),
            Err(PackageError::LockStale(_))
        ));
    }
}
