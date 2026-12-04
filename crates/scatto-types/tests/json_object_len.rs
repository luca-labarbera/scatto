use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_one_error(source: &str, code: DiagnosticCode, expected_span: &str) {
    let result = check_one(source);
    let errors = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect::<Vec<_>>();
    assert_eq!(
        errors.len(),
        1,
        "unexpected diagnostics: {:?}",
        result.diagnostics
    );
    let diagnostic = errors[0];
    assert_eq!(diagnostic.code, code);
    let span = diagnostic
        .primary
        .as_ref()
        .expect("diagnostic primary span");
    let start = source.find(expected_span).expect("expected source span");
    assert_eq!(span.start_byte(), start);
    assert_eq!(span.end_byte(), start + expected_span.len());
    assert_eq!(&source[span.start_byte()..span.end_byte()], expected_span);
}

#[test]
fn json_object_len_accepts_value_and_returns_int_json_result() {
    let source = r#"import std.json as json

fn member_count(value: Value) -> Result<Int, JsonError> {
    return json.object_len(value)
}
"#;
    let result = check_one(source);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "unexpected diagnostics: {:?}",
        result.diagnostics
    );
}

#[test]
fn json_object_len_requires_a_value_receiver() {
    let source = r#"import std.json as json

fn main() -> Unit {
    let _bad = json.object_len(42)
}
"#;
    assert_one_error(source, DiagnosticCode::E2001, "42");
}

#[test]
fn json_object_len_requires_exactly_one_argument() {
    let source = r#"import std.json as json

fn main(value: Value) -> Unit {
    let _bad = json.object_len(value, value)
}
"#;
    assert_one_error(
        source,
        DiagnosticCode::E2006,
        "json.object_len(value, value)",
    );
}
