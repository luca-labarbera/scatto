#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{lower, plan_unique_array_updates, verify};
use scatto_types::check;

mod common;

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-array-unique-{}", std::process::id()))
}

fn run(
    source: &str,
    profile: CodegenProfile,
    directory: &Path,
    runtime_archive: &Path,
    gc_stress: bool,
    expect_unique: bool,
) -> Output {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    assert_eq!(
        !plan_unique_array_updates(&program).is_empty(),
        expect_unique,
        "unexpected proof result for {profile:?}"
    );
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::new(main.id, "scatto_array_unique_case").expect("valid export");
    let object =
        emit_program_object_with_profile(&program, Some(&export), profile).expect("native object");
    let object_path = directory.join(format!("{:?}.o", profile));
    fs::write(&object_path, object).expect("write native object");

    let harness = directory.join(format!("{:?}.c", profile));
    let harness_object = directory.join(format!("{:?}-harness.o", profile));
    fs::write(
        &harness,
        "#include <stdint.h>\nextern int64_t scatto_array_unique_case(void);\nint main(void) { int64_t value = scatto_array_unique_case(); return value < 0 || value > 255 ? 255 : (int)value; }\n",
    )
    .expect("write C harness");
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let compilation = Command::new(&linker)
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(&harness)
        .arg("-o")
        .arg(&harness_object)
        .output()
        .expect("C compiler must start");
    assert!(
        compilation.status.success(),
        "C harness failed: {}",
        String::from_utf8_lossy(&compilation.stderr)
    );

    let executable = directory.join(format!("{:?}", profile));
    SystemLinker::new(linker)
        .link_objects(
            &[harness_object.as_path(), object_path.as_path()],
            runtime_archive,
            &executable,
        )
        .expect("link native case");
    let mut command = Command::new(&executable);
    if gc_stress {
        command.env("SCATTO_GC_STRESS", "1");
    }
    command.output().expect("execute native case")
}

#[test]
fn unique_array_set_matches_immutable_path_under_gc_stress() {
    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create native array work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let cases = [
        (
            "fresh scalar chain remains live across stress collection",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.push(array.empty<Int>(), 0)
    values = match array.set(values, 0, 20) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    values = match array.set(values, 0, 22) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    let _collect = array.empty<String>()
    return match array.get(values, 0) {
        Some(value) => value * 2,
        None => 0,
    }
}
",
            44,
            true,
        ),
        (
            "ignored set result does not mutate its source",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.push(array.empty<Int>(), 1)
    values = match array.set(values, 0, 2) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    let _ignored = array.set(values, 0, 3)
    return match array.get(values, 0) {
        Some(value) => value,
        None => 0,
    }
}
",
            2,
            true,
        ),
        (
            "set result stored in another local does not mutate its source",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.push(array.empty<Int>(), 1)
    values = match array.set(values, 0, 2) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    let _other = match array.set(values, 0, 3) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    return match array.get(values, 0) {
        Some(value) => value,
        None => 0,
    }
}
",
            2,
            true,
        ),
        (
            "observable alias keeps immutable value semantics",
            "\
import std.array as array
fn main() -> Int {
    let original = array.push(array.empty<Int>(), 1)
    let mut values = original
    let before = values
    values = match array.set(values, 0, 20) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    values = match array.set(values, 0, 22) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    let old = match array.get(before, 0) { Some(value) => value, None => 0 }
    let new = match array.get(values, 0) { Some(value) => value, None => 0 }
    return old + new
}
",
            23,
            false,
        ),
    ];

    for (name, source, expected, expect_unique) in cases {
        let debug = run(
            source,
            CodegenProfile::Debug,
            &directory,
            &runtime_archive,
            true,
            expect_unique,
        );
        let release = run(
            source,
            CodegenProfile::Release,
            &directory,
            &runtime_archive,
            true,
            expect_unique,
        );
        assert_eq!(debug.status.code(), Some(expected), "{name} debug");
        assert_eq!(
            release.status.code(),
            Some(expected),
            "{name} release: {}",
            String::from_utf8_lossy(&release.stderr)
        );
        assert_eq!(debug.stdout, release.stdout, "{name} stdout differs");
        assert_eq!(debug.stderr, release.stderr, "{name} stderr differs");
    }

    fs::remove_dir_all(directory).expect("remove native array work directory");
}

#[test]
fn unique_array_push_matches_immutable_path_under_gc_stress() {
    let directory = work_dir().with_extension("push");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create native array work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let cases = [
        (
            "fresh scalar array grows through repeated loop appends",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.empty<Int>()
    let mut index = 0
    while index < 140 {
        values = array.push(values, index)
        index = index + 1
    }
    return match array.get(values, 139) { Some(value) => value, None => -1 }
}
",
            139,
            true,
        ),
        (
            "aliased seed remains immutable",
            "\
import std.array as array
fn main() -> Int {
    let original = array.empty<Int>()
    let mut values = original
    let mut index = 0
    while index < 20 {
        values = array.push(values, index)
        index = index + 1
    }
    return array.len(original) + array.len(values)
}
",
            20,
            false,
        ),
        (
            "live alias of fresh seed remains immutable",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.empty<Int>()
    let before = values
    let mut index = 0
    while index < 20 {
        values = array.push(values, index)
        index = index + 1
    }
    return array.len(before) + array.len(values)
}
",
            20,
            false,
        ),
        (
            "ignored push after committed push stays immutable",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.empty<Int>()
    let mut index = 0
    while index < 20 {
        values = array.push(values, index)
        let _ignored = array.push(values, index)
        index = index + 1
    }
    return array.len(values)
}
",
            20,
            false,
        ),
        (
            "push result diverted through another local stays immutable",
            "\
import std.array as array
fn main() -> Int {
    let mut values = array.empty<Int>()
    let mut index = 0
    while index < 20 {
        let next = array.push(values, index)
        values = next
        index = index + 1
    }
    return array.len(values)
}
",
            20,
            false,
        ),
        (
            "managed strings grow in place and remain live through GC",
            "\
import std.array as array
import std.text as text
fn main() -> Int {
    let mut values = array.empty<String>()
    let mut index = 0
    while index < 20 {
        values = array.push(values, \"value\")
        index = index + 1
    }
    return match array.get(values, 19) {
        Some(value) => text.char_count(value),
        None => 0,
    }
}
",
            5,
            true,
        ),
    ];

    for (name, source, expected, expect_unique) in cases {
        let debug = run(
            source,
            CodegenProfile::Debug,
            &directory,
            &runtime_archive,
            true,
            expect_unique,
        );
        let release = run(
            source,
            CodegenProfile::Release,
            &directory,
            &runtime_archive,
            true,
            expect_unique,
        );
        assert_eq!(debug.status.code(), Some(expected), "{name} debug");
        assert_eq!(
            release.status.code(),
            Some(expected),
            "{name} release: {}",
            String::from_utf8_lossy(&release.stderr)
        );
        assert_eq!(debug.stdout, release.stdout, "{name} stdout differs");
        assert_eq!(debug.stderr, release.stderr, "{name} stderr differs");
    }

    fs::remove_dir_all(directory).expect("remove native array work directory");
}
