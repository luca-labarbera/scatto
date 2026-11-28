use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::dependency::{DependencySpec, VersionRequirement};
use crate::error::PackageError;
use crate::id::{PackageId, validate_alias};
use crate::util::{atomic_write, read_bounded, valid_lower_sha256};

pub const LOCK_FILE_NAME: &str = "scatto.lock";
pub const LOCK_SCHEMA_VERSION: u32 = 1;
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
}

impl Lockfile {
    pub fn new(mut packages: Vec<LockedPackage>) -> Result<Self, PackageError> {
        packages.sort_by(|left, right| left.package.cmp(&right.package));
        let lock = Self { packages };
        lock.validate()?;
        Ok(lock)
    }

    pub fn packages(&self) -> &[LockedPackage] {
        &self.packages
    }

    pub fn package(&self, package: &PackageId) -> Option<&LockedPackage> {
        self.packages
            .binary_search_by(|candidate| candidate.package.cmp(package))
            .ok()
            .map(|index| &self.packages[index])
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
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
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String, PackageError> {
        let value = RawLock {
            schema: LOCK_SCHEMA_VERSION,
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
        };
        toml::to_string_pretty(&value).map_err(|error| PackageError::InvalidLock(error.to_string()))
    }

    pub fn parse(text: &str) -> Result<Self, PackageError> {
        let raw: RawLock =
            toml::from_str(text).map_err(|error| PackageError::InvalidLock(error.to_string()))?;
        if raw.schema != LOCK_SCHEMA_VERSION {
            return Err(PackageError::InvalidLock(format!(
                "unsupported schema {}",
                raw.schema
            )));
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
        Self::new(packages)
    }

    pub fn load(root: &Path) -> Result<Self, PackageError> {
        let path = root.join(LOCK_FILE_NAME);
        if fs::symlink_metadata(&path).is_err() {
            return Err(PackageError::LockMissing(path));
        }
        let text = read_bounded(&path, MAX_LOCK_BYTES, "lock file")?;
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
