//! Offline distribution and extracted-toolchain smoke for the SQLite outbox.

use std::fs;
use std::path::Path;

use crate::{
    ArchiveEntry, ReleaseError, add_bytes, add_directory, clean_command, create_directory,
    read_component, require_regular_file, require_success, sha256, write_archive_to,
};

const PACKAGE_ID: &str = "scatto-labs/scatto-outbox";
const PACKAGE_VERSION: &str = "0.1.0";
const SOURCE_PATH: &str = "packages/scatto-outbox";
pub(super) const INDEX_PATH: &str = "registry/index.toml";

pub(super) struct Distribution {
    index: Vec<u8>,
    archive: Vec<u8>,
    archive_path: String,
}

impl Distribution {
    pub(super) fn from_source(root: &Path) -> Result<Self, ReleaseError> {
        let source = root.join(SOURCE_PATH);
        let entries = ["scatto.toml", "src/lib.sctt", "README.md"]
            .into_iter()
            .map(|name| {
                let file = source.join(name);
                require_regular_file(&file, "outbox package input")?;
                Ok(ArchiveEntry {
                    name: name.to_owned(),
                    data: read_component(&file)?,
                    mode: 0o644,
                    directory: false,
                })
            })
            .collect::<Result<Vec<_>, ReleaseError>>()?;
        let archive = write_archive_to(Vec::new(), &entries)?;
        let archive_path = format!("archives/scatto-outbox-{PACKAGE_VERSION}.tar.gz");
        let digest = sha256(&archive);
        let index = format!(
            "schema = 1\n\n[[package]]\nname = \"{PACKAGE_ID}\"\nversion = \"{PACKAGE_VERSION}\"\narchive = \"{archive_path}\"\nsha256 = \"{digest}\"\n"
        );
        Ok(Self {
            index: index.into_bytes(),
            archive,
            archive_path: format!("registry/{archive_path}"),
        })
    }

    pub(super) fn add_entries(&self, entries: &mut Vec<ArchiveEntry>, root: &str) {
        add_directory(entries, root, "registry");
        add_directory(entries, root, "registry/archives");
        add_bytes(entries, root, INDEX_PATH, self.index.clone(), 0o644);
        add_bytes(
            entries,
            root,
            &self.archive_path,
            self.archive.clone(),
            0o644,
        );
    }
}

pub(super) fn smoke(compiler: &Path, root: &Path, work_dir: &Path) -> Result<(), ReleaseError> {
    let project = work_dir.join("outbox-project");
    create_directory(&project.join("src"))?;
    create_directory(&project.join("data"))?;
    fs::write(
        project.join("scatto.toml"),
        "[package]\nname = \"outbox_smoke\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
    )
    .map_err(|error| ReleaseError::io("write outbox smoke manifest", &project, error))?;
    fs::write(project.join("src/main.sctt"), OUTBOX_SMOKE_SOURCE)
        .map_err(|error| ReleaseError::io("write outbox smoke source", &project, error))?;
    let registry = root.join("registry");
    let invoke = |args: &[&str]| {
        clean_command(compiler, &project, work_dir, args)
            .env("SCATTO_REGISTRY", &registry)
            .output()
            .map_err(|error| ReleaseError::io("execute packaged outbox smoke", compiler, error))
    };
    let dependency = format!("{PACKAGE_ID}@{PACKAGE_VERSION}");
    require_success(&invoke(&["add", &dependency])?, "packaged outbox add")?;
    require_success(&invoke(&["fetch"])?, "packaged outbox fetch")?;
    require_success(
        &invoke(&["build", "--locked", "--offline"])?,
        "packaged outbox build",
    )?;
    let output = invoke(&[
        "run",
        "--allow",
        "filesystem_read",
        "--allow",
        "filesystem_write",
    ])?;
    require_success(&output, "packaged outbox run")?;
    if output.stdout != b"outbox-ok\n" || !output.stderr.is_empty() {
        return Err(ReleaseError::new(format!(
            "packaged outbox smoke failed; stdout={:?}, stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

const OUTBOX_SMOKE_SOURCE: &str = r#"import scatto_outbox.lib as outbox
import std.array
import std.io
import std.text

fn exercise() -> Result<Bool, outbox.OutboxError> effects [Database, FileRead, FileWrite] {
    let path = "./data/outbox.sqlite"
    let payload = text.to_utf8("bounded payload")
    let _queued = outbox.enqueue_with_checkpoint(path, "jobs", "key", 1, "next", payload)?
    let rows = outbox.pending(path, "jobs", 1)?
    let stored = outbox.checkpoint(path, "jobs")?
    let ready = match stored {
        Some(value) => value.sequence == 1 && value.cursor == "next",
        None => false,
    }
    let acked = outbox.acknowledge(path, "jobs", "key")?
    let remaining = outbox.pending(path, "jobs", 1)?
    return Ok(array.len(rows) == 1 && ready && acked && array.len(remaining) == 0)
}

fn main() -> Unit effects [Console, Database, FileRead, FileWrite] {
    let _ = match exercise() {
        Ok(true) => io.print("outbox-ok"),
        _ => io.print("outbox-failed"),
    }
}
"#;
