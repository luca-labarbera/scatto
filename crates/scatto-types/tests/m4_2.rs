use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_ok(source: &str) -> CheckResult {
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
    result
}

#[test]
fn join2_timeout_and_try_join2_are_checked_as_task_intrinsics() {
    assert_ok(
        "import std.task\n\
         import std.io\n\
         \n\
         async fn one() -> Int {\n\
             return 1\n\
         }\n\
         async fn two() -> Int {\n\
             return 2\n\
         }\n\
         async fn result_one() -> Result<Int, FsError> {\n\
             return Ok(1)\n\
         }\n\
         async fn result_two() -> Result<Int, FsError> {\n\
             return Ok(2)\n\
         }\n\
         \n\
         async fn main() -> Unit effects [Task, Console] {\n\
             let pair = await task.join2(one(), two())\n\
             let first = match pair {\n\
                 Ok(values) => values.0 + values.1,\n\
                 Err(error) => match error {\n\
                     TaskError.Cancelled => 0,\n\
                     TaskError.Timeout => 1,\n\
                     TaskError.InvalidTimeout => 2,\n\
                     TaskError.Limit => 3,\n\
                 },\n\
             }\n\
             let timed = await task.timeout(one(), 10)\n\
             let second = match timed {\n\
                 Ok(value) => value + first,\n\
                 Err(error) => match error {\n\
                     TaskError.Cancelled => 0,\n\
                     TaskError.Timeout => 1,\n\
                     TaskError.InvalidTimeout => 2,\n\
                     TaskError.Limit => 3,\n\
                 },\n\
             }\n\
             let combined = await task.try_join2(result_one(), result_two())\n\
             let third = match combined {\n\
                 Ok(result) => match result {\n\
                     Ok(values) => values.0 + values.1,\n\
                     Err(error) => match error {\n\
                         FsError.NotFound => 0,\n\
                         FsError.Denied => 1,\n\
                         FsError.Limit => 2,\n\
                         FsError.InvalidPath => 3,\n\
                         FsError.IO => 4,\n\
                     },\n\
                 },\n\
                 Err(error) => match error {\n\
                     TaskError.Cancelled => 0,\n\
                     TaskError.Timeout => 1,\n\
                     TaskError.InvalidTimeout => 2,\n\
                     TaskError.Limit => 3,\n\
                 },\n\
             }\n\
             io.print_int(second + third)\n\
         }\n",
    );
}

#[test]
fn task_intrinsics_reject_unawaited_calls_and_wrong_args() {
    let result = check_one(
        "import std.task\n\
         \n\
         async fn value() -> Int {\n\
             return 1\n\
         }\n\
         \n\
         async fn main() -> Unit effects [Task] {\n\
             let pending = value()\n\
             task.join2(pending, pending)\n\
         }\n",
    );
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == Severity::Error && diagnostic.code == DiagnosticCode::E2001
        }),
        "{:?}",
        result.diagnostics
    );

    let result = check_one(
        "import std.task\n\
         \n\
         async fn value() -> Int {\n\
             return 1\n\
         }\n\
         \n\
         async fn main() -> Unit effects [Task] {\n\
             let result = await task.timeout(value(), true)\n\
         }\n",
    );
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == Severity::Error && diagnostic.code == DiagnosticCode::E2001
        }),
        "{:?}",
        result.diagnostics
    );
}
