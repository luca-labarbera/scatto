//! Deterministic package metadata, local registry resolution and verified cache.

mod archive;
mod cache;
mod dependency;
mod error;
mod id;
mod lock;
mod registry;
mod resolver;
mod util;

pub use cache::{InstalledPackage, PackageCache};
pub use dependency::{
    DependencyInput, DependencySpec, DependencyTable, ManifestDependency, VersionRequirement,
    parse_dependencies,
};
pub use error::PackageError;
pub use id::{PackageId, validate_alias};
pub use lock::{
    LOCK_FILE_NAME, LOCK_SCHEMA_VERSION, LockedNativeAdapter, LockedNativeAdapterBridge,
    LockedNativeAdapterDependency, LockedNativeAdapterProtocol, LockedNativeAdapterTarget,
    LockedPackage, Lockfile,
};
pub use registry::{
    REGISTRY_INDEX_FILE, REGISTRY_SCHEMA_VERSION, Registry, RegistryPackage, ResolverEnvironment,
};
pub use resolver::{ResolveLimits, resolve, resolve_with_limits};

pub fn default_data_root() -> std::path::PathBuf {
    util::data_root()
}

pub fn default_registry_root() -> std::path::PathBuf {
    util::data_root().join("registry")
}

pub fn default_package_cache_root() -> std::path::PathBuf {
    util::data_root().join("packages")
}

pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), PackageError> {
    util::atomic_write(path, bytes)
}
