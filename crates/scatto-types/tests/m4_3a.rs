use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{
    BuiltinFunction, BuiltinModule, Effect, ModuleSource, ParameterMode, Type, analyze,
};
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

fn has_error_with_related(
    result: &CheckResult,
    source: &str,
    code: DiagnosticCode,
    needle: &str,
) -> bool {
    result.diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == Severity::Error
            && diagnostic.code == code
            && diagnostic.related.iter().any(|related| {
                &source[related.span.start_byte()..related.span.end_byte()] == needle
            })
    })
}

#[test]
fn http_task_intrinsics_await_with_consumed_response() {
    let source = "import std.http\n\n\
        async fn fetch() -> Result<String, HttpError> effects [Network, Task] {\n\
            let options = http.defaults()\n\
            let response = (await http.get(\"https://example.com/\", options))?\n\
            let body = (await http.body_text(response, 1024))?\n\
            return Ok(body)\n\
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
    assert!(result.program.is_some(), "missing checked program");
}

#[test]
fn http_request_requires_a_client_method_and_a_byte_body() {
    let source = r#"import std.http

async fn request() -> Result<Response, HttpError> effects [Network, Task] {
    return await http.request(ServerMethod.Post, "https://example.com/", "body", http.defaults())
}
"#;
    let result = check_one(source);
    for operand in ["ServerMethod.Post", "\"body\""] {
        assert!(
            has_error_at(&result, source, DiagnosticCode::E2001, operand),
            "{:?}",
            result.diagnostics
        );
    }
}

#[test]
fn http_error_variants_are_matchable_and_exhaustive() {
    let source = "fn classify(error: HttpError) -> Int {\n\
            return match error {\n\
                HttpError.InvalidUrl => 1,\n\
                HttpError.Denied => 2,\n\
                HttpError.DNS => 3,\n\
                HttpError.Connect => 4,\n\
                HttpError.TLS => 5,\n\
                HttpError.Timeout => 6,\n\
                HttpError.Protocol => 7,\n\
                HttpError.BodyLimit => 8,\n\
                HttpError.InvalidUtf8 => 9,\n\
                HttpError.Cancelled => 10,\n\
            }\n\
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
fn http_error_variant_pattern_checks_the_scrutinee_type() {
    let source = "fn classify(error: HttpError) -> Int {\n\
            return match error {\n\
                HttpError.Timeout => 1,\n\
                _ => 0,\n\
            }\n\
        }\n\
        fn misuse(value: Int) -> Int {\n\
            return match value {\n\
                HttpError.Timeout => 1,\n\
                _ => 0,\n\
            }\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E2018, "HttpError.Timeout"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn unawaited_http_get_is_rejected() {
    let source = "import std.http\n\n\
        fn main() -> Unit {\n\
            let options = http.defaults()\n\
            http.get(\"https://example.com/\", options)\n\
            return ()\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_at(
            &result,
            source,
            DiagnosticCode::E2001,
            "http.get(\"https://example.com/\", options)"
        ),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn response_must_be_consumed_exactly_once() {
    let source = "import std.http\n\n\
        async fn main() -> Result<Unit, HttpError> effects [Network, Task] {\n\
            let options = http.defaults()\n\
            let response = (await http.get(\"https://example.com/\", options))?\n\
            let first = (await http.body_text(response, 1024))?\n\
            let second = (await http.body_bytes(response, 1024))?\n\
            let _ = first\n\
            let _ = second\n\
            return Ok(())\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E4001, "response"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn live_response_not_consumed_is_rejected() {
    let source = "import std.http\n\n\
        async fn main() -> Result<Unit, HttpError> effects [Network, Task] {\n\
            let options = http.defaults()\n\
            let response = (await http.get(\"https://example.com/\", options))?\n\
            return Ok(())\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_with_related(&result, source, DiagnosticCode::E4002, "response"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn std_http_builtin_signatures_are_fixed() {
    assert_eq!(BuiltinFunction::HttpGet.module(), BuiltinModule::StdHttp);
    assert_eq!(BuiltinFunction::HttpGet.module().name(), "std.http");
    assert_eq!(BuiltinFunction::HttpGet.name(), "get");
    assert_eq!(
        BuiltinFunction::HttpGet.parameter_types(),
        &[Type::String, Type::RequestOptions]
    );
    assert_eq!(
        BuiltinFunction::HttpGet.effects(),
        &[Effect::Network, Effect::Task]
    );
    assert_eq!(
        BuiltinFunction::HttpGet.http_awaited_result(),
        Some(Type::ResponseHttpResult)
    );
    assert_eq!(BuiltinFunction::HttpDefaults.parameter_types(), &[]);
    assert_eq!(BuiltinFunction::HttpDefaults.effects(), &[]);
    assert_eq!(
        BuiltinFunction::HttpDefaults.return_type(),
        Type::RequestOptions
    );
    assert_eq!(
        BuiltinFunction::HttpOptions.parameter_types(),
        &[Type::Int, Type::Int, Type::Int]
    );
    assert_eq!(BuiltinFunction::HttpOptions.effects(), &[]);
    assert_eq!(
        BuiltinFunction::HttpOptions.return_type(),
        Type::RequestOptions
    );
    assert_eq!(
        BuiltinFunction::HttpHeader.parameter_types(),
        &[Type::String, Type::String]
    );
    assert_eq!(BuiltinFunction::HttpHeader.effects(), &[]);
    assert_eq!(BuiltinFunction::HttpHeader.return_type(), Type::Header);
    assert_eq!(
        BuiltinFunction::HttpWithHeader.parameter_types(),
        &[Type::RequestOptions, Type::Header]
    );
    assert_eq!(BuiltinFunction::HttpWithHeader.effects(), &[]);
    assert_eq!(
        BuiltinFunction::HttpWithHeader.return_type(),
        Type::RequestOptions
    );
    assert_eq!(
        BuiltinFunction::HttpBodyBytes.parameter_modes(),
        &[ParameterMode::Consume, ParameterMode::Value]
    );
    assert_eq!(
        BuiltinFunction::HttpBodyText.http_awaited_result(),
        Some(Type::StringHttpResult)
    );
    assert_eq!(BuiltinFunction::HttpClose.effects(), &[Effect::Network]);
    assert_eq!(BuiltinFunction::HttpClose.return_type(), Type::Unit);
    assert_eq!(
        BuiltinFunction::from_member(BuiltinModule::StdHttp, "body_text"),
        Some(BuiltinFunction::HttpBodyText)
    );
}
