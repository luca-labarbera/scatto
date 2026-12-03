use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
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
fn direct_sqlite_connection_can_remain_live_across_await() {
    let source = r#"import std.array
import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let connection = sqlite.open_readwrite("async.sqlite")?
    let pending = value()
    let _value = await pending
    let parameters: Array<SqlValue> = array.empty()
    let _queried = sqlite.query_int(connection, "SELECT 1", parameters)?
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
fn direct_sqlite_connection_can_remain_live_at_an_async_loop_checkpoint() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let connection = sqlite.open_readwrite("async-loop.sqlite")?
    while true {
        let pending = value()
        let _value = await pending
        break
    }
    let _closed = sqlite.close(connection)?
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
fn sqlite_statement_remains_forbidden_across_await() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let connection = sqlite.open_readwrite("statement.sqlite")?
    using database = connection
    let statement = sqlite.prepare(database, "SELECT 1")?
    let pending = value()
    let _value = await pending
    sqlite.close_statement(statement)?
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E4002, "await pending"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn sqlite_transaction_remains_forbidden_across_await() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let connection = sqlite.open_readwrite("transaction.sqlite")?
    using database = connection
    let transaction = sqlite.begin(database)?
    let pending = value()
    let _value = await pending
    sqlite.rollback(transaction)?
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E4002, "await pending"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn sqlite_statement_and_transaction_cannot_cross_async_loop_checkpoints() {
    for (resource, operation) in [
        (
            "Statement",
            "using held = sqlite.prepare(database, \"SELECT 1\")?",
        ),
        ("Transaction", "using held = sqlite.begin(database)?"),
    ] {
        let source = format!(
            r#"import std.sqlite

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {{
    let connection = sqlite.open_readwrite("loop.sqlite")?
    using database = connection
    {operation}
    let mut count = 0
    while count < 2 {{
        count = count + 1
    }}
    return Ok(())
}}
"#
        );
        let result = check_one(&source);
        assert!(
            result.diagnostics.iter().any(|diagnostic| {
                diagnostic.severity == Severity::Error
                    && diagnostic.code == DiagnosticCode::E4002
                    && diagnostic
                        .message
                        .contains("cannot remain live across a loop")
            }),
            "{resource} must not cross an async-loop checkpoint: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn using_sqlite_statement_remains_forbidden_at_async_loop_checkpoint() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    using connection = sqlite.open_readwrite("statement-loop.sqlite")?
    using statement = sqlite.prepare(connection, "SELECT 1")?
    let _before = sqlite.statement_query_int2(statement, 1, 2)?
    while true {
        let pending = value()
        let _value = await pending
        break
    }
    let _after = sqlite.statement_query_int2(statement, 1, 2)?
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(
            &result,
            source,
            DiagnosticCode::E4002,
            "while true {\n        let pending = value()\n        let _value = await pending\n        break\n    }",
        ),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn using_sqlite_transaction_remains_forbidden_at_async_loop_checkpoint() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    using connection = sqlite.open_readwrite("transaction-loop.sqlite")?
    using _transaction = sqlite.begin(connection)?
    while true {
        let pending = value()
        let _value = await pending
        break
    }
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(
            &result,
            source,
            DiagnosticCode::E4002,
            "while true {\n        let pending = value()\n        let _value = await pending\n        break\n    }",
        ),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn resource_bearing_sqlite_result_remains_forbidden_across_await() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn main() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let opened = sqlite.open_readwrite("wrapped.sqlite")
    let pending = value()
    let _value = await pending
    let connection = opened?
    sqlite.close(connection)?
    return Ok(())
}
"#;
    let result = check_one(source);
    assert!(
        has_error_at(&result, source, DiagnosticCode::E4002, "await pending"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn sqlite_connection_cannot_be_an_async_parameter() {
    let source = r#"import std.sqlite

async fn value() -> Int {
    return 7
}

async fn use_connection(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite, Task] {
    let pending = value()
    let _value = await pending
    sqlite.close(connection)?
    return Ok(())
}

fn main() -> Unit {}
"#;
    let result = check_one(source);
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == Severity::Error && diagnostic.code == DiagnosticCode::E5002
        }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn sqlite_connection_cannot_be_stored_in_a_user_aggregate() {
    let source = r#"import std.sqlite

struct Holder {
    connection: Connection,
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
