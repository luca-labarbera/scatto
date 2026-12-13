use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use scatto_hir::ModuleSource;
use scatto_package::{
    DependencySpec, LockedNativeAdapter, LockedNativeAdapterBridge, LockedNativeAdapterDependency,
    LockedNativeAdapterTarget, Lockfile, PackageCache, PackageError, PackageId, Registry,
    ResolverEnvironment, default_package_cache_root, default_registry_root, resolve,
};

use crate::manifest::{MANIFEST_FILE_NAME, Manifest};
use crate::{
    NativeAdapterBridge, NativeAdapterManifest, Project, validate_native_adapter_manifest,
};

const MAX_PACKAGE_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PACKAGE_SOURCES_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct PreparedPackages {
    pub sources: Vec<ModuleSource>,
    pub native_adapter_archives: Vec<PinnedNativeArchive>,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PinnedNativeArchive {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Clone, Copy)]
pub(crate) enum PackageCacheMode {
    ReadOnly,
    EvictCorrupt,
}

pub(crate) fn prepare_dependencies(
    root: &Path,
    dependencies: &[DependencySpec],
    cache_mode: PackageCacheMode,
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
            native_adapter_archives: Vec::new(),
            fingerprint: String::new(),
        });
    };
    lock.matches_manifest(dependencies)?;
    if lock.is_empty() {
        return Ok(PreparedPackages {
            sources: Vec::new(),
            native_adapter_archives: Vec::new(),
            fingerprint: String::new(),
        });
    }

    let cache_root = default_package_cache_root();
    let installed = match cache_mode {
        PackageCacheMode::ReadOnly => inspect_packages(&lock, &cache_root)?,
        PackageCacheMode::EvictCorrupt => PackageCache::open(cache_root)?.verify_all(&lock)?,
    };
    let mut sources = Vec::new();
    let mut native_adapter_archives_by_id = BTreeMap::new();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scatto-package-set-v1\0");
    hasher.update(lock.to_toml()?.as_bytes());
    let mut total_source_bytes = 0u64;
    for package in installed {
        if let Some(adapter) = lock
            .adapters()
            .iter()
            .find(|adapter| adapter.package == *package.package())
        {
            let target = native_adapter_host_target().ok_or_else(|| {
                PackageError::InvalidLock(
                    "native adapters are unsupported for this build target".to_owned(),
                )
            })?;
            let adapter_manifest = validate_locked_adapter(adapter, package.root(), target)?;
            if matches!(adapter.bridge, LockedNativeAdapterBridge::CAbi { .. }) {
                native_adapter_archives_by_id.insert(
                    adapter.id.clone(),
                    (
                        adapter_manifest.artifact_path.clone(),
                        adapter_manifest.sha256.clone(),
                    ),
                );
            }
        }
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
                "package `{}` has no .sctt sources",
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
    let ordered_native_adapters: Vec<_> = adapter_link_order(&lock)?
        .into_iter()
        .filter_map(|adapter| native_adapter_archives_by_id.remove(&adapter.id))
        .collect();
    let native_adapter_archives = ordered_native_adapters
        .into_iter()
        .map(|(path, sha256)| PinnedNativeArchive { path, sha256 })
        .collect();
    Ok(PreparedPackages {
        sources,
        native_adapter_archives,
        fingerprint: hasher.finalize().to_hex().to_string(),
    })
}

fn inspect_packages(
    lock: &Lockfile,
    cache_root: &Path,
) -> Result<Vec<scatto_package::InstalledPackage>, PackageError> {
    let cache = PackageCache::open_read_only(cache_root).map_err(|error| {
        if let PackageError::Io { source, .. } = &error
            && source.kind() == io::ErrorKind::NotFound
            && let Some(package) = lock.packages().first()
        {
            return PackageError::PackageNotFetched {
                package: package.package().to_string(),
                version: package.version().to_string(),
            };
        }
        error
    })?;
    lock.packages()
        .iter()
        .map(|package| cache.inspect_locked_tree(package))
        .collect()
}

fn adapter_link_order(lock: &Lockfile) -> Result<Vec<&LockedNativeAdapter>, PackageError> {
    let mut dependent_counts = lock
        .adapters()
        .iter()
        .map(|adapter| (adapter.id.as_str(), 0_usize))
        .collect::<BTreeMap<_, _>>();
    for adapter in lock.adapters() {
        for dependency in &adapter.dependencies {
            let count = dependent_counts
                .get_mut(dependency.id.as_str())
                .ok_or_else(|| {
                    PackageError::InvalidLock(format!(
                        "native adapter `{}` references missing dependency `{}`",
                        adapter.id, dependency.id
                    ))
                })?;
            *count += 1;
        }
    }
    let mut ready = dependent_counts
        .iter()
        .filter_map(|(id, count)| (*count == 0).then_some(*id))
        .collect::<BTreeSet<_>>();
    let mut ordered = Vec::with_capacity(lock.adapters().len());
    while let Some(id) = ready.pop_first() {
        let adapter = lock
            .adapter(id)
            .ok_or_else(|| PackageError::InvalidLock(format!("missing native adapter `{id}`")))?;
        ordered.push(adapter);
        for dependency in &adapter.dependencies {
            let count = dependent_counts
                .get_mut(dependency.id.as_str())
                .ok_or_else(|| {
                    PackageError::InvalidLock(format!(
                        "native adapter `{}` references missing dependency `{}`",
                        adapter.id, dependency.id
                    ))
                })?;
            *count -= 1;
            if *count == 0 {
                ready.insert(dependency.id.as_str());
            }
        }
    }
    if ordered.len() != lock.adapters().len() {
        return Err(PackageError::InvalidLock(
            "native adapter dependency graph contains a cycle".to_owned(),
        ));
    }
    Ok(ordered)
}

/// Checks a locked adapter in a verified package tree without executing it.
/// The caller supplies the target to verify and the root of the package
/// identified by the lock.
pub fn validate_locked_adapter(
    adapter: &LockedNativeAdapter,
    package_root: &Path,
    target: &str,
) -> Result<NativeAdapterManifest, PackageError> {
    let expected_bridge_abi = match adapter.bridge {
        LockedNativeAdapterBridge::CAbi { abi } => Some(abi),
        LockedNativeAdapterBridge::Process { .. } => None,
    };
    let manifest = validate_native_adapter_manifest(
        Path::new(&adapter.manifest),
        package_root,
        target,
        expected_bridge_abi,
    )
    .map_err(|error| {
        PackageError::InvalidLock(format!(
            "native adapter `{}` does not validate against its locked package: {error}",
            adapter.id
        ))
    })?;
    validate_adapter_lock_match(adapter, &manifest)?;
    Ok(manifest)
}

fn validate_adapter_lock_match(
    locked: &LockedNativeAdapter,
    manifest: &NativeAdapterManifest,
) -> Result<(), PackageError> {
    let bridge_matches = match (&locked.bridge, &manifest.bridge) {
        (
            LockedNativeAdapterBridge::CAbi { abi: expected },
            NativeAdapterBridge::CAbi { abi: actual, .. },
        ) => expected == actual,
        (
            LockedNativeAdapterBridge::Process { protocol: expected },
            NativeAdapterBridge::Process { process },
        ) => expected.as_str() == process.protocol.to_string(),
        _ => false,
    };
    let mut locked_dependencies = locked
        .dependencies
        .iter()
        .map(|dependency| {
            (
                dependency.id.clone(),
                dependency.version.clone(),
                dependency.artifact_sha256.clone(),
            )
        })
        .collect::<Vec<_>>();
    let mut manifest_dependencies = manifest
        .dependencies
        .iter()
        .map(|dependency| {
            (
                dependency.id.clone(),
                dependency.version.clone(),
                dependency.sha256.clone(),
            )
        })
        .collect::<Vec<_>>();
    locked_dependencies.sort();
    manifest_dependencies.sort();

    let mut locked_effects = locked.effects.clone();
    let mut manifest_effects = manifest
        .effects
        .iter()
        .map(|effect| effect.name().to_owned())
        .collect::<Vec<_>>();
    locked_effects.sort();
    manifest_effects.sort();
    let mut manifest_permissions = manifest.permissions.clone();
    manifest_permissions.sort();

    if locked.id != manifest.id
        || locked.version != manifest.version
        || locked.target.as_str() != manifest.target.to_string()
        || !bridge_matches
        || locked.artifact_sha256 != manifest.sha256
        || locked.license != manifest.license
        || locked_dependencies != manifest_dependencies
        || locked_effects != manifest_effects
        || locked.permissions != manifest_permissions
    {
        return Err(PackageError::InvalidLock(format!(
            "native adapter `{}` manifest metadata differs from its lock entry",
            locked.id
        )));
    }
    Ok(())
}

pub(crate) fn native_adapter_host_target() -> Option<&'static str> {
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    {
        Some("aarch64-apple-darwin")
    }
    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    {
        Some("x86_64-unknown-linux-gnu")
    }
    #[cfg(not(any(
        all(target_arch = "aarch64", target_os = "macos"),
        all(target_arch = "x86_64", target_os = "linux")
    )))]
    {
        None
    }
}

pub fn registry_root() -> PathBuf {
    std::env::var_os("SCATTO_REGISTRY")
        .map(PathBuf::from)
        .unwrap_or_else(default_registry_root)
}

pub fn export_locked_registry(
    project: &Project,
    destination: &Path,
) -> Result<usize, PackageError> {
    let lock = Lockfile::load(project.root())?;
    lock.matches_manifest(project.manifest().dependencies())?;
    Registry::open(registry_root())?.export_locked_with_adapter_check(
        &lock,
        destination,
        |adapter, package_root| {
            validate_locked_adapter(adapter, package_root, adapter.target.as_str()).map(|_| ())
        },
    )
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
    let lock = write_manifest_and_lock(root, &manifest, &dependencies, &lock)?;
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
    let lock = write_manifest_and_lock(root, &manifest, &dependencies, &lock)?;
    Ok(lock)
}

pub fn update_dependencies(
    root: &Path,
    environment: &ResolverEnvironment,
) -> Result<Lockfile, PackageError> {
    let manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    let lock = resolve_local(manifest.dependencies(), environment)?;
    let lock = write_manifest_and_lock(root, &manifest, manifest.dependencies(), &lock)?;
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
        let adapter = lock
            .adapters()
            .iter()
            .find(|adapter| &adapter.package == package.package());
        cache.install_with_check(&registry, candidate, |root| {
            if let Some(adapter) = adapter {
                validate_locked_adapter(adapter, root, adapter.target.as_str())?;
            }
            Ok(())
        })?;
    }
    Ok(lock.packages().len())
}

/// Pins a validated adapter manifest to an already declared and fetched
/// project package. No registry access or package code is executed.
pub fn pin_native_adapter(
    root: &Path,
    package_id: &PackageId,
    manifest_path: &str,
    expected_target: &str,
    expected_bridge_abi: Option<u32>,
) -> Result<Lockfile, PackageError> {
    let project_manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    if !project_manifest
        .dependencies()
        .iter()
        .any(|dependency| dependency.package() == package_id)
    {
        return Err(PackageError::InvalidLock(format!(
            "native adapter package `{package_id}` must be a direct project dependency"
        )));
    }
    let lock = Lockfile::load(root)?;
    lock.matches_manifest(project_manifest.dependencies())?;
    let package = lock
        .package(package_id)
        .ok_or_else(|| PackageError::LockStale(format!("missing package `{package_id}`")))?;
    let cache = PackageCache::open_read_only(default_package_cache_root())?;
    let installed = cache.inspect_locked(package)?;
    let package_manifest = Manifest::load(installed.root())
        .map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    if package_manifest.package().name() != installed.alias()
        || package_manifest.package().version() != installed.version().to_string()
    {
        return Err(PackageError::InvalidLock(format!(
            "native adapter package `{package_id}` manifest does not match its locked package identity"
        )));
    }
    validate_package_dependencies(package, package_manifest.dependencies(), &lock)?;
    let manifest = validate_native_adapter_manifest(
        &installed.root().join(manifest_path),
        installed.root(),
        expected_target,
        expected_bridge_abi,
    )
    .map_err(|error| {
        PackageError::InvalidLock(format!(
            "cannot pin native adapter from `{package_id}`: {error}"
        ))
    })?;
    let target = match manifest.target {
        crate::NativeAdapterTarget::Aarch64AppleDarwin => {
            LockedNativeAdapterTarget::Aarch64AppleDarwin
        }
        crate::NativeAdapterTarget::X86_64UnknownLinuxGnu => {
            LockedNativeAdapterTarget::X86_64UnknownLinuxGnu
        }
    };
    let bridge = match &manifest.bridge {
        NativeAdapterBridge::CAbi { abi, .. } => LockedNativeAdapterBridge::c_abi(*abi)?,
        NativeAdapterBridge::Process { process } => {
            LockedNativeAdapterBridge::process(&process.protocol.to_string())?
        }
    };
    let dependencies = manifest
        .dependencies
        .iter()
        .map(|dependency| {
            LockedNativeAdapterDependency::new(
                dependency.id.clone(),
                dependency.version.clone(),
                dependency.sha256.clone(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let adapter = LockedNativeAdapter::new(
        package_id.clone(),
        manifest.id.clone(),
        manifest_path,
        manifest.version.clone(),
        target,
        bridge,
        manifest.sha256.clone(),
        package.archive_sha256(),
        dependencies,
        manifest.license.clone(),
        manifest
            .effects
            .iter()
            .map(|effect| effect.name().to_owned())
            .collect(),
        manifest.permissions.clone(),
    )?;
    let mut adapters = lock
        .adapters()
        .iter()
        .filter(|existing| existing.package != *package_id)
        .cloned()
        .collect::<Vec<_>>();
    adapters.push(adapter);
    let pinned = Lockfile::new_with_adapters(lock.packages().to_vec(), adapters)?;
    pinned.matches_manifest(project_manifest.dependencies())?;
    pinned.write(root)?;
    Ok(pinned)
}

/// Removes a native adapter pin while keeping its package dependency intact.
/// Adapter dependencies fail closed if other pinned adapters still require it.
pub fn unpin_native_adapter(root: &Path, package_id: &PackageId) -> Result<Lockfile, PackageError> {
    let project_manifest =
        Manifest::load(root).map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    if !project_manifest
        .dependencies()
        .iter()
        .any(|dependency| dependency.package() == package_id)
    {
        return Err(PackageError::InvalidLock(format!(
            "native adapter package `{package_id}` must be a direct project dependency"
        )));
    }
    let lock = Lockfile::load(root)?;
    lock.matches_manifest(project_manifest.dependencies())?;
    if !lock
        .adapters()
        .iter()
        .any(|adapter| adapter.package == *package_id)
    {
        return Err(PackageError::DependencyNotFound {
            package: package_id.to_string(),
            requirement: "native adapter lock pin".to_owned(),
        });
    }
    let adapters = lock
        .adapters()
        .iter()
        .filter(|adapter| adapter.package != *package_id)
        .cloned()
        .collect();
    let unpinned = Lockfile::new_with_adapters(lock.packages().to_vec(), adapters)?;
    unpinned.matches_manifest(project_manifest.dependencies())?;
    unpinned.write(root)?;
    Ok(unpinned)
}

fn write_manifest_and_lock(
    root: &Path,
    manifest: &Manifest,
    dependencies: &[DependencySpec],
    lock: &Lockfile,
) -> Result<Lockfile, PackageError> {
    let adapter_pins = match Lockfile::load(root) {
        Ok(existing) => {
            let direct_packages = dependencies
                .iter()
                .map(|dependency| dependency.package().clone())
                .collect::<BTreeSet<_>>();
            existing
                .adapters()
                .iter()
                .filter(|adapter| direct_packages.contains(&adapter.package))
                .cloned()
                .collect()
        }
        Err(PackageError::LockMissing(_)) => Vec::new(),
        Err(error) => return Err(error),
    };
    let lock = Lockfile::new_with_adapters(lock.packages().to_vec(), adapter_pins)?;
    lock.matches_manifest(dependencies)?;
    let manifest_text = manifest
        .render_with_dependencies(dependencies)
        .map_err(|error| PackageError::InvalidManifest(error.to_string()))?;
    scatto_package::write_atomic(&root.join(MANIFEST_FILE_NAME), manifest_text.as_bytes())?;
    lock.write(root)?;
    Ok(lock)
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
        if !metadata.is_file() || !child_relative.ends_with(".sctt") {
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
