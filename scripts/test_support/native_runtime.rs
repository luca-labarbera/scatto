use std::path::{Path, PathBuf};
use std::process::Command;

pub fn build_runtime(release: bool) -> PathBuf {
    build_workspace_archive("scatto-runtime", "libscatto_runtime.a", release)
}

pub fn build_workspace_archive(package: &str, archive: &str, release: bool) -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let test = std::env::current_exe().expect("test executable path");
    let target = test
        .ancestors()
        .nth(3)
        .expect("test executable runs under target/profile/deps");
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args(["build", "--locked", "--offline", "-p", package])
        .arg("--manifest-path")
        .arg(workspace)
        .arg("--target-dir")
        .arg(target);
    if release {
        cargo.arg("--release");
    }
    let output = cargo.output().expect("Cargo archive build starts");
    assert!(
        output.status.success(),
        "{package} archive build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = target
        .join(if release { "release" } else { "debug" })
        .join(archive);
    assert!(path.is_file(), "archive {} exists", path.display());
    path
}
