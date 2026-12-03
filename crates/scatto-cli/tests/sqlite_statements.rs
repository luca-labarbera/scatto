use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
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
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let root = target_root().join("tmp").join(format!(
            "cli-sqlite-statements-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::create_dir_all(root.join("data")).expect("project data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"sqlite_statements\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
        )
        .expect("project manifest is written");
        fs::write(root.join("src/main.sctt"), SOURCE).expect("project source is written");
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

fn run() -> Result<Unit, DbError> effects [Console, Database, FileRead, FileWrite] {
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
    let release_run = Command::new(release_project.0.join("dist/program"))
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
