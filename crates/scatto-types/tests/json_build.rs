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
fn json_builders_accept_the_documented_types() {
    let source = r#"import std.json

fn build(value: Value, key: String) -> Unit {
    let _null = json.null_value()
    let _bool = json.bool_value(true)
    let _int = json.int_value(7)
    let _float = json.float_value(1.5)
    let _string = json.string_value("value")
    let _array = json.array()
    let _object = json.object()
    let _appended = json.array_append(value, value)
    let _updated = json.object_set(value, key, value)
}
"#;
    let result = check_one(source);
    assert!(
        result.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        result.diagnostics
    );
}

#[test]
fn json_builders_reject_incompatible_arguments_with_exact_spans() {
    for (source, expected) in [
        (
            "import std.json\nfn main() -> Unit { let _value = json.bool_value(42) }\n",
            "42",
        ),
        (
            "import std.json\nfn main() -> Unit { let _value = json.int_value(true) }\n",
            "true",
        ),
        (
            "import std.json\nfn main() -> Unit { let _value = json.float_value(\"1.5\") }\n",
            "\"1.5\"",
        ),
        (
            "import std.json\nfn main() -> Unit { let _value = json.string_value(false) }\n",
            "false",
        ),
        (
            "import std.json\nfn main(value: Value) -> Unit { let _value = json.array_append(42, value) }\n",
            "42",
        ),
        (
            "import std.json\nfn main(value: Value) -> Unit { let _value = json.object_set(value, 42, value) }\n",
            "42",
        ),
    ] {
        assert_one_error(source, DiagnosticCode::E2001, expected);
    }
}

#[test]
fn json_builders_reject_wrong_arity_with_exact_call_spans() {
    for (source, call) in [
        (
            "import std.json\nfn main() -> Unit { let _value = json.null_value(0) }\n",
            "json.null_value(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _value = json.array(0) }\n",
            "json.array(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _value = json.object(0) }\n",
            "json.object(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _value = json.bool_value() }\n",
            "json.bool_value()",
        ),
        (
            "import std.json\nfn main(value: Value) -> Unit { let _value = json.array_append(value) }\n",
            "json.array_append(value)",
        ),
        (
            "import std.json\nfn main(value: Value) -> Unit { let _value = json.object_set(value, \"key\") }\n",
            "json.object_set(value, \"key\")",
        ),
    ] {
        assert_one_error(source, DiagnosticCode::E2006, call);
    }
}
