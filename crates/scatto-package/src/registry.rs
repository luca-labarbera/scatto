use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use semver::Version;
use serde::Deserialize;

use crate::dependency::{DependencySpec, VersionRequirement};
use crate::error::PackageError;
use crate::id::PackageId;
use crate::util::{read_bounded, valid_lower_sha256};

pub const REGISTRY_INDEX_FILE: &str = "index.toml";
pub const REGISTRY_SCHEMA_VERSION: u32 = 1;
const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ResolverEnvironment {
    pub compiler: Version,
    pub std: Version,
}

#[derive(Debug, Clone)]
pub struct RegistryPackage {
    package: PackageId,
    version: Version,
    archive: PathBuf,
    sha256: String,
    dependencies: Vec<DependencySpec>,
    std: Option<VersionRequirement>,
    compiler: Option<VersionRequirement>,
}

impl RegistryPackage {
    pub fn package(&self) -> &PackageId {
        &self.package
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn archive(&self) -> &Path {
        &self.archive
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn dependencies(&self) -> &[DependencySpec] {
        &self.dependencies
    }

    pub fn std_constraint(&self) -> Option<&VersionRequirement> {
        self.std.as_ref()
    }

    pub fn compiler_constraint(&self) -> Option<&VersionRequirement> {
        self.compiler.as_ref()
    }

    pub fn compatible_with(&self, environment: &ResolverEnvironment) -> bool {
        self.compiler
            .as_ref()
            .is_none_or(|constraint| constraint.matches(&environment.compiler))
            && self
                .std
                .as_ref()
                .is_none_or(|constraint| constraint.matches(&environment.std))
    }
}

#[derive(Debug, Clone)]
pub struct Registry {
    root: PathBuf,
    packages: BTreeMap<PackageId, Vec<RegistryPackage>>,
}

impl Registry {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, PackageError> {
        let requested = root.as_ref().to_path_buf();
        let root = fs::canonicalize(&requested).map_err(|source| PackageError::Io {
            operation: "resolve registry root",
            path: requested,
            source,
        })?;
        let metadata = fs::symlink_metadata(&root).map_err(|source| PackageError::Io {
            operation: "inspect registry root",
            path: root.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(PackageError::InvalidRegistry(
                "registry root must be a real directory".to_owned(),
            ));
        }
        let index_path = root.join(REGISTRY_INDEX_FILE);
        let text = read_bounded(&index_path, MAX_INDEX_BYTES, "registry index")?;
        let raw: RawRegistry = toml::from_str(&text)
            .map_err(|error| PackageError::InvalidRegistry(error.to_string()))?;
        if raw.schema != REGISTRY_SCHEMA_VERSION {
            return Err(PackageError::InvalidRegistry(format!(
                "unsupported schema {}",
                raw.schema
            )));
        }
        if raw.package.len() > 10_000 {
            return Err(PackageError::InvalidRegistry(
                "registry index exceeds 10000 package entries".to_owned(),
            ));
        }
        let mut packages = BTreeMap::<PackageId, Vec<RegistryPackage>>::new();
        for package in raw.package {
            let parsed = parse_package(package)?;
            let versions = packages.entry(parsed.package.clone()).or_default();
            if versions
                .iter()
                .any(|existing| existing.version == parsed.version)
            {
                return Err(PackageError::InvalidRegistry(format!(
                    "duplicate package `{}` version `{}`",
                    parsed.package, parsed.version
                )));
            }
            versions.push(parsed);
        }
        for versions in packages.values_mut() {
            versions.sort_by(|left, right| right.version.cmp(&left.version));
        }
        Ok(Self { root, packages })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn candidates(
        &self,
        package: &PackageId,
        requirement: &VersionRequirement,
        environment: &ResolverEnvironment,
    ) -> Vec<&RegistryPackage> {
        self.packages
            .get(package)
            .into_iter()
            .flatten()
            .filter(|candidate| {
                requirement.matches(&candidate.version) && candidate.compatible_with(environment)
            })
            .collect()
    }

    pub fn package(&self, package: &PackageId, version: &Version) -> Option<&RegistryPackage> {
        self.packages
            .get(package)?
            .iter()
            .find(|candidate| &candidate.version == version)
    }

    pub fn archive_path(&self, package: &RegistryPackage) -> Result<PathBuf, PackageError> {
        let joined = self.root.join(package.archive());
        let canonical = fs::canonicalize(&joined).map_err(|source| PackageError::Io {
            operation: "resolve package archive",
            path: joined,
            source,
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(PackageError::InvalidRegistry(format!(
                "archive for `{}` escapes the registry root",
                package.package
            )));
        }
        let metadata = fs::symlink_metadata(&canonical).map_err(|source| PackageError::Io {
            operation: "inspect package archive",
            path: canonical.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(PackageError::InvalidRegistry(format!(
                "archive for `{}` is not a regular file",
                package.package
            )));
        }
        Ok(canonical)
    }

    pub fn verify_archive(&self, package: &RegistryPackage) -> Result<PathBuf, PackageError> {
        let path = self.archive_path(package)?;
        crate::archive::inspect_archive(&path, package.sha256())?;
        Ok(path)
    }
}

fn parse_package(raw: RawRegistryPackage) -> Result<RegistryPackage, PackageError> {
    let package = PackageId::parse(raw.name)?;
    let version =
        Version::parse(&raw.version).map_err(|_| PackageError::InvalidVersion(raw.version))?;
    let archive = validate_archive_path(&raw.archive)?;
    if !valid_lower_sha256(&raw.sha256) {
        return Err(PackageError::InvalidRegistry(format!(
            "package `{package}` has an invalid SHA-256"
        )));
    }
    let mut dependencies = raw
        .dependencies
        .into_iter()
        .map(|dependency| {
            DependencySpec::new(
                PackageId::parse(dependency.name)?,
                VersionRequirement::parse(&dependency.version)?,
                dependency.alias.as_deref(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    dependencies.sort();
    if dependencies.len() > 128 {
        return Err(PackageError::InvalidRegistry(format!(
            "package `{package}` has more than 128 dependencies"
        )));
    }
    let mut aliases = BTreeSet::new();
    for dependency in &dependencies {
        if !aliases.insert(dependency.alias()) {
            return Err(PackageError::InvalidRegistry(format!(
                "package `{package}` repeats alias `{}`",
                dependency.alias()
            )));
        }
    }
    let std = raw
        .std
        .as_deref()
        .map(VersionRequirement::parse)
        .transpose()?;
    let compiler = raw
        .compiler
        .as_deref()
        .map(VersionRequirement::parse)
        .transpose()?;
    Ok(RegistryPackage {
        package,
        version,
        archive,
        sha256: raw.sha256,
        dependencies,
        std,
        compiler,
    })
}

fn validate_archive_path(value: &str) -> Result<PathBuf, PackageError> {
    if value.is_empty() || value.contains('\\') || !value.ends_with(".tar.gz") || value.len() > 1024
    {
        return Err(PackageError::InvalidRegistry(format!(
            "invalid archive path `{value}`"
        )));
    }
    let path = Path::new(value);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(PackageError::InvalidRegistry(format!(
            "archive path `{value}` must be a normalized relative path"
        )));
    }
    Ok(path.to_path_buf())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistry {
    schema: u32,
    #[serde(default, rename = "package")]
    package: Vec<RawRegistryPackage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistryPackage {
    name: String,
    version: String,
    archive: String,
    sha256: String,
    #[serde(default)]
    dependencies: Vec<RawRegistryDependency>,
    #[serde(default)]
    std: Option<String>,
    #[serde(default)]
    compiler: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistryDependency {
    name: String,
    version: String,
    #[serde(default)]
    alias: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn index_orders_candidates_and_filters_toolchain_constraints() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("scatto-registry-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(REGISTRY_INDEX_FILE),
            "schema = 1\n[[package]]\nname = \"scope/lib\"\nversion = \"0.1.0\"\narchive = \"a.tar.gz\"\nsha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n[[package]]\nname = \"scope/lib\"\nversion = \"0.2.0\"\narchive = \"b.tar.gz\"\nsha256 = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\ncompiler = \"^1.0.0\"\n",
        )
        .unwrap();
        let registry = Registry::open(&root).unwrap();
        let package = PackageId::parse("scope/lib").unwrap();
        let requirement = VersionRequirement::parse("^0.1.0").unwrap();
        let environment = ResolverEnvironment {
            compiler: Version::parse("0.1.0").unwrap(),
            std: Version::parse("0.1.0").unwrap(),
        };
        let versions = registry
            .candidates(&package, &requirement, &environment)
            .into_iter()
            .map(|candidate| candidate.version().to_string())
            .collect::<Vec<_>>();
        assert_eq!(versions, ["0.1.0"]);
        fs::remove_dir_all(root).unwrap();
    }
}
