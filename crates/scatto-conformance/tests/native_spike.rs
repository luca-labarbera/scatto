#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use scatto_link::SystemLinker;

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-spike-{}", std::process::id()))
}

fn build_runtime_archive(directory: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scatto-runtime/src/lib.rs")
        .canonicalize()
        .unwrap();
    let archive = directory.join("libscatto_runtime.a");
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));

    let output = Command::new(rustc)
        .arg("--crate-type=staticlib")
        .arg("--crate-name=scatto_runtime")
        .arg("--edition=2024")
        .arg("-C")
        .arg("panic=abort")
        .arg("-O")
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

#[test]
fn cranelift_object_links_runtime_and_executes() {
    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();

    let runtime_started = Instant::now();
    let runtime_archive = build_runtime_archive(&directory);
    let runtime_build = runtime_started.elapsed();

    let codegen_started = Instant::now();
    let object_bytes = scatto_cranelift::emit_bootstrap_object().unwrap();
    let codegen = codegen_started.elapsed();
    let object = directory.join("main.o");
    fs::write(&object, &object_bytes).unwrap();

    let executable = directory.join("scatto-native-spike");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let link_started = Instant::now();
    SystemLinker::new(linker)
        .link(&object, &runtime_archive, &executable)
        .unwrap();
    let link = link_started.elapsed();
    assert!(executable.is_file());
    let runtime_bytes = fs::metadata(&runtime_archive).unwrap().len();
    let executable_bytes = fs::metadata(&executable).unwrap().len();

    let run_started = Instant::now();
    let run = Command::new(&executable).output().unwrap();
    let execution = run_started.elapsed();

    assert_eq!(run.status.code(), Some(42));
    assert_eq!(run.stdout, b"42\n");
    assert!(run.stderr.is_empty());

    eprintln!(
        "native-spike object_bytes={} runtime_archive_bytes={} executable_bytes={} runtime_build_ms={:.3} codegen_ms={:.3} link_ms={:.3} run_ms={:.3}",
        object_bytes.len(),
        runtime_bytes,
        executable_bytes,
        runtime_build.as_secs_f64() * 1_000.0,
        codegen.as_secs_f64() * 1_000.0,
        link.as_secs_f64() * 1_000.0,
        execution.as_secs_f64() * 1_000.0,
    );

    fs::remove_dir_all(directory).unwrap();
}
