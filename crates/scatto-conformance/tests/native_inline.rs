#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

//! Differential tests for the O4 scalar inliner.
//!
//! Every case is compiled twice through the native backend: once with the
//! reference Debug profile (no inlining) and once with the Release profile
//! (bounded scalar inlining), linked against the same runtime, executed, and
//! compared. This is the semantic guard for removing a call: results, traps and
//! stdout must stay identical.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{Program, Type, TypeKind, lower, verify};
use scatto_types::check;

mod common;

struct InlineCase {
    name: &'static str,
    source: &'static str,
    exit_code: i32,
    stderr: &'static str,
    stdout: &'static str,
}

struct RunOutput {
    exit_code: Option<i32>,
    stderr: String,
    stdout: String,
}

fn work_dir(name: &str) -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-inline-{}-{name}", std::process::id()))
}

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    program
}

fn harness_source(program: &Program, return_type: Type) -> &'static str {
    match program.types.kind(return_type) {
        TypeKind::Unit => {
            "\
#include <stdint.h>
extern void scatto_case(void);
int main(void) {
    scatto_case();
    return 0;
}
"
        }
        TypeKind::Bool => {
            "\
#include <stdint.h>
extern int8_t scatto_case(void);
int main(void) {
    return (int)scatto_case();
}
"
        }
        TypeKind::Integer {
            bits: 64,
            signed: true,
        } => {
            "\
#include <stdint.h>
extern int64_t scatto_case(void);
int main(void) {
    int64_t value = scatto_case();
    if (value < 0 || value > 255) {
        return 255;
    }
    return (int)value;
}
"
        }
        _ => panic!("native harness supports only Unit, Bool and I64 results"),
    }
}

fn run_profile(
    case: &InlineCase,
    directory: &Path,
    program: &Program,
    runtime_archive: &Path,
    linker: &OsString,
    profile: CodegenProfile,
) -> RunOutput {
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::new(main.id, "scatto_case").expect("valid native export");
    let object =
        emit_program_object_with_profile(program, Some(&export), profile).expect("native object");
    let object_path = directory.join("main.o");
    fs::write(&object_path, object).expect("write native object");

    let harness = directory.join("harness.c");
    let harness_object = directory.join("harness.o");
    fs::write(
        &harness,
        harness_source(program, main.signature.return_type),
    )
    .expect("write C harness");
    let compilation = Command::new(linker)
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg("-c")
        .arg(&harness)
        .arg("-o")
        .arg(&harness_object)
        .output()
        .expect("C harness compiler must start");
    assert!(
        compilation.status.success(),
        "{} harness compilation failed:\n{}",
        case.name,
        String::from_utf8_lossy(&compilation.stderr)
    );

    let executable = directory.join(case.name);
    SystemLinker::new(linker)
        .link_objects(
            &[harness_object.as_path(), object_path.as_path()],
            runtime_archive,
            &executable,
        )
        .expect("link native program");
    let output = Command::new(&executable)
        .output()
        .expect("execute native program");
    RunOutput {
        exit_code: output.status.code(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    }
}

#[test]
fn scalar_inlining_preserves_observable_behavior() {
    let directory = work_dir("semantics");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create inline work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));

    let cases = [
        InlineCase {
            name: "loop-call-and-spilled-tail",
            // `total` and `index` are live across the call, so the cut must
            // spill them into fresh locals before re-entering the tail.
            source: "\
fn add(left: Int, right: Int) -> Int {
    return left + right
}
fn main() -> Int {
    let mut index = 0
    let mut total = 0
    while index < 10 {
        index = index + 1
        total = total + add(index, 1)
    }
    return total
}
",
            exit_code: 65,
            stderr: "",
            stdout: "",
        },
        InlineCase {
            name: "multiple-returns-and-branch-result",
            source: "\
fn choose(flag: Bool) -> Int {
    if flag {
        return 40
    } else {
        return 2
    }
}
fn main() -> Int {
    if choose(true) + choose(false) == 42 {
        return 42
    } else {
        return 0
    }
}
",
            exit_code: 42,
            stderr: "",
            stdout: "",
        },
        InlineCase {
            name: "callee-with-loop-and-remainder",
            source: "\
fn digits(value: Int) -> Int {
    let mut n = value
    let mut total = 0
    while n > 0 {
        total = total + n % 10
        n = n / 10
    }
    return total
}
fn main() -> Int {
    return digits(99996)
}
",
            exit_code: 42,
            stderr: "",
            stdout: "",
        },
        InlineCase {
            name: "callee-trap-division-by-zero",
            source: "\
fn divide(value: Int, by: Int) -> Int {
    return value / by
}
fn main() -> Int {
    return divide(42, 0)
}
",
            exit_code: 70,
            stderr: "scatto trap: integer division by zero\n",
            stdout: "",
        },
        InlineCase {
            name: "callee-trap-overflow",
            source: "\
fn bump(value: Int) -> Int {
    return value + 1
}
fn main() -> Int {
    return bump(9223372036854775807)
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            stdout: "",
        },
        InlineCase {
            name: "recursive-callee-stays-out-of-line",
            source: "\
fn factorial(value: Int) -> Int {
    if value <= 1 {
        return 1
    }
    return value * factorial(value - 1)
}
fn main() -> Int {
    return factorial(5)
}
",
            exit_code: 120,
            stderr: "",
            stdout: "",
        },
        InlineCase {
            name: "nested-call-callee-stays-out-of-line",
            source: "\
fn twice(value: Int) -> Int {
    return value * 2
}
fn four(value: Int) -> Int {
    return twice(twice(value))
}
fn main() -> Int {
    return four(10) + 2
}
",
            exit_code: 42,
            stderr: "",
            stdout: "",
        },
        InlineCase {
            name: "float-callee",
            source: "\
fn scale(value: Float) -> Float {
    return value * 2.5
}
fn main() -> Int {
    if scale(16.0) == 40.0 {
        return 42
    } else {
        return 0
    }
}
",
            exit_code: 42,
            stderr: "",
            stdout: "",
        },
        InlineCase {
            name: "bool-callee-and-console-output",
            source: "\
import std.io

fn positive(value: Int) -> Bool {
    return value > 0
}
fn main() -> Unit effects [Console] {
    if positive(41) {
        io.print_int(42)
    }
}
",
            exit_code: 0,
            stderr: "",
            stdout: "42\n",
        },
        InlineCase {
            name: "two-calls-in-one-block",
            source: "\
fn inc(value: Int) -> Int {
    return value + 1
}
fn main() -> Int {
    return inc(inc(40))
}
",
            exit_code: 42,
            stderr: "",
            stdout: "",
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let case_directory = directory.join(format!("{index}-{}", case.name));
        let debug_directory = case_directory.join("debug");
        let release_directory = case_directory.join("release");
        fs::create_dir_all(&debug_directory).expect("create debug directory");
        fs::create_dir_all(&release_directory).expect("create release directory");
        let program = lower_source(case.source);

        let baseline = run_profile(
            case,
            &debug_directory,
            &program,
            &runtime_archive,
            &linker,
            CodegenProfile::Debug,
        );
        let optimized = run_profile(
            case,
            &release_directory,
            &program,
            &runtime_archive,
            &linker,
            CodegenProfile::Release,
        );

        assert_eq!(
            baseline.exit_code,
            Some(case.exit_code),
            "{} reference exit code; stderr: {}",
            case.name,
            baseline.stderr
        );
        assert_eq!(
            optimized.exit_code, baseline.exit_code,
            "{} optimized exit code diverged; stderr: {}",
            case.name, optimized.stderr
        );
        assert_eq!(
            optimized.stderr, baseline.stderr,
            "{} optimized stderr diverged",
            case.name
        );
        assert_eq!(
            optimized.stdout, baseline.stdout,
            "{} optimized stdout diverged",
            case.name
        );
        assert_eq!(
            optimized.stdout, case.stdout,
            "{} expected stdout",
            case.name
        );
        assert_eq!(
            optimized.stderr, case.stderr,
            "{} expected stderr",
            case.name
        );
    }
}
