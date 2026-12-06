use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{Effect, ModuleSource, Type, TypeKind, analyze};
use scatto_types::{CheckResult, CheckedExprKind, CheckedStmt, check};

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
fn time_sleep_is_async_effectful_and_returns_dynamic_unit_task_result() {
    let source = r#"import std.time

async fn main() -> Unit effects [Clock, Task] {
    let _result = await time.sleep(-1)
}
"#;
    let result = check_one(source);
    assert!(result.program.is_some(), "{:?}", result.diagnostics);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        result.diagnostics
    );

    let program = result.program.expect("checked program");
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("main");
    let CheckedStmt::Let { value, .. } = &main.body.statements[0] else {
        panic!("expected let binding");
    };
    assert!(matches!(value.kind, CheckedExprKind::TimeSleep { .. }));
    assert_eq!(
        program.types.kind(value.ty),
        &TypeKind::Result(Type::Unit, Type::TaskError)
    );
    assert_eq!(main.actual_effects, [Effect::Clock, Effect::Task]);
}

#[test]
fn time_sleep_await_is_rejected_outside_async_functions() {
    let source = r#"import std.time

fn main() -> Unit effects [Clock, Task] {
    let _result = await time.sleep(1)
}
"#;
    assert_one_error(source, DiagnosticCode::E5003, "await time.sleep(1)");
}

#[test]
fn time_sleep_rejects_unawaited_calls_and_invalid_arguments_at_exact_spans() {
    let unawaited = r#"import std.time

async fn main() -> Unit effects [Clock, Task] {
    let _task = time.sleep(1)
}
"#;
    assert_one_error(unawaited, DiagnosticCode::E2001, "time.sleep(1)");

    let wrong_arity = r#"import std.time

async fn main() -> Unit effects [Clock, Task] {
    let _result = await time.sleep()
}
"#;
    assert_one_error(wrong_arity, DiagnosticCode::E2006, "await time.sleep()");

    let wrong_type = r#"import std.time

async fn main() -> Unit effects [Clock, Task] {
    let _result = await time.sleep(true)
}
"#;
    assert_one_error(wrong_type, DiagnosticCode::E2001, "true");
}

#[test]
fn time_sleep_requires_both_clock_and_task_effects() {
    for (effects, missing, expected_contract) in [
        ("Task", "Clock", "effects [Clock]"),
        ("Clock", "Task", "effects [Task]"),
    ] {
        let source = format!(
            "import std.time\n\nasync fn main() -> Unit effects [{effects}] {{\n    let _result = await time.sleep(1)\n}}\n"
        );
        let result = check_one(&source);
        let error = result
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == DiagnosticCode::E3001)
            .unwrap_or_else(|| panic!("missing {missing} diagnostic: {:?}", result.diagnostics));
        assert_eq!(error.expected.as_deref(), Some(expected_contract));
        let declared_effects = format!("effects [{effects}]");
        assert_eq!(error.actual.as_deref(), Some(declared_effects.as_str()));
        let span = error.primary.as_ref().expect("effect diagnostic span");
        assert_eq!(
            &source[span.start_byte()..span.end_byte()],
            "await time.sleep(1)"
        );
    }
}
