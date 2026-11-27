#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use scatto_cranelift::{NativeExport, emit_program_object};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{Program, Type, lower, verify};
use scatto_types::check;

struct NativeCase {
    name: &'static str,
    source: &'static str,
    exit_code: i32,
    stderr: &'static str,
}

fn work_dir() -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-mir-{}", std::process::id()))
}

fn build_runtime_archive(directory: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scatto-runtime/src/lib.rs")
        .canonicalize()
        .expect("runtime source exists");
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

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.scatto", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program).expect("verified MIR");
    program
}

fn harness_source(return_type: Type) -> &'static str {
    match return_type {
        Type::Unit => {
            "\
#include <stdint.h>
extern void scatto_case(void);
int main(void) {
    scatto_case();
    return 0;
}
"
        }
        Type::Bool => {
            "\
#include <stdint.h>
extern int8_t scatto_case(void);
int main(void) {
    return (int)scatto_case();
}
"
        }
        Type::Int => {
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
    }
}

#[test]
fn verified_mir_executes_with_checked_native_semantics() {
    let directory = work_dir();
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create native MIR work directory");
    let runtime_archive = build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let cases = [
        NativeCase {
            name: "calls-bool-unit-and-arithmetic",
            source: "\
fn is_true() -> Bool {
    return true
}
fn choose(flag: Bool) -> Int {
    if flag {
        return 42
    } else {
        return 0
    }
}
fn noop() -> Unit {
    let mut index = 0
    while index < 1 {
        index = index + 1
    }
}
fn ignore(_value: Unit) -> Int {
    return choose(is_true())
}
fn main() -> Int {
    noop()
    return ignore(())
}
",
            exit_code: 42,
            stderr: "",
        },
        NativeCase {
            name: "loops-branches-and-cross-function-call",
            source: "\
fn add(left: Int, right: Int) -> Int {
    return left + right
}
fn main() -> Int {
    let mut index = 0
    let mut total = 0
    while index < 4 {
        index = index + 1
        if index == 2 {
            continue
        }
        total = add(total, index)
    }
    return total
}
",
            exit_code: 1 + 3 + 4,
            stderr: "",
        },
        NativeCase {
            name: "short-circuit-skips-trap",
            source: "\
fn main() -> Int {
    let mut flag = false
    if flag && (1 / 0 == 0) {
        return 1
    } else {
        return 7
    }
}
",
            exit_code: 7,
            stderr: "",
        },
        NativeCase {
            name: "not-bool-equality-and-unit-equality",
            source: "\
fn unit() -> Unit {
}
fn yes() -> Bool {
    return true
}
fn main() -> Int {
    if !false && yes() == true && () == unit() {
        return 42
    } else {
        return 0
    }
}
",
            exit_code: 42,
            stderr: "",
        },
        NativeCase {
            name: "short-circuit-call-arguments",
            source: "\
fn select(left: Bool, right: Bool) -> Int {
    if left && right {
        return 1
    } else {
        return 0
    }
}
fn main() -> Int {
    return select(true && true, false || true)
}
",
            exit_code: 1,
            stderr: "",
        },
        NativeCase {
            name: "short-circuit-binary-operands",
            source: "\
fn main() -> Int {
    let mut left = false
    let mut right = true
    if (left && true) == (right || false) {
        return 1
    } else {
        return 2
    }
}
",
            exit_code: 2,
            stderr: "",
        },
        NativeCase {
            name: "negation-and-remainder",
            source: "\
fn main() -> Int {
    return -(-7) + (7 % 4)
}
",
            exit_code: 10,
            stderr: "",
        },
        NativeCase {
            name: "bool-export",
            source: "\
fn main() -> Bool {
    return 1 < 2
}
",
            exit_code: 1,
            stderr: "",
        },
        NativeCase {
            name: "unit-export",
            source: "\
fn main() -> Unit {
    let mut index = 0
    while index < 1 {
        index = index + 1
    }
}
",
            exit_code: 0,
            stderr: "",
        },
        NativeCase {
            name: "addition-overflow",
            source: "\
fn main() -> Int {
    return 9223372036854775807 + 1
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "subtraction-underflow",
            source: "\
fn main() -> Int {
    return 0 - 9223372036854775807 - 2
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "multiplication-overflow",
            source: "\
fn main() -> Int {
    return 9223372036854775807 * 2
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "negation-overflow",
            source: "\
fn main() -> Int {
    return -(-9223372036854775808)
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "division-by-zero",
            source: "\
fn main() -> Int {
    return 1 / 0
}
",
            exit_code: 70,
            stderr: "scatto trap: integer division by zero\n",
        },
        NativeCase {
            name: "minimum-integer-division",
            source: "\
fn main() -> Int {
    return -9223372036854775808 / -1
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "minimum-integer-remainder",
            source: "\
fn main() -> Int {
    return -9223372036854775808 % -1
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let case_directory = directory.join(format!("{index}-{}", case.name));
        fs::create_dir_all(&case_directory).expect("create case directory");
        let program = lower_source(case.source);
        let main = program
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("main function");
        let export = NativeExport::new(main.id, "scatto_case").expect("valid native export");
        let object = emit_program_object(&program, Some(&export)).expect("native object");
        let object_path = case_directory.join("main.o");
        fs::write(&object_path, object).expect("write native object");

        let harness = case_directory.join("harness.c");
        let harness_object = case_directory.join("harness.o");
        fs::write(&harness, harness_source(main.signature.return_type)).expect("write C harness");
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
            .expect("C harness compiler must start");
        assert!(
            compilation.status.success(),
            "{} harness compilation failed:\n{}",
            case.name,
            String::from_utf8_lossy(&compilation.stderr)
        );

        let executable = case_directory.join(case.name);
        SystemLinker::new(&linker)
            .link_objects(
                &[harness_object.as_path(), object_path.as_path()],
                &runtime_archive,
                &executable,
            )
            .expect("link native program");
        let output = Command::new(&executable)
            .output()
            .expect("execute native program");

        assert_eq!(
            output.status.code(),
            Some(case.exit_code),
            "{} exited with {:?}; stderr: {}",
            case.name,
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stdout.is_empty(),
            "{} unexpectedly wrote stdout: {}",
            case.name,
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            case.stderr,
            "{} trap diagnostic mismatch",
            case.name
        );
    }

    fs::remove_dir_all(directory).expect("remove native MIR work directory");
}
