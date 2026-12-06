use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{BuiltinFunction, BuiltinModule, ModuleSource, ParameterMode, Type, analyze};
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
fn response_status_has_a_pure_borrowing_signature() {
    let builtin = BuiltinFunction::from_member(BuiltinModule::StdHttp, "response_status")
        .expect("std.http.response_status is registered");

    assert_eq!(builtin, BuiltinFunction::HttpResponseStatus);
    assert!(BuiltinFunction::ALL.contains(&builtin));
    assert_eq!(builtin.module(), BuiltinModule::StdHttp);
    assert_eq!(builtin.name(), "response_status");
    assert_eq!(builtin.parameter_types(), &[Type::Response]);
    assert_eq!(builtin.parameter_modes(), &[ParameterMode::Borrow]);
    assert_eq!(builtin.return_type(), Type::Int);
    assert!(builtin.effects().is_empty());
    assert!(!builtin.is_http_task());
}

#[test]
fn response_status_borrows_without_consuming_the_response() {
    let source = "import std.http\n\n\
        fn status_and_close(response: Response) -> Int effects [Network] {\n\
            let status = http.response_status(response)\n\
            http.close(response)\n\
            return status\n\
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
fn response_status_rejects_another_affine_http_resource_at_its_span() {
    let source = "import std.http\n\n\
        fn wrong_resource(stream: ResponseStream) -> Int {\n\
            return http.response_status(stream)\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E2001, "stream"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn response_status_requires_exactly_one_argument() {
    let missing = "import std.http\n\n\
        fn main() -> Int {\n\
            return http.response_status()\n\
        }\n";
    let result = check_one(missing);
    assert!(
        has_error_at(
            &result,
            missing,
            DiagnosticCode::E2006,
            "http.response_status()"
        ),
        "{:?}",
        result.diagnostics
    );

    let extra = "import std.http\n\n\
        fn main(response: Response) -> Int {\n\
            return http.response_status(response, response)\n\
        }\n";
    let result = check_one(extra);
    assert!(
        has_error_at(
            &result,
            extra,
            DiagnosticCode::E2006,
            "http.response_status(response, response)"
        ),
        "{:?}",
        result.diagnostics
    );
}
