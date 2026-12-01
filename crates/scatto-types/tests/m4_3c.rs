use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{BuiltinFunction, ModuleSource, Type, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn has_error_at(result: &CheckResult, source: &str, code: DiagnosticCode, needle: &str) -> bool {
    result.diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == Severity::Error
            && diagnostic.code == code
            && diagnostic
                .primary
                .as_ref()
                .is_some_and(|span| &source[span.start_byte()..span.end_byte()] == needle)
    })
}

#[test]
fn session_options_builders_check_and_propagate_http_error() {
    let source = "import std.http\n\n\
        fn configure() -> Result<Unit, HttpError> {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            let widened = (http.with_redirect_origin(options, \"https://example.com\"))?\n\
            let _ = widened\n\
            return Ok(())\n\
        }\n";
    let result = check_one(source);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn session_options_wrong_arity_and_types_have_exact_spans() {
    let arity = "import std.http\n\n\
        fn main() -> Unit {\n\
            let _ = http.session_options(10, 3, 15000)\n\
        }\n";
    let result = check_one(arity);
    assert!(
        has_error_at(
            &result,
            arity,
            DiagnosticCode::E2006,
            "http.session_options(10, 3, 15000)"
        ),
        "{:?}",
        result.diagnostics
    );

    let cookie = "import std.http\n\n\
        fn main() -> Unit {\n\
            let _ = http.session_options(10, 3, 15000, 0)\n\
        }\n";
    let result = check_one(cookie);
    assert!(
        has_error_at(&result, cookie, DiagnosticCode::E2001, "0"),
        "{:?}",
        result.diagnostics
    );

    let options = "import std.http\n\n\
        fn main() -> Unit {\n\
            let _ = http.with_redirect_origin(http.defaults(), \"https://example.com\")\n\
        }\n";
    let result = check_one(options);
    assert!(
        has_error_at(&result, options, DiagnosticCode::E2001, "http.defaults()"),
        "{:?}",
        result.diagnostics
    );

    let origin = "import std.http\n\n\
        fn main() -> Result<Unit, HttpError> {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            let _ = http.with_redirect_origin(options, 42)\n\
            return Ok(())\n\
        }\n";
    let result = check_one(origin);
    assert!(
        has_error_at(&result, origin, DiagnosticCode::E2001, "42"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn session_options_builtin_signatures_are_fixed() {
    assert_eq!(
        BuiltinFunction::HttpSessionOptions.parameter_types(),
        &[Type::Int, Type::Int, Type::Int, Type::Bool]
    );
    assert_eq!(BuiltinFunction::HttpSessionOptions.effects(), &[]);
    assert_eq!(
        BuiltinFunction::HttpSessionOptions.return_type(),
        Type::SessionOptionsResult
    );
    assert_eq!(
        BuiltinFunction::HttpWithRedirectOrigin.parameter_types(),
        &[Type::SessionOptions, Type::String]
    );
    assert_eq!(BuiltinFunction::HttpWithRedirectOrigin.effects(), &[]);
    assert_eq!(
        BuiltinFunction::HttpWithRedirectOrigin.return_type(),
        Type::SessionOptionsResult
    );
}
