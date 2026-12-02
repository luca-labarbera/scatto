#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

//! Differential native coverage for release O5 integer range proofs.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use scatto_cranelift::{CodegenProfile, NativeExport, emit_program_object_with_profile};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{Program, Type, TypeKind, lower};
use scatto_types::check;

mod common;

struct Case {
    name: &'static str,
    source: &'static str,
    exit_code: i32,
    stderr: &'static str,
    has_proof: bool,
}

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-range-{}", std::process::id()))
}

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    lower(&checked.program.expect("checked program")).expect("MIR lowering")
}

fn run(
    program: &Program,
    work: &Path,
    runtime_archive: &Path,
    linker: &OsString,
    profile: CodegenProfile,
) -> (Option<i32>, String) {
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::new(main.id, "scatto_range_case").expect("valid export");
    let object =
        emit_program_object_with_profile(program, Some(&export), profile).expect("native object");
    let object_path = work.join("main.o");
    fs::write(&object_path, object).expect("write Scatto object");

    let harness = work.join("harness.c");
    let harness_object = work.join("harness.o");
    fs::write(
        &harness,
        "#include <stdint.h>\nextern int64_t scatto_range_case(void);\nint main(void) { int64_t v = scatto_range_case(); return v < 0 || v > 255 ? 255 : (int)v; }\n",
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
        .expect("start C compiler");
    assert!(
        compilation.status.success(),
        "harness compilation failed: {}",
        String::from_utf8_lossy(&compilation.stderr)
    );

    let executable = work.join("scatto-range-case");
    SystemLinker::new(linker)
        .link_objects(
            &[harness_object.as_path(), object_path.as_path()],
            runtime_archive,
            &executable,
        )
        .expect("link native case");
    let output = Command::new(executable)
        .output()
        .expect("execute native case");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn assert_int_return(program: &Program) {
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    assert!(matches!(
        program.types.kind(main.signature.return_type),
        TypeKind::Integer {
            bits: 64,
            signed: true
        }
    ));
    assert_eq!(main.signature.return_type, Type::Int);
}

#[test]
fn release_range_proofs_preserve_values_and_overflow_traps() {
    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create range test directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let cases = [
        Case {
            name: "constant-add-safe",
            source: "fn main() -> Int {\n    let x = 20\n    let y = x + 22\n    return y\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "constant-add-overflow",
            source: "fn main() -> Int {\n    let x = 9223372036854775807\n    let y = x + 1\n    return y\n}\n",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
        Case {
            name: "i8-boundary-safe",
            source: "fn main() -> Int {\n    let left: I8 = 120\n    let right: I8 = 7\n    let result: I8 = left + right\n    if result == 127 { return 42 }\n    return 43\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "i8-boundary-overflow",
            source: "fn main() -> Int {\n    let left: I8 = 127\n    let right: I8 = 1\n    let result: I8 = left + right\n    if result == 0 { return 42 }\n    return 43\n}\n",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
        Case {
            name: "u16-boundary-safe",
            source: "fn main() -> Int {\n    let left: U16 = 65534\n    let right: U16 = 1\n    let result: U16 = left + right\n    if result == 65535 { return 42 }\n    return 43\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "u8-boundary-overflow",
            source: "fn main() -> Int {\n    let left: U8 = 255\n    let right: U8 = 1\n    let result: U8 = left + right\n    if result == 0 { return 42 }\n    return 43\n}\n",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
        Case {
            name: "i32-boundary-safe",
            source: "fn main() -> Int {\n    let left: I32 = 2147483646\n    let right: I32 = 1\n    let result: I32 = left + right\n    if result == 2147483647 { return 42 }\n    return 43\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "i32-boundary-overflow",
            source: "fn main() -> Int {\n    let left: I32 = 2147483647\n    let right: I32 = 1\n    let result: I32 = left + right\n    if result == 0 { return 42 }\n    return 43\n}\n",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
        Case {
            name: "u32-boundary-safe",
            source: "fn main() -> Int {\n    let left: U32 = 4294967294\n    let right: U32 = 1\n    let result: U32 = left + right\n    if result == 4294967295 { return 42 }\n    return 43\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "u32-boundary-overflow",
            source: "fn main() -> Int {\n    let left: U32 = 4294967295\n    let right: U32 = 1\n    let result: U32 = left + right\n    if result == 0 { return 42 }\n    return 43\n}\n",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
        Case {
            name: "i8-subtract-safe",
            source: "fn main() -> Int {\n    let left: I8 = 100\n    let right: I8 = -27\n    let result: I8 = left - right\n    if result == 127 { return 42 }\n    return 43\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "i8-multiply-safe",
            source: "fn main() -> Int {\n    let left: I8 = 10\n    let right: I8 = 12\n    let result: I8 = left * right\n    if result == 120 { return 42 }\n    return 43\n}\n",
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "i8-multiply-overflow",
            source: "fn main() -> Int {\n    let left: I8 = 20\n    let right: I8 = 10\n    let result: I8 = left * right\n    if result == 0 { return 42 }\n    return 43\n}\n",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
        Case {
            name: "positive-seed-loop",
            source: include_str!("fixtures/native_range/positive_seed.sctt"),
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "negative-seed-loop",
            source: include_str!("fixtures/native_range/negative_seed.sctt"),
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "reversed-comparison",
            source: include_str!("fixtures/native_range/reversed_comparison.sctt"),
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "false-comparison-edge",
            source: include_str!("fixtures/native_range/false_edge.sctt"),
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "u32-guarded-safe-loop",
            source: include_str!("fixtures/native_range/u32_guarded_safe.sctt"),
            exit_code: 42,
            stderr: "",
            has_proof: true,
        },
        Case {
            name: "u32-guarded-overflow-loop",
            source: include_str!("fixtures/native_range/u32_guarded_overflow.sctt"),
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
            has_proof: false,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let case_dir = directory.join(format!("{index}-{}", case.name));
        let debug_dir = case_dir.join("debug");
        let release_dir = case_dir.join("release");
        fs::create_dir_all(&debug_dir).expect("create debug directory");
        fs::create_dir_all(&release_dir).expect("create release directory");
        let program = lower_source(case.source);
        assert_int_return(&program);

        let proofs = scatto_mir::prove_program(&program);
        if case.has_proof {
            assert!(
                !proofs.is_empty(),
                "{} safe fixed-width operation should be proved",
                case.name
            );
        } else {
            assert!(
                proofs.is_empty(),
                "{} overflow must remain checked",
                case.name
            );
        }
        scatto_mir::verify_proofs(&program, &proofs).expect("proof verification");

        let baseline = run(
            &program,
            &debug_dir,
            &runtime_archive,
            &linker,
            CodegenProfile::Debug,
        );
        let optimized = run(
            &program,
            &release_dir,
            &runtime_archive,
            &linker,
            CodegenProfile::Release,
        );
        assert_eq!(baseline.0, Some(case.exit_code), "{} reference", case.name);
        assert_eq!(optimized, baseline, "{} optimized result", case.name);
        assert_eq!(optimized.1, case.stderr, "{} trap output", case.name);
    }
}
