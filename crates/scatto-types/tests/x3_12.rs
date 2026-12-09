use scatto_hir::{DiagnosticCode, ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_error(source: &str, code: DiagnosticCode, text: &str, expected: Option<&str>) {
    let result = check_one(source);
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == code
                && expected.is_none_or(|value| diagnostic.expected.as_deref() == Some(value))
                && diagnostic
                    .primary
                    .as_ref()
                    .is_some_and(|span| &source[span.start_byte()..span.end_byte()] == text)
        }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn process_call_returns_an_ordinary_task() {
    let source = r#"import std.process as worker
import std.task

async fn request() -> Result<String, (ProcessError, Int, String)> effects [Process, Task] {
    let pending: Task<Result<String, (ProcessError, Int, String)>> = worker.call("worker", "hash", "echo", "{}", 200)
    return await pending
}

async fn timed() -> Result<Result<String, (ProcessError, Int, String)>, TaskError> effects [Process, Task] {
    return await task.timeout(worker.call("worker", "hash", "echo", "{}", 200), 10)
}

fn classify(error: ProcessError) -> Int {
    return match error {
        ProcessError.Denied => 0,
        ProcessError.InvalidRequest => 1,
        ProcessError.Limit => 2,
        ProcessError.Timeout => 3,
        ProcessError.Cancelled => 4,
        ProcessError.Protocol => 5,
        ProcessError.Spawn => 6,
        ProcessError.Exit => 7,
        ProcessError.Remote => 8,
    }
}
"#;
    let result = check_one(source);
    assert!(result.program.is_some(), "{:?}", result.diagnostics);
}

#[test]
fn process_call_checks_argument_type_and_arity() {
    let source = r#"import std.process

async fn request() -> Result<String, (ProcessError, Int, String)> effects [Process, Task] {
    return await process.call("worker", "hash", "echo", "{}", true)
}
"#;
    assert_error(source, DiagnosticCode::E2001, "true", Some("I64"));
    let source = source.replace(", true", "");
    assert_error(
        &source,
        DiagnosticCode::E2006,
        r#"process.call("worker", "hash", "echo", "{}")"#,
        Some("5"),
    );
}

#[test]
fn process_and_task_effects_are_required() {
    let source = r#"import std.process

async fn request() -> Result<String, (ProcessError, Int, String)> effects [Process, Task] {
    return await process.call("worker", "hash", "echo", "{}", 200)
}

async fn caller() -> Result<String, (ProcessError, Int, String)> effects [Task] {
    return await request()
}
"#;
    assert_error(
        source,
        DiagnosticCode::E3001,
        "request()",
        Some("effects [Process]"),
    );

    let call = r#"process.call("worker", "hash", "echo", "{}", 200)"#;
    let missing_process = source.replace("effects [Process, Task]", "effects [Task]");
    assert_error(
        &missing_process,
        DiagnosticCode::E3001,
        call,
        Some("effects [Process]"),
    );
    let missing_task = source.replace("effects [Process, Task]", "effects [Process]");
    assert_error(
        &missing_task,
        DiagnosticCode::E3001,
        call,
        Some("effects [Task]"),
    );
}

#[test]
fn process_error_variants_take_no_payload() {
    let source = r#"fn error() -> ProcessError {
    return ProcessError.Exit(1)
}
"#;
    assert_error(
        source,
        DiagnosticCode::E2006,
        "ProcessError.Exit(1)",
        Some("0"),
    );
}

#[test]
fn match_checks_all_process_error_variants() {
    let source = r#"fn classify(error: ProcessError) -> Int {
    return match error {
        ProcessError.Exit => 1,
    }
}
"#;
    assert_error(
        source,
        DiagnosticCode::E2010,
        "match error {\n        ProcessError.Exit => 1,\n    }",
        None,
    );
}
