use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::archive::{
    copy_verified_archive, extract_archive, remove_tree, sha256_file, tree_digest,
};
use crate::error::PackageError;
use crate::id::PackageId;
use crate::lock::{LockedPackage, Lockfile};
use crate::registry::{Registry, RegistryPackage};

const CACHE_MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_ENTRY_MANIFEST_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone)]
pub struct InstalledPackage {
    package: PackageId,
    version: Version,
    alias: String,
    root: PathBuf,
}

impl InstalledPackage {
    pub fn package(&self) -> &PackageId {
        &self.package
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[derive(Debug, Clone)]
pub struct PackageCache {
    root: PathBuf,
}

impl PackageCache {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, PackageError> {
        let requested = root.as_ref().to_path_buf();
        if !requested.exists() {
            fs::create_dir_all(&requested).map_err(|source| PackageError::Io {
                operation: "create package cache root",
                path: requested.clone(),
                source,
            })?;
        }
        let root = fs::canonicalize(&requested).map_err(|source| PackageError::Io {
            operation: "resolve package cache root",
            path: requested,
            source,
        })?;
        require_real_directory(&root)?;
        Ok(Self { root })
    }

    pub fn open_read_only(root: impl AsRef<Path>) -> Result<Self, PackageError> {
        let requested = root.as_ref().to_path_buf();
        let root = fs::canonicalize(&requested).map_err(|source| PackageError::Io {
            operation: "resolve package cache root",
            path: requested,
            source,
        })?;
        require_real_directory(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn install(
        &self,
        registry: &Registry,
        package: &RegistryPackage,
    ) -> Result<InstalledPackage, PackageError> {
        self.install_with_check(registry, package, |_| Ok(()))
    }

    /// Validates package-specific metadata inside the install transaction.
    /// The check also runs on a verified cache hit, which may have been
    /// installed by a project with different metadata requirements.
    pub fn install_with_check(
        &self,
        registry: &Registry,
        package: &RegistryPackage,
        check_tree: impl FnOnce(&Path) -> Result<(), PackageError>,
    ) -> Result<InstalledPackage, PackageError> {
        let archive = registry.archive_path(package)?;
        let _lock = self.lock_entry(package.package(), package.version(), package.sha256())?;
        let cached_archive = self.archive_path(package.sha256());
        ensure_safe_directory(
            &self.root,
            cached_archive.parent().expect("archive has parent"),
        )?;
        ensure_safe_directory(&self.root, &self.root.join("tmp"))?;
        self.ensure_archive(&archive, &cached_archive, package.sha256())?;
        let entry = self.entry_path(package.package(), package.version(), package.sha256());
        if self.verify_entry_path(&entry, package.sha256()).is_ok() {
            check_tree(&entry.join("tree"))?;
            return Ok(installed(package.package(), package.version(), &entry));
        }
        remove_tree(&entry)?;
        ensure_safe_directory(&self.root, entry.parent().expect("entry has parent"))?;
        let temporary = self.temporary_path("extract");
        ensure_safe_directory(
            &self.root,
            temporary.parent().expect("temporary has parent"),
        )?;
        fs::create_dir(&temporary).map_err(|source| PackageError::Io {
            operation: "create package extraction transaction",
            path: temporary.clone(),
            source,
        })?;
        let result = (|| {
            let tree = temporary.join("tree");
            extract_archive(&cached_archive, package.sha256(), &tree)?;
            check_tree(&tree)?;
            let digest = tree_digest(&tree)?;
            let manifest = EntryManifest {
                schema: CACHE_MANIFEST_SCHEMA_VERSION,
                package: package.package().to_string(),
                version: package.version().to_string(),
                archive_sha256: package.sha256().to_owned(),
                tree_blake3: digest,
            };
            let manifest_bytes =
                serde_json::to_vec(&manifest).map_err(|error| PackageError::CacheCorrupt {
                    path: temporary.clone(),
                    reason: error.to_string(),
                })?;
            let manifest_path = temporary.join("entry.json");
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&manifest_path)
                .map_err(|source| PackageError::Io {
                    operation: "create package cache manifest",
                    path: manifest_path.clone(),
                    source,
                })?;
            file.write_all(&manifest_bytes)
                .map_err(|source| PackageError::Io {
                    operation: "write package cache manifest",
                    path: manifest_path.clone(),
                    source,
                })?;
            file.sync_all().map_err(|source| PackageError::Io {
                operation: "sync package cache manifest",
                path: manifest_path,
                source,
            })?;
            fs::rename(&temporary, &entry).map_err(|source| PackageError::Io {
                operation: "commit package cache entry",
                path: entry.clone(),
                source,
            })
        })();
        if result.is_err() {
            let _ = remove_tree(&temporary);
        }
        result?;
        Ok(installed(package.package(), package.version(), &entry))
    }

    pub fn verify_all(&self, lock: &Lockfile) -> Result<Vec<InstalledPackage>, PackageError> {
        lock.validate()?;
        let mut installed = Vec::with_capacity(lock.packages().len());
        for package in lock.packages() {
            installed.push(self.verify_locked(package)?);
        }
        Ok(installed)
    }

    pub fn inspect_locked(
        &self,
        package: &LockedPackage,
    ) -> Result<InstalledPackage, PackageError> {
        let entry = self.entry_path(
            package.package(),
            package.version(),
            package.archive_sha256(),
        );
        if fs::symlink_metadata(&entry).is_err() {
            return Err(PackageError::PackageNotFetched {
                package: package.package().to_string(),
                version: package.version().to_string(),
            });
        }
        self.verify_entry_path(&entry, package.archive_sha256())?;

        let archive = self.archive_path(package.archive_sha256());
        let metadata = fs::symlink_metadata(&archive).map_err(|source| PackageError::Io {
            operation: "inspect cached package archive",
            path: archive.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(PackageError::CacheCorrupt {
                path: archive,
                reason: "cached archive is not a regular file".to_owned(),
            });
        }
        let actual = sha256_file(&archive)?;
        if actual != package.archive_sha256() {
            return Err(PackageError::CacheCorrupt {
                path: archive,
                reason: "cached archive SHA-256 does not match the lock".to_owned(),
            });
        }

        Ok(InstalledPackage {
            package: package.package().clone(),
            version: package.version().clone(),
            alias: package.alias().to_owned(),
            root: entry.join("tree"),
        })
    }

    pub fn verify_locked(&self, package: &LockedPackage) -> Result<InstalledPackage, PackageError> {
        let entry = self.entry_path(
            package.package(),
            package.version(),
            package.archive_sha256(),
        );
        if fs::symlink_metadata(&entry).is_err() {
            return Err(PackageError::PackageNotFetched {
                package: package.package().to_string(),
                version: package.version().to_string(),
            });
        }
        match self.verify_entry_path(&entry, package.archive_sha256()) {
            Ok(()) => Ok(InstalledPackage {
                package: package.package().clone(),
                version: package.version().clone(),
                alias: package.alias().to_owned(),
                root: entry.join("tree"),
            }),
            Err(error) => {
                let _ = remove_tree(&entry);
                Err(error)
            }
        }
    }

    fn ensure_archive(
        &self,
        source: &Path,
        destination: &Path,
        expected_sha256: &str,
    ) -> Result<(), PackageError> {
        if let Ok(metadata) = fs::symlink_metadata(destination) {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                remove_tree(destination)?;
            } else if sha256_file(destination).is_ok_and(|hash| hash == expected_sha256) {
                return Ok(());
            } else {
                fs::remove_file(destination).map_err(|source| PackageError::Io {
                    operation: "remove corrupt cached archive",
                    path: destination.to_path_buf(),
                    source,
                })?;
            }
        }
        let temporary = self.temporary_path("archive");
        copy_verified_archive(source, &temporary, expected_sha256)?;
        fs::rename(&temporary, destination).map_err(|source| PackageError::Io {
            operation: "commit cached package archive",
            path: destination.to_path_buf(),
            source,
        })?;
        Ok(())
    }

    fn verify_entry_path(&self, entry: &Path, archive_sha256: &str) -> Result<(), PackageError> {
        let metadata = fs::symlink_metadata(entry).map_err(|source| PackageError::Io {
            operation: "inspect package cache entry",
            path: entry.to_path_buf(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(PackageError::CacheCorrupt {
                path: entry.to_path_buf(),
                reason: "entry is not a real directory".to_owned(),
            });
        }
        let tree = entry.join("tree");
        let tree_metadata = fs::symlink_metadata(&tree).map_err(|source| PackageError::Io {
            operation: "inspect package tree",
            path: tree.clone(),
            source,
        })?;
        if tree_metadata.file_type().is_symlink() || !tree_metadata.is_dir() {
            return Err(PackageError::CacheCorrupt {
                path: tree,
                reason: "tree is not a real directory".to_owned(),
            });
        }
        let manifest_path = entry.join("entry.json");
        let bytes = fs::read(&manifest_path).map_err(|source| PackageError::Io {
            operation: "read package cache manifest",
            path: manifest_path.clone(),
            source,
        })?;
        if bytes.len() as u64 > MAX_ENTRY_MANIFEST_BYTES {
            return Err(PackageError::CacheCorrupt {
                path: manifest_path,
                reason: "entry manifest is oversized".to_owned(),
            });
        }
        let manifest: EntryManifest =
            serde_json::from_slice(&bytes).map_err(|error| PackageError::CacheCorrupt {
                path: manifest_path.clone(),
                reason: error.to_string(),
            })?;
        if manifest.schema != CACHE_MANIFEST_SCHEMA_VERSION
            || manifest.archive_sha256 != archive_sha256
        {
            return Err(PackageError::CacheCorrupt {
                path: manifest_path,
                reason: "entry manifest does not match the lock".to_owned(),
            });
        }
        let actual = tree_digest(&tree)?;
        if actual != manifest.tree_blake3 {
            return Err(PackageError::CacheCorrupt {
                path: entry.to_path_buf(),
                reason: "tree digest does not match the entry manifest".to_owned(),
            });
        }
        Ok(())
    }

    fn lock_entry(
        &self,
        package: &PackageId,
        version: &Version,
        sha256: &str,
    ) -> Result<File, PackageError> {
        let locks = self.root.join("locks");
        ensure_safe_directory(&self.root, &locks)?;
        let name = format!(
            "{}-{}-{}-{}.lock",
            package.scope(),
            package.name(),
            version,
            sha256
        );
        let path = locks.join(name);
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| PackageError::Io {
                operation: "open package cache lock",
                path: path.clone(),
                source,
            })?;
        file.lock().map_err(|source| PackageError::Io {
            operation: "lock package cache entry",
            path,
            source,
        })?;
        Ok(file)
    }

    fn archive_path(&self, sha256: &str) -> PathBuf {
        self.root.join("archives").join(format!("{sha256}.tar.gz"))
    }

    fn entry_path(&self, package: &PackageId, version: &Version, sha256: &str) -> PathBuf {
        self.root
            .join("entries")
            .join(package.scope())
            .join(package.name())
            .join(version.to_string())
            .join(sha256)
    }

    fn temporary_path(&self, label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        self.root
            .join("tmp")
            .join(format!("{label}-{}-{nonce}", std::process::id()))
    }
}

fn installed(package: &PackageId, version: &Version, entry: &Path) -> InstalledPackage {
    InstalledPackage {
        package: package.clone(),
        version: version.clone(),
        alias: package.default_alias(),
        root: entry.join("tree"),
    }
}

fn ensure_safe_directory(root: &Path, target: &Path) -> Result<(), PackageError> {
    let relative = target.strip_prefix(root).map_err(|_| PackageError::Io {
        operation: "validate package cache path",
        path: target.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "path escapes cache root"),
    })?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(component) = component else {
            return Err(PackageError::Io {
                operation: "validate package cache path",
                path: target.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "path is not normalized"),
            });
        };
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(PackageError::UnsafeArchive(format!(
                        "cache path contains symlink {}",
                        current.display()
                    )));
                }
                if !metadata.is_dir() {
                    return Err(PackageError::Io {
                        operation: "create package cache directory",
                        path: current.clone(),
                        source: io::Error::new(io::ErrorKind::NotADirectory, "not a directory"),
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|source| PackageError::Io {
                    operation: "create package cache directory",
                    path: current.clone(),
                    source,
                })?;
            }
            Err(source) => {
                return Err(PackageError::Io {
                    operation: "inspect package cache directory",
                    path: current,
                    source,
                });
            }
        }
    }
    Ok(())
}

fn require_real_directory(path: &Path) -> Result<(), PackageError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| PackageError::Io {
        operation: "inspect package cache root",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(PackageError::CacheCorrupt {
            path: path.to_path_buf(),
            reason: "cache root is not a real directory".to_owned(),
        });
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryManifest {
    schema: u32,
    package: String,
    version: String,
    archive_sha256: String,
    tree_blake3: String,
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::Header;

    use super::*;
    use crate::archive::sha256_file;
    use crate::registry::REGISTRY_INDEX_FILE;

    fn temporary_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "scatto-package-cache-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn package_registry(root: &Path, expected_hash: Option<String>) -> (Registry, String) {
        let archive_dir = root.join("registry/archives");
        fs::create_dir_all(&archive_dir).unwrap();
        let archive = archive_dir.join("math.tar.gz");
        let file = File::create(&archive).unwrap();
        let encoder = GzEncoder::new(file, Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (path, bytes) in [
            (
                "scatto.toml",
                "[package]\nname = \"math\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n".as_bytes(),
            ),
            (
                "src/lib.sctt",
                "pub fn answer() -> Int { return 42 }\n".as_bytes(),
            ),
        ] {
            let mut header = Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            builder
                .append_data(&mut header, path, Cursor::new(bytes))
                .unwrap();
        }
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();
        let hash = expected_hash.unwrap_or_else(|| sha256_file(&archive).unwrap());
        fs::write(
            root.join("registry").join(REGISTRY_INDEX_FILE),
            format!(
                "schema = 1\n[[package]]\nname = \"scope/math\"\nversion = \"0.1.0\"\narchive = \"archives/math.tar.gz\"\nsha256 = \"{hash}\"\n"
            ),
        )
        .unwrap();
        (Registry::open(root.join("registry")).unwrap(), hash)
    }

    fn locked(name: &str, version: &str, hash: &str) -> LockedPackage {
        LockedPackage::new(
            PackageId::parse(name).unwrap(),
            Version::parse(version).unwrap(),
            PackageId::parse(name).unwrap().default_alias(),
            "local",
            hash,
            Vec::new(),
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn fetch_verifies_and_reuses_a_cached_package_tree() {
        let root = temporary_root("roundtrip");
        let (registry, hash) = package_registry(&root, None);
        let package = registry
            .package(
                &PackageId::parse("scope/math").unwrap(),
                &Version::parse("0.1.0").unwrap(),
            )
            .unwrap();
        let cache = PackageCache::open(root.join("cache")).unwrap();
        let installed = cache.install(&registry, package).unwrap();
        assert_eq!(
            fs::read_to_string(installed.root().join("src/lib.sctt")).unwrap(),
            "pub fn answer() -> Int { return 42 }\n"
        );
        let lock = Lockfile::new(vec![locked("scope/math", "0.1.0", &hash)]).unwrap();
        assert_eq!(cache.verify_all(&lock).unwrap().len(), 1);
        cache.install(&registry, package).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tampered_tree_is_removed_and_reported() {
        let root = temporary_root("tamper");
        let (registry, hash) = package_registry(&root, None);
        let package = registry
            .package(
                &PackageId::parse("scope/math").unwrap(),
                &Version::parse("0.1.0").unwrap(),
            )
            .unwrap();
        let cache = PackageCache::open(root.join("cache")).unwrap();
        let installed = cache.install(&registry, package).unwrap();
        fs::write(
            installed.root().join("src/lib.sctt"),
            "pub fn answer() -> Int { return 0 }\n",
        )
        .unwrap();
        let lock = Lockfile::new(vec![locked("scope/math", "0.1.0", &hash)]).unwrap();
        let error = cache.verify_all(&lock).unwrap_err();
        assert!(matches!(error, PackageError::CacheCorrupt { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_checksum_mismatch_never_publishes_a_tree() {
        let root = temporary_root("checksum");
        let (registry, _) = package_registry(&root, Some("0".repeat(64)));
        let package = registry
            .package(
                &PackageId::parse("scope/math").unwrap(),
                &Version::parse("0.1.0").unwrap(),
            )
            .unwrap();
        let cache = PackageCache::open(root.join("cache")).unwrap();
        let error = cache.install(&registry, package).unwrap_err();
        assert!(matches!(
            error,
            PackageError::ArchiveChecksumMismatch { .. }
        ));
        assert!(!root.join("cache/entries").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
