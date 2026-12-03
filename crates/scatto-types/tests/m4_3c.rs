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

#[test]
fn session_builtin_signatures_are_fixed() {
    assert_eq!(
        BuiltinFunction::HttpSessionCreate.module(),
        BuiltinModule::StdHttp
    );
    assert_eq!(BuiltinFunction::HttpSessionCreate.name(), "session");
    assert_eq!(
        BuiltinFunction::HttpSessionCreate.parameter_types(),
        &[Type::SessionOptions]
    );
    assert_eq!(
        BuiltinFunction::HttpSessionCreate.return_type(),
        Type::HttpSessionResult
    );
    assert_eq!(
        BuiltinFunction::HttpSessionCreate.effects(),
        &[Effect::Network]
    );

    assert_eq!(BuiltinFunction::HttpSessionGet.name(), "session_get");
    assert_eq!(
        BuiltinFunction::HttpSessionGet.parameter_types(),
        &[Type::HttpSession, Type::String, Type::RequestOptions]
    );
    assert_eq!(
        BuiltinFunction::HttpSessionGet.parameter_modes(),
        &[
            ParameterMode::Borrow,
            ParameterMode::Value,
            ParameterMode::Value
        ]
    );
    assert_eq!(
        BuiltinFunction::HttpSessionGet.effects(),
        &[Effect::Network, Effect::Task]
    );
    assert!(BuiltinFunction::HttpSessionGet.is_http_task());
    assert_eq!(
        BuiltinFunction::HttpSessionGet.http_awaited_result(),
        Some(Type::ResponseHttpResult)
    );

    assert_eq!(BuiltinFunction::HttpSessionClose.name(), "session_close");
    assert_eq!(
        BuiltinFunction::HttpSessionClose.parameter_types(),
        &[Type::HttpSession]
    );
    assert_eq!(
        BuiltinFunction::HttpSessionClose.parameter_modes(),
        &[ParameterMode::Consume]
    );
    assert_eq!(BuiltinFunction::HttpSessionClose.return_type(), Type::Unit);
    assert_eq!(
        BuiltinFunction::HttpSessionClose.effects(),
        &[Effect::Network]
    );
}

#[test]
fn response_header_values_has_a_borrowing_pure_signature() {
    assert_eq!(
        BuiltinFunction::HttpResponseHeaderValues.parameter_types(),
        &[Type::Response, Type::String]
    );
    assert_eq!(
        BuiltinFunction::HttpResponseHeaderValues.parameter_modes(),
        &[ParameterMode::Borrow, ParameterMode::Value]
    );
    assert_eq!(
        BuiltinFunction::HttpResponseHeaderValues.return_type(),
        Type::StringArray
    );
    assert!(
        BuiltinFunction::HttpResponseHeaderValues
            .effects()
            .is_empty()
    );
}

#[test]
fn session_create_and_close_check_without_generic_resource_close() {
    let source = "import std.http\n\n\
        fn main() -> Result<Unit, HttpError> effects [Network] {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            let session = (http.session(options))?\n\
            http.session_close(session)\n\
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
    assert!(result.program.is_some(), "missing checked program");
}

#[test]
fn using_session_uses_the_reviewed_session_close_path() {
    let source = "import std.http\n\n\
        fn main() -> Result<Unit, HttpError> effects [Network] {\n\
            let options = (http.session_options(10, 3, 15000, false))?\n\
            using _session = (http.session(options))?\n\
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
fn session_get_must_be_awaited() {
    let source = "import std.http\n\n\
        fn fetch(session: HttpSession) -> Unit {\n\
            http.session_get(session, \"https://example.com/\", http.defaults())\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_at(
            &result,
            source,
            DiagnosticCode::E2001,
            "http.session_get(session, \"https://example.com/\", http.defaults())"
        ),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn session_get_task_composes_with_the_await_only_timeout_intrinsic() {
    let source = r#"import std.http
import std.task

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let outcome = await task.timeout(
        http.session_get(session, "https://example.com/", http.defaults()),
        1000
    )
    let _closed = match outcome {
        Ok(Ok(response)) => http.close(response),
        Ok(Err(_)) => (),
        Err(_) => (),
    }
    return Ok(())
}
"#;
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
fn session_get_can_await_with_its_task_owned_session_live() {
    let source = r#"import std.http

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let response = (await http.session_get(session, "https://example.com/", http.defaults()))?
    http.close(response)
    return Ok(())
}
"#;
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
fn session_get_await_does_not_exempt_other_live_sessions() {
    let source = r#"import std.http

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let other = (http.session(options))?
    let response = (await http.session_get(session, "https://example.com/", http.defaults()))?
    http.close(response)
    http.session_close(other)
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == Severity::Error
                && diagnostic.code == DiagnosticCode::E4002
                && diagnostic.message.contains("other")
        }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn task_await_keeps_a_task_owned_session_live() {
    let source = r#"import std.http

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let awaited = await value()
    let response = (await http.session_get(session, "https://example.com/", http.defaults()))?
    http.close(response)
    if awaited == 0 {
        return Err(HttpError.Protocol)
    }
    return Ok(())
}
"#;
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
fn session_close_rejects_a_non_session_argument() {
    let source = "import std.http\n\n\
        fn main() -> Unit effects [Network] {\n\
            let options = http.defaults()\n\
            http.session_close(options)\n\
        }\n";
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E2001, "options"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn response_header_values_borrows_a_response_and_returns_strings() {
    let source = "import std.http\nimport std.array\n\n\
        fn headers(response: Response) -> Array<String> effects [Network] {\n\
            let values = http.response_header_values(response, \"set-cookie\")\n\
            let _count = array.len(values)\n\
            http.close(response)\n\
            return values\n\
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
fn response_stream_builtins_have_fixed_borrow_and_close_signatures() {
    assert_eq!(
        BuiltinFunction::HttpSessionStream.module(),
        BuiltinModule::StdHttp
    );
    assert_eq!(BuiltinFunction::HttpSessionStream.name(), "session_stream");
    assert_eq!(
        BuiltinFunction::HttpSessionStream.parameter_types(),
        &[Type::HttpSession, Type::String, Type::RequestOptions]
    );
    assert_eq!(
        BuiltinFunction::HttpSessionStream.parameter_modes(),
        &[
            ParameterMode::Borrow,
            ParameterMode::Value,
            ParameterMode::Value
        ]
    );
    assert_eq!(
        BuiltinFunction::HttpSessionStream.effects(),
        &[Effect::Network, Effect::Task]
    );
    assert!(BuiltinFunction::HttpSessionStream.is_http_task());
    assert_eq!(
        BuiltinFunction::HttpSessionStream.http_awaited_result(),
        Some(Type::ResponseStreamHttpResult)
    );

    assert_eq!(BuiltinFunction::HttpStreamNext.name(), "stream_next");
    assert_eq!(
        BuiltinFunction::HttpStreamNext.parameter_types(),
        &[Type::ResponseStream, Type::Int]
    );
    assert_eq!(
        BuiltinFunction::HttpStreamNext.parameter_modes(),
        &[ParameterMode::Borrow, ParameterMode::Value]
    );
    assert_eq!(
        BuiltinFunction::HttpStreamNext.effects(),
        &[Effect::Network, Effect::Task]
    );
    assert!(BuiltinFunction::HttpStreamNext.is_http_task());
    assert_eq!(
        BuiltinFunction::HttpStreamNext.http_awaited_result(),
        Some(Type::StreamChunkHttpResult)
    );

    assert_eq!(BuiltinFunction::HttpStreamStatus.name(), "stream_status");
    assert_eq!(
        BuiltinFunction::HttpStreamStatus.parameter_types(),
        &[Type::ResponseStream]
    );
    assert_eq!(
        BuiltinFunction::HttpStreamStatus.parameter_modes(),
        &[ParameterMode::Borrow]
    );
    assert_eq!(BuiltinFunction::HttpStreamStatus.return_type(), Type::Int);
    assert!(BuiltinFunction::HttpStreamStatus.effects().is_empty());

    assert_eq!(
        BuiltinFunction::HttpStreamHeaderValues.name(),
        "stream_header_values"
    );
    assert_eq!(
        BuiltinFunction::HttpStreamHeaderValues.parameter_types(),
        &[Type::ResponseStream, Type::String]
    );
    assert_eq!(
        BuiltinFunction::HttpStreamHeaderValues.parameter_modes(),
        &[ParameterMode::Borrow, ParameterMode::Value]
    );
    assert_eq!(
        BuiltinFunction::HttpStreamHeaderValues.return_type(),
        Type::StringArray
    );
    assert!(BuiltinFunction::HttpStreamHeaderValues.effects().is_empty());

    assert_eq!(BuiltinFunction::HttpStreamClose.name(), "stream_close");
    assert_eq!(
        BuiltinFunction::HttpStreamClose.parameter_types(),
        &[Type::ResponseStream]
    );
    assert_eq!(
        BuiltinFunction::HttpStreamClose.parameter_modes(),
        &[ParameterMode::Consume]
    );
    assert_eq!(BuiltinFunction::HttpStreamClose.return_type(), Type::Unit);
    assert_eq!(
        BuiltinFunction::HttpStreamClose.effects(),
        &[Effect::Network]
    );
}

#[test]
fn response_stream_can_be_used_across_pulls_and_timeout_under_using() {
    let source = r#"import std.array
import std.http
import std.task

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    using stream = (await http.session_stream(session, "https://example.com/", http.defaults()))?
    let _status = http.stream_status(stream)
    let headers = http.stream_header_values(stream, "content-type")
    let _header_count = array.len(headers)
    let _first = (await http.stream_next(stream, 4096))?
    let _second = await task.timeout(http.stream_next(stream, 4096), 1000)
    return Ok(())
}
"#;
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
fn task_owned_response_stream_can_cross_an_async_while_checkpoint() {
    let source = r#"import std.http

async fn main() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let stream = (await http.session_stream(session, "https://example.com/", http.defaults()))?
    while true {
        let _chunk = (await http.stream_next(stream, 4096))?
    }
}
"#;
    let result = check_one(source);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        result.diagnostics
    );
    assert!(result.program.is_some());
}

#[test]
fn task_owned_response_stream_is_released_when_question_mark_ends_the_task() {
    let source = r#"import std.http

async fn fetch() -> Result<Unit, HttpError> effects [Network, Task] {
    let options = (http.session_options(10, 3, 15000, false))?
    using session = (http.session(options))?
    let stream = (await http.session_stream(session, "https://example.com/", http.defaults()))?
    let _chunk = (await http.stream_next(stream, 4096))?
    return Ok(())
}
"#;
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
fn response_stream_task_must_be_awaited() {
    let source = r#"import std.http

fn poll(stream: ResponseStream) -> Unit effects [Network, Task] {
    http.stream_next(stream, 1024)
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(
            &result,
            source,
            DiagnosticCode::E2001,
            "http.stream_next(stream, 1024)"
        ),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn async_response_stream_parameters_are_rejected_as_non_owned() {
    let source = r#"import std.http

async fn poll(stream: ResponseStream) -> Unit effects [Network, Task] {
    let _item = await http.stream_next(stream, 1024)
}

async fn return_stream(stream: ResponseStream) -> ResponseStream {
    return stream
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E5002, "stream"),
        "{:?}",
        result.diagnostics
    );
    assert!(
        has_error_at(&result, source, DiagnosticCode::E5002, "return_stream"),
        "{:?}",
        result.diagnostics
    );
    assert!(
        has_error_at(
            &result,
            source,
            DiagnosticCode::E4002,
            "await http.stream_next(stream, 1024)"
        ),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn response_stream_cannot_be_stored_in_a_user_aggregate() {
    let source = r#"import std.http

struct Holder {
    stream: ResponseStream,
}

fn main() -> Unit {}
"#;
    let result = check_one(source);
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == Severity::Error && diagnostic.code == DiagnosticCode::E4003
        }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn read_file_remains_forbidden_across_await_with_response_stream_enabled() {
    let source = r#"import std.fs

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, FsError> effects [FileRead, Task] {
    let file = (fs.open("data.txt"))?
    let _value = await value()
    fs.close_read(file)
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E4002, "await value()"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn sqlite_transaction_cannot_cross_await() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 1
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let connection = sqlite.open_readwrite("data.sqlite")?
    using database = connection
    let transaction = sqlite.begin(database)?
    let task = value()
    let _value = await task
    sqlite.rollback(transaction)?
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E4002, "await task"),
        "{:?}",
        result.diagnostics
    );
}
