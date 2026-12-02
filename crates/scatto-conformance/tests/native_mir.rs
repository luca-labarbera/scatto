#![cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use scatto_cranelift::{
    CodegenProfile, NativeExport, emit_program_object, emit_program_object_with_profile,
};
use scatto_hir::{ModuleSource, analyze};
use scatto_link::SystemLinker;
use scatto_mir::{Program, Type, TypeKind, lower, verify};
use scatto_types::check;

mod common;

struct NativeCase {
    name: &'static str,
    source: &'static str,
    exit_code: i32,
    stderr: &'static str,
}

fn work_dir_for(name: &str) -> PathBuf {
    let root = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    root.join(format!("native-mir-{}-{name}", std::process::id()))
}

fn lower_source(source: &str) -> Program {
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = lower(&checked.program.expect("checked program")).expect("MIR lowering");
    verify(&program)
        .unwrap_or_else(|error| panic!("verified MIR for source {source:?}: {error:?}"));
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

#[test]
fn verified_mir_executes_with_checked_native_semantics() {
    let directory = work_dir_for("core");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create native MIR work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let cases = [
        NativeCase {
            name: "map-contains-key-gc-managed",
            source: "\
import std.map as map
fn main() -> Int {
    let empty = map.empty<String, String>()
    let filled = map.insert(empty, \"present\", \"value\")
    if map.contains_key(filled, \"present\") && !map.contains_key(filled, \"missing\") {
        return 42
    }
    return 0
}
",
            exit_code: 42,
            stderr: "",
        },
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
            name: "array-is-empty-on-empty-and-populated-values",
            source: "\
import std.array
fn main() -> Int {
    let empty = array.empty<String>()
    let occupied = array.push(empty, \"value\")
    if array.is_empty<String>(empty) && !array.is_empty(occupied) {
        return 7
    }
    return 0
}
",
            exit_code: 7,
            stderr: "",
        },
        NativeCase {
            name: "array-iteration-order-continue-break-and-snapshot",
            source: "\
import std.array as array
fn main() -> Int {
    let first = array.empty<Int>()
    let second = array.push(first, 1)
    let third = array.push(second, 2)
    let original = array.push(third, 3)
    let mut values = original
    let mut total = 0
    for value in values {
        values = array.empty<Int>()
        if value == 1 {
            continue
        }
        total = total + value
        if value == 3 {
            break
        }
    }
    return total + array.len(values)
}
",
            exit_code: 5,
            stderr: "",
        },
        NativeCase {
            name: "empty-array-iteration",
            source: "\
import std.array as array
fn main() -> Int {
    let values = array.empty<Int>()
    for value in values {
        return value
    }
    return 17
}
",
            exit_code: 17,
            stderr: "",
        },
        NativeCase {
            name: "array-iteration-constant-break-only-body",
            source: "\
import std.array as array
fn main() -> Int {
    let first = array.empty<Int>()
    let second = array.push(first, 9)
    let values = array.push(second, 20)
    let mut total = 0
    for value in values {
        if true {
            total = value
            break
        }
    }
    return total
}
",
            exit_code: 9,
            stderr: "",
        },
        NativeCase {
            name: "array-iteration-gc-managed-elements",
            source: "\
import std.array as array
import std.text as text

fn main() -> Int {
    let first = array.empty<String>()
    let second = array.push(first, \"a\")
    let third = array.push(second, \"bb\")
    let values = array.push(third, \"ccc\")
    let mut total = 0
    for value in values {
        total = total + text.char_count(value)
    }
    return total
}
",
            exit_code: 6,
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
        NativeCase {
            name: "m2-struct-copy-and-return",
            source: "\
struct Pair {
    left: Int,
    right: Int,
}
fn make(value: Int) -> Pair {
    return Pair { left: value, right: value + 1 }
}
fn main() -> Int {
    let pair = make(20)
    let copy = pair
    return copy.left + copy.right - 1
}
",
            exit_code: 40,
            stderr: "",
        },
        NativeCase {
            name: "m2-enum-and-option-match",
            source: "\
enum Choice {
    Value(Int),
    Empty,
}
fn choose(input: Option<Int>) -> Int {
    return match input {
        Some(value) => value,
        None => 0,
    }
}
fn score(choice: Choice) -> Int {
    return match choice {
        Choice.Value(value) => value,
        Choice.Empty => -1,
    }
}
fn main() -> Int {
    return choose(Some(40)) + score(Choice.Value(2))
}
",
            exit_code: 42,
            stderr: "",
        },
        NativeCase {
            name: "m2-result-propagation",
            source: "\
enum Failure {
    Bad,
}
fn twice(value: Result<Int, Failure>) -> Result<Int, Failure> {
    let number = value?
    return Ok(number * 2)
}
fn main() -> Int {
    return match twice(Ok(21)) {
        Ok(value) => value,
        Err(_) => 0,
    }
}
",
            exit_code: 42,
            stderr: "",
        },
        NativeCase {
            name: "m2-result-propagation-error-edge",
            source: "\
enum Failure {
    Code(U8),
}
fn twice(value: Result<I32, Failure>) -> Result<I32, Failure> {
    let number = value?
    return Ok(number * 2)
}
fn score(value: Result<I32, Failure>) -> Int {
    return match value {
        Ok(_) => 0,
        Err(Failure.Code(code)) => match code {
            7 => 42,
            _ => 0,
        },
    }
}
fn main() -> Int {
    return score(twice(Err(Failure.Code(7))))
}
",
            exit_code: 42,
            stderr: "",
        },
        NativeCase {
            name: "m2-numeric-checked-success",
            source: "\
import std.num

fn main() -> Int {
    return match num.checked_add(20, 22) {
        Ok(value) => value,
        Err(_) => 0,
    }
}
",
            exit_code: 42,
            stderr: "",
        },
        NativeCase {
            name: "m2-numeric-overflow-results",
            source: "\
import std.num

fn score(value: Result<Int, NumericError>) -> Int {
    return match value {
        Ok(result) => result,
        Err(NumericError.Overflow) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int {
    let add = score(num.checked_add(9223372036854775807, 1))
    let sub = score(num.checked_sub(-9223372036854775808, 1))
    let mul = score(num.checked_mul(9223372036854775807, 2))
    if add == 1 && sub == 1 && mul == 1 {
        return 1
    } else {
        return 0
    }
}
",
            exit_code: 1,
            stderr: "",
        },
        NativeCase {
            name: "m2-numeric-division-results",
            source: "\
import std.num

fn score(value: Result<Int, NumericError>) -> Int {
    return match value {
        Ok(result) => result,
        Err(NumericError.DivisionByZero) => 1,
        Err(NumericError.Overflow) => 2,
        Err(_) => 0,
    }
}

fn main() -> Int {
    let zero = score(num.checked_div(1, 0))
    let overflow = score(num.checked_div(-9223372036854775808, -1))
    if zero == 1 && overflow == 2 {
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
            name: "m2-numeric-to-i32-results",
            source: "\
import std.num

fn score(value: Result<I32, NumericError>) -> Int {
    return match value {
        Ok(result) => 42,
        Err(NumericError.OutOfRange) => 1,
        Err(_) => 0,
    }
}

fn main() -> Int {
    let success = score(num.to_i32(42))
    let high = score(num.to_i32(2147483648))
    let low = score(num.to_i32(-2147483649))
    if success == 42 && high == 1 && low == 1 {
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
            name: "m2-fixed-width-boundaries",
            source: "\
fn main() -> Int {
    let a: I8 = -128
    let b: I16 = -32768
    let c: I32 = -2147483648
    let d: I64 = -9223372036854775808
    let e: U8 = 255
    let f: U16 = 65535
    let g: U32 = 4294967295
    let h: U64 = 18446744073709551615
    if a < 0 && b < 0 && c < 0 && d < 0 && e > 0 && f > 0 && g > 0 && h > 0 {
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
            name: "m2-fixed-width-cross-function-abi",
            source: "\
fn negate_i8(value: I8) -> I8 {
    return -value
}
fn bump_i16(value: I16) -> I16 {
    return value + 1
}
fn bump_u8(value: U8) -> U8 {
    return value + 1
}
fn bump_u16(value: U16) -> U16 {
    return value + 1
}
fn bump_u32(value: U32) -> U32 {
    return value + 1
}
fn bump_u64(value: U64) -> U64 {
    return value + 1
}
fn half_f32(value: F32) -> F32 {
    return value * 0.5
}
fn double_f64(value: F64) -> F64 {
    return value * 2.0
}
fn main() -> Int {
    if negate_i8(-21) == 21 && bump_i16(41) == 42 && bump_u8(41) == 42 && bump_u16(41) == 42 && bump_u32(41) == 42 && bump_u64(41) == 42 && half_f32(84.0) == 42.0 && double_f64(21.0) == 42.0 {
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
            name: "m2-unsigned-byte-overflow",
            source: "\
fn main() -> Int {
    let value: U8 = 255
    let next = value + 1
    if next == 0 {
        return 1
    } else {
        return 2
    }
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "m2-signed-byte-underflow",
            source: "\
fn main() -> Int {
    let value: I8 = -128
    let next = value - 1
    if next == 0 {
        return 1
    } else {
        return 2
    }
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "m2-fixed-width-division-traps",
            source: "\
fn main() -> Int {
    let value: I32 = -2147483648
    let result = value / -1
    if result == 0 {
        return 1
    } else {
        return 2
    }
}
",
            exit_code: 70,
            stderr: "scatto trap: integer overflow\n",
        },
        NativeCase {
            name: "m2-float-ieee",
            source: "\
fn half(value: F32) -> F32 {
    return value * 0.5
}
fn main() -> Bool {
    let nan = 0.0 / 0.0
    return half(84.0) == 42.0 && nan != nan
}
",
            exit_code: 1,
            stderr: "",
        },
        NativeCase {
            name: "m2-structural-equality",
            source: "\
struct Pair {
    left: Int,
    right: Bool,
}
enum Choice {
    Value(Int),
    Empty,
}
fn same(left: Choice, right: Choice) -> Bool {
    return left == right
}
fn main() -> Bool {
    let a = Pair { left: 42, right: true }
    let b = Pair { left: 42, right: true }
    return a == b && same(Choice.Value(7), Choice.Value(7))
}
",
            exit_code: 1,
            stderr: "",
        },
        NativeCase {
            name: "m2-multi-field-enum-payload",
            source: "\
enum Mixed {
    Data(U8, U64, U16),
    Empty,
}
fn first(value: Mixed) -> U8 {
    return match value {
        Mixed.Data(field, _, _) => field,
        Mixed.Empty => 0,
    }
}
fn second(value: Mixed) -> U64 {
    return match value {
        Mixed.Data(_, field, _) => field,
        Mixed.Empty => 0,
    }
}
fn third(value: Mixed) -> U16 {
    return match value {
        Mixed.Data(_, _, field) => field,
        Mixed.Empty => 0,
    }
}
fn main() -> Int {
    let value = Mixed.Data(0, 40, 2)
    if first(value) == 0 && second(value) == 40 && third(value) == 2 {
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
            name: "m2-literal-bool-and-tuple-patterns",
            source: "\
fn score(flag: Bool, code: I32) -> Int {
    return match (flag, code) {
        (true, 7) => 42,
        (_, _) => 0,
    }
}
fn main() -> Int {
    return score(true, 7)
}
",
            exit_code: 42,
            stderr: "",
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
        fs::write(
            &harness,
            harness_source(&program, main.signature.return_type),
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
        let mut command = Command::new(&executable);
        if case.name.starts_with("array-iteration-gc-")
            || case.name.starts_with("map-contains-key-gc-")
        {
            command.env("SCATTO_GC_STRESS", "1");
        }
        let output = command.output().expect("execute native program");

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

#[test]
fn async_process_entry_runs_lazy_nested_and_aggregate_tasks() {
    let directory = work_dir_for("tasks");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create async native work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let cases = [
        (
            "nested-lazy",
            "\
import std.io

async fn delayed(value: Int) -> Int effects [Console] {
    io.print_int(value)
    return value + 1
}

async fn nested(value: Int) -> Int effects [Console, Task] {
    let inner = delayed(value)
    return await inner
}

async fn main() -> Unit effects [Console, Task] {
    let task = nested(40)
    io.print_int(1)
    let value = await task
    io.print_int(value)
}
",
            "1\n40\n41\n",
            false,
        ),
        (
            "aggregate-result",
            "\
import std.io

struct Pair {
    left: Int,
    right: Int,
}

async fn make(left: Int, right: Int) -> Pair {
    return Pair { left: left, right: right }
}

async fn main() -> Unit effects [Console, Task] {
    let task = make(20, 22)
    let pair = await task
    io.print_int(pair.left + pair.right)
}
",
            "42\n",
            false,
        ),
        (
            "two-awaits",
            "\
import std.io

async fn delayed_add(value: Int) -> Int {
    return value + 2
}

async fn main() -> Unit effects [Console, Task] {
    let first = delayed_add(20)
    let value = await first
    let second = delayed_add(value)
    let result = await second
    io.print_int(result)
}
",
            "24\n",
            false,
        ),
        (
            "nested-aggregate",
            "\
import std.io

struct Inner {
    value: Int,
}

struct Outer {
    inner: Inner,
}

async fn make() -> Outer {
    return Outer { inner: Inner { value: 42 } }
}

async fn main() -> Unit effects [Console, Task] {
    let task = make()
    let outer = await task
    io.print_int(outer.inner.value)
}
",
            "42\n",
            false,
        ),
        (
            "nested-aggregate-task-result-gc-stress",
            "\
import std.array as array
import std.io

struct Payload {
    label: String,
    values: Array<String>,
}

enum Outcome {
    Pending,
    Ready(Payload),
}

fn show_payload(payload: Payload) -> Unit effects [Console] {
    io.print(payload.label)
    for value in payload.values {
        io.print(value)
    }
}

async fn make_payload() -> Outcome {
    let first = array.push(array.empty<String>(), \"alpha\")
    let values = array.push(first, \"beta\")
    return Outcome.Ready(Payload { label: \"retained\", values: values })
}

async fn main() -> Unit effects [Console, Task] {
    let pending = make_payload()
    let result = await pending
    let mut index = 0
    while index < 24 {
        let discarded = array.push(array.empty<String>(), \"temporary\")
        index = index + array.len(discarded)
    }
    let _printed = match result {
        Outcome.Pending => io.print(\"pending\"),
        Outcome.Ready(payload) => show_payload(payload),
    }
}
",
            "retained\nalpha\nbeta\n",
            true,
        ),
        (
            "managed-capture",
            "\
import std.io

async fn identity(value: String) -> String {
    return value
}

async fn main() -> Unit effects [Console, Task] {
    let task = identity(\"rooted\")
    let value = await task
    io.print(value)
}
",
            "rooted\n",
            true,
        ),
        (
            "managed-local-across-await",
            "\
import std.io

async fn identity(value: String) -> String {
    return value
}

async fn main() -> Unit effects [Console, Task] {
    let prefix = \"rooted\"
    let task = identity(\"value\")
    let value = await task
    io.print(prefix)
    io.print(value)
}
",
            "rooted\nvalue\n",
            true,
        ),
        (
            "join2-success",
            "\
import std.io
import std.task

async fn one() -> Int {
    return 20
}

async fn two() -> Int {
    return 22
}

async fn main() -> Unit effects [Console, Task] {
    let first = one()
    let second = two()
    let joined = await task.join2(first, second)
    let _printed = match joined {
        Ok(pair) => io.print_int(pair.0 + pair.1),
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(0),
            TaskError.Timeout => io.print_int(1),
            TaskError.InvalidTimeout => io.print_int(2),
            TaskError.Limit => io.print_int(3),
        },
    }
}
",
            "42\n",
            false,
        ),
        (
            "timeout-zero-does-not-start-child",
            "\
import std.io
import std.task

async fn work() -> Int effects [Console] {
    io.print_int(99)
    return 99
}

async fn main() -> Unit effects [Console, Task] {
    let pending = work()
    let result = await task.timeout(pending, 0)
    let _printed = match result {
        Ok(value) => io.print_int(value),
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(0),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(2),
            TaskError.Limit => io.print_int(3),
        },
    }
}
",
            "7\n",
            false,
        ),
        (
            "timeout-positive-completes",
            "\
import std.io
import std.task

async fn work() -> Int effects [Console] {
    io.print_int(99)
    return 99
}

async fn main() -> Unit effects [Console, Task] {
    let pending = work()
    let result = await task.timeout(pending, 1000)
    let _printed = match result {
        Ok(value) => io.print_int(value),
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(0),
            TaskError.Timeout => io.print_int(1),
            TaskError.InvalidTimeout => io.print_int(2),
            TaskError.Limit => io.print_int(3),
        },
    }
}
",
            "99\n99\n",
            false,
        ),
        (
            "try-join2-application-error",
            "\
import std.io
import std.task

async fn good() -> Result<Int, FsError> {
    return Ok(20)
}

async fn bad() -> Result<Int, FsError> {
    return Err(FsError.IO)
}

async fn main() -> Unit effects [Console, Task] {
    let first = good()
    let second = bad()
    let joined = await task.try_join2(first, second)
    let _printed = match joined {
        Ok(result) => match result {
            Ok(pair) => io.print_int(pair.0 + pair.1),
            Err(error) => match error {
                FsError.NotFound => io.print_int(0),
                FsError.Denied => io.print_int(1),
                FsError.Limit => io.print_int(2),
                FsError.InvalidPath => io.print_int(3),
                FsError.IO => io.print_int(5),
            },
        },
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(6),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(8),
            TaskError.Limit => io.print_int(9),
        },
    }
}
",
            "5\n",
            false,
        ),
        (
            "try-join2-first-error-wins",
            "\
import std.io
import std.task

async fn bad() -> Result<Int, FsError> {
    return Err(FsError.IO)
}

async fn slow() -> Result<Int, FsError> {
    let mut index = 0
    while index < 1000000000 {
        index = index + 1
    }
    return Ok(index)
}

async fn main() -> Unit effects [Console, Task] {
    let first = bad()
    let second = slow()
    let joined = await task.try_join2(first, second)
    let _printed = match joined {
        Ok(result) => match result {
            Ok(pair) => io.print_int(pair.0 + pair.1),
            Err(error) => match error {
                FsError.NotFound => io.print_int(0),
                FsError.Denied => io.print_int(1),
                FsError.Limit => io.print_int(2),
                FsError.InvalidPath => io.print_int(3),
                FsError.IO => io.print_int(5),
            },
        },
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(6),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(8),
            TaskError.Limit => io.print_int(9),
        },
    }
}
",
            "5\n",
            false,
        ),
        (
            "try-join2-sibling-already-ready",
            "\
import std.io
import std.task

async fn good_inner() -> Result<Int, FsError> {
    return Ok(20)
}

async fn delayed_bad() -> Result<Int, FsError> effects [Task] {
    let nested = good_inner()
    let value = await nested
    let _seen = match value {
        Ok(item) => item,
        Err(_) => 0,
    }
    return Err(FsError.IO)
}

async fn good() -> Result<Int, FsError> {
    return Ok(22)
}

async fn main() -> Unit effects [Console, Task] {
    let first = delayed_bad()
    let second = good()
    let joined = await task.try_join2(first, second)
    let _printed = match joined {
        Ok(result) => match result {
            Ok(pair) => io.print_int(pair.0 + pair.1),
            Err(error) => match error {
                FsError.NotFound => io.print_int(0),
                FsError.Denied => io.print_int(1),
                FsError.Limit => io.print_int(2),
                FsError.InvalidPath => io.print_int(3),
                FsError.IO => io.print_int(5),
            },
        },
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(6),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(8),
            TaskError.Limit => io.print_int(9),
        },
    }
}
",
            "5\n",
            false,
        ),
        (
            "timeout-positive-expires",
            "\
import std.io
import std.task

async fn spin() -> Int {
    let mut index = 0
    while index < 1000000000 {
        index = index + 1
    }
    return index
}

async fn main() -> Unit effects [Console, Task] {
    let pending = spin()
    let result = await task.timeout(pending, 1)
    let _printed = match result {
        Ok(value) => io.print_int(value),
        Err(error) => match error {
            TaskError.Cancelled => io.print_int(6),
            TaskError.Timeout => io.print_int(7),
            TaskError.InvalidTimeout => io.print_int(8),
            TaskError.Limit => io.print_int(9),
        },
    }
}
",
            "7\n",
            false,
        ),
        (
            "budget-loop",
            "\
import std.io

async fn main() -> Unit effects [Console] {
    let mut index = 0
    let mut total = 0
    while index < 300 {
        index = index + 1
        total = total + index
    }
    io.print_int(total)
}
",
            "45150\n",
            false,
        ),
        (
            "async-array-await-continue",
            "\
import std.array as array
import std.io

async fn identity(value: Int) -> Int {
    return value
}

async fn main() -> Unit effects [Console, Task] {
    let first = array.empty<Int>()
    let second = array.push(first, 1)
    let third = array.push(second, 2)
    let values = array.push(third, 3)
    let mut total = 0
    for value in values {
        let pending = identity(value)
        let resolved = await pending
        if resolved == 2 {
            continue
        }
        total = total + resolved
    }
    io.print_int(total)
}
",
            "4\n",
            false,
        ),
        (
            "array-iteration-gc-managed-elements",
            "\
import std.array as array
import std.io
import std.text as text

async fn identity(value: String) -> String {
    return value
}

async fn main() -> Unit effects [Console, Task] {
    let first = array.empty<String>()
    let second = array.push(first, \"a\")
    let third = array.push(second, \"bb\")
    let values = array.push(third, \"ccc\")
    let mut total = 0
    for value in values {
        let pending = identity(value)
        let resolved = await pending
        total = total + text.char_count(resolved)
    }
    io.print_int(total)
}
",
            "6\n",
            true,
        ),
    ];

    for (name, source, expected_stdout, gc_stress) in cases {
        let case_directory = directory.join(name);
        fs::create_dir_all(&case_directory).expect("create async case directory");
        let program = lower_source(source);
        let main = program
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("async main function");
        assert!(main.is_async, "{name}: main must remain async in MIR");
        let has_checkpoint = main
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, scatto_mir::Terminator::Checkpoint { .. }));
        assert_eq!(
            has_checkpoint,
            name == "budget-loop"
                || name == "async-array-await-continue"
                || name == "array-iteration-gc-managed-elements"
                || name == "nested-aggregate-task-result-gc-stress",
            "{name}: unexpected checkpoint presence"
        );
        let frame = main
            .async_frame
            .as_ref()
            .expect("async main must have frame metadata");
        assert!(
            frame.size >= 16 && frame.align >= 8,
            "{name}: async main must include the hidden frame header"
        );
        let export = NativeExport::process_main(main.id);
        let object = emit_program_object(&program, Some(&export)).expect("native async object");
        let object_path = case_directory.join("main.o");
        fs::write(&object_path, object).expect("write native async object");
        let executable = case_directory.join(name);
        SystemLinker::new(&linker)
            .link(&object_path, &runtime_archive, &executable)
            .expect("link async native program");

        let mut command = Command::new(&executable);
        if gc_stress {
            command.env("SCATTO_GC_STRESS", "1");
        }
        let output = command.output().expect("execute async native program");
        assert_eq!(
            output.status.code(),
            Some(0),
            "{name} exited with {:?}; stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            expected_stdout,
            "{name} stdout mismatch"
        );
        assert!(
            output.stderr.is_empty(),
            "{name} wrote stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fs::remove_dir_all(directory).expect("remove async native work directory");
}

#[test]
fn async_process_entry_passes_zeroed_verified_frame() {
    let directory = work_dir_for("async-frame-probe");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create async frame probe directory");

    let program = lower_source("async fn main() -> Unit {}\n");
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("async main function");
    let frame = main
        .async_frame
        .as_ref()
        .expect("async main must have frame metadata");
    assert!(frame.size >= 16);
    assert!(frame.align >= 8);

    let export = NativeExport::process_main(main.id);
    let object = emit_program_object(&program, Some(&export)).expect("native async object");
    let object_path = directory.join("main.o");
    fs::write(&object_path, object).expect("write async frame probe object");

    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/async_main_frame_probe.c");
    let probe_object = directory.join("probe.o");
    let compile = Command::new(&linker)
        .args(["-std=c11", "-O2", "-c"])
        .arg(&fixture)
        .arg("-o")
        .arg(&probe_object)
        .output()
        .expect("compile async frame probe");
    assert!(
        compile.status.success(),
        "probe compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let executable = directory.join("async-frame-probe");
    let link = link_probe(
        &linker,
        &executable,
        &[object_path.as_path(), probe_object.as_path()],
    );
    assert!(
        link.status.success(),
        "probe link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );

    let run = Command::new(&executable)
        .output()
        .expect("execute async frame probe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "probe failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.stdout.is_empty());
    assert!(run.stderr.is_empty());
    fs::remove_dir_all(directory).expect("remove async frame probe directory");
}

#[test]
fn async_checkpoint_yields_and_resumes_before_the_loop_condition() {
    run_async_checkpoint_probe("async-checkpoint-probe", "async_checkpoint_probe.c");
}

#[test]
fn async_checkpoint_cancellation_returns_the_terminal_status() {
    run_async_checkpoint_probe(
        "async-checkpoint-cancel-probe",
        "async_checkpoint_cancel_probe.c",
    );
}

#[test]
fn async_checkpoint_cancellation_closes_live_resources_once() {
    run_async_checkpoint_probe_with_source(
        "async-checkpoint-cleanup-cancel-probe",
        "async_checkpoint_cleanup_cancel_probe.c",
        "\
import std.fs

async fn consume() -> Result<Unit, FsError> effects [FileRead] {
    using _file = fs.open(\"input.txt\")?
    let mut active = true
    while active {
        active = false
    }
    return Ok(())
}

async fn main() -> Unit effects [FileRead, Task] {
    let task = consume()
    let result = await task
    let _ = match result {
        Ok(_) => (),
        Err(_) => (),
    }
}
",
    );
}

fn run_async_checkpoint_probe(name: &str, fixture_name: &str) {
    run_async_checkpoint_probe_with_source(
        name,
        fixture_name,
        "\
async fn main() -> Unit {
    let mut active = true
    while active {
        active = false
    }
}
",
    );
}

fn run_async_checkpoint_probe_with_source(name: &str, fixture_name: &str, source: &str) {
    let directory = work_dir_for(name);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create async checkpoint probe directory");

    let program = lower_source(source);
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("async main function");
    let export = NativeExport::process_main(main.id);
    let object = emit_program_object(&program, Some(&export)).expect("native async object");
    let object_path = directory.join("main.o");
    fs::write(&object_path, object).expect("write async checkpoint probe object");

    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture_name);
    let probe_object = directory.join("probe.o");
    let compile = Command::new(&linker)
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(&fixture)
        .arg("-o")
        .arg(&probe_object)
        .output()
        .expect("compile async checkpoint probe");
    assert!(
        compile.status.success(),
        "probe compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let executable = directory.join("async-checkpoint-probe");
    let link = link_probe(
        &linker,
        &executable,
        &[object_path.as_path(), probe_object.as_path()],
    );
    assert!(
        link.status.success(),
        "probe link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );

    let run = Command::new(&executable)
        .output()
        .expect("execute async checkpoint probe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "probe failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.stdout.is_empty());
    assert!(run.stderr.is_empty());
    fs::remove_dir_all(directory).expect("remove async checkpoint probe directory");
}

fn link_probe(linker: &std::ffi::OsStr, executable: &Path, objects: &[&Path]) -> Output {
    let mut command = Command::new(linker);
    #[cfg(target_os = "macos")]
    command.arg("-Wl,-dead_strip");
    #[cfg(target_os = "linux")]
    command.arg("-Wl,--gc-sections");
    command
        .arg("-o")
        .arg(executable)
        .args(objects)
        .output()
        .expect("link native probe")
}

#[test]
fn yield_status_requeues_across_the_c_abi() {
    let directory = work_dir_for("yield-status-probe");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create yield status probe directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/yield_status_probe.c");
    let probe_object = directory.join("probe.o");
    let compile = Command::new(&linker)
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(&fixture)
        .arg("-o")
        .arg(&probe_object)
        .output()
        .expect("compile yield status probe");
    assert!(
        compile.status.success(),
        "probe compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let executable = directory.join("yield-status-probe");
    SystemLinker::new(&linker)
        .link(&probe_object, &runtime_archive, &executable)
        .expect("link yield status probe");
    let run = Command::new(&executable)
        .output()
        .expect("execute yield status probe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "probe failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.stdout.is_empty());
    assert!(run.stderr.is_empty());
    fs::remove_dir_all(directory).expect("remove yield status probe directory");
}

#[test]
fn await_into_hands_a_child_result_to_the_parent_frame_across_the_c_abi() {
    let directory = work_dir_for("await-into-probe");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create await-into probe directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/await_into_probe.c");
    let probe_object = directory.join("probe.o");
    let compile = Command::new(&linker)
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(&fixture)
        .arg("-o")
        .arg(&probe_object)
        .output()
        .expect("compile await-into probe");
    assert!(
        compile.status.success(),
        "probe compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let executable = directory.join("await-into-probe");
    SystemLinker::new(&linker)
        .link(&probe_object, &runtime_archive, &executable)
        .expect("link await-into probe");
    let run = Command::new(&executable)
        .output()
        .expect("execute await-into probe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "probe failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.stdout.is_empty());
    assert!(run.stderr.is_empty());
    fs::remove_dir_all(directory).expect("remove await-into probe directory");
}

#[test]
#[ignore = "run explicitly with --release --ignored --nocapture"]
fn p1_yield_dispatch_microbenchmark() {
    let directory = work_dir_for("yield-benchmark-probe");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create yield benchmark probe directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/yield_benchmark_probe.c");
    let probe_object = directory.join("probe.o");
    let compile = Command::new(&linker)
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-c"])
        .arg(&fixture)
        .arg("-o")
        .arg(&probe_object)
        .output()
        .expect("compile yield benchmark probe");
    assert!(
        compile.status.success(),
        "benchmark probe compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let executable = directory.join("yield-benchmark-probe");
    SystemLinker::new(&linker)
        .link(&probe_object, &runtime_archive, &executable)
        .expect("link yield benchmark probe");
    let run = Command::new(&executable)
        .output()
        .expect("execute yield benchmark probe");
    assert_eq!(
        run.status.code(),
        Some(0),
        "benchmark probe failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.stderr.is_empty());
    print!("{}", String::from_utf8_lossy(&run.stdout));
    fs::remove_dir_all(directory).expect("remove yield benchmark probe directory");
}

#[test]
fn http_example_lowers_and_emits_an_object() {
    let source =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/http.sctt"))
            .expect("read http example");
    let program = lower_source(&source);
    let object = emit_program_object(&program, None).expect("emit http object");
    assert!(!object.is_empty());
}

#[test]
fn release_map_update_keeps_unique_and_aliased_values_correct() {
    let directory = work_dir_for("map-unique-release");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("create map update work directory");
    let runtime_archive = common::build_runtime_archive(&directory);
    let linker = env::var_os("CC").unwrap_or_else(|| OsString::from("cc"));
    let source = "\
import std.map as map

fn main() -> Int {
    let mut unique = map.empty<Int, Int>()
    unique = map.insert(unique, 7, 1)
    unique = map.insert(unique, 7, 9)
    let unique_value = match map.get(unique, 7) {
        Some(value) => value,
        None => 0,
    }

    let mut aliased = map.empty<Int, Int>()
    aliased = map.insert(aliased, 7, 1)
    let before = aliased
    aliased = map.insert(aliased, 7, 9)
    let old_value = match map.get(before, 7) {
        Some(value) => value,
        None => 0,
    }
    let new_value = match map.get(aliased, 7) {
        Some(value) => value,
        None => 0,
    }

    let mut continuing = map.empty<Int, Int>()
    continuing = map.insert(continuing, 1, 1)
    let snapshot = map.insert(continuing, 2, 2)
    continuing = map.insert(continuing, 1, 3)
    let snapshot_value = match map.get(snapshot, 1) {
        Some(value) => value,
        None => 0,
    }
    if unique_value == 9 && old_value == 1 && new_value == 9 && snapshot_value == 1 {
        return 42
    }
    return 0
}
";
    let program = lower_source(source);
    let main = program
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main function");
    let export = NativeExport::new(main.id, "scatto_case").expect("valid native export");
    let object = emit_program_object_with_profile(&program, Some(&export), CodegenProfile::Release)
        .expect("optimized native object");
    let object_path = directory.join("main.o");
    fs::write(&object_path, object).expect("write native object");
    let harness = directory.join("harness.c");
    let harness_object = directory.join("harness.o");
    fs::write(
        &harness,
        harness_source(&program, main.signature.return_type),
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
        .expect("C harness compiler must start");
    assert!(
        compilation.status.success(),
        "harness compilation failed:\n{}",
        String::from_utf8_lossy(&compilation.stderr)
    );
    let executable = directory.join("map-unique-release");
    SystemLinker::new(&linker)
        .link_objects(
            &[harness_object.as_path(), object_path.as_path()],
            &runtime_archive,
            &executable,
        )
        .expect("link native map program");
    let output = Command::new(&executable)
        .output()
        .expect("execute native map program");
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    fs::remove_dir_all(directory).expect("remove native map work directory");
}
