use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use scatto_effects::Capability;
use scatto_package::{DependencyInput, DependencySpec, parse_dependencies};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::permission::{PermissionError, Permissions};

pub const MANIFEST_FILE_NAME: &str = "scatto.toml";
pub const DEFAULT_TEST_TIMEOUT_MS: u64 = 10_000;
pub const MIN_TEST_TIMEOUT_MS: u64 = 100;
pub const MAX_TEST_TIMEOUT_MS: u64 = 600_000;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_ERROR_CHARS: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    package: PackageManifest,
    test_timeout_ms: u64,
    permissions: Permissions,
    dependencies: Vec<DependencySpec>,
}

impl Manifest {
    pub fn load(root: &Path) -> Result<Self, ManifestError> {
        let path = root.join(MANIFEST_FILE_NAME);
        let metadata = fs::symlink_metadata(&path).map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                ManifestError::Missing(path.clone())
            } else {
                ManifestError::Io {
                    operation: "inspect manifest",
                    path: path.clone(),
                    source,
                }
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(ManifestError::Symlink(path));
        }
        if !metadata.is_file() {
            return Err(ManifestError::NotAFile(path));
        }
        if metadata.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                path,
                limit: MAX_MANIFEST_BYTES,
            });
        }

        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(&path)
            .map_err(|source| ManifestError::Io {
                operation: "open manifest",
                path: path.clone(),
                source,
            })?
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|source| ManifestError::Io {
                operation: "read manifest",
                path: path.clone(),
                source,
            })?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                path,
                limit: MAX_MANIFEST_BYTES,
            });
        }
        let text =
            String::from_utf8(bytes).map_err(|_| ManifestError::InvalidUtf8(path.clone()))?;
        Self::parse_text(&text, &path)
    }

    pub(crate) fn parse_text(text: &str, path: &Path) -> Result<Self, ManifestError> {
        let raw: RawManifest =
            toml::from_str(text).map_err(|error| ManifestError::InvalidToml {
                path: path.to_path_buf(),
                message: bounded(&error.to_string()),
            })?;

        validate_name(&raw.package.name)?;
        Version::parse(&raw.package.version)
            .map_err(|_| ManifestError::InvalidVersion(raw.package.version.clone()))?;
        if raw.package.edition != "2026" {
            return Err(ManifestError::InvalidEdition(raw.package.edition));
        }
        if raw.package.kind != "bin" && raw.package.kind != "lib" {
            return Err(ManifestError::UnsupportedKind(raw.package.kind));
        }
        if !(MIN_TEST_TIMEOUT_MS..=MAX_TEST_TIMEOUT_MS).contains(&raw.test.timeout_ms) {
            return Err(ManifestError::TimeoutOutOfRange(raw.test.timeout_ms));
        }
        let permissions = Permissions::from_entries_and_args(
            [
                (Capability::Network, raw.permissions.network),
                (Capability::NetworkListen, raw.permissions.network_listen),
                (Capability::FileRead, raw.permissions.filesystem_read),
                (Capability::FileWrite, raw.permissions.filesystem_write),
                (Capability::Env, raw.permissions.env),
                (Capability::Process, raw.permissions.process),
            ],
            raw.permissions.args,
        )
        .map_err(ManifestError::InvalidPermissions)?;
        let dependencies =
            parse_dependencies(raw.dependencies).map_err(ManifestError::InvalidDependency)?;

        Ok(Self {
            package: PackageManifest {
                name: raw.package.name,
                version: raw.package.version,
                edition: raw.package.edition,
                kind: raw.package.kind,
            },
            test_timeout_ms: raw.test.timeout_ms,
            permissions,
            dependencies,
        })
    }

    pub fn package(&self) -> &PackageManifest {
        &self.package
    }

    pub fn test_timeout(&self) -> Duration {
        Duration::from_millis(self.test_timeout_ms)
    }

    pub fn test_timeout_ms(&self) -> u64 {
        self.test_timeout_ms
    }

    pub fn permissions(&self) -> &Permissions {
        &self.permissions
    }

    pub fn dependencies(&self) -> &[DependencySpec] {
        &self.dependencies
    }

    pub fn render_with_dependencies(
        &self,
        dependencies: &[DependencySpec],
    ) -> Result<String, ManifestError> {
        let mut dependency_table = BTreeMap::new();
        for dependency in dependencies {
            dependency_table.insert(
                dependency.package().to_string(),
                RawDependency {
                    version: dependency.requirement().canonical(),
                    alias: dependency.alias().to_owned(),
                },
            );
        }
        let permissions = if self.permissions_are_empty() {
            None
        } else {
            Some(RawPermissionsOut {
                network: self.permissions.values(Capability::Network).to_vec(),
                network_listen: self.permissions.values(Capability::NetworkListen).to_vec(),
                filesystem_read: self.permissions.values(Capability::FileRead).to_vec(),
                filesystem_write: self.permissions.values(Capability::FileWrite).to_vec(),
                env: self.permissions.values(Capability::Env).to_vec(),
                args: self.permissions.requested_args(),
                process: self.permissions.values(Capability::Process).to_vec(),
            })
        };
        let output = RawManifestOut {
            package: RawPackageOut {
                name: self.package.name.clone(),
                version: self.package.version.clone(),
                edition: self.package.edition.clone(),
                kind: self.package.kind.clone(),
            },
            test: (self.test_timeout_ms != DEFAULT_TEST_TIMEOUT_MS).then_some(RawTestOut {
                timeout_ms: self.test_timeout_ms,
            }),
            permissions,
            dependencies: dependency_table,
        };
        toml::to_string_pretty(&output).map_err(|error| ManifestError::Serialization {
            message: bounded(&error.to_string()),
        })
    }

    fn permissions_are_empty(&self) -> bool {
        !self.permissions.requested_args()
            && [
                Capability::Network,
                Capability::NetworkListen,
                Capability::FileRead,
                Capability::FileWrite,
                Capability::Env,
                Capability::Process,
            ]
            .into_iter()
            .all(|capability| self.permissions.values(capability).is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    name: String,
    version: String,
    edition: String,
    kind: String,
}

impl PackageManifest {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn edition(&self) -> &str {
        &self.edition
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }
}

#[derive(Debug)]
pub enum ManifestError {
    Missing(PathBuf),
    Symlink(PathBuf),
    NotAFile(PathBuf),
    TooLarge {
        path: PathBuf,
        limit: u64,
    },
    InvalidUtf8(PathBuf),
    InvalidToml {
        path: PathBuf,
        message: String,
    },
    InvalidName(String),
    InvalidVersion(String),
    InvalidEdition(String),
    UnsupportedKind(String),
    TimeoutOutOfRange(u64),
    InvalidPermissions(PermissionError),
    InvalidDependency(scatto_package::PackageError),
    Serialization {
        message: String,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(
                formatter,
                "Scatto project requires a manifest: {}",
                path.display()
            ),
            Self::Symlink(path) => {
                write!(
                    formatter,
                    "manifest must not be a symlink: {}",
                    path.display()
                )
            }
            Self::NotAFile(path) => {
                write!(
                    formatter,
                    "manifest is not a regular file: {}",
                    path.display()
                )
            }
            Self::TooLarge { path, limit } => write!(
                formatter,
                "manifest exceeds the {limit}-byte limit: {}",
                path.display()
            ),
            Self::InvalidUtf8(path) => {
                write!(formatter, "manifest is not valid UTF-8: {}", path.display())
            }
            Self::InvalidToml { path, message } => {
                write!(formatter, "invalid manifest {}: {message}", path.display())
            }
            Self::InvalidName(name) => write!(
                formatter,
                "package.name must start with a lowercase ASCII letter and contain only lowercase ASCII letters, digits or `_`: {name}"
            ),
            Self::InvalidVersion(version) => {
                write!(
                    formatter,
                    "package.version is not a semantic version: {version}"
                )
            }
            Self::InvalidEdition(edition) => {
                write!(formatter, "package.edition must be `2026`, found {edition}")
            }
            Self::UnsupportedKind(kind) => {
                write!(formatter, "package.kind must be `bin`, found {kind}")
            }
            Self::TimeoutOutOfRange(timeout) => write!(
                formatter,
                "test.timeout_ms must be between {MIN_TEST_TIMEOUT_MS} and {MAX_TEST_TIMEOUT_MS}, found {timeout}"
            ),
            Self::InvalidPermissions(error) => error.fmt(formatter),
            Self::InvalidDependency(error) => error.fmt(formatter),
            Self::Serialization { message } => {
                write!(formatter, "cannot serialize manifest: {message}")
            }
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
        }
    }
}

impl Error for ManifestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidPermissions(error) => Some(error),
            Self::InvalidDependency(error) => Some(error),
            _ => None,
        }
    }
}

pub fn validate_name(name: &str) -> Result<(), ManifestError> {
    let mut bytes = name.bytes();
    let valid = bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if valid {
        Ok(())
    } else {
        Err(ManifestError::InvalidName(name.to_owned()))
    }
}

fn bounded(message: &str) -> String {
    if message.chars().count() <= MAX_ERROR_CHARS {
        return message.to_owned();
    }
    message.chars().take(MAX_ERROR_CHARS).collect()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    package: RawPackage,
    #[serde(default)]
    test: RawTest,
    #[serde(default)]
    permissions: RawPermissions,
    #[serde(default)]
    dependencies: BTreeMap<String, DependencyInput>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackage {
    name: String,
    version: String,
    edition: String,
    kind: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTest {
    #[serde(default = "default_timeout_ms")]
    timeout_ms: u64,
}

impl Default for RawTest {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_TEST_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawPermissions {
    network: Vec<String>,
    network_listen: Vec<String>,
    filesystem_read: Vec<String>,
    filesystem_write: Vec<String>,
    env: Vec<String>,
    args: bool,
    process: Vec<String>,
}

const fn default_timeout_ms() -> u64 {
    DEFAULT_TEST_TIMEOUT_MS
}

#[derive(Serialize)]
struct RawManifestOut {
    package: RawPackageOut,
    #[serde(skip_serializing_if = "Option::is_none")]
    test: Option<RawTestOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    permissions: Option<RawPermissionsOut>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    dependencies: BTreeMap<String, RawDependency>,
}

#[derive(Serialize)]
struct RawPackageOut {
    name: String,
    version: String,
    edition: String,
    kind: String,
}

#[derive(Serialize)]
struct RawTestOut {
    timeout_ms: u64,
}

#[derive(Serialize)]
struct RawPermissionsOut {
    network: Vec<String>,
    network_listen: Vec<String>,
    filesystem_read: Vec<String>,
    filesystem_write: Vec<String>,
    env: Vec<String>,
    args: bool,
    process: Vec<String>,
}

#[derive(Serialize)]
struct RawDependency {
    version: String,
    alias: String,
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn test_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("manifest-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_manifest(root: &Path, text: &str) {
        fs::write(root.join(MANIFEST_FILE_NAME), text).unwrap();
    }

    #[test]
    fn minimal_manifest_and_default_timeout_are_accepted() {
        let root = test_dir("minimal");
        write_manifest(
            &root,
            "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        );

        let manifest = Manifest::load(&root).unwrap();

        assert_eq!(manifest.package().name(), "hello");
        assert_eq!(manifest.package().version(), "0.1.0");
        assert_eq!(manifest.test_timeout_ms(), DEFAULT_TEST_TIMEOUT_MS);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn documented_permission_requests_are_canonicalized() {
        let root = test_dir("permissions");
        write_manifest(
            &root,
            "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nnetwork = [\"https://b.example\", \"https://a.example\", \"https://a.example\"]\nnetwork_listen = [\"127.0.0.1:8080\"]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./output\"]\nenv = [\"APP_MODE\"]\nargs = true\nprocess = []\n",
        );

        let manifest = Manifest::load(&root).unwrap();
        let permissions = manifest.permissions();

        assert!(permissions.requested(Capability::Network));
        assert_eq!(
            permissions.values(Capability::Network),
            ["https://a.example", "https://b.example"]
        );
        assert!(permissions.requested(Capability::NetworkListen));
        assert_eq!(
            permissions.values(Capability::NetworkListen),
            ["127.0.0.1:8080"]
        );
        assert!(permissions.requested(Capability::FileRead));
        assert!(permissions.requested(Capability::FileWrite));
        assert!(permissions.requested(Capability::Env));
        assert!(permissions.requested_args());
        assert!(!permissions.requested(Capability::Process));
        let rendered = manifest
            .render_with_dependencies(manifest.dependencies())
            .unwrap();
        let reparsed = Manifest::parse_text(&rendered, &root.join(MANIFEST_FILE_NAME)).unwrap();
        assert_eq!(
            reparsed.permissions().values(Capability::NetworkListen),
            ["127.0.0.1:8080"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn arguments_permission_defaults_to_false() {
        let root = test_dir("arguments-default");
        write_manifest(
            &root,
            "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        );

        let manifest = Manifest::load(&root).unwrap();

        assert!(!manifest.permissions().requested_args());
        assert!(!manifest.permissions().requested(Capability::Env));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_or_unknown_permissions_are_rejected() {
        for (label, table) in [
            (
                "unknown",
                "[permissions]\nnetwork = [\"https://example.com\"]\nshell = []\n",
            ),
            (
                "relative-network",
                "[permissions]\nnetwork = [\"example.com\"]\n",
            ),
            (
                "wildcard-listen",
                "[permissions]\nnetwork_listen = [\"0.0.0.0:8080\"]\n",
            ),
            (
                "absolute-read",
                "[permissions]\nfilesystem_read = [\"/etc\"]\n",
            ),
            ("lower-env", "[permissions]\nenv = [\"app_mode\"]\n"),
            (
                "reserved-env",
                "[permissions]\nenv = [\"SCATTO_ENV_ARGS_ALLOWED\"]\n",
            ),
            ("args-type", "[permissions]\nargs = []\n"),
        ] {
            let root = test_dir(label);
            write_manifest(
                &root,
                &format!(
                    "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n{table}"
                ),
            );

            assert!(
                Manifest::load(&root).is_err(),
                "{label} was accepted unexpectedly"
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn invalid_manifest_values_and_unknown_keys_are_rejected() {
        for (label, body) in [
            (
                "name",
                "[package]\nname = \"Hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
            ),
            (
                "version",
                "[package]\nname = \"hello\"\nversion = \"latest\"\nedition = \"2026\"\nkind = \"bin\"\n",
            ),
            (
                "edition",
                "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2025\"\nkind = \"bin\"\n",
            ),
            (
                "kind",
                "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"exe\"\n",
            ),
            (
                "timeout",
                "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n[test]\ntimeout_ms = 99\n",
            ),
            (
                "timeout-max",
                "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n[test]\ntimeout_ms = 600001\n",
            ),
            (
                "duplicate",
                "[package]\nname = \"hello\"\nname = \"again\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
            ),
            (
                "unknown",
                "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n[package.extra]\n",
            ),
        ] {
            let root = test_dir(label);
            write_manifest(&root, body);

            assert!(
                Manifest::load(&root).is_err(),
                "{label} was accepted unexpectedly"
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn missing_and_non_file_manifests_are_distinct_errors() {
        let root = test_dir("missing");
        assert!(matches!(
            Manifest::load(&root),
            Err(ManifestError::Missing(_))
        ));
        fs::create_dir(root.join(MANIFEST_FILE_NAME)).unwrap();
        assert!(matches!(
            Manifest::load(&root),
            Err(ManifestError::NotAFile(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_manifest_is_rejected() {
        use std::os::unix::fs::symlink;

        let root = test_dir("symlink");
        symlink("missing.toml", root.join(MANIFEST_FILE_NAME)).unwrap();

        assert!(matches!(
            Manifest::load(&root),
            Err(ManifestError::Symlink(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_and_non_utf8_manifests_are_rejected_before_parsing() {
        let root = test_dir("bounded");
        fs::write(
            root.join(MANIFEST_FILE_NAME),
            vec![b'#'; MAX_MANIFEST_BYTES as usize + 1],
        )
        .unwrap();
        assert!(matches!(
            Manifest::load(&root),
            Err(ManifestError::TooLarge { .. })
        ));

        fs::write(root.join(MANIFEST_FILE_NAME), [0xff]).unwrap();
        assert!(matches!(
            Manifest::load(&root),
            Err(ManifestError::InvalidUtf8(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dependencies_are_parsed_and_rendered_canonically() {
        let root = test_dir("dependencies");
        write_manifest(
            &root,
            "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[dependencies]\n\"scope/math\" = \"^0.1.0\"\n\"scope/text\" = { version = \"1.2.3\", alias = \"text\" }\n",
        );

        let manifest = Manifest::load(&root).unwrap();
        assert_eq!(manifest.dependencies().len(), 2);
        assert_eq!(manifest.dependencies()[0].package().as_str(), "scope/math");
        assert_eq!(manifest.dependencies()[0].alias(), "math");
        assert_eq!(
            manifest.dependencies()[1].requirement().canonical(),
            "1.2.3"
        );

        let rendered = manifest
            .render_with_dependencies(manifest.dependencies())
            .unwrap();
        let reparsed = Manifest::parse_text(&rendered, &root.join(MANIFEST_FILE_NAME)).unwrap();
        assert_eq!(reparsed.dependencies(), manifest.dependencies());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn library_package_manifest_is_valid() {
        let root = test_dir("library");
        write_manifest(
            &root,
            "[package]\nname = \"math\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"lib\"\n",
        );
        let manifest = Manifest::load(&root).unwrap();
        assert_eq!(manifest.package().kind(), "lib");
        fs::remove_dir_all(root).unwrap();
    }
}
