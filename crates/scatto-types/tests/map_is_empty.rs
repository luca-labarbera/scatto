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
fn map_is_empty_infers_map_types_and_returns_bool() {
    let source = "\
import std.map as map
fn inferred(m: Map<String, Int>) -> Bool {
    return map.is_empty(m)
}
fn explicit(m: Map<Int, String>) -> Bool {
    return map.is_empty<Int, String>(m)
}
fn main() -> Unit {}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let program = result.program.expect("checked program");
    let module = program
        .module_by_source_path("src/main.sctt")
        .expect("source module");
    let inferred = module.function("inferred").expect("inferred function");
    let explicit = module.function("explicit").expect("explicit function");
    assert_eq!(inferred.signature.return_type, Type::Bool);
    assert_eq!(explicit.signature.return_type, Type::Bool);
    assert!(matches!(
        program.types.kind(inferred.signature.parameters[0].ty),
        TypeKind::Map(Type::String, Type::Int)
    ));
}

#[test]
fn map_is_empty_rejects_non_maps_and_wrong_arity_at_exact_spans() {
    let non_map = "\
import std.array as array
import std.map as map
fn main() -> Unit {
    let _empty = map.is_empty(array.empty<Int>())
}
";
    let result = check_one(non_map);
    assert_error_at(
        non_map,
        &result,
        DiagnosticCode::E2001,
        "array.empty<Int>()",
    );

    let wrong_arity = "\
import std.map as map
fn main() -> Unit {
    let _empty = map.is_empty(map.empty<Int, Int>(), 4)
}
";
    let result = check_one(wrong_arity);
    assert_error_at(
        wrong_arity,
        &result,
        DiagnosticCode::E2006,
        "map.is_empty(map.empty<Int, Int>(), 4)",
    );

    let non_hash = "\
import std.map as map
struct Key { value: Int, }
fn is_empty(m: Map<Key, Int>) -> Bool {
    return map.is_empty(m)
}
fn main() -> Unit {}
";
    let result = check_one(non_hash);
    assert_error_at(non_hash, &result, DiagnosticCode::E2021, " Map<Key, Int>");
}
