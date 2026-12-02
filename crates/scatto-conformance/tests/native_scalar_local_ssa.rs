#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

//! Conformance coverage for scalar local promotion to Cranelift SSA variables.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

struct LocalSsaSwitch(Option<OsString>);

impl LocalSsaSwitch {
    fn set(value: &str) -> Self {
        let previous = env::var_os("SCATTO_OPT_LOCAL_SSA");
        // SAFETY: this test binary has one test. Future tests that mutate this
        // process-wide setting must use the same serialization guard.
        unsafe { env::set_var("SCATTO_OPT_LOCAL_SSA", value) };
        Self(previous)
    }
}

impl Drop for LocalSsaSwitch {
    fn drop(&mut self) {
        match self.0.take() {
            // SAFETY: see LocalSsaSwitch::set.
            Some(value) => unsafe { env::set_var("SCATTO_OPT_LOCAL_SSA", value) },
            // SAFETY: see LocalSsaSwitch::set.
            None => unsafe { env::remove_var("SCATTO_OPT_LOCAL_SSA") },
        }
    }
}

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-scalar-local-ssa-{}", std::process::id()))
}

#[test]
fn scalar_parameters_and_mutable_temporaries_survive_branches_and_loops() {
    const CHILD: &str = "SCATTO_NATIVE_LOCAL_SSA_CHILD";
    if env::var_os(CHILD).is_none() {
        let test_binary = env::current_exe().expect("test executable path");
        for (setting, expected_name) in [("1", "enabled"), ("0", "disabled")] {
            let output = Command::new(&test_binary)
                .args([
                    "--exact",
                    "scalar_parameters_and_mutable_temporaries_survive_branches_and_loops",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("SCATTO_OPT_LOCAL_SSA", setting)
                .output()
                .expect("start local-SSA conformance child");
            assert!(
                output.status.success(),
                "local SSA {expected_name} child failed\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    }

    let source = "\
fn accumulate(seed: Int, limit: Int) -> Int {
    let mut index = 0
    let mut total = seed
    while index < limit {
        if index % 2 == 0 {
            total = total + index
        } else {
            total = total + 2
        }
        index = index + 1
    }
    return total
}

fn main() -> Int {
    if accumulate(10, 4) == 16 {
        return 42
    }
    return 43
}
";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");

    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create SSA test directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::new(main.id, "scatto_scalar_local_ssa_case").expect("valid export");

    let harness = directory.join("harness.c");
    let harness_object = directory.join("harness.o");
    fs::write(
        &harness,
        "#include <stdint.h>\nextern int64_t scatto_scalar_local_ssa_case(void);\nint main(void) { int64_t value = scatto_scalar_local_ssa_case(); return value < 0 || value > 255 ? 255 : (int)value; }\n",
    )
    .expect("write C harness");
    let compilation = Command::new(&linker)
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg("-c")
        .arg(&harness)
        .arg("-o")
        .arg(&harness_object)
        .output()
        .expect("start C compiler");
    assert!(
        compilation.status.success(),
        "harness compilation failed: {}",
        String::from_utf8_lossy(&compilation.stderr)
    );

    for (ssa_name, ssa_switch) in [("enabled", "1"), ("disabled", "0")] {
        for (profile_name, profile) in [
            ("debug", CodegenProfile::Debug),
            ("release", CodegenProfile::Release),
        ] {
            let object = {
                let _ssa_switch = LocalSsaSwitch::set(ssa_switch);
                emit_program_object_with_profile(&program, Some(&export), profile)
                    .expect("native object")
            };
            let object_path = directory.join(format!("main-{ssa_name}-{profile_name}.o"));
            fs::write(&object_path, object).expect("write Scatto object");

            let executable = directory.join(format!("scalar-local-ssa-{ssa_name}-{profile_name}"));
            SystemLinker::new(&linker)
                .link_objects(
                    &[harness_object.as_path(), object_path.as_path()],
                    &runtime_archive,
                    &executable,
                )
                .expect("link native case");
            let output = Command::new(executable)
                .output()
                .expect("execute native case");
            assert_eq!(
                output.status.code(),
                Some(42),
                "{profile_name} profile with SSA {ssa_name}"
            );
            assert!(
                output.stderr.is_empty(),
                "{profile_name} profile with SSA {ssa_name} emitted stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
