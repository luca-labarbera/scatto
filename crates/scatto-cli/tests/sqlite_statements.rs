use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

fn scatto(args: &[&str], project: &Path, release: bool) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .current_dir(project)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive(release))
        .env(
            "SCATTO_SQLITE_ADAPTER_ARCHIVE",
            sqlite_adapter_archive(release),
        )
        .env("SCATTO_GC_STRESS", "1")
        .output()
        .expect("Scatto process must start")
}

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("Cargo integration test runs under target/debug/deps")
}

fn build_archive(manifest: &Path, package: &str, archive_name: &str, release: bool) -> PathBuf {
    let target = target_root();
    let mut command = Command::new(env!("CARGO"));
    command.args(["build", "--offline", "--locked"]);
    if release {
        command.arg("--release");
    }
    let output = command
        .args([
            "--manifest-path",
            manifest.to_str().expect("manifest path is UTF-8"),
            "--package",
            package,
            "--target-dir",
            target.to_str().expect("target path is UTF-8"),
        ])
        .output()
        .expect("native archive build process must start");
    assert!(
        output.status.success(),
        "building {package} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let profile = if release { "release" } else { "debug" };
    let archive = target.join(profile).join(archive_name);
    assert!(
        archive.is_file(),
        "archive {} must exist",
        archive.display()
    );
    archive
}

fn runtime_archive(release: bool) -> &'static Path {
    static DEBUG_ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    static RELEASE_ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    let archive = if release {
        &RELEASE_ARCHIVE
    } else {
        &DEBUG_ARCHIVE
    };
    archive
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            build_archive(
                &root.join("../../Cargo.toml"),
                "scatto-runtime",
                "libscatto_runtime.a",
                release,
            )
        })
        .as_path()
}

fn sqlite_adapter_archive(release: bool) -> &'static Path {
    static DEBUG_ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    static RELEASE_ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    let archive = if release {
        &RELEASE_ARCHIVE
    } else {
        &DEBUG_ARCHIVE
    };
    archive
        .get_or_init(|| {
            let manifest =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-sqlite-adapter/Cargo.toml");
            build_archive(
                &manifest,
                "scatto-sqlite-adapter",
                "libscatto_sqlite_adapter.a",
                release,
            )
        })
        .as_path()
}

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        Self::with_source(SOURCE)
    }

    fn with_source(source: &str) -> Self {
        static NEXT_PROJECT_ID: AtomicU64 = AtomicU64::new(1);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let project_id = NEXT_PROJECT_ID.fetch_add(1, Ordering::Relaxed);
        let root = target_root().join("tmp").join(format!(
            "cli-sqlite-statements-{}-{nonce}-{project_id}",
            std::process::id(),
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::create_dir_all(root.join("data")).expect("project data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"sqlite_statements\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
        )
        .expect("project manifest is written");
        fs::write(root.join("src/main.sctt"), source).expect("project source is written");
        Self(root)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SOURCE: &str = r#"import std.io
import std.array
import std.sql
import std.sqlite

fn first_row(rows: Array<Array<SqlValue>>) -> Result<Array<SqlValue>, DbError> {
    return match array.get(rows, 0) {
        Some(row) => Ok(row),
        None => Err(DbError.NotFound),
    }
}

fn check_closed_child(child: Statement, parent_closed: Bool) -> Result<Bool, DbError> effects [Database, FileRead, FileWrite] {
    using statement = child
    let parameters: Array<SqlValue> = array.empty()
    let query_result = sqlite.statement_query(statement, parameters)
    let reports_closed = match query_result {
        Err(DbError.Closed) => true,
        _ => false,
    }
    // Returning runs the implicit ResourceClose after parent invalidation.
    return Ok(parent_closed && reports_closed)
}

fn prepare_then_close_parent(connection: Connection) -> Result<Bool, DbError> effects [Database, FileRead, FileWrite] {
    let prepared = sqlite.prepare(connection, "SELECT 1")
    let parent_close_result = sqlite.close(connection)
    let parent_closed = match parent_close_result {
        Ok(_) => true,
        Err(_) => false,
    }
    return match prepared {
        Ok(child) => check_closed_child(child, parent_closed),
        Err(error) => Err(error),
    }
}

fn parent_close_reports_closed_statement() -> Result<Bool, DbError> effects [Database, FileRead, FileWrite] {
    let connection_result = sqlite.open_readwrite("./data/closed-parent.sqlite")
    return match connection_result {
        Ok(connection) => prepare_then_close_parent(connection),
        Err(error) => Err(error),
    }
}

fn schema_reprepare_is_transparent() -> Result<Bool, DbError> effects [Database, FileRead, FileWrite] {
    let connection = sqlite.open_readwrite("./data/schema-change.sqlite")?
    using database = connection
    let empty: Array<SqlValue> = array.empty()
    let _created = sqlite.execute(database, "CREATE TABLE schema_records (id INTEGER NOT NULL)", empty)?
    let row_value = array.push(empty, sql.int_value(42))
    let _inserted = sqlite.execute(database, "INSERT INTO schema_records VALUES (?1)", row_value)?

    let projection = sqlite.prepare(database, "SELECT * FROM schema_records")?
    using query = projection
    let before_rows = sqlite.statement_query(query, empty)?
    let before = first_row(before_rows)?
    let int_kinds: Array<SqlKind> = array.empty()
    let old_schema = array.push(int_kinds, sql.int_kind())
    let before_valid = match sql.validate_row(before, old_schema) {
        Ok(_) => true,
        Err(_) => false,
    }

    let scalar_projection = sqlite.prepare(database, "SELECT id FROM schema_records WHERE id = ?1 AND ?2 = ?2")?
    using scalar_query = scalar_projection
    let scalar_before = sqlite.statement_query_int2(scalar_query, 42, 42)?

    let _altered = sqlite.execute(database, "ALTER TABLE schema_records ADD COLUMN label TEXT NOT NULL DEFAULT 'fresh'", empty)?
    let after_rows = sqlite.statement_query(query, empty)?
    let after = first_row(after_rows)?
    let after_width = array.len(after)
    let stale_schema = sql.validate_row(after, old_schema)
    let width_mismatch = match stale_schema {
        Err(DbError.TypeMismatch) => true,
        _ => false,
    }
    let new_schema_first = array.push(int_kinds, sql.int_kind())
    let new_schema = array.push(new_schema_first, sql.text_kind())
    let new_schema_valid = match sql.validate_row(after, new_schema) {
        Ok(_) => true,
        Err(_) => false,
    }
    let scalar_after = sqlite.statement_query_int2(scalar_query, 42, 42)?

    let invalidated_projection = sqlite.prepare(database, "SELECT id FROM schema_records")?
    using invalidated_query = invalidated_projection
    let _dropped = sqlite.execute(database, "DROP TABLE schema_records", empty)?
    let invalidated = sqlite.statement_query(invalidated_query, empty)
    let invalid_schema = match invalidated {
        Err(DbError.Sqlite) => true,
        _ => false,
    }

    return Ok(before_valid && after_width == 2 && width_mismatch && new_schema_valid && scalar_before == 42 && scalar_after == 42 && invalid_schema)
}

fn run() -> Result<Unit, DbError> effects [Console, Database, FileRead, FileWrite] {
    if !schema_reprepare_is_transparent()? { return Err(DbError.TypeMismatch) }
    let connection = sqlite.open_readwrite("./data/statements.sqlite")?
    using database = connection
    let empty: Array<SqlValue> = array.empty()
    let _created = sqlite.execute(database, "CREATE TABLE records (id INTEGER PRIMARY KEY, label TEXT NOT NULL)", empty)?

    let insert = sqlite.prepare(database, "INSERT INTO records (id, label) VALUES (?1, ?2)")?
    using insert_statement = insert
    let no_parameters: Array<SqlValue> = array.empty()
    let wrong_count = sqlite.statement_execute(insert_statement, no_parameters)
    let wrong_count_rejected = match wrong_count {
        Err(DbError.Limit) => true,
        Ok(_) => false,
        Err(_) => false,
    }
    if !wrong_count_rejected { return Err(DbError.TypeMismatch) }

    let first_parameters = array.push(no_parameters, sql.int_value(1))
    let first_parameters_with_label = array.push(first_parameters, sql.text_value("uno"))
    let first_changes = sqlite.statement_execute(insert_statement, first_parameters_with_label)?
    let duplicate_id = array.push(no_parameters, sql.int_value(1))
    let duplicate_parameters = array.push(duplicate_id, sql.text_value("duplicate"))
    let duplicate_insert = sqlite.statement_execute(insert_statement, duplicate_parameters)
    let duplicate_rejected = match duplicate_insert {
        Err(DbError.Sqlite) => true,
        Ok(_) => false,
        Err(_) => false,
    }
    if !duplicate_rejected { return Err(DbError.TypeMismatch) }

    let second_parameters = array.push(no_parameters, sql.int_value(2))
    let second_parameters_with_label = array.push(second_parameters, sql.text_value("due"))
    let second_changes = sqlite.statement_execute(insert_statement, second_parameters_with_label)?
    if first_changes != 1 || second_changes != 1 { return Err(DbError.TypeMismatch) }
    let write_query = sqlite.statement_query(insert_statement, first_parameters_with_label)
    let write_query_rejected = match write_query {
        Err(DbError.Sqlite) => true,
        Ok(_) => false,
        Err(_) => false,
    }
    if !write_query_rejected { return Err(DbError.TypeMismatch) }

    let scalar_select = sqlite.prepare(database, "SELECT ?1 * 10 + ?2")?
    using scalar_query = scalar_select
    let scalar_first = sqlite.statement_query_int2(scalar_query, 1, 3)?
    let scalar_second = sqlite.statement_query_int2(scalar_query, 4, 2)?
    if scalar_first != 13 || scalar_second != 42 { return Err(DbError.TypeMismatch) }

    let select = sqlite.prepare(database, "SELECT id, label FROM records WHERE id = ?1")?
    using query = select
    let first_id = array.push(no_parameters, sql.int_value(1))
    let first_rows = sqlite.statement_query(query, first_id)?
    let first = first_row(first_rows)?
    let first_id_result = match array.get(first, 0) {
        Some(value) => sql.as_int(value),
        None => Err(DbError.NotFound),
    }
    let first_id_value = first_id_result?
    let first_label_result = match array.get(first, 1) {
        Some(value) => sql.as_text(value),
        None => Err(DbError.NotFound),
    }
    let first_label = first_label_result?

    let second_id = array.push(no_parameters, sql.int_value(2))
    let second_rows = sqlite.statement_query(query, second_id)?
    let second = first_row(second_rows)?
    let second_id_result = match array.get(second, 0) {
        Some(value) => sql.as_int(value),
        None => Err(DbError.NotFound),
    }
    let second_id_value = second_id_result?
    let second_label_result = match array.get(second, 1) {
        Some(value) => sql.as_text(value),
        None => Err(DbError.NotFound),
    }
    let second_label = second_label_result?
    if first_id_value != 1 || first_label != "uno" || second_id_value != 2 || second_label != "due" {
        return Err(DbError.TypeMismatch)
    }

    let wrong_query_count = sqlite.statement_query(query, no_parameters)
    let wrong_query_count_rejected = match wrong_query_count {
        Err(DbError.Limit) => true,
        Ok(_) => false,
        Err(_) => false,
    }
    if !wrong_query_count_rejected { return Err(DbError.TypeMismatch) }

    let parent_close_reports_closed = parent_close_reports_closed_statement()?
    if !parent_close_reports_closed {
        return Err(DbError.TypeMismatch)
    }

    io.print("sqlite-statements-ok")
    return Ok(())
}

fn main() -> Unit effects [Console, Database, FileRead, FileWrite] {
    let outcome = run()
    let _reported = match outcome {
        Ok(_) => io.print("sqlite-statements-main-ok"),
        Err(_) => io.print("sqlite-statements-failed"),
    }
}
"#;

#[test]
fn sqlite_reusable_statements_bind_query_close_and_cleanup() {
    let project = TempProject::new();
    let check = scatto(&["check", "--locked"], &project.0, false);
    assert!(
        check.status.success(),
        "SQLite reusable statement API should type-check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let run = scatto(
        &[
            "run",
            "--allow",
            "filesystem_read",
            "--allow",
            "filesystem_write",
        ],
        &project.0,
        false,
    );
    assert!(
        run.status.success(),
        "SQLite reusable statements should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "sqlite-statements-ok\nsqlite-statements-main-ok\n"
    );
    assert!(run.stderr.is_empty());

    let release_project = TempProject::new();
    let release_build = scatto(
        &["build", "--release", "--locked"],
        &release_project.0,
        true,
    );
    assert!(
        release_build.status.success(),
        "SQLite reusable statements should build in Release:\n{}",
        String::from_utf8_lossy(&release_build.stderr)
    );
    let release_data_root = fs::canonicalize(release_project.0.join("data"))
        .expect("Release project data directory is canonicalized");
    let extracted_dir = release_project.0.join("extracted");
    fs::create_dir_all(&extracted_dir).expect("extracted executable directory is created");
    let extracted_program = extracted_dir.join("transaction-program");
    fs::copy(release_project.0.join("dist/program"), &extracted_program)
        .expect("Release executable is copied to an extraction directory");
    let release_run = Command::new(&extracted_program)
        .current_dir(&release_project.0)
        .env("SCATTO_GC_STRESS", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &release_data_root)
        .env("SCATTO_FS_WRITE_ROOT_COUNT", "1")
        .env("SCATTO_FS_WRITE_ROOT_0", &release_data_root)
        .output()
        .expect("Release program must start");
    assert!(
        release_run.status.success(),
        "SQLite reusable statements should run in Release:\n{}",
        String::from_utf8_lossy(&release_run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&release_run.stdout),
        "sqlite-statements-ok\nsqlite-statements-main-ok\n"
    );
    assert!(release_run.stderr.is_empty());

    fs::write(project.0.join("src/main.sctt"), STALE_SOURCE)
        .expect("stale-handle source is written");
    let stale_use = scatto(&["check", "--json", "--locked"], &project.0, false);
    assert!(
        !stale_use.status.success(),
        "using a statement after close_statement must be rejected"
    );
    assert!(stale_use.stderr.is_empty());
    let report: Value = serde_json::from_slice(&stale_use.stdout)
        .expect("stale statement check returns diagnostic JSON");
    assert_eq!(report["success"], false);
    let diagnostics = report["diagnostics"]
        .as_array()
        .expect("diagnostics is an array");
    let stale_diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E4001")
        .expect("use-after-close reports E4001");
    let use_start = STALE_SOURCE
        .find("sqlite.statement_query(statement, parameters)")
        .expect("stale query call exists")
        + "sqlite.statement_query(".len();
    let use_end = use_start + "statement".len();
    assert_eq!(stale_diagnostic["primary"]["path"], "src/main.sctt");
    assert_eq!(
        stale_diagnostic["primary"]["start_byte"].as_u64(),
        Some(use_start as u64),
        "use-after-close must start at the stale `statement` argument: {stale_diagnostic:#}"
    );
    assert_eq!(
        stale_diagnostic["primary"]["end_byte"].as_u64(),
        Some(use_end as u64),
        "use-after-close must end after the stale `statement` argument: {stale_diagnostic:#}"
    );
}

#[test]
fn sqlite_transactions_commit_rollback_and_using_cleanup() {
    let project = TempProject::with_source(TRANSACTION_SOURCE);
    let check = scatto(&["check", "--locked"], &project.0, false);
    assert!(
        check.status.success(),
        "SQLite transaction API should type-check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let run = scatto(
        &[
            "run",
            "--allow",
            "filesystem_read",
            "--allow",
            "filesystem_write",
        ],
        &project.0,
        false,
    );
    assert!(
        run.status.success(),
        "SQLite transactions should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "sqlite-transactions-ok\nsqlite-transactions-main-ok\n"
    );
    assert!(run.stderr.is_empty());

    let release_project = TempProject::with_source(TRANSACTION_SOURCE);
    let release_build = scatto(
        &["build", "--release", "--locked"],
        &release_project.0,
        true,
    );
    assert!(
        release_build.status.success(),
        "SQLite transactions should build in Release:\n{}",
        String::from_utf8_lossy(&release_build.stderr)
    );
    let release_data_root = fs::canonicalize(release_project.0.join("data"))
        .expect("Release project data directory is canonicalized");
    let extracted_dir = release_project.0.join("extracted");
    fs::create_dir_all(&extracted_dir).expect("extracted executable directory is created");
    let extracted_program = extracted_dir.join("transaction-program");
    fs::copy(release_project.0.join("dist/program"), &extracted_program)
        .expect("Release transaction executable is copied to an extraction directory");
    let release_run = Command::new(&extracted_program)
        .current_dir(&release_project.0)
        .env("SCATTO_GC_STRESS", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &release_data_root)
        .env("SCATTO_FS_WRITE_ROOT_COUNT", "1")
        .env("SCATTO_FS_WRITE_ROOT_0", &release_data_root)
        .output()
        .expect("Release program must start");
    assert!(
        release_run.status.success(),
        "SQLite transactions should run in Release:\n{}",
        String::from_utf8_lossy(&release_run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&release_run.stdout),
        "sqlite-transactions-ok\nsqlite-transactions-main-ok\n"
    );
    assert!(release_run.stderr.is_empty());

    let extracted_root = release_project.0.join("extracted-package");
    let extracted_data = extracted_root.join("data");
    fs::create_dir_all(&extracted_data).expect("extracted package data directory is created");
    let extracted_program = extracted_root.join("program");
    fs::copy(release_project.0.join("dist/program"), &extracted_program)
        .expect("Release executable is copied into the extracted package");
    let extracted_data_root = fs::canonicalize(&extracted_data)
        .expect("extracted package data directory is canonicalized");
    let extracted_run = Command::new(&extracted_program)
        .current_dir(&extracted_root)
        .env("SCATTO_GC_STRESS", "1")
        .env("SCATTO_FS_READ_ROOT_COUNT", "1")
        .env("SCATTO_FS_READ_ROOT_0", &extracted_data_root)
        .env("SCATTO_FS_WRITE_ROOT_COUNT", "1")
        .env("SCATTO_FS_WRITE_ROOT_0", &extracted_data_root)
        .output()
        .expect("copied Release executable must start");
    assert!(
        extracted_run.status.success(),
        "copied SQLite program should run from an extracted package:\n{}",
        String::from_utf8_lossy(&extracted_run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&extracted_run.stdout),
        "sqlite-transactions-ok\nsqlite-transactions-main-ok\n"
    );
    assert!(extracted_run.stderr.is_empty());

    fs::write(project.0.join("src/main.sctt"), STALE_TRANSACTION_SOURCE)
        .expect("stale transaction source is written");
    let stale_use = scatto(&["check", "--json", "--locked"], &project.0, false);
    assert!(!stale_use.status.success());
    assert!(stale_use.stderr.is_empty());
    let report: Value = serde_json::from_slice(&stale_use.stdout)
        .expect("stale transaction check returns diagnostic JSON");
    assert_eq!(report["success"], false);
    let diagnostics = report["diagnostics"]
        .as_array()
        .expect("diagnostics is an array");
    for (call, variable) in [
        ("sqlite.rollback(after_commit)", "after_commit"),
        ("sqlite.commit(after_rollback)", "after_rollback"),
    ] {
        let use_start = STALE_TRANSACTION_SOURCE
            .find(call)
            .expect("stale transaction call exists")
            + call
                .find(variable)
                .expect("stale transaction argument exists");
        let use_end = use_start + variable.len();
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| {
                diagnostic["code"] == "E4001"
                    && diagnostic["primary"]["start_byte"].as_u64() == Some(use_start as u64)
            })
            .expect("use-after-consume reports E4001 at the stale argument");
        assert_eq!(diagnostic["primary"]["path"], "src/main.sctt");
        assert_eq!(
            diagnostic["primary"]["end_byte"].as_u64(),
            Some(use_end as u64)
        );
    }
}

const TRANSACTION_SOURCE: &str = r#"import std.array
import std.io
import std.sql
import std.sqlite

fn rollback_explicit(transaction: Transaction) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    return sqlite.rollback(transaction)
}

fn return_error() -> Result<Unit, DbError> {
    return Err(DbError.NotFound)
}

fn insert_then_leave_transaction(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    using _transaction = sqlite.begin(database)?
    let empty: Array<SqlValue> = array.empty()
    let id_parameters = array.push(empty, sql.int_value(3))
    let row_parameters = array.push(id_parameters, sql.text_value("tre"))
    let _changes = sqlite.execute(database, "INSERT INTO records (id, label) VALUES (?1, ?2)", row_parameters)?
    return Ok(())
}

fn insert_then_scope_exit(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    if true {
        using _transaction = sqlite.begin(database)?
        let empty: Array<SqlValue> = array.empty()
        let id_parameters = array.push(empty, sql.int_value(4))
        let row_parameters = array.push(id_parameters, sql.text_value("quattro"))
        let _changes = sqlite.execute(database, "INSERT INTO records (id, label) VALUES (?1, ?2)", row_parameters)?
    }
    return Ok(())
}

fn insert_then_propagate(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    using _transaction = sqlite.begin(database)?
    let empty: Array<SqlValue> = array.empty()
    let id_parameters = array.push(empty, sql.int_value(5))
    let row_parameters = array.push(id_parameters, sql.text_value("cinque"))
    let _changes = sqlite.execute(database, "INSERT INTO records (id, label) VALUES (?1, ?2)", row_parameters)?
    let _unreachable = return_error()?
    return Ok(())
}

fn insert_then_break(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    let mut index = 0
    while index < 1 {
        using _transaction = sqlite.begin(database)?
        let empty: Array<SqlValue> = array.empty()
        let id_parameters = array.push(empty, sql.int_value(6))
        let row_parameters = array.push(id_parameters, sql.text_value("sei"))
        let _changes = sqlite.execute(database, "INSERT INTO records (id, label) VALUES (?1, ?2)", row_parameters)?
        index = index + 1
        break
    }
    return Ok(())
}

fn insert_then_continue(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    let mut index = 0
    while index < 1 {
        using _transaction = sqlite.begin(database)?
        let empty: Array<SqlValue> = array.empty()
        let id_parameters = array.push(empty, sql.int_value(7))
        let row_parameters = array.push(id_parameters, sql.text_value("sette"))
        let _changes = sqlite.execute(database, "INSERT INTO records (id, label) VALUES (?1, ?2)", row_parameters)?
        index = index + 1
        continue
    }
    return Ok(())
}

fn count_for(connection: Connection, id: Int) -> Result<Int, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    let empty: Array<SqlValue> = array.empty()
    let parameters = array.push(empty, sql.int_value(id))
    return sqlite.query_int(database, "SELECT count(*) FROM records WHERE id = ?1", parameters)
}

fn run() -> Result<Unit, DbError> effects [Console, Database, FileRead, FileWrite] {
    let connection = sqlite.open_readwrite("./data/transactions.sqlite")?
    using database = connection
    let empty: Array<SqlValue> = array.empty()
    let _created = sqlite.execute(database, "CREATE TABLE records (id INTEGER PRIMARY KEY, label TEXT NOT NULL)", empty)?

    let active = sqlite.begin(database)?
    let _active_rolled_back = rollback_explicit(active)?

    let insert = sqlite.prepare(database, "INSERT INTO records (id, label) VALUES (?1, ?2)")?
    using statement = insert

    let committed = sqlite.begin(database)?
    let first_id = array.push(empty, sql.int_value(1))
    let first_parameters = array.push(first_id, sql.text_value("uno"))
    let first_result = sqlite.statement_execute(statement, first_parameters)
    let first_changes = match first_result {
        Ok(changes) => changes,
        Err(_) => 0,
    }
    if first_changes != 1 {
        let _rolled_back = sqlite.rollback(committed)?
        return Err(DbError.TypeMismatch)
    }
    let _committed = sqlite.commit(committed)?

    let rolled_back = sqlite.begin(database)?
    let second_id = array.push(empty, sql.int_value(2))
    let second_parameters = array.push(second_id, sql.text_value("due"))
    let second_result = sqlite.statement_execute(statement, second_parameters)
    let second_changes = match second_result {
        Ok(changes) => changes,
        Err(_) => 0,
    }
    if second_changes != 1 {
        let _rolled_back = sqlite.rollback(rolled_back)?
        return Err(DbError.TypeMismatch)
    }
    let _rolled_back = sqlite.rollback(rolled_back)?

    let _rollback_scope = insert_then_leave_transaction(sqlite.open_readwrite("./data/transactions.sqlite")?)?
    let _normal_scope = insert_then_scope_exit(sqlite.open_readwrite("./data/transactions.sqlite")?)?
    let propagated = match insert_then_propagate(sqlite.open_readwrite("./data/transactions.sqlite")?) {
        Err(DbError.NotFound) => true,
        _ => false,
    }
    if !propagated { return Err(DbError.TypeMismatch) }
    let _break_scope = insert_then_break(sqlite.open_readwrite("./data/transactions.sqlite")?)?
    let _continue_scope = insert_then_continue(sqlite.open_readwrite("./data/transactions.sqlite")?)?
    let committed_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 1)?
    let explicit_rollback_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 2)?
    let scope_rollback_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 3)?
    let normal_exit_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 4)?
    let propagated_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 5)?
    let break_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 6)?
    let continue_count = count_for(sqlite.open_readwrite("./data/transactions.sqlite")?, 7)?
    if committed_count != 1 || explicit_rollback_count != 0 || scope_rollback_count != 0 || normal_exit_count != 0 || propagated_count != 0 || break_count != 0 || continue_count != 0 {
        return Err(DbError.TypeMismatch)
    }
    io.print("sqlite-transactions-ok")
    return Ok(())
}

fn main() -> Unit effects [Console, Database, FileRead, FileWrite] {
    let outcome = run()
    let _reported = match outcome {
        Ok(_) => io.print("sqlite-transactions-main-ok"),
        Err(_) => io.print("sqlite-transactions-failed"),
    }
}
"#;

const STALE_SOURCE: &str = r#"import std.array
import std.sql
import std.sqlite

fn run() -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    let connection = sqlite.open_readwrite("./data/stale.sqlite")?
    using database = connection
    let statement = sqlite.prepare(database, "SELECT 1")?
    sqlite.close_statement(statement)?
    let parameters: Array<SqlValue> = array.empty()
    let _rows = sqlite.statement_query(statement, parameters)?
    return Ok(())
}

fn main() -> Unit effects [Database, FileRead, FileWrite] {
    let _outcome = run()
}
"#;

const STALE_TRANSACTION_SOURCE: &str = r#"import std.sqlite

fn after_commit(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    let after_commit = sqlite.begin(database)?
    sqlite.commit(after_commit)?
    sqlite.rollback(after_commit)?
    return Ok(())
}

fn after_rollback(connection: Connection) -> Result<Unit, DbError> effects [Database, FileRead, FileWrite] {
    using database = connection
    let after_rollback = sqlite.begin(database)?
    sqlite.rollback(after_rollback)?
    sqlite.commit(after_rollback)?
    return Ok(())
}

fn main() -> Unit {}
"#;
