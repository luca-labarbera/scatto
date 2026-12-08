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
fn map_entries_reports_operand_and_arity_spans() {
    for (call, code, target) in [
        ("map.entries(false)", DiagnosticCode::E2001, "false"),
        (
            "map.entries<Int, Int>(entries)",
            DiagnosticCode::E2001,
            "entries",
        ),
        (
            "map.entries(entries, 0)",
            DiagnosticCode::E2006,
            "map.entries(entries, 0)",
        ),
    ] {
        let binding = if call.contains("entries)") || call.contains("entries,") {
            "entries"
        } else {
            "_entries"
        };
        let source = format!(
            "import std.map\nfn probe({binding}: Map<Int, String>) -> Unit {{\n    let _pairs = {call}\n}}\n"
        );
        let result = check_one(&source);
        let diagnostics = result
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| {
                let span = d.primary.as_ref().expect("primary span");
                (d.code, &source[span.start_byte()..span.end_byte()])
            })
            .collect::<Vec<_>>();
        assert_eq!(diagnostics, [(code, target)], "{call}");
    }
}

#[test]
fn map_values_rejects_non_maps_explicit_type_mismatches_and_wrong_arity() {
    for (call, code, target) in [
        ("map.values(false)", DiagnosticCode::E2001, "false"),
        (
            "map.values<Int, Int>(entries)",
            DiagnosticCode::E2001,
            "entries",
        ),
        (
            "map.values(entries, 0)",
            DiagnosticCode::E2006,
            "map.values(entries, 0)",
        ),
    ] {
        let binding = if call.contains("entries") {
            "entries"
        } else {
            "_entries"
        };
        let source = format!(
            "import std.map\nfn probe({binding}: Map<Int, String>) -> Unit {{\n    let _values = {call}\n}}\n"
        );
        let result = check_one(&source);
        let start = source.rfind(target).expect("argument in the call");
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error
                    && d.code == code
                    && d.primary
                        .as_ref()
                        .is_some_and(|span| span.start_byte() == start
                            && span.end_byte() == start + target.len())),
            "{:?}",
            result.diagnostics
        );
    }
}

#[test]
fn map_keys_infers_element_type_and_returns_array_in_source_type() {
    let source = "\
import std.map as map
fn inferred(m: Map<String, Int>) -> Array<String> {
    return map.keys(m)
}
fn explicit(m: Map<Int, String>) -> Array<Int> {
    return map.keys<Int, String>(m)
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
    assert!(matches!(
        program.types.kind(inferred.signature.return_type),
        TypeKind::Array(Type::String)
    ));
    assert!(matches!(
        program.types.kind(explicit.signature.return_type),
        TypeKind::Array(Type::Int)
    ));
}

#[test]
fn map_keys_rejects_non_maps_wrong_arity_and_non_hash_keys_at_exact_spans() {
    let non_map = "\
import std.array as array
import std.map as map
fn main() -> Unit {
    let _keys = map.keys(array.empty<Int>())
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
    let m = map.empty<Int, Int>()
    let _keys = map.keys(m, 1)
}
";
    let result = check_one(wrong_arity);
    assert_error_at(
        wrong_arity,
        &result,
        DiagnosticCode::E2006,
        "map.keys(m, 1)",
    );

    let non_hash = "\
import std.map as map
struct Key { value: Int, }
fn keys(m: Map<Key, Int>) -> Array<Key> {
    return map.keys(m)
}
fn main() -> Unit {}
";
    let result = check_one(non_hash);
    assert_error_at(non_hash, &result, DiagnosticCode::E2021, " Map<Key, Int>");
}
