#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

//! Execute checked Debug and trusted Release container reads through native objects.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, verify};
use scatto_types::check;

mod common;

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-trusted-access-{}", std::process::id()))
}

fn run(source: &str, profile: CodegenProfile, directory: &Path, runtime_archive: &Path) -> Output {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::new(main.id, "scatto_trusted_access_case").expect("valid export");
    let object =
        emit_program_object_with_profile(&program, Some(&export), profile).expect("native object");
    let object_path = directory.join(format!("{profile:?}.o"));
    fs::write(&object_path, object).expect("write Scatto object");

    let harness = directory.join(format!("{profile:?}.c"));
    let harness_object = directory.join(format!("{profile:?}-harness.o"));
    fs::write(
        &harness,
        "#include <stdint.h>\nextern int64_t scatto_trusted_access_case(void);\nint main(void) { int64_t value = scatto_trusted_access_case(); return value < 0 || value > 255 ? 255 : (int)value; }\n",
    )
    .expect("write native harness");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let compilation = Command::new(&linker)
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(&harness)
        .arg("-o")
        .arg(&harness_object)
        .output()
        .expect("start C compiler");
    assert!(
        compilation.status.success(),
        "C harness compilation failed: {}",
        String::from_utf8_lossy(&compilation.stderr)
    );

    let executable = directory.join(format!("{profile:?}"));
    SystemLinker::new(linker)
        .link_objects(
            &[harness_object.as_path(), object_path.as_path()],
            runtime_archive,
            &executable,
        )
        .expect("link native case");
    Command::new(executable)
        .env("SCATTO_GC_STRESS", "1")
        .output()
        .expect("execute native case")
}

struct TrustedSwitchGuard(Option<OsString>, Option<OsString>);

impl TrustedSwitchGuard {
    fn enable() -> Self {
        let previous = env::var_os("SCATTO_OPT_TRUSTED_ACCESS");
        let previous_map = env::var_os("SCATTO_OPT_TRUSTED_MAP_ACCESS");
        // SAFETY: this integration-test binary contains one test, and no other
        // threads or child processes are active while the compiler reads the switch.
        unsafe { env::set_var("SCATTO_OPT_TRUSTED_ACCESS", "1") };
        unsafe { env::set_var("SCATTO_OPT_TRUSTED_MAP_ACCESS", "1") };
        Self(previous, previous_map)
    }
}

impl Drop for TrustedSwitchGuard {
    fn drop(&mut self) {
        match self.0.take() {
            // SAFETY: this test is the only environment mutator in its binary;
            // restore the caller's value after all spawned native processes exit.
            Some(value) => unsafe { env::set_var("SCATTO_OPT_TRUSTED_ACCESS", value) },
            // SAFETY: same single-test process guarantee as above.
            None => unsafe { env::remove_var("SCATTO_OPT_TRUSTED_ACCESS") },
        }
        match self.1.take() {
            // SAFETY: this test is the only environment mutator in its binary;
            // restore the caller's value after all spawned native processes exit.
            Some(value) => unsafe { env::set_var("SCATTO_OPT_TRUSTED_MAP_ACCESS", value) },
            // SAFETY: same single-test process guarantee as above.
            None => unsafe { env::remove_var("SCATTO_OPT_TRUSTED_MAP_ACCESS") },
        }
    }
}

#[test]
fn native_debug_and_release_execute_trusted_reads_and_checked_managed_key_fallbacks() {
    let _trusted_switch = TrustedSwitchGuard::enable();
    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create native trusted-read work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let source = r#"
import std.array as array
import std.map as map
import std.text as text

fn main() -> Int {
    let values = array.push(array.empty<Int>(), 40)
    let array_length = array.len(values)
    let array_value = match array.get(values, 0) {
        Some(value) => value,
        None => 0,
    }
    let out_of_bounds = match array.get(values, 1) {
        Some(_) => 0,
        None => 1,
    }

    let int_map = map.insert(map.empty<Int, Int>(), 7, 42)
    let int_hit = match map.get(int_map, 7) { Some(value) => value, None => 0 }
    let int_miss = match map.get(int_map, 8) { None => 1, Some(_) => 0 }

    let string_map = map.insert(map.empty<String, Int>(), "s", 43)
    let string_hit = match map.get(string_map, "s") { Some(value) => value, None => 0 }
    let string_miss = match map.get(string_map, "missing") { None => 1, Some(_) => 0 }

    let bytes_key = text.to_utf8("b")
    let bytes_map = map.insert(map.empty<Bytes, Int>(), bytes_key, 44)
    let bytes_hit = match map.get(bytes_map, text.to_utf8("b")) { Some(value) => value, None => 0 }
    let bytes_miss = match map.get(bytes_map, text.to_utf8("missing")) { None => 1, Some(_) => 0 }

    if array_length == 1 && array_value == 40 && out_of_bounds == 1 &&
        int_hit == 42 && int_miss == 1 && string_hit == 43 && string_miss == 1 &&
        bytes_hit == 44 && bytes_miss == 1 {
        return 42
    }
    return 0
}
"#;

    let debug = run(source, CodegenProfile::Debug, &directory, &runtime_archive);
    let release = run(
        source,
        CodegenProfile::Release,
        &directory,
        &runtime_archive,
    );
    assert_eq!(
        debug.status.code(),
        Some(42),
        "Debug: {}",
        String::from_utf8_lossy(&debug.stderr)
    );
    assert_eq!(
        release.status.code(),
        Some(42),
        "Release: {}",
        String::from_utf8_lossy(&release.stderr)
    );
    assert_eq!(debug.stdout, release.stdout);
    assert_eq!(debug.stderr, release.stderr);
    fs::remove_dir_all(directory).expect("remove native trusted-read work directory");
}
