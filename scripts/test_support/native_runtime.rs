use std::path::{Path, PathBuf};
use std::process::Command;

pub fn build_runtime(release: bool) -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let test = std::env::current_exe().expect("test executable path");
    let target = test
        .ancestors()
        .nth(3)
        .expect("test executable runs under target/profile/deps");
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args(["build", "--locked", "--offline", "-p", "scatto-runtime"])
        .arg("--manifest-path")
        .arg(workspace)
        .arg("--target-dir")
        .arg(target);
    if release {
        cargo.arg("--release");
    }
    let output = cargo.output().expect("Cargo runtime archive build starts");
    assert!(
        output.status.success(),
        "runtime archive build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    target
        .join(if release { "release" } else { "debug" })
        .join("libscatto_runtime.a")
}
