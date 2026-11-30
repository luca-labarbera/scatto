use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn build_runtime_archive(directory: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scatto-runtime/src/lib.rs")
        .canonicalize()
        .expect("runtime source exists");
    let archive = directory.join("libscatto_runtime.a");
    let dependencies = env::current_exe()
        .expect("test executable path")
        .parent()
        .expect("test dependency directory")
        .to_path_buf();
    let getrandom = find_getrandom_rlib(&dependencies);
    let scatto_abi = find_newest_rlib(&dependencies, "scatto_abi");
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
    let output = Command::new(rustc)
        .arg("--crate-type=staticlib")
        .arg("--crate-name=scatto_runtime")
        .arg("--edition=2024")
        .arg("-C")
        .arg("panic=abort")
        .arg("-O")
        .arg("-L")
        .arg(format!("dependency={}", dependencies.display()))
        .arg("--extern")
        .arg(format!("getrandom={}", getrandom.display()))
        .arg("--extern")
        .arg(format!("scatto_abi={}", scatto_abi.display()))
        .arg(source)
        .arg("-o")
        .arg(&archive)
        .output()
        .expect("rustc must start");

    assert!(
        output.status.success(),
        "runtime staticlib build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(archive.is_file());
    archive
}

fn find_newest_rlib(dependencies: &Path, crate_name: &str) -> PathBuf {
    let prefix = format!("lib{crate_name}-");
    fs::read_dir(dependencies)
        .expect("dependency directory must be readable")
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(&prefix) && name.ends_with(".rlib")
        })
        .max_by_key(|entry| {
            fs::metadata(entry.path())
                .and_then(|metadata| metadata.modified())
                .ok()
        })
        .map(|entry| entry.path())
        .unwrap_or_else(|| panic!("expected a {crate_name} rlib in {}", dependencies.display()))
}

fn find_getrandom_rlib(dependencies: &Path) -> PathBuf {
    let matches = fs::read_dir(dependencies)
        .expect("dependency directory must be readable")
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with("libgetrandom-")
                && name.to_string_lossy().ends_with(".rlib")
        })
        .filter(|entry| {
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            let stem = name
                .strip_prefix("lib")
                .and_then(|name| name.strip_suffix(".rlib"))
                .expect("getrandom rlib name");
            let dependency_file = dependencies.join(format!("{stem}.d"));
            fs::read_to_string(dependency_file).is_ok_and(|text| text.contains("/getrandom-0.4.3/"))
        })
        .collect::<Vec<_>>();
    assert!(
        !matches.is_empty(),
        "expected a getrandom 0.4.3 rlib in {}",
        dependencies.display()
    );
    matches
        .into_iter()
        .max_by_key(|entry| {
            fs::metadata(entry.path())
                .and_then(|metadata| metadata.modified())
                .ok()
        })
        .expect("matching getrandom rlib")
        .path()
}
