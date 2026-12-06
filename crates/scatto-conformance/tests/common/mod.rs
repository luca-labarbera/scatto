use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[path = "../../../../scripts/test_support/native_runtime.rs"]
mod native_runtime;

pub fn build_runtime_archive(_directory: &Path) -> PathBuf {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| native_runtime::build_runtime(true))
        .clone()
}
