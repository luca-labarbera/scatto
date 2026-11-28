//! Content-addressed, corruption-safe storage for rebuildable artifacts.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const CACHE_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_CACHE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum CacheError {
    InvalidNamespace(String),
    InvalidKey(String),
    SymlinkNotAllowed(PathBuf),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    InvalidManifest {
        path: PathBuf,
        reason: String,
    },
    InvalidLimit(String),
}

impl fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNamespace(namespace) => {
                write!(formatter, "invalid cache namespace: {namespace}")
            }
            Self::InvalidKey(key) => write!(formatter, "invalid cache key: {key}"),
            Self::SymlinkNotAllowed(path) => {
                write!(
                    formatter,
                    "symlink cache path is not allowed: {}",
                    path.display()
                )
            }
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
            Self::InvalidManifest { path, reason } => {
                write!(
                    formatter,
                    "invalid cache manifest {}: {reason}",
                    path.display()
                )
            }
            Self::InvalidLimit(value) => write!(formatter, "invalid cache limit: {value}"),
        }
    }
}

impl Error for CacheError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CacheLookup {
    pub artifact: Option<PathBuf>,
    pub corruption_recovered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheStats {
    pub limit_bytes: u64,
    pub total_bytes: u64,
    pub entry_count: usize,
    pub categories: BTreeMap<String, u64>,
}

impl CacheStats {
    pub const fn over_limit(&self) -> bool {
        self.total_bytes > self.limit_bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneReport {
    pub dry_run: bool,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub reclaimed_bytes: u64,
    pub removed_entries: usize,
    pub skipped_locked: usize,
    pub over_limit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ArtifactManifest {
    schema: u32,
    namespace: String,
    key: String,
    kind: String,
    length: u64,
    hash: String,
    metadata: BTreeMap<String, String>,
}

pub struct KeyLock {
    _file: File,
}

#[derive(Debug)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, CacheError> {
        let root = root.as_ref();
        if !root.exists() {
            fs::create_dir_all(root).map_err(|source| CacheError::Io {
                operation: "create cache root",
                path: root.to_path_buf(),
                source,
            })?;
        }
        require_directory(root)?;
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn lock_key(&self, namespace: &str, key: &str) -> Result<KeyLock, CacheError> {
        validate_namespace(namespace)?;
        validate_key(key)?;
        let directory = self.root.join("locks");
        ensure_directory(&directory)?;
        let path = directory.join(format!("{namespace}-{key}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| CacheError::Io {
                operation: "open cache key lock",
                path,
                source,
            })?;
        file.lock().map_err(|source| CacheError::Io {
            operation: "lock cache key",
            path: directory.join(format!("{namespace}-{key}.lock")),
            source,
        })?;
        Ok(KeyLock { _file: file })
    }

    pub fn lookup(&self, namespace: &str, key: &str) -> Result<CacheLookup, CacheError> {
        validate_namespace(namespace)?;
        validate_key(key)?;
        let artifact = self.artifact_path(namespace, key);
        let manifest = self.manifest_path(namespace, key);
        let artifact_metadata = match fs::symlink_metadata(&artifact) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(CacheError::Io {
                    operation: "inspect cached artifact",
                    path: artifact,
                    source,
                });
            }
        };
        let manifest_metadata = match fs::symlink_metadata(&manifest) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(CacheError::Io {
                    operation: "inspect cache manifest",
                    path: manifest,
                    source,
                });
            }
        };
        if artifact_metadata.is_none() && manifest_metadata.is_none() {
            return Ok(CacheLookup {
                artifact: None,
                corruption_recovered: false,
            });
        }
        if manifest_metadata.is_none() || artifact_metadata.is_none() {
            self.remove_entry(namespace, key)?;
            return Ok(CacheLookup {
                artifact: None,
                corruption_recovered: true,
            });
        }
        if artifact_metadata.as_ref().is_some_and(is_symlink)
            || manifest_metadata.as_ref().is_some_and(is_symlink)
        {
            self.remove_entry(namespace, key)?;
            return Ok(CacheLookup {
                artifact: None,
                corruption_recovered: true,
            });
        }

        let parsed = match read_manifest(&manifest) {
            Ok(manifest) => manifest,
            Err(_) => {
                self.remove_entry(namespace, key)?;
                return Ok(CacheLookup {
                    artifact: None,
                    corruption_recovered: true,
                });
            }
        };
        let metadata = artifact_metadata.expect("both cache entries were checked");
        if parsed.schema != CACHE_SCHEMA_VERSION
            || parsed.namespace != namespace
            || parsed.key != key
            || !metadata.is_file()
            || metadata.len() != parsed.length
            || hash_file(&artifact)? != parsed.hash
        {
            self.remove_entry(namespace, key)?;
            return Ok(CacheLookup {
                artifact: None,
                corruption_recovered: true,
            });
        }
        let result = CacheLookup {
            artifact: Some(artifact),
            corruption_recovered: false,
        };
        let _ = self.record_access(namespace, key);
        Ok(result)
    }

    pub fn publish_file(
        &self,
        namespace: &str,
        key: &str,
        kind: &str,
        source: &Path,
        metadata: BTreeMap<String, String>,
    ) -> Result<PathBuf, CacheError> {
        validate_namespace(namespace)?;
        validate_key(key)?;
        if !source.is_file() {
            return Err(CacheError::Io {
                operation: "publish non-file cache artifact",
                path: source.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "source is not a regular file"),
            });
        }
        let directory = self.root.join(namespace);
        ensure_directory(&directory)?;
        let temporary_directory = self.root.join("tmp");
        ensure_directory(&temporary_directory)?;
        let artifact = self.artifact_path(namespace, key);
        let manifest = self.manifest_path(namespace, key);
        let nonce = format!("{}-{}", std::process::id(), monotonic_nonce());
        let temporary_artifact =
            temporary_directory.join(format!("{namespace}-{key}-{nonce}.artifact"));
        let temporary_manifest =
            temporary_directory.join(format!("{namespace}-{key}-{nonce}.json"));
        let _ = fs::remove_file(&temporary_artifact);
        let _ = fs::remove_file(&temporary_manifest);

        let (length, hash) = copy_hashed(source, &temporary_artifact)?;
        sync_file(&temporary_artifact)?;
        fs::rename(&temporary_artifact, &artifact).map_err(|source| CacheError::Io {
            operation: "commit cached artifact",
            path: artifact.clone(),
            source,
        })?;

        let manifest_value = ArtifactManifest {
            schema: CACHE_SCHEMA_VERSION,
            namespace: namespace.to_owned(),
            key: key.to_owned(),
            kind: kind.to_owned(),
            length,
            hash,
            metadata,
        };
        let bytes =
            serde_json::to_vec(&manifest_value).map_err(|error| CacheError::InvalidManifest {
                path: temporary_manifest.clone(),
                reason: error.to_string(),
            })?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary_manifest)
            .map_err(|source| CacheError::Io {
                operation: "create cache manifest",
                path: temporary_manifest.clone(),
                source,
            })?;
        file.write_all(&bytes).map_err(|source| CacheError::Io {
            operation: "write cache manifest",
            path: temporary_manifest.clone(),
            source,
        })?;
        file.sync_all().map_err(|source| CacheError::Io {
            operation: "sync cache manifest",
            path: temporary_manifest.clone(),
            source,
        })?;
        fs::rename(&temporary_manifest, &manifest).map_err(|source| CacheError::Io {
            operation: "commit cache manifest",
            path: manifest,
            source,
        })?;
        let _ = self.record_access(namespace, key);
        Ok(artifact)
    }

    fn artifact_path(&self, namespace: &str, key: &str) -> PathBuf {
        self.root.join(namespace).join(format!("{key}.artifact"))
    }

    fn manifest_path(&self, namespace: &str, key: &str) -> PathBuf {
        self.root.join(namespace).join(format!("{key}.json"))
    }

    fn remove_entry(&self, namespace: &str, key: &str) -> Result<(), CacheError> {
        for path in [
            self.artifact_path(namespace, key),
            self.manifest_path(namespace, key),
            self.access_path(namespace, key),
        ] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(CacheError::Io {
                        operation: "remove corrupt cache entry",
                        path,
                        source,
                    });
                }
            }
        }
        Ok(())
    }

    fn access_path(&self, namespace: &str, key: &str) -> PathBuf {
        self.root
            .join("access")
            .join(format!("{namespace}-{key}.access"))
    }

    fn record_access(&self, namespace: &str, key: &str) -> Result<(), CacheError> {
        let directory = self.root.join("access");
        ensure_directory(&directory)?;
        let path = self.access_path(namespace, key);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let temporary = directory.join(format!(
            ".{namespace}-{key}-{}-{}.tmp",
            std::process::id(),
            monotonic_nonce()
        ));
        let _ = fs::remove_file(&temporary);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|source| CacheError::Io {
                operation: "create cache access record",
                path: temporary.clone(),
                source,
            })?;
        file.write_all(timestamp.to_string().as_bytes())
            .map_err(|source| CacheError::Io {
                operation: "write cache access record",
                path: temporary.clone(),
                source,
            })?;
        fs::rename(&temporary, &path).map_err(|source| CacheError::Io {
            operation: "commit cache access record",
            path,
            source,
        })
    }

    pub fn limit_bytes(&self) -> Result<u64, CacheError> {
        let path = self.root.join("limit");
        match fs::read_to_string(&path) {
            Ok(value) => value
                .trim()
                .parse()
                .map_err(|_| CacheError::InvalidLimit(value)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(DEFAULT_CACHE_LIMIT_BYTES),
            Err(source) => Err(CacheError::Io {
                operation: "read cache limit",
                path,
                source,
            }),
        }
    }

    pub fn set_limit_bytes(&self, limit: u64) -> Result<(), CacheError> {
        let path = self.root.join("limit");
        let temporary = self.root.join(format!(
            ".limit-{}-{}.tmp",
            std::process::id(),
            monotonic_nonce()
        ));
        let _ = fs::remove_file(&temporary);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|source| CacheError::Io {
                operation: "create cache limit file",
                path: temporary.clone(),
                source,
            })?;
        file.write_all(limit.to_string().as_bytes())
            .map_err(|source| CacheError::Io {
                operation: "write cache limit file",
                path: temporary.clone(),
                source,
            })?;
        file.sync_all().map_err(|source| CacheError::Io {
            operation: "sync cache limit file",
            path: temporary.clone(),
            source,
        })?;
        fs::rename(&temporary, &path).map_err(|source| CacheError::Io {
            operation: "commit cache limit file",
            path,
            source,
        })
    }

    pub fn stats(&self) -> Result<CacheStats, CacheError> {
        let limit_bytes = self.limit_bytes()?;
        let mut categories = BTreeMap::new();
        let mut total_bytes = 0u64;
        for namespace in self.namespace_directories()? {
            let bytes = directory_size(&self.root.join(&namespace))?;
            total_bytes = total_bytes
                .checked_add(bytes)
                .ok_or_else(|| CacheError::Io {
                    operation: "measure cache total",
                    path: self.root.clone(),
                    source: io::Error::other("cache size overflow"),
                })?;
            categories.insert(namespace, bytes);
        }
        let entries = self.entries()?;
        Ok(CacheStats {
            limit_bytes,
            total_bytes,
            entry_count: entries.len(),
            categories,
        })
    }

    pub fn prune(&self, dry_run: bool) -> Result<PruneReport, CacheError> {
        let stats = self.stats()?;
        let before_bytes = stats.total_bytes;
        if before_bytes <= stats.limit_bytes {
            return Ok(PruneReport {
                dry_run,
                before_bytes,
                after_bytes: before_bytes,
                reclaimed_bytes: 0,
                removed_entries: 0,
                skipped_locked: 0,
                over_limit: false,
            });
        }
        let mut entries = self.entries()?;
        entries.sort_by(|left, right| {
            left.access
                .cmp(&right.access)
                .then_with(|| left.namespace.cmp(&right.namespace))
                .then_with(|| left.key.cmp(&right.key))
        });
        let mut projected = before_bytes;
        let mut removed_entries = 0;
        let mut skipped_locked = 0;
        for entry in entries {
            if projected <= stats.limit_bytes {
                break;
            }
            let Some(_lock) = self.try_lock_entry(&entry.namespace, &entry.key)? else {
                skipped_locked += 1;
                continue;
            };
            if !dry_run {
                self.remove_entry(&entry.namespace, &entry.key)?;
            }
            projected = projected.saturating_sub(entry.bytes);
            removed_entries += 1;
        }
        let after_bytes = if dry_run {
            projected
        } else {
            self.stats()?.total_bytes
        };
        Ok(PruneReport {
            dry_run,
            before_bytes,
            after_bytes,
            reclaimed_bytes: before_bytes.saturating_sub(after_bytes),
            removed_entries,
            skipped_locked,
            over_limit: after_bytes > stats.limit_bytes,
        })
    }

    fn namespace_directories(&self) -> Result<Vec<String>, CacheError> {
        let mut namespaces = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|source| CacheError::Io {
            operation: "list cache root",
            path: self.root.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| CacheError::Io {
                operation: "read cache root entry",
                path: self.root.clone(),
                source,
            })?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| CacheError::Io {
                    operation: "decode cache namespace",
                    path: entry.path(),
                    source: io::Error::new(io::ErrorKind::InvalidData, "namespace is not UTF-8"),
                })?;
            let metadata = fs::symlink_metadata(entry.path()).map_err(|source| CacheError::Io {
                operation: "inspect cache root entry",
                path: entry.path(),
                source,
            })?;
            if metadata.file_type().is_symlink() {
                return Err(CacheError::SymlinkNotAllowed(entry.path()));
            }
            if metadata.is_dir() && !matches!(name.as_str(), "access" | "locks" | "tmp") {
                validate_namespace(&name)?;
                namespaces.push(name);
            }
        }
        namespaces.sort();
        Ok(namespaces)
    }

    fn entries(&self) -> Result<Vec<CacheEntry>, CacheError> {
        let mut entries = Vec::new();
        for namespace in self.namespace_directories()? {
            let directory = self.root.join(&namespace);
            for entry in fs::read_dir(&directory).map_err(|source| CacheError::Io {
                operation: "list cache namespace",
                path: directory.clone(),
                source,
            })? {
                let entry = entry.map_err(|source| CacheError::Io {
                    operation: "read cache namespace entry",
                    path: directory.clone(),
                    source,
                })?;
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("json") {
                    continue;
                }
                let key = path
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| CacheError::InvalidKey(path.display().to_string()))?
                    .to_owned();
                validate_key(&key)?;
                let artifact = self.artifact_path(&namespace, &key);
                let manifest = self.manifest_path(&namespace, &key);
                let access = self.access_path(&namespace, &key);
                let bytes = file_size_or_zero(&artifact)?
                    .checked_add(file_size_or_zero(&manifest)?)
                    .and_then(|value| value.checked_add(file_size_or_zero(&access).ok()?))
                    .ok_or_else(|| CacheError::Io {
                        operation: "measure cache entry",
                        path: manifest.clone(),
                        source: io::Error::other("cache entry size overflow"),
                    })?;
                let access = fs::read_to_string(&access)
                    .ok()
                    .and_then(|value| value.trim().parse::<u128>().ok())
                    .unwrap_or(0);
                entries.push(CacheEntry {
                    namespace: namespace.clone(),
                    key,
                    bytes,
                    access,
                });
            }
        }
        Ok(entries)
    }

    fn try_lock_entry(&self, namespace: &str, key: &str) -> Result<Option<File>, CacheError> {
        let directory = self.root.join("locks");
        ensure_directory(&directory)?;
        let path = directory.join(format!("{namespace}-{key}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| CacheError::Io {
                operation: "open cache key lock",
                path: path.clone(),
                source,
            })?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(CacheError::Io {
                operation: "try cache key lock",
                path,
                source,
            }),
        }
    }
}

#[derive(Debug)]
struct CacheEntry {
    namespace: String,
    key: String,
    bytes: u64,
    access: u128,
}

fn file_size_or_zero(path: &Path) -> Result<u64, CacheError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(CacheError::SymlinkNotAllowed(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_file() => Ok(metadata.len()),
        Ok(_) => Ok(0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(source) => Err(CacheError::Io {
            operation: "inspect cache entry file",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn directory_size(directory: &Path) -> Result<u64, CacheError> {
    let mut total = 0u64;
    for entry in fs::read_dir(directory).map_err(|source| CacheError::Io {
        operation: "list cache directory for size",
        path: directory.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| CacheError::Io {
            operation: "read cache directory entry for size",
            path: directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|source| CacheError::Io {
            operation: "inspect cache entry for size",
            path: path.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CacheError::SymlinkNotAllowed(path));
        }
        let bytes = if metadata.is_dir() {
            directory_size(&path)?
        } else if metadata.is_file() {
            metadata.len()
        } else {
            0
        };
        total = total.checked_add(bytes).ok_or_else(|| CacheError::Io {
            operation: "measure cache directory",
            path: directory.to_path_buf(),
            source: io::Error::other("cache directory size overflow"),
        })?;
    }
    Ok(total)
}

fn validate_namespace(namespace: &str) -> Result<(), CacheError> {
    if namespace.is_empty()
        || !namespace
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(CacheError::InvalidNamespace(namespace.to_owned()));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), CacheError> {
    if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CacheError::InvalidKey(key.to_owned()));
    }
    Ok(())
}

fn ensure_directory(path: &Path) -> Result<(), CacheError> {
    if !path.exists() {
        fs::create_dir_all(path).map_err(|source| CacheError::Io {
            operation: "create cache directory",
            path: path.to_path_buf(),
            source,
        })?;
    }
    require_directory(path)
}

fn require_directory(path: &Path) -> Result<(), CacheError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| CacheError::Io {
        operation: "inspect cache directory",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() {
        return Err(CacheError::SymlinkNotAllowed(path.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(CacheError::Io {
            operation: "use cache directory",
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::NotADirectory, "path is not a directory"),
        });
    }
    Ok(())
}

fn is_symlink(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn read_manifest(path: &Path) -> Result<ArtifactManifest, CacheError> {
    let file = File::open(path).map_err(|source| CacheError::Io {
        operation: "open cache manifest",
        path: path.to_path_buf(),
        source,
    })?;
    let metadata = file.metadata().map_err(|source| CacheError::Io {
        operation: "inspect cache manifest",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(CacheError::InvalidManifest {
            path: path.to_path_buf(),
            reason: format!("manifest exceeds {MAX_MANIFEST_BYTES} bytes"),
        });
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| CacheError::Io {
            operation: "read cache manifest",
            path: path.to_path_buf(),
            source,
        })?;
    serde_json::from_slice(&bytes).map_err(|error| CacheError::InvalidManifest {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}

fn copy_hashed(source: &Path, destination: &Path) -> Result<(u64, String), CacheError> {
    let mut input = File::open(source).map_err(|error| CacheError::Io {
        operation: "open cache source",
        path: source.to_path_buf(),
        source: error,
    })?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)
        .map_err(|error| CacheError::Io {
            operation: "create cached artifact",
            path: destination.to_path_buf(),
            source: error,
        })?;
    let mut hasher = blake3::Hasher::new();
    let mut length = 0u64;
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    loop {
        let read = input.read(&mut buffer).map_err(|error| CacheError::Io {
            operation: "read cache source",
            path: source.to_path_buf(),
            source: error,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|error| CacheError::Io {
                operation: "write cached artifact",
                path: destination.to_path_buf(),
                source: error,
            })?;
        length = length
            .checked_add(read as u64)
            .ok_or_else(|| CacheError::Io {
                operation: "measure cached artifact",
                path: destination.to_path_buf(),
                source: io::Error::other("artifact length overflow"),
            })?;
    }
    let permissions = fs::metadata(source)
        .map_err(|error| CacheError::Io {
            operation: "inspect cache source permissions",
            path: source.to_path_buf(),
            source: error,
        })?
        .permissions();
    fs::set_permissions(destination, permissions).map_err(|error| CacheError::Io {
        operation: "preserve cached artifact permissions",
        path: destination.to_path_buf(),
        source: error,
    })?;
    Ok((length, hasher.finalize().to_hex().to_string()))
}

fn hash_file(path: &Path) -> Result<String, CacheError> {
    let mut file = File::open(path).map_err(|source| CacheError::Io {
        operation: "open cached artifact",
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buffer).map_err(|source| CacheError::Io {
            operation: "read cached artifact",
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn sync_file(path: &Path) -> Result<(), CacheError> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|source| CacheError::Io {
            operation: "sync cached artifact",
            path: path.to_path_buf(),
            source,
        })
}

fn monotonic_nonce() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "scatto-cache-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("temporary cache");
        root
    }

    fn key(byte: u8) -> String {
        format!("{byte:02x}").repeat(32)
    }

    #[test]
    fn published_artifact_is_verified_and_reused() {
        let root = temporary_root("roundtrip");
        let source = root.join("source.bin");
        fs::write(&source, b"native artifact").expect("source");
        let cache = Cache::open(root.join("cache")).expect("cache");
        let key = key(0x1a);
        let _lock = cache.lock_key("executables", &key).expect("lock");
        let artifact = cache
            .publish_file("executables", &key, "executable", &source, BTreeMap::new())
            .expect("publish");
        assert_eq!(artifact, cache.artifact_path("executables", &key));

        let lookup = cache.lookup("executables", &key).expect("lookup");
        assert!(!lookup.corruption_recovered);
        assert_eq!(lookup.artifact, Some(artifact));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_artifact_is_deleted_and_becomes_a_miss() {
        let root = temporary_root("corrupt");
        let source = root.join("source.bin");
        fs::write(&source, b"native artifact").expect("source");
        let cache = Cache::open(root.join("cache")).expect("cache");
        let key = key(0x2b);
        let artifact = {
            let _lock = cache.lock_key("executables", &key).expect("lock");
            cache
                .publish_file("executables", &key, "executable", &source, BTreeMap::new())
                .expect("publish")
        };
        fs::write(&artifact, b"tampered").expect("tamper");

        let lookup = cache.lookup("executables", &key).expect("lookup");
        assert!(lookup.corruption_recovered);
        assert!(lookup.artifact.is_none());
        assert!(!artifact.exists());
        assert!(!cache.manifest_path("executables", &key).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn lru_prune_uses_recorded_access_and_honors_active_locks() {
        let root = temporary_root("prune");
        let cache = Cache::open(root.join("cache")).expect("cache");
        let source = root.join("source.bin");
        fs::write(&source, vec![0x5a; 2048]).expect("source");
        let oldest = key(0x31);
        let newest = key(0x32);
        {
            let _lock = cache.lock_key("executables", &oldest).expect("lock");
            cache
                .publish_file(
                    "executables",
                    &oldest,
                    "executable",
                    &source,
                    BTreeMap::new(),
                )
                .expect("publish oldest");
        }
        {
            let _lock = cache.lock_key("executables", &newest).expect("lock");
            cache
                .publish_file(
                    "executables",
                    &newest,
                    "executable",
                    &source,
                    BTreeMap::new(),
                )
                .expect("publish newest");
        }
        fs::write(cache.access_path("executables", &oldest), b"1").unwrap();
        fs::write(cache.access_path("executables", &newest), b"2").unwrap();
        let stats = cache.stats().expect("stats");
        assert_eq!(stats.entry_count, 2);
        cache.set_limit_bytes(1).expect("limit");

        let held = cache.lock_key("executables", &oldest).expect("hold oldest");
        let report = cache.prune(false).expect("prune");
        assert_eq!(report.removed_entries, 1);
        assert_eq!(report.skipped_locked, 1);
        assert!(cache.artifact_path("executables", &oldest).exists());
        assert!(!cache.artifact_path("executables", &newest).exists());
        assert!(report.over_limit);
        drop(held);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dry_run_reports_reclaimable_bytes_without_deleting_entries() {
        let root = temporary_root("dry-run");
        let cache = Cache::open(root.join("cache")).expect("cache");
        let source = root.join("source.bin");
        fs::write(&source, vec![1u8; 4096]).expect("source");
        let key = key(0x41);
        {
            let _lock = cache.lock_key("executables", &key).expect("lock");
            cache
                .publish_file("executables", &key, "executable", &source, BTreeMap::new())
                .expect("publish");
        }
        cache.set_limit_bytes(1).expect("limit");
        let report = cache.prune(true).expect("prune dry run");
        assert!(report.dry_run);
        assert_eq!(report.removed_entries, 1);
        assert!(report.reclaimed_bytes > 0);
        assert!(cache.artifact_path("executables", &key).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn non_hex_keys_and_unsafe_namespaces_are_rejected() {
        let root = temporary_root("validation");
        let cache = Cache::open(root.join("cache")).expect("cache");
        assert!(matches!(
            cache.lookup("../escape", &key(1)),
            Err(CacheError::InvalidNamespace(_))
        ));
        assert!(matches!(
            cache.lookup("executables", "../../escape"),
            Err(CacheError::InvalidKey(_))
        ));
        let _ = fs::remove_dir_all(root);
    }
}
