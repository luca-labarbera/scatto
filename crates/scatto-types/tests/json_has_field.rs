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
fn json_has_field_requires_a_value_receiver() {
    let source = r#"import std.json as json

fn main() -> Unit {
    let _bad = json.has_field(42, "name")
}
"#;
    assert_one_error(source, DiagnosticCode::E2001, "42");
}

#[test]
fn json_has_field_requires_a_string_name() {
    let source = r#"import std.json as json

fn main(value: Value) -> Unit {
    let _bad = json.has_field(value, true)
}
"#;
    assert_one_error(source, DiagnosticCode::E2001, "true");
}

#[test]
fn json_has_field_requires_exactly_two_arguments() {
    let source = r#"import std.json as json

fn main(value: Value) -> Unit {
    let _bad = json.has_field(value)
}
"#;
    assert_one_error(source, DiagnosticCode::E2006, "json.has_field(value)");
}

#[test]
fn json_object_keys_requires_a_value_receiver() {
    assert_one_error(
        "import std.json\nfn main() -> Unit { let _bad = json.object_keys(42) }\n",
        DiagnosticCode::E2001,
        "42",
    );
}

#[test]
fn json_object_keys_requires_one_argument() {
    assert_one_error(
        "import std.json\nfn main() -> Unit { let _bad = json.object_keys() }\n",
        DiagnosticCode::E2006,
        "json.object_keys()",
    );
}
