use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use scatto_diagnostics::{Diagnostic, DiagnosticCode, DiagnosticReport};
use scatto_fmt::format as format_source;
use scatto_source::{SourceFile, SourceLimits, Vfs};
use scatto_syntax::SyntaxDiagnostic;

#[cfg(unix)]
mod renderer;
#[cfg(unix)]
mod wire;

use crate::project::Project;
use crate::{BuildError, ProjectError};

#[derive(Debug)]
pub struct FormatOutput {
    pub changed: Vec<String>,
    pub check_only: bool,
}

impl FormatOutput {
    pub fn clean(&self) -> bool {
        self.changed.is_empty()
    }
}

pub enum FormatEngine<'a> {
    Rust,
    Scatto(&'a Path),
    Auto(&'a Path),
}

impl Project {
    pub fn format(&self, check_only: bool) -> Result<FormatOutput, BuildError> {
        self.format_with_engine(check_only, FormatEngine::Rust)
    }

    pub fn format_with_engine(
        &self,
        check_only: bool,
        engine: FormatEngine<'_>,
    ) -> Result<FormatOutput, BuildError> {
        let mut vfs =
            Vfs::new(self.root(), SourceLimits::default()).map_err(ProjectError::Source)?;
        for path in self.source_paths(true)? {
            vfs.load(path).map_err(ProjectError::Source)?;
        }
        // Below the measured crossover, starting a renderer costs more than
        // formatting in process. Select once for the complete project.
        let renderer = match engine {
            FormatEngine::Rust => None,
            FormatEngine::Scatto(path) => Some(path),
            FormatEngine::Auto(path) => {
                let bytes = vfs.files().map(|file| file.text().len()).sum::<usize>();
                (bytes >= 512 * 1024).then_some(path)
            }
        };
        let mut diagnostics = Vec::new();
        let mut formatted = Vec::new();
        let collect = |formatted: &mut Vec<FormattedFile>,
                       source: &SourceFile,
                       text: String|
         -> Result<(), BuildError> {
            if text != source.original_text() {
                let absolute = self.root().join(source.path());
                formatted.push(FormattedFile {
                    relative: source.path().to_owned(),
                    permissions: source_permissions(&absolute)?,
                    absolute,
                    text,
                });
            }
            Ok(())
        };
        let use_rust = match renderer {
            #[cfg(unix)]
            Some(path) => match renderer::render(path, &vfs, &mut |source, text| {
                collect(&mut formatted, source, text)
            })? {
                renderer::Outcome::Complete(errors) => {
                    diagnostics = errors;
                    false
                }
                renderer::Outcome::OutputLimit => {
                    formatted.clear();
                    true
                }
            },
            #[cfg(not(unix))]
            Some(path) => {
                return Err(BuildError::Io {
                    operation: "run Scatto formatter",
                    path: path.to_owned(),
                    source: io::Error::other("unsupported platform"),
                });
            }
            None => true,
        };
        if use_rust {
            for source in vfs.files() {
                match format_source(source.text()) {
                    Ok(text) => collect(&mut formatted, source, text)?,
                    Err(error) => add_diagnostics(&mut diagnostics, source, error.diagnostics()),
                }
            }
        }
        if !diagnostics.is_empty() {
            let report =
                DiagnosticReport::new(vfs.source_revision(), diagnostics).map_err(|error| {
                    BuildError::Io {
                        operation: "create formatter diagnostic report",
                        path: self.root().to_path_buf(),
                        source: io::Error::other(error.to_string()),
                    }
                })?;
            return Err(BuildError::Diagnostics(report));
        }

        let changed = formatted.iter().map(|file| file.relative.clone()).collect();
        if !check_only {
            for file in formatted {
                write_formatted(&file)?;
            }
        }
        Ok(FormatOutput {
            changed,
            check_only,
        })
    }
}

fn add_diagnostics(output: &mut Vec<Diagnostic>, source: &SourceFile, errors: &[SyntaxDiagnostic]) {
    for diagnostic in errors {
        output.push(diagnostic.to_diagnostic(source.path()).unwrap_or_else(|_| {
            Diagnostic::error(
                DiagnosticCode::E0001,
                "format diagnostic span cannot be represented",
                None,
            )
        }));
    }
}

struct FormattedFile {
    relative: String,
    absolute: PathBuf,
    text: String,
    permissions: fs::Permissions,
}

fn source_permissions(path: &Path) -> Result<fs::Permissions, BuildError> {
    fs::metadata(path)
        .map(|metadata| metadata.permissions())
        .map_err(|source| BuildError::Io {
            operation: "read source permissions",
            path: path.to_path_buf(),
            source,
        })
}

fn write_formatted(file: &FormattedFile) -> Result<(), BuildError> {
    let parent = file.absolute.parent().ok_or_else(|| BuildError::Io {
        operation: "resolve formatted source directory",
        path: file.absolute.clone(),
        source: io::Error::other("source path has no parent directory"),
    })?;
    let name = file.absolute.file_name().ok_or_else(|| BuildError::Io {
        operation: "resolve formatted source name",
        path: file.absolute.clone(),
        source: io::Error::other("source path has no file name"),
    })?;
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(format!(".fmt-{}.tmp", std::process::id()));
    let temporary = parent.join(temporary_name);
    let _ = fs::remove_file(&temporary);

    let result = (|| {
        if fs::symlink_metadata(&file.absolute)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(BuildError::Io {
                operation: "replace formatted source",
                path: file.absolute.clone(),
                source: io::Error::other("source became a symlink during formatting"),
            });
        }
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|source| BuildError::Io {
                operation: "create formatted temporary",
                path: temporary.clone(),
                source,
            })?;
        output
            .write_all(file.text.as_bytes())
            .and_then(|()| output.sync_all())
            .map_err(|source| BuildError::Io {
                operation: "write formatted temporary",
                path: temporary.clone(),
                source,
            })?;
        fs::set_permissions(&temporary, file.permissions.clone()).map_err(|source| {
            BuildError::Io {
                operation: "preserve source permissions",
                path: temporary.clone(),
                source,
            }
        })?;
        fs::rename(&temporary, &file.absolute).map_err(|source| BuildError::Io {
            operation: "replace formatted source",
            path: file.absolute.clone(),
            source,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn project(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("format-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"format_project\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn check_reports_and_write_formats_all_sources() {
        let root = project("project");
        fs::write(
            root.join("src/main.sctt"),
            "import   std.io\nfn main()->Unit effects [Console]{\nio.print_int( 1 )\n}\n",
        )
        .unwrap();
        let original =
            "import   std.io\nfn main()->Unit effects [Console]{\nio.print_int( 1 )\n}\n";

        let project = Project::open(&root).unwrap();
        let checked = project.format(true).unwrap();
        assert_eq!(checked.changed, ["src/main.sctt"]);
        assert_eq!(
            fs::read_to_string(root.join("src/main.sctt")).unwrap(),
            original
        );

        let written = project.format(false).unwrap();
        assert_eq!(written.changed, ["src/main.sctt"]);
        let text = fs::read_to_string(root.join("src/main.sctt")).unwrap();
        assert_eq!(
            text,
            "import std.io\nfn main() -> Unit effects [Console] {\n    io.print_int(1)\n}\n"
        );
        assert!(project.format(true).unwrap().clean());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn any_syntax_error_aborts_every_write() {
        let root = project("invalid");
        let messy = "fn main()->Unit{\n}\n";
        fs::write(root.join("src/main.sctt"), messy).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        let invalid = "fn test_broken( {\n";
        fs::write(root.join("tests/broken.sctt"), invalid).unwrap();

        let error = Project::open(&root).unwrap().format(false).unwrap_err();

        assert!(matches!(error, BuildError::Diagnostics(_)));
        assert_eq!(
            fs::read_to_string(root.join("src/main.sctt")).unwrap(),
            messy
        );
        assert_eq!(
            fs::read_to_string(root.join("tests/broken.sctt")).unwrap(),
            invalid
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn formatting_preserves_source_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = project("permissions");
        let path = root.join("src/main.sctt");
        fs::write(&path, "fn main()->Unit{\n}\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        Project::open(&root).unwrap().format(false).unwrap();

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        fs::remove_dir_all(root).unwrap();
    }
}
