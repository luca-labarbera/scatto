use scatto_diagnostics::{Diagnostic, DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, Type, TypeKind, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_error_at(source: &str, result: &CheckResult, code: DiagnosticCode, needle: &str) {
    let start = source
        .find(needle)
        .expect("source contains diagnostic marker");
    let end = start + needle.len();
    assert!(
        result.diagnostics.iter().any(|diagnostic: &Diagnostic| {
            diagnostic.severity == Severity::Error
                && diagnostic.code == code
                && diagnostic
                    .primary
                    .as_ref()
                    .is_some_and(|span| span.start_byte() == start && span.end_byte() == end)
        }),
        "expected {code} at {needle:?}, got {:?}",
        result.diagnostics
    );
}

#[test]
fn map_remove_infers_key_and_value_from_map_and_returns_the_same_map_type() {
    let source = "\
import std.map as map
fn remove_one(m: Map<String, Int>, key: String) -> Map<String, Int> {
    return map.remove(m, key)
}
fn main() -> Unit {}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let program = result.program.expect("checked program");
    let remove_one = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("remove_one")
        .expect("remove function");
    assert!(matches!(
        program.types.kind(remove_one.signature.return_type),
        TypeKind::Map(Type::String, Type::Int)
    ));
}

#[test]
fn map_remove_rejects_mismatched_non_map_and_non_hash_arguments_at_their_spans() {
    let mismatched = "\
import std.map as map
fn main() -> Unit {
    let m = map.empty<String, Int>()
    let _removed = map.remove(m, 42)
}
";
    let result = check_one(mismatched);
    assert_error_at(mismatched, &result, DiagnosticCode::E2001, "42");

    let non_map = "\
import std.map as map
fn main() -> Unit {
    let _removed = map.remove(42, 42)
}
";
    let result = check_one(non_map);
    assert_error_at(non_map, &result, DiagnosticCode::E2001, "42");

    let non_hash = "\
import std.map as map
struct Key { value: Int, }
fn remove_one(m: Map<Key, Int>, key: Key) -> Map<Key, Int> {
    return map.remove(m, key)
}
fn main() -> Unit {}
";
    let result = check_one(non_hash);
    assert_error_at(non_hash, &result, DiagnosticCode::E2021, " Map<Key, Int>");
}
