use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_no_errors(source: &str) {
    let result = check_one(source);
    let errors = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect::<Vec<_>>();
    assert!(
        errors.is_empty(),
        "unexpected diagnostics: {:?}",
        result.diagnostics
    );
    assert!(result.program.is_some(), "missing checked program");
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
fn toml_builtins_have_fixed_typed_signatures_and_closed_errors() {
    assert_no_errors(
        r#"import std.toml as toml

fn parse_document(source: String) -> Result<TomlDocument, TomlError> {
    return toml.parse(source)
}

fn read_string(document: TomlDocument, path: String) -> Result<String, TomlError> {
    return toml.get_string(document, path)
}

fn read_int(document: TomlDocument, path: String) -> Result<Int, TomlError> {
    return toml.get_int(document, path)
}

fn read_bool(document: TomlDocument, path: String) -> Result<Bool, TomlError> {
    return toml.get_bool(document, path)
}

fn syntax_offset(error: TomlError) -> Int {
    return match error {
        TomlError.Syntax(offset) => offset,
        TomlError.Limit => 1,
        TomlError.InvalidPath => 2,
        TomlError.Missing => 3,
        TomlError.WrongType => 4,
    }
}
"#,
    );
}

#[test]
fn toml_getters_reject_wrong_receiver_and_path_types_at_the_argument() {
    assert_one_error(
        "import std.toml as toml\nfn main() -> Unit { let _bad = toml.get_int(42, \"server.port\") }\n",
        DiagnosticCode::E2001,
        "42",
    );
    assert_one_error(
        "import std.toml as toml\nfn main(document: TomlDocument) -> Unit { let _bad = toml.get_bool(document, 9) }\n",
        DiagnosticCode::E2001,
        "9",
    );
}

#[test]
fn toml_builtins_reject_wrong_arity_at_the_call() {
    assert_one_error(
        "import std.toml as toml\nfn main(document: TomlDocument) -> Unit { let _bad = toml.get_string(document) }\n",
        DiagnosticCode::E2006,
        "toml.get_string(document)",
    );
}

#[test]
fn toml_document_is_opaque_and_cannot_be_forged() {
    assert_one_error(
        "fn forge() -> Unit { let _bad = TomlDocument() }\n",
        DiagnosticCode::E1001,
        "TomlDocument",
    );
}

#[test]
fn toml_error_constructors_enforce_fixed_payload_and_variant_set() {
    assert_one_error(
        "fn bad() -> TomlError { return TomlError.Syntax(\"not an offset\") }\n",
        DiagnosticCode::E2001,
        "\"not an offset\"",
    );
    assert_one_error(
        "fn bad() -> TomlError { return TomlError.Limit(1) }\n",
        DiagnosticCode::E2006,
        "TomlError.Limit(1)",
    );
    assert_one_error(
        "fn bad() -> TomlError { return TomlError.Unknown }\n",
        DiagnosticCode::E1001,
        "TomlError.Unknown",
    );
}

#[test]
fn toml_error_patterns_must_cover_every_fixed_variant() {
    assert_one_error(
        "fn code(error: TomlError) -> Int { return match error { TomlError.Syntax(offset) => offset, TomlError.Limit => 1, TomlError.InvalidPath => 2, TomlError.Missing => 3 } }\n",
        DiagnosticCode::E2010,
        "match error { TomlError.Syntax(offset) => offset, TomlError.Limit => 1, TomlError.InvalidPath => 2, TomlError.Missing => 3 }",
    );
}

#[test]
fn toml_documents_are_not_hash_keys() {
    assert_one_error(
        "import std.map as map\nfn main() -> Unit { let _bad = map.empty<TomlDocument, Int>() }\n",
        DiagnosticCode::E2021,
        "map.empty<TomlDocument, Int>()",
    );
}

#[test]
fn toml_schema_builtin_has_the_result_type_and_error_patterns_bind_payloads() {
    assert_no_errors(
        r#"import std.toml as toml

fn apply(document: TomlDocument, schema: String) -> Result<TomlDocument, TomlSchemaError> {
    return toml.apply_schema(document, schema)
}

fn error_offset(error: TomlSchemaError) -> Int {
    return match error {
        TomlSchemaError.Syntax(offset) => offset,
        TomlSchemaError.InvalidSchema(_) => 1,
        TomlSchemaError.Missing(_) => 2,
        TomlSchemaError.WrongType(_) => 3,
        TomlSchemaError.UnknownField(_) => 4,
        TomlSchemaError.Limit => 5,
    }
}

fn error_text(error: TomlSchemaError) -> String {
    return match error {
        TomlSchemaError.Syntax(_) => "syntax",
        TomlSchemaError.InvalidSchema(message) => message,
        TomlSchemaError.Missing(path) => path,
        TomlSchemaError.WrongType(path) => path,
        TomlSchemaError.UnknownField(path) => path,
        TomlSchemaError.Limit => "limit",
    }
}

fn errors_equal(left: TomlSchemaError, right: TomlSchemaError) -> Bool {
    return left == right
}
"#,
    );
}

#[test]
fn toml_apply_schema_rejects_wrong_argument_types_and_arity_with_exact_spans() {
    assert_one_error(
        "import std.toml as toml\nfn main() -> Unit { let _bad = toml.apply_schema(42, \"[fields]\") }\n",
        DiagnosticCode::E2001,
        "42",
    );
    assert_one_error(
        "import std.toml as toml\nfn main(document: TomlDocument) -> Unit { let _bad = toml.apply_schema(document, true) }\n",
        DiagnosticCode::E2001,
        "true",
    );
    assert_one_error(
        "import std.toml as toml\nfn main(document: TomlDocument) -> Unit { let _bad = toml.apply_schema(document) }\n",
        DiagnosticCode::E2006,
        "toml.apply_schema(document)",
    );
}

#[test]
fn toml_schema_error_constructors_enforce_payload_types_and_arities() {
    assert_one_error(
        "fn bad() -> TomlSchemaError { return TomlSchemaError.Syntax(\"not an offset\") }\n",
        DiagnosticCode::E2001,
        "\"not an offset\"",
    );
    assert_one_error(
        "fn bad() -> TomlSchemaError { return TomlSchemaError.Missing(1) }\n",
        DiagnosticCode::E2001,
        "1",
    );
    assert_one_error(
        "fn bad() -> TomlSchemaError { return TomlSchemaError.Limit(1) }\n",
        DiagnosticCode::E2006,
        "TomlSchemaError.Limit(1)",
    );
}

#[test]
fn toml_schema_error_patterns_must_be_exhaustive() {
    assert_one_error(
        "fn code(error: TomlSchemaError) -> Int { return match error { TomlSchemaError.Syntax(offset) => offset, TomlSchemaError.InvalidSchema(_) => 1, TomlSchemaError.Missing(_) => 2, TomlSchemaError.WrongType(_) => 3, TomlSchemaError.Limit => 4 } }\n",
        DiagnosticCode::E2010,
        "match error { TomlSchemaError.Syntax(offset) => offset, TomlSchemaError.InvalidSchema(_) => 1, TomlSchemaError.Missing(_) => 2, TomlSchemaError.WrongType(_) => 3, TomlSchemaError.Limit => 4 }",
    );
}
