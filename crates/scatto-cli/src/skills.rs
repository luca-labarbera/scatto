use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{EXIT_INTERNAL, EXIT_USAGE};

pub(crate) const GUIDE_VERSION: u32 = 1;
pub(crate) const GUIDE: &str = include_str!("../templates/skills-guide-v1.md");

const MAX_GUIDE_BYTES: usize = 4_096;
const AGENTS_FILE: &str = "AGENTS.md";
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) fn show(stdout: &mut impl Write) -> io::Result<u8> {
    validate_guide().map_err(io::Error::other)?;
    stdout.write_all(GUIDE.as_bytes())?;
    Ok(0)
}

pub(crate) fn export(
    output: Option<&Path>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(output) = output else {
        return show(stdout);
    };
    validate_guide().map_err(io::Error::other)?;
    let output = match safe_output_path(output) {
        Ok(output) => output,
        Err(message) => {
            writeln!(stderr, "scatto: unsafe skills output: {message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if let Err(error) = write_atomic(&output, GUIDE.as_bytes()) {
        writeln!(stderr, "scatto: skills export failed: {error}")?;
        return Ok(EXIT_INTERNAL);
    }
    Ok(0)
}

fn safe_output_path(path: &Path) -> Result<PathBuf, &'static str> {
    if path.as_os_str().is_empty() {
        return Err("output path is empty");
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("parent traversal is not allowed");
    }
    let Some(name) = path.file_name() else {
        return Err("output path must name a file");
    };
    if name.to_string_lossy().eq_ignore_ascii_case(AGENTS_FILE) {
        return Err("AGENTS.md cannot be written or overwritten");
    }

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let parent = parent.unwrap_or_else(|| Path::new("."));
    let parent_metadata =
        fs::symlink_metadata(parent).map_err(|_| "parent directory does not exist")?;
    if parent_metadata.file_type().is_symlink() {
        return Err("symlink parent directories are not allowed");
    }
    if !parent_metadata.is_dir() {
        return Err("parent path is not a directory");
    }

    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err("symlink destinations are not allowed");
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err("output destination is not a regular file");
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err("output destination cannot be inspected"),
    }

    let canonical_parent = fs::canonicalize(parent).map_err(|_| "parent path is unsafe")?;
    let resolved = canonical_parent.join(name);
    match fs::symlink_metadata(&resolved) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err("symlink destinations are not allowed")
        }
        Ok(metadata) if !metadata.is_file() => Err("output destination is not a regular file"),
        Ok(_) => Ok(resolved),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(resolved),
        Err(_) => Err("output destination cannot be inspected"),
    }
}

fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    let (temporary, mut file) = create_temporary(parent)?;
    let result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "destination changed during export",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_temporary(parent: &Path) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".scatto-skills-{}-{sequence}.tmp",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "cannot allocate a temporary output file",
    ))
}

pub(crate) fn validate_guide() -> Result<(), &'static str> {
    if GUIDE.len() > MAX_GUIDE_BYTES {
        return Err("guide exceeds the output bound");
    }
    if !GUIDE.is_ascii() {
        return Err("guide must be ASCII");
    }
    let expected = format!("# Scatto agent workflow guide v{GUIDE_VERSION}\n");
    if !GUIDE.starts_with(&expected) {
        return Err("guide version header is inconsistent");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command;

    #[test]
    fn guide_is_versioned_bounded_ascii_and_uses_live_commands() {
        validate_guide().unwrap();
        assert!(!GUIDE.contains('\u{2192}'));

        for arguments in [
            vec!["scatto", "cli", "search", "TASK", "--json", "--limit", "10"],
            vec!["scatto", "schema", "COMMAND", "--json"],
            vec!["scatto", "inspect", "MODULE.SYMBOL", "--json"],
            vec!["scatto", "check", "--json"],
            vec!["scatto", "explain", "CODE"],
            vec!["scatto", "fix", "--safe", "--dry-run", "--json"],
            vec![
                "scatto",
                "test",
                "--affected",
                "--changed",
                "PATH",
                "--plan",
            ],
            vec!["scatto", "test", "--affected", "--changed", "PATH"],
            vec!["scatto", "test"],
        ] {
            command()
                .try_get_matches_from(arguments.clone())
                .unwrap_or_else(|error| {
                    panic!("guide command {arguments:?} is not implemented: {error}")
                });
        }
    }
}
