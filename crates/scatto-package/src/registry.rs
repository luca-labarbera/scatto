use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::dependency::{DependencySpec, VersionRequirement};
use crate::error::PackageError;
use crate::id::PackageId;
use crate::lock::{LockedNativeAdapter, Lockfile};
use crate::util::{atomic_write, read_bounded, valid_lower_sha256};

pub const REGISTRY_INDEX_FILE: &str = "index.toml";
pub const REGISTRY_SCHEMA_VERSION: u32 = 1;
const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
type AdapterCheck<'a> = dyn FnMut(&LockedNativeAdapter, &Path) -> Result<(), PackageError> + 'a;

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

    /// Exports exactly the packages selected by `lock` to a new, fetch-ready registry.
    /// The index is written last so an incomplete export is never advertised as usable.
    pub fn export_locked(
        &self,
        lock: &Lockfile,
        destination: &Path,
    ) -> Result<usize, PackageError> {
        self.export_locked_inner(lock, destination, None)
    }

    /// Validate pinned adapters from the copied archives before publishing the index.
    /// The callback inspects a temporary package tree and must treat it as data.
    pub fn export_locked_with_adapter_check(
        &self,
        lock: &Lockfile,
        destination: &Path,
        mut check: impl FnMut(&LockedNativeAdapter, &Path) -> Result<(), PackageError>,
    ) -> Result<usize, PackageError> {
        self.export_locked_inner(lock, destination, Some(&mut check))
    }

    fn export_locked_inner(
        &self,
        lock: &Lockfile,
        destination: &Path,
        mut check_adapter: Option<&mut AdapterCheck<'_>>,
    ) -> Result<usize, PackageError> {
        lock.validate()?;
        if lock.packages().len() > 10_000 {
            return Err(PackageError::InvalidLock(
                "lock exceeds 10000 package entries".to_owned(),
            ));
        }
        let destination = destination.to_path_buf();
        fs::create_dir(&destination).map_err(|source| PackageError::Io {
            operation: "create offline registry destination",
            path: destination.clone(),
            source,
        })?;

        let result = (|| {
            let mut entries = Vec::with_capacity(lock.packages().len());
            let mut exported_archives = BTreeSet::new();
            let adapters_by_package: BTreeMap<_, _> = if check_adapter.is_some() {
                lock.adapters()
                    .iter()
                    .map(|adapter| (&adapter.package, adapter))
                    .collect()
            } else {
                BTreeMap::new()
            };
            for locked in lock.packages() {
                let selected = self
                    .package(locked.package(), locked.version())
                    .ok_or_else(|| {
                        PackageError::InvalidRegistry(format!(
                            "lock selects missing registry package `{}` version `{}`",
                            locked.package(),
                            locked.version()
                        ))
                    })?;
                if selected.sha256() != locked.archive_sha256() {
                    return Err(PackageError::InvalidLock(format!(
                        "archive digest for `{}` does not match the selected registry package",
                        locked.package()
                    )));
                }

                let mut selected_dependencies = selected
                    .dependencies()
                    .iter()
                    .map(|dependency| dependency.package().clone())
                    .collect::<Vec<_>>();
                selected_dependencies.sort();
                let mut locked_dependencies = locked.dependencies().to_vec();
                locked_dependencies.sort();
                if selected_dependencies != locked_dependencies {
                    return Err(PackageError::InvalidLock(format!(
                        "dependency set for `{}` does not match the selected registry package",
                        locked.package()
                    )));
                }
                for dependency in selected.dependencies() {
                    let Some(dependency_lock) = lock.package(dependency.package()) else {
                        return Err(PackageError::InvalidLock(format!(
                            "lock is missing dependency `{}` required by `{}`",
                            dependency.package(),
                            locked.package()
                        )));
                    };
                    if !dependency.requirement().matches(dependency_lock.version()) {
                        return Err(PackageError::InvalidLock(format!(
                            "locked `{}` version `{}` does not satisfy `{}` required by `{}`",
                            dependency.package(),
                            dependency_lock.version(),
                            dependency.requirement(),
                            locked.package()
                        )));
                    }
                }
                let selected_std = selected.std_constraint().map(VersionRequirement::canonical);
                let selected_compiler = selected
                    .compiler_constraint()
                    .map(VersionRequirement::canonical);
                if selected_std.as_deref() != locked.std_constraint()
                    || selected_compiler.as_deref() != locked.compiler_constraint()
                {
                    return Err(PackageError::InvalidLock(format!(
                        "toolchain constraints for `{}` do not match the selected registry package",
                        locked.package()
                    )));
                }

                let archive = format!("archives/{}.tar.gz", selected.sha256());
                let target = destination.join(&archive);
                let adapter = adapters_by_package.get(locked.package()).copied();
                if exported_archives.insert(selected.sha256().to_owned()) {
                    let source = self.archive_path(selected)?;
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent).map_err(|source| PackageError::Io {
                            operation: "create offline registry archive directory",
                            path: parent.to_path_buf(),
                            source,
                        })?;
                    }
                    crate::archive::copy_verified_archive(&source, &target, selected.sha256())?;
                    if adapter.is_none() {
                        crate::archive::inspect_archive(&target, selected.sha256())?;
                    }
                }
                if let Some((check, adapter)) = check_adapter.as_deref_mut().zip(adapter) {
                    check_exported_adapter(&destination, &target, adapter, check)?;
                }
                entries.push(RawRegistryPackage {
                    name: locked.package().to_string(),
                    version: locked.version().to_string(),
                    archive,
                    sha256: selected.sha256().to_owned(),
                    dependencies: selected
                        .dependencies()
                        .iter()
                        .map(|dependency| RawRegistryDependency {
                            name: dependency.package().to_string(),
                            version: dependency.requirement().canonical(),
                            alias: (dependency.alias() != dependency.package().default_alias())
                                .then(|| dependency.alias().to_owned()),
                        })
                        .collect(),
                    std: selected_std,
                    compiler: selected_compiler,
                });
            }

            let index = toml::to_string(&RawRegistry {
                schema: REGISTRY_SCHEMA_VERSION,
                package: entries,
            })
            .map_err(|error| PackageError::InvalidRegistry(error.to_string()))?;
            if index.len() as u64 > MAX_INDEX_BYTES {
                return Err(PackageError::InvalidRegistry(format!(
                    "exported index exceeds {MAX_INDEX_BYTES} bytes"
                )));
            }
            let index_path = destination.join(REGISTRY_INDEX_FILE);
            atomic_write(&index_path, index.as_bytes())?;
            Ok(lock.packages().len())
        })();

        if result.is_err() {
            let _ = fs::remove_dir_all(&destination);
        }
        result
    }
}

fn check_exported_adapter(
    destination: &Path,
    archive: &Path,
    adapter: &LockedNativeAdapter,
    check: &mut AdapterCheck<'_>,
) -> Result<(), PackageError> {
    let staging = destination.join(".adapter-check");
    fs::create_dir(&staging).map_err(|source| PackageError::Io {
        operation: "create offline adapter check directory",
        path: staging.clone(),
        source,
    })?;
    let tree = staging.join("tree");
    crate::archive::extract_archive(archive, &adapter.archive_sha256, &tree)?;
    check(adapter, &tree)?;
    fs::remove_dir_all(&staging).map_err(|source| PackageError::Io {
        operation: "remove offline adapter check directory",
        path: staging,
        source,
    })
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawRegistry {
    schema: u32,
    #[serde(default, rename = "package")]
    package: Vec<RawRegistryPackage>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawRegistryPackage {
    name: String,
    version: String,
    archive: String,
    sha256: String,
    #[serde(default)]
    dependencies: Vec<RawRegistryDependency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    std: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compiler: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawRegistryDependency {
    name: String,
    version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, Header};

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

    #[test]
    fn export_locked_preserves_selected_transitive_registry_entries() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!(
                "scatto-registry-export-{}-{unique}",
                std::process::id()
            ));
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        let mut packages = Vec::new();
        for (name, version, dependency) in [
            ("scope/app", "1.0.0", Some("scope/core = ^0.2.0")),
            ("scope/core", "0.2.1", None),
        ] {
            let archive_path = source.join(format!("{name}.tar.gz"));
            fs::create_dir_all(archive_path.parent().unwrap()).unwrap();
            let encoder = GzEncoder::new(
                fs::File::create(&archive_path).unwrap(),
                Compression::fast(),
            );
            let mut builder = Builder::new(encoder);
            for (path, bytes) in [
                ("scatto.toml", b"name = \"scope/test\"\n".as_slice()),
                ("src/lib.sctt", b"fn value() -> Int { return 1 }".as_slice()),
            ] {
                let mut header = Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, path, Cursor::new(bytes))
                    .unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
            let hash = crate::archive::sha256_file(&archive_path).unwrap();
            let dependency = dependency
                .map(|value| {
                    let (_, version) = value.split_once(" = ").unwrap();
                    format!(
                        "dependencies = [{{ name = \"scope/core\", version = \"{version}\" }}]\n"
                    )
                })
                .unwrap_or_default();
            packages.push(format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\narchive = \"{name}.tar.gz\"\nsha256 = \"{hash}\"\n{dependency}"
            ));
        }
        fs::write(
            source.join(REGISTRY_INDEX_FILE),
            format!("schema = 1\n{}", packages.join("")),
        )
        .unwrap();
        let registry = Registry::open(&source).unwrap();
        let app = PackageId::parse("scope/app").unwrap();
        let dependency =
            DependencySpec::new(app, VersionRequirement::parse("^1.0.0").unwrap(), None).unwrap();
        let environment = ResolverEnvironment {
            compiler: Version::parse("1.0.0").unwrap(),
            std: Version::parse("1.0.0").unwrap(),
        };
        let lock = crate::resolve(&[dependency], &registry, &environment).unwrap();
        assert_eq!(
            registry
                .export_locked(&lock, &root.join("exported"))
                .unwrap(),
            2
        );
        let exported = Registry::open(root.join("exported")).unwrap();
        assert!(
            exported
                .package(
                    &PackageId::parse("scope/app").unwrap(),
                    &Version::parse("1.0.0").unwrap()
                )
                .is_some()
        );
        assert!(
            exported
                .package(
                    &PackageId::parse("scope/core").unwrap(),
                    &Version::parse("0.2.1").unwrap()
                )
                .is_some()
        );
        for locked in lock.packages() {
            let package = exported
                .package(locked.package(), locked.version())
                .unwrap();
            exported.verify_archive(package).unwrap();
        }
        assert!(
            registry
                .export_locked(&lock, &root.join("exported"))
                .is_err()
        );
        assert!(root.join("exported").join(REGISTRY_INDEX_FILE).is_file());
        fs::write(source.join("scope/app.tar.gz"), b"modified archive").unwrap();
        let rejected = root.join("rejected");
        assert!(matches!(
            registry.export_locked(&lock, &rejected),
            Err(PackageError::ArchiveChecksumMismatch { .. })
        ));
        assert!(!rejected.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
