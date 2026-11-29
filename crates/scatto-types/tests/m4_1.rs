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

fn diagnostics<'a>(source: &'a str, result: &CheckResult) -> Vec<(DiagnosticCode, &'a str)> {
    result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| {
            let span = diagnostic.primary.as_ref().expect("primary span");
            (diagnostic.code, &source[span.start_byte()..span.end_byte()])
        })
        .collect()
}

#[test]
fn async_call_is_lazy_at_the_type_level_and_await_consumes_the_task() {
    let result = assert_ok(
        "async fn increment(value: Int) -> Int {\n\
         \x20   return value + 1\n\
         }\n\
         \n\
         async fn main() -> Unit effects [Task] {\n\
         \x20   let task = increment(41)\n\
         \x20   let value = await task\n\
         \x20   if value != 42 {\n\
         \x20       return\n\
         \x20   }\n\
         }\n",
    );
    let program = result.program.expect("typed program");
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("main module")
        .function("main")
        .expect("main function");
    assert!(main.signature.is_async);
}

#[test]
fn await_outside_async_function_reports_e5003_at_the_await_expression() {
    let source = "async fn value() -> Int {\n\
                  \x20   return 1\n\
                  }\n\
                  \n\
                  fn main() -> Unit effects [Task] {\n\
                  \x20   let task = value()\n\
                  \x20   let _result = await task\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E5003, "await task")]
    );
}

#[test]
fn await_requires_the_task_effect_at_its_span() {
    let source = "async fn value() -> Int {\n\
                  \x20   return 1\n\
                  }\n\
                  \n\
                  async fn main() -> Unit {\n\
                  \x20   let task = value()\n\
                  \x20   let _result = await task\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E3001, "await task")]
    );
}

#[test]
fn discarded_task_reports_e5002_at_the_call() {
    let source = "async fn side_effect() -> Unit {\n\
                  }\n\
                  \n\
                  async fn main() -> Unit effects [Task] {\n\
                  \x20   side_effect()\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E5002, "side_effect()")]
    );
}

#[test]
fn task_must_be_consumed_on_every_branch_and_only_once() {
    let branch_source = "async fn value() -> Int {\n\
                         \x20   return 1\n\
                         }\n\
                         \n\
                         async fn main(flag: Bool) -> Unit effects [Task] {\n\
                         \x20   let task = value()\n\
                         \x20   if flag {\n\
                         \x20       let _result = await task\n\
                         \x20   }\n\
                         }\n";
    let branch_result = check_one(branch_source);
    assert_eq!(
        diagnostics(branch_source, &branch_result),
        [(
            DiagnosticCode::E5002,
            "if flag {\n        let _result = await task\n    }"
        )]
    );

    let double_source = "async fn value() -> Int {\n\
                         \x20   return 1\n\
                         }\n\
                         \n\
                         async fn main() -> Unit effects [Task] {\n\
                         \x20   let task = value()\n\
                         \x20   let _first = await task\n\
                         \x20   let _second = await task\n\
                         }\n";
    let double_result = check_one(double_source);
    assert_eq!(
        diagnostics(double_source, &double_result),
        [(DiagnosticCode::E5002, "task")]
    );
}

#[test]
fn tasks_are_rejected_in_parameters_and_return_types() {
    let source = "fn pass(input: Task<Int>) -> Task<Int> {\n\
                  \x20   return input\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [
            (DiagnosticCode::E5002, "pass"),
            (DiagnosticCode::E5002, "input"),
        ]
    );
}

#[test]
fn live_using_resource_cannot_cross_await() {
    let source = "import std.fs\n\
                  \n\
                  async fn value() -> Int {\n\
                  \x20   return 1\n\
                  }\n\
                  \n\
                  async fn main() -> Result<Unit, FsError> effects [FileRead, Task] {\n\
                  \x20   using _file = fs.open(\"data.txt\")?\n\
                  \x20   let task = value()\n\
                  \x20   let _value = await task\n\
                  \x20   return Ok(())\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E4002, "await task")]
    );
}

#[test]
fn async_task_payload_rejects_resource_parameters_and_results() {
    let source = "async fn pass(file: ReadFile) -> ReadFile {\n\
                  \x20   return file\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [
            (DiagnosticCode::E5002, "pass"),
            (DiagnosticCode::E5002, "file"),
        ]
    );
}

#[test]
fn async_generic_function_is_staged_at_its_name() {
    let source = "async fn identity<T>(value: T) -> T {\n\
                  \x20   return value\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E0003, "identity")]
    );
}

#[test]
fn ordinary_resource_cannot_cross_await() {
    let source = "import std.fs\n\
                  \n\
                  async fn value() -> Int {\n\
                  \x20   return 1\n\
                  }\n\
                  \n\
                  async fn main() -> Result<Unit, FsError> effects [FileRead, Task] {\n\
                  \x20   let file = fs.open(\"data.txt\")?\n\
                  \x20   let task = value()\n\
                  \x20   let _value = await task\n\
                  \x20   fs.close_read(file)\n\
                  \x20   return Ok(())\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E4002, "await task")]
    );
}

#[test]
fn resource_bearing_result_cannot_cross_await() {
    let source = "import std.fs\n\
                  \n\
                  async fn value() -> Int {\n\
                  \x20   return 1\n\
                  }\n\
                  \n\
                  async fn main() -> Result<Unit, FsError> effects [FileRead, Task] {\n\
                  \x20   let pending = fs.open(\"data.txt\")\n\
                  \x20   let task = value()\n\
                  \x20   let _value = await task\n\
                  \x20   let _closed = match pending {\n\
                  \x20       Ok(file) => fs.close_read(file),\n\
                  \x20       Err(_) => (),\n\
                  \x20   }\n\
                  \x20   return Ok(())\n\
                  }\n";
    let result = check_one(source);
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E4002, "await task")]
    );
}

#[test]
fn ordinary_resource_cannot_live_across_async_while_header() {
    let source = "import std.fs\n\
                  \n\
                  async fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
                  \x20   let file = fs.open(\"data.txt\")?\n\
                  \x20   let stop = 0\n\
                  \x20   while stop > 100 {\n\
                  \x20       let _probe = fs.read_chunk(file, 0)\n\
                  \x20   }\n\
                  \x20   fs.close_read(file)\n\
                  \x20   return Ok(())\n\
                  }\n";
    let result = check_one(source);
    let codes = diagnostics(source, &result)
        .into_iter()
        .map(|(code, _)| code)
        .collect::<Vec<_>>();
    assert_eq!(codes, [DiagnosticCode::E4002]);
}

#[test]
fn resource_bearing_result_cannot_live_across_async_while_header() {
    let source = "import std.fs\n\
                  \n\
                  async fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
                  \x20   let pending = fs.open(\"data.txt\")\n\
                  \x20   let stop = 0\n\
                  \x20   while stop > 100 {\n\
                  \x20       let _probe = stop\n\
                  \x20   }\n\
                  \x20   let _closed = match pending {\n\
                  \x20       Ok(file) => fs.close_read(file),\n\
                  \x20       Err(_) => (),\n\
                  \x20   }\n\
                  \x20   return Ok(())\n\
                  }\n";
    let result = check_one(source);
    let codes = diagnostics(source, &result)
        .into_iter()
        .map(|(code, _)| code)
        .collect::<Vec<_>>();
    assert_eq!(codes, [DiagnosticCode::E4002]);
}

#[test]
fn using_resource_across_async_while_header_is_accepted() {
    assert_ok(
        "import std.fs\n\
         \n\
         async fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
         \x20   using file = fs.open(\"data.txt\")?\n\
         \x20   let stop = 0\n\
         \x20   while stop > 100 {\n\
         \x20       let _probe = fs.read_chunk(file, 0)\n\
         \x20   }\n\
         \x20   return Ok(())\n\
         }\n",
    );
}

#[test]
fn ordinary_resource_in_non_async_while_is_accepted() {
    assert_ok(
        "import std.fs\n\
         \n\
         fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
         \x20   let file = fs.open(\"data.txt\")?\n\
         \x20   let stop = 0\n\
         \x20   while stop > 100 {\n\
         \x20       let _probe = fs.read_chunk(file, 0)\n\
         \x20   }\n\
         \x20   fs.close_read(file)\n\
         \x20   return Ok(())\n\
         }\n",
    );
}
