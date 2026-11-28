use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use scatto_hir::ModuleSource;
use scatto_package::{
    DependencySpec, Lockfile, PackageCache, PackageError, PackageId, Registry, ResolverEnvironment,
    default_package_cache_root, default_registry_root, resolve,
};

use crate::manifest::{MANIFEST_FILE_NAME, Manifest};

const MAX_PACKAGE_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PACKAGE_SOURCES_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct PreparedPackages {
    pub sources: Vec<ModuleSource>,
    pub fingerprint: String,
}

pub(crate) fn prepare_dependencies(
    root: &Path,
    dependencies: &[DependencySpec],
) -> Result<PreparedPackages, PackageError> {
    let lock_path = root.join(scatto_package::LOCK_FILE_NAME);
    let lock = match fs::symlink_metadata(&lock_path) {
        Ok(_) => Some(Lockfile::load(root)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound && dependencies.is_empty() => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(PackageError::LockMissing(lock_path));
        }
        Err(source) => {
            return Err(PackageError::Io {
                operation: "inspect package lock",
                path: lock_path,
                source,
            });
        }
    };
    let Some(lock) = lock else {
        return Ok(PreparedPackages {
            sources: Vec::new(),
            fingerprint: String::new(),
        });
    };
    lock.matches_manifest(dependencies)?;
    if lock.is_empty() {
        return Ok(PreparedPackages {
            sources: Vec::new(),
            fingerprint: String::new(),
        });
    }

    let cache = PackageCache::open(default_package_cache_root())?;
    let installed = cache.verify_all(&lock)?;
    let mut sources = Vec::new();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scatto-package-set-v1\0");
    hasher.update(lock.to_toml()?.as_bytes());
    let mut total_source_bytes = 0u64;
    for package in installed {
        let manifest = Manifest::load(package.root())
            .map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
        if manifest.package().name() != package.alias() {
            return Err(PackageError::InvalidLock(format!(
                "archive manifest name `{}` does not match package alias `{}`",
                manifest.package().name(),
                package.alias()
            )));
        }
        if manifest.package().version() != package.version().to_string() {
            return Err(PackageError::InvalidLock(format!(
                "archive manifest version `{}` does not match lock version `{}`",
                manifest.package().version(),
                package.version()
            )));
        }
        let locked = lock
            .package(package.package())
            .ok_or_else(|| PackageError::InvalidLock("installed package is absent".to_owned()))?;
        validate_package_dependencies(locked, manifest.dependencies(), &lock)?;
        let mut package_files = Vec::new();
        collect_sources(
            &package.root().join("src"),
            "",
            package.alias(),
            &mut package_files,
            &mut total_source_bytes,
        )?;
        if package_files.is_empty() {
            return Err(PackageError::InvalidLock(format!(
                "package `{}` has no .scatto sources",
                package.package()
            )));
        }
        package_files.sort_by(|left, right| left.0.cmp(&right.0));
        for (virtual_path, text) in package_files {
            hasher.update(virtual_path.as_bytes());
            hasher.update(&[0]);
            hasher.update(text.as_bytes());
            sources.push(ModuleSource::new(virtual_path, text));
        }
    }
    Ok(PreparedPackages {
        sources,
        fingerprint: hasher.finalize().to_hex().to_string(),
    })
}

pub fn registry_root() -> PathBuf {
    std::env::var_os("SCATTO_REGISTRY")
        .map(PathBuf::from)
        .unwrap_or_else(default_registry_root)
}

pub fn add_dependency(
    root: &Path,
    dependency: DependencySpec,
    environment: &ResolverEnvironment,
) -> Result<Lockfile, PackageError> {
    let manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    let mut dependencies = manifest.dependencies().to_vec();
    dependencies.retain(|existing| existing.package() != dependency.package());
    dependencies.push(dependency);
    dependencies.sort();
    let registry = Registry::open(registry_root())?;
    let lock = resolve(&dependencies, &registry, environment)?;
    write_manifest_and_lock(root, &manifest, &dependencies, &lock)?;
    Ok(lock)
}

pub fn remove_dependency(
    root: &Path,
    query: &str,
    environment: &ResolverEnvironment,
) -> Result<Lockfile, PackageError> {
    let manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    let mut dependencies = manifest.dependencies().to_vec();
    let initial_len = dependencies.len();
    dependencies
        .retain(|dependency| dependency.package().as_str() != query && dependency.alias() != query);
    if dependencies.len() == initial_len {
        return Err(PackageError::DependencyNotFound {
            package: query.to_owned(),
            requirement: "manifest dependency".to_owned(),
        });
    }
    let lock = resolve_local(&dependencies, environment)?;
    write_manifest_and_lock(root, &manifest, &dependencies, &lock)?;
    Ok(lock)
}

pub fn update_dependencies(
    root: &Path,
    environment: &ResolverEnvironment,
) -> Result<Lockfile, PackageError> {
    let manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    let lock = resolve_local(manifest.dependencies(), environment)?;
    write_manifest_and_lock(root, &manifest, manifest.dependencies(), &lock)?;
    Ok(lock)
}

pub fn fetch_dependencies(root: &Path) -> Result<usize, PackageError> {
    let manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    let lock = Lockfile::load(root)?;
    lock.matches_manifest(manifest.dependencies())?;
    let registry = Registry::open(registry_root())?;
    let cache = PackageCache::open(default_package_cache_root())?;
    for package in lock.packages() {
        let candidate = registry
            .package(package.package(), package.version())
            .ok_or_else(|| PackageError::DependencyNotFound {
                package: package.package().to_string(),
                requirement: package.version().to_string(),
            })?;
        if candidate.sha256() != package.archive_sha256() {
            return Err(PackageError::ArchiveChecksumMismatch {
                path: candidate.archive().to_path_buf(),
                expected: package.archive_sha256().to_owned(),
                actual: candidate.sha256().to_owned(),
            });
        }
        cache.install(&registry, candidate)?;
    }
    Ok(lock.packages().len())
}

fn write_manifest_and_lock(
    root: &Path,
    manifest: &Manifest,
    dependencies: &[DependencySpec],
    lock: &Lockfile,
) -> Result<(), PackageError> {
    let manifest_text = manifest
        .render_with_dependencies(dependencies)
        .map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    scatto_package::write_atomic(&root.join(MANIFEST_FILE_NAME), manifest_text.as_bytes())?;
    lock.write(root)?;
    Ok(())
}

fn resolve_local(
    dependencies: &[DependencySpec],
    environment: &ResolverEnvironment,
) -> Result<Lockfile, PackageError> {
    if dependencies.is_empty() {
        return Lockfile::new(Vec::new());
    }
    let registry = Registry::open(registry_root())?;
    resolve(dependencies, &registry, environment)
}

fn validate_package_dependencies(
    package: &scatto_package::LockedPackage,
    dependencies: &[DependencySpec],
    lock: &Lockfile,
) -> Result<(), PackageError> {
    let mut expected = BTreeSet::new();
    for dependency in dependencies {
        let locked = lock.package(dependency.package()).ok_or_else(|| {
            PackageError::LockStale(format!(
                "package `{}` dependency `{}` is missing",
                package.package(),
                dependency.package()
            ))
        })?;
        if !dependency.requirement().matches(locked.version()) {
            return Err(PackageError::LockStale(format!(
                "package `{}` requires `{}` at `{}`, lock has `{}`",
                package.package(),
                dependency.package(),
                dependency.requirement(),
                locked.version()
            )));
        }
        expected.insert(dependency.package().clone());
    }
    let actual = package
        .dependencies()
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if expected != actual {
        return Err(PackageError::LockStale(format!(
            "package `{}` dependency list does not match its archive manifest",
            package.package()
        )));
    }
    Ok(())
}

fn collect_sources(
    directory: &Path,
    relative: &str,
    alias: &str,
    output: &mut Vec<(String, String)>,
    total_bytes: &mut u64,
) -> Result<(), PackageError> {
    let metadata = fs::symlink_metadata(directory).map_err(|source| PackageError::Io {
        operation: "inspect package source directory",
        path: directory.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(PackageError::UnsafeArchive(format!(
            "package source root is not a real directory: {}",
            directory.display()
        )));
    }
    let mut entries = fs::read_dir(directory)
        .map_err(|source| PackageError::Io {
            operation: "list package source directory",
            path: directory.to_path_buf(),
            source,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| PackageError::Io {
            operation: "read package source directory entry",
            path: directory.to_path_buf(),
            source,
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|source| PackageError::Io {
            operation: "inspect package source entry",
            path: path.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() {
            return Err(PackageError::UnsafeArchive(format!(
                "package source contains symlink {}",
                path.display()
            )));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            PackageError::UnsafeArchive("package source path is not UTF-8".to_owned())
        })?;
        let child_relative = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        if metadata.is_dir() {
            collect_sources(&path, &child_relative, alias, output, total_bytes)?;
            continue;
        }
        if !metadata.is_file() || !child_relative.ends_with(".scatto") {
            continue;
        }
        if metadata.len() > MAX_PACKAGE_SOURCE_BYTES {
            return Err(PackageError::UnsafeArchive(format!(
                "package source {} exceeds {MAX_PACKAGE_SOURCE_BYTES} bytes",
                path.display()
            )));
        }
        *total_bytes = total_bytes.checked_add(metadata.len()).ok_or_else(|| {
            PackageError::UnsafeArchive("package source size overflow".to_owned())
        })?;
        if *total_bytes > MAX_PACKAGE_SOURCES_BYTES {
            return Err(PackageError::UnsafeArchive(format!(
                "package sources exceed {MAX_PACKAGE_SOURCES_BYTES} bytes"
            )));
        }
        let bytes = fs::read(&path).map_err(|source| PackageError::Io {
            operation: "read package source",
            path: path.clone(),
            source,
        })?;
        let text = String::from_utf8(bytes).map_err(|_| {
            PackageError::UnsafeArchive(format!(
                "package source is not valid UTF-8: {}",
                path.display()
            ))
        })?;
        output.push((format!("src/{alias}/{child_relative}"), text));
    }
    Ok(())
}

pub fn parse_add_argument(value: &str) -> Result<DependencySpec, PackageError> {
    let Some((name, requirement)) = value.rsplit_once('@') else {
        return Err(PackageError::InvalidVersionRequirement(value.to_owned()));
    };
    let package = PackageId::parse(name)?;
    let requirement = scatto_package::VersionRequirement::parse(requirement)?;
    DependencySpec::new(package, requirement, None)
}
