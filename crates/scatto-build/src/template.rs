use std::error::Error;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::manifest::{
    DEFAULT_TEST_TIMEOUT_MS, MANIFEST_FILE_NAME, Manifest, ManifestError, validate_name,
};

pub const MAIN_TEMPLATE: &str = "\
import std.io

fn main() -> Unit effects [Console] {
    io.print_int(42)
}
";

pub const TEST_TEMPLATE: &str = "\
import std.test

fn test_smoke() -> Unit {
    test.assert_eq_int(42, 42)
}
";

#[derive(Debug)]
pub enum TemplateError {
    InvalidName(ManifestError),
    Existing(PathBuf),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    InvalidTemplate {
        path: &'static str,
        message: String,
    },
}

impl TemplateError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::InvalidName(_) | Self::Existing(_) => 2,
            Self::Io { .. } | Self::InvalidTemplate { .. } => 70,
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(error) => error.fmt(formatter),
            Self::Existing(path) => write!(
                formatter,
                "refusing to create project in a nonempty or non-directory target: {}",
                path.display()
            ),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
            Self::InvalidTemplate { path, message } => {
                write!(
                    formatter,
                    "internal project template {path} is invalid: {message}"
                )
            }
        }
    }
}

impl Error for TemplateError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidName(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub fn create_project(parent: &Path, name: &str) -> Result<PathBuf, TemplateError> {
    validate_name(name).map_err(TemplateError::InvalidName)?;
    if !parent.is_dir() {
        return Err(TemplateError::Io {
            operation: "use project parent",
            path: parent.to_path_buf(),
            source: io::Error::other("parent is not a directory"),
        });
    }

    let manifest = manifest_template(name);
    Manifest::parse_text(&manifest, Path::new(MANIFEST_FILE_NAME)).map_err(|error| {
        TemplateError::InvalidTemplate {
            path: MANIFEST_FILE_NAME,
            message: error.to_string(),
        }
    })?;
    for (path, source) in [
        ("src/main.sctt", MAIN_TEMPLATE),
        ("tests/smoke.sctt", TEST_TEMPLATE),
    ] {
        scatto_fmt::format(source).map_err(|error| TemplateError::InvalidTemplate {
            path,
            message: error.to_string(),
        })?;
    }

    let target = parent.join(name);
    let created_root = match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(TemplateError::Existing(target));
        }
        Ok(metadata) if metadata.is_dir() => {
            let mut entries = fs::read_dir(&target).map_err(|source| TemplateError::Io {
                operation: "inspect project target",
                path: target.clone(),
                source,
            })?;
            let has_entries = entries
                .next()
                .transpose()
                .map_err(|source| TemplateError::Io {
                    operation: "inspect project target",
                    path: target.clone(),
                    source,
                })?
                .is_some();
            if has_entries {
                return Err(TemplateError::Existing(target));
            }
            false
        }
        Ok(_) => return Err(TemplateError::Existing(target)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&target).map_err(|source| TemplateError::Io {
                operation: "create project directory",
                path: target.clone(),
                source,
            })?;
            true
        }
        Err(source) => {
            return Err(TemplateError::Io {
                operation: "inspect project target",
                path: target.clone(),
                source,
            });
        }
    };

    let files = [
        (MANIFEST_FILE_NAME, manifest.as_str()),
        ("src/main.sctt", MAIN_TEMPLATE),
        ("tests/smoke.sctt", TEST_TEMPLATE),
        ("README.md", README_TEMPLATE),
    ];
    let mut created_files = Vec::new();
    for (relative, contents) in files {
        let path = target.join(relative);
        let Some(parent) = path.parent() else {
            cleanup(&target, created_root, &created_files);
            return Err(TemplateError::InvalidTemplate {
                path: relative,
                message: "template path has no parent".to_owned(),
            });
        };
        if let Err(source) = fs::create_dir_all(parent) {
            cleanup(&target, created_root, &created_files);
            return Err(TemplateError::Io {
                operation: "create project directory",
                path: parent.to_path_buf(),
                source,
            });
        }
        let mut file = match OpenOptions::new().create_new(true).write(true).open(&path) {
            Ok(file) => file,
            Err(source) => {
                cleanup(&target, created_root, &created_files);
                return Err(TemplateError::Io {
                    operation: "create project file",
                    path,
                    source,
                });
            }
        };
        if let Err(source) = file.write_all(contents.as_bytes()) {
            cleanup(&target, created_root, &created_files);
            return Err(TemplateError::Io {
                operation: "write project file",
                path,
                source,
            });
        }
        created_files.push(path);
    }
    Ok(target)
}

fn manifest_template(name: &str) -> String {
    format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[test]\ntimeout_ms = {DEFAULT_TEST_TIMEOUT_MS}\n"
    )
}

fn cleanup(target: &Path, created_root: bool, created_files: &[PathBuf]) {
    for file in created_files.iter().rev() {
        let _ = fs::remove_file(file);
    }
    if created_root {
        let _ = fs::remove_dir_all(target);
        return;
    }
    let _ = fs::remove_dir(target.join("tests"));
    let _ = fs::remove_dir(target.join("src"));
}

const README_TEMPLATE: &str = "\
# Scatto project

## Commands

```sh
scatto check
scatto run
scatto test
scatto fmt
```
";

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::Project;

    fn parent(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("template-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn creates_the_documented_project_layout() {
        let parent = parent("create");

        let target = create_project(&parent, "hello").unwrap();

        assert_eq!(
            fs::read_to_string(target.join("src/main.sctt")).unwrap(),
            MAIN_TEMPLATE
        );
        assert!(!target.join("src/main.scatto").exists());
        assert!(!target.join("tests/smoke.scatto").exists());
        assert_eq!(
            fs::read_to_string(target.join("tests/smoke.sctt")).unwrap(),
            TEST_TEMPLATE
        );
        assert_eq!(
            fs::read_to_string(target.join("scatto.toml")).unwrap(),
            "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[test]\ntimeout_ms = 10000\n"
        );
        assert_eq!(
            fs::read_to_string(target.join("README.md")).unwrap(),
            "# Scatto project\n\n## Commands\n\n```sh\nscatto check\nscatto run\nscatto test\nscatto fmt\n```\n"
        );
        assert_eq!(scatto_fmt::format(MAIN_TEMPLATE).unwrap(), MAIN_TEMPLATE);
        assert_eq!(scatto_fmt::format(TEST_TEMPLATE).unwrap(), TEST_TEMPLATE);
        Project::open(&target).unwrap();
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn rejects_invalid_names_and_nonempty_targets_without_changes() {
        let parent = parent("reject");
        assert!(matches!(
            create_project(&parent, "Hello"),
            Err(TemplateError::InvalidName(_))
        ));
        let target = parent.join("kept");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("existing"), "data").unwrap();

        assert!(matches!(
            create_project(&parent, "kept"),
            Err(TemplateError::Existing(_))
        ));
        assert_eq!(fs::read_to_string(target.join("existing")).unwrap(), "data");
        fs::remove_dir_all(parent).unwrap();
    }
}
