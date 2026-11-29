use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn error_codes(result: &CheckResult) -> Vec<DiagnosticCode> {
    result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn typed_hole_records_the_expected_return_type_and_blocks_the_program() {
    let source = "fn main() -> Int {\n    return ??calculate\n}\n";
    let result = check_one(source);

    assert!(result.program.is_none());
    assert_eq!(error_codes(&result), [DiagnosticCode::E5001]);
    assert_eq!(result.holes.len(), 1);
    assert_eq!(result.holes[0].name, "calculate");
    assert_eq!(result.holes[0].expected_type.as_deref(), Some("I64"));
    let start = source.find("??calculate").expect("hole source");
    assert_eq!(result.holes[0].span.start_byte(), start);
    assert_eq!(result.holes[0].span.end_byte(), start + "??calculate".len());
    assert!(
        result.diagnostics[0]
            .message
            .contains("requires a value of type `I64`"),
        "{:?}",
        result.diagnostics[0]
    );
}

#[test]
fn typed_hole_without_context_reports_the_missing_annotation() {
    let result = check_one("fn main() -> Unit {\n    let value = ??missing\n}\n");

    assert!(result.program.is_none());
    assert!(error_codes(&result).contains(&DiagnosticCode::E5001));
    assert_eq!(result.holes.len(), 1);
    assert_eq!(result.holes[0].expected_type, None);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("has no expected type"))
    );
}

#[test]
fn typed_hole_infers_from_the_opposite_binary_operand() {
    let result = check_one("fn main() -> Unit {\n    let value = ??left + 1\n}\n");

    assert_eq!(result.holes.len(), 1);
    assert_eq!(result.holes[0].expected_type.as_deref(), Some("I64"));
}

#[test]
fn typed_hole_does_not_suppress_independent_type_errors() {
    let source =
        "fn broken() -> Int {\n    return true\n}\n\nfn main() -> Int {\n    return ??answer\n}\n";
    let result = check_one(source);
    let codes = error_codes(&result);

    assert!(codes.contains(&DiagnosticCode::E2001), "{codes:?}");
    assert!(codes.contains(&DiagnosticCode::E5001), "{codes:?}");
    assert_eq!(result.holes.len(), 1);
}

#[test]
fn checked_in_hole_example_remains_a_negative_fixture() {
    let source = include_str!("../../../examples/hole.sctt");
    let result = check_one(source);

    assert!(result.program.is_none());
    assert!(error_codes(&result).contains(&DiagnosticCode::E5001));
    assert_eq!(result.holes.len(), 1);
    assert_eq!(result.holes[0].name, "discount_formula");
    assert_eq!(result.holes[0].expected_type.as_deref(), Some("I64"));
}

#[test]
fn generic_instance_checks_emit_one_diagnostic_per_hole_id() {
    let source = "fn identity<T>(value: T) -> T {\n    return ??body\n}\n\nfn main() -> Unit {\n    let _: Int = identity(1)\n    let _: Bool = identity(true)\n}\n";
    let result = check_one(source);

    assert_eq!(
        error_codes(&result)
            .into_iter()
            .filter(|code| *code == DiagnosticCode::E5001)
            .count(),
        1
    );
    assert_eq!(result.holes.len(), 1);
    assert_eq!(result.holes[0].name, "body");
}

#[test]
fn typed_hole_retains_scope_state_and_deterministic_candidates() {
    let source = "pub fn answer() -> Int {\n    return 42\n}\n\nfn helper(value: Int) -> Int {\n    return value\n}\n\nfn main() -> Int {\n    let label = \"discount\"\n    let base = 10\n    return ??calculate\n}\n";
    let result = check_one(source);

    assert_eq!(result.holes.len(), 1);
    let hole = &result.holes[0];
    assert_eq!(hole.public_id, "main#0");
    assert_eq!(hole.expected_type.as_deref(), Some("I64"));
    assert_eq!(
        hole.function.as_ref().map(|function| function.id.as_str()),
        Some("main::main")
    );
    assert_eq!(
        hole.bindings
            .iter()
            .map(|binding| (binding.name.as_str(), binding.ty.as_str()))
            .collect::<Vec<_>>(),
        [("label", "String"), ("base", "I64")]
    );
    assert!(hole.moved_bindings.is_empty());
    assert!(hole.effects_allowed.is_empty());
    assert_eq!(
        hole.candidates
            .iter()
            .map(|candidate| candidate.id.as_str())
            .collect::<Vec<_>>(),
        ["main::answer", "main::helper", "main::main"]
    );
    assert!(hole.candidates.iter().all(|candidate| {
        candidate.origin == "function"
            && candidate.consumption == "call"
            && candidate.effects.is_empty()
    }));
}
