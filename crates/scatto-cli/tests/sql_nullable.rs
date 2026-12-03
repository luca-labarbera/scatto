use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

fn scatto(args: &[&str], project: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(args)
        .current_dir(project)
        .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
        .env("SCATTO_SQLITE_ADAPTER_ARCHIVE", sqlite_adapter_archive())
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

fn build_archive(manifest: &Path, package: &str, archive_name: &str) -> PathBuf {
    let target = target_root();
    let output = Command::new(env!("CARGO"))
        .args([
            "build",
            "--offline",
            "--locked",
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
    let archive = target.join("debug").join(archive_name);
    assert!(
        archive.is_file(),
        "archive {} must exist",
        archive.display()
    );
    archive
}

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            build_archive(
                &root.join("../../Cargo.toml"),
                "scatto-runtime",
                "libscatto_runtime.a",
            )
        })
        .as_path()
}

fn sqlite_adapter_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let manifest =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../scatto-sqlite-adapter/Cargo.toml");
            build_archive(
                &manifest,
                "scatto-sqlite-adapter",
                "libscatto_sqlite_adapter.a",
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
        let root = target_root()
            .join("tmp")
            .join(format!("cli-sql-nullable-{}-{nonce}", std::process::id()));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::create_dir_all(root.join("data")).expect("project data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"sql_nullable\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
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
import std.text

fn rejected(row: Array<SqlValue>, schema: Array<SqlKind>) -> Bool {
    return match sql.validate_row(row, schema) {
        Ok(_) => false,
        Err(_) => true,
    }
}

fn require(value: Bool) -> Result<Unit, DbError> {
    return match value {
        true => Ok(()),
        false => Err(DbError.TypeMismatch),
    }
}

fn first_cell(rows: Array<Array<SqlValue>>) -> Result<SqlValue, DbError> {
    return match array.get(rows, 0) {
        Some(row) => match array.get(row, 0) {
            Some(value) => Ok(value),
            None => Err(DbError.NotFound),
        },
        None => Err(DbError.NotFound),
    }
}

fn rejects_optional_int(value: SqlValue) -> Bool {
    return match sql.as_optional_int(value) {
        Ok(_) => false,
        Err(_) => true,
    }
}

fn rejects_optional_float(value: SqlValue) -> Bool {
    return match sql.as_optional_float(value) {
        Ok(_) => false,
        Err(_) => true,
    }
}

fn rejects_optional_text(value: SqlValue) -> Bool {
    return match sql.as_optional_text(value) {
        Ok(_) => false,
        Err(_) => true,
    }
}

fn rejects_optional_blob(value: SqlValue) -> Bool {
    return match sql.as_optional_blob(value) {
        Ok(_) => false,
        Err(_) => true,
    }
}

fn rejects_optional_bool(value: SqlValue) -> Bool {
    return match sql.as_optional_bool(value) {
        Ok(_) => false,
        Err(_) => true,
    }
}

fn run() -> Result<Unit, DbError> effects [Console, Database, FileRead, FileWrite] {
    let null_int_ok = match sql.as_optional_int(sql.null_value())? {
        None => true,
        Some(_) => false,
    }
    let _check_null_int = require(null_int_ok)?
    let null_float_ok = match sql.as_optional_float(sql.null_value())? {
        None => true,
        Some(_) => false,
    }
    let _check_null_float = require(null_float_ok)?
    let null_text_ok = match sql.as_optional_text(sql.null_value())? {
        None => true,
        Some(_) => false,
    }
    let _check_null_text = require(null_text_ok)?
    let null_blob_ok = match sql.as_optional_blob(sql.null_value())? {
        None => true,
        Some(_) => false,
    }
    let _check_null_blob = require(null_blob_ok)?
    let null_bool_ok = match sql.as_optional_bool(sql.null_value())? {
        None => true,
        Some(_) => false,
    }
    let _check_null_bool = require(null_bool_ok)?

    let int_ok = match sql.as_optional_int(sql.int_value(42))? {
        Some(value) => value == 42,
        _ => false,
    }
    let _check_int = require(int_ok)?
    let float_ok = match sql.as_optional_float(sql.float_value(2.5))? {
        Some(value) => value == 2.5,
        _ => false,
    }
    let _check_float = require(float_ok)?
    let text_ok = match sql.as_optional_text(sql.text_value("value"))? {
        Some(value) => value == "value",
        _ => false,
    }
    let _check_text = require(text_ok)?
    let blob = text.to_utf8("blob")
    let blob_ok = match sql.as_optional_blob(sql.blob_value(blob))? {
        Some(value) => value == blob,
        _ => false,
    }
    let _check_blob = require(blob_ok)?
    let bool_ok = match sql.as_optional_bool(sql.bool_value(true))? {
        Some(value) => value,
        _ => false,
    }
    let _check_bool = require(bool_ok)?

    let _check_reject_int_float = require(rejects_optional_int(sql.float_value(1.0)))?
    let _check_reject_float_text = require(rejects_optional_float(sql.text_value("1")))?
    let _check_reject_text_blob = require(rejects_optional_text(sql.blob_value(blob)))?
    let _check_reject_blob_bool = require(rejects_optional_blob(sql.bool_value(false)))?
    let _check_reject_bool_int_one = require(rejects_optional_bool(sql.int_value(1)))?
    let _check_reject_bool_int_zero = require(rejects_optional_bool(sql.int_value(0)))?
    let existing_decoder_rejects_null = match sql.as_int(sql.null_value()) {
        Ok(_) => false,
        Err(_) => true,
    }
    let _check_existing_int_null = require(existing_decoder_rejects_null)?

    let values_empty: Array<SqlValue> = array.empty()
    let values_null = array.push(values_empty, sql.null_value())
    let values_int = array.push(values_null, sql.int_value(9))
    let values_float = array.push(values_int, sql.float_value(2.5))
    let values_text = array.push(values_float, sql.text_value("row"))
    let values_blob = array.push(values_text, sql.blob_value(text.to_utf8("row")))
    let values = array.push(values_blob, sql.bool_value(false))
    let kinds_empty: Array<SqlKind> = array.empty()
    let kinds_null = array.push(kinds_empty, sql.nullable_kind(sql.null_kind()))
    let kinds_int = array.push(kinds_null, sql.nullable_kind(sql.int_kind()))
    let kinds_float = array.push(kinds_int, sql.nullable_kind(sql.float_kind()))
    let kinds_text = array.push(kinds_float, sql.nullable_kind(sql.text_kind()))
    let kinds_blob = array.push(kinds_text, sql.nullable_kind(sql.blob_kind()))
    let kinds = array.push(kinds_blob, sql.nullable_kind(sql.bool_kind()))
    let _row = sql.validate_row(values, kinds)?

    let idempotent_kind = sql.nullable_kind(sql.nullable_kind(sql.int_kind()))
    let idempotent_empty: Array<SqlKind> = array.empty()
    let idempotent_schema = array.push(idempotent_empty, idempotent_kind)
    let _idempotent = sql.validate_row(values_null, idempotent_schema)?

    let nullable_int_empty: Array<SqlKind> = array.empty()
    let nullable_int_schema = array.push(nullable_int_empty, sql.nullable_kind(sql.int_kind()))
    let bool_row_empty: Array<SqlValue> = array.empty()
    let bool_row = array.push(bool_row_empty, sql.bool_value(false))
    let _check_reject_bool_row = require(rejected(bool_row, nullable_int_schema))?

    let null_only = sql.nullable_kind(sql.null_kind())
    let null_only_empty: Array<SqlKind> = array.empty()
    let null_only_schema = array.push(null_only_empty, null_only)
    let _null_accepted = sql.validate_row(values_null, null_only_schema)?
    let int_only_empty: Array<SqlValue> = array.empty()
    let int_only = array.push(int_only_empty, sql.int_value(1))
    let _check_reject_int_null_only = require(rejected(int_only, null_only_schema))?

    let nonnullable_empty: Array<SqlKind> = array.empty()
    let nonnullable_schema = array.push(nonnullable_empty, sql.int_kind())
    let _check_reject_nonnullable_null = require(rejected(values_null, nonnullable_schema))?
    let short_empty: Array<SqlKind> = array.empty()
    let short_schema = array.push(short_empty, sql.nullable_kind(sql.int_kind()))
    let _check_reject_short_row = require(rejected(values, short_schema))?

    let connection = sqlite.open_readwrite("./data/nullable.sqlite")?
    using database = connection
    let parameters_empty: Array<SqlValue> = array.empty()
    let parameters = array.push(parameters_empty, sql.int_value(0))
    let rows = sqlite.query(database, "SELECT ?1", parameters)?
    let cell = first_cell(rows)?
    let _check_reject_sql_bool_zero = require(rejects_optional_bool(cell))?
    let cell_is_zero_int = match sql.as_optional_int(cell)? {
        Some(value) => value == 0,
        _ => false,
    }
    let _check_sqlite_zero_int = require(cell_is_zero_int)?

    let one_parameters = array.push(parameters_empty, sql.int_value(1))
    let one_rows = sqlite.query(database, "SELECT ?1", one_parameters)?
    let one_cell = first_cell(one_rows)?
    let _check_reject_sql_bool_one = require(rejects_optional_bool(one_cell))?
    let cell_is_one_int = match sql.as_optional_int(one_cell)? {
        Some(value) => value == 1,
        _ => false,
    }
    let _check_sqlite_one_int = require(cell_is_one_int)?

    io.print("sql-nullable-ok")
    return Ok(())
}

fn main() -> Unit effects [Console, Database, FileRead, FileWrite] {
    let outcome = run()
    let _reported = match outcome {
        Ok(_) => io.print("sql-nullable-main-ok"),
        Err(_) => io.print("sql-nullable-failed"),
    }
}
"#;

#[test]
fn sql_nullable_codecs_are_exact_and_row_nullability_is_explicit() {
    let project = TempProject::new();
    let check = scatto(&["check", "--locked"], &project.0);
    assert!(
        check.status.success(),
        "nullable SQL API should type-check:\n{}",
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
    );
    assert!(
        run.status.success(),
        "nullable SQL codec checks should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "sql-nullable-ok\nsql-nullable-main-ok\n"
    );
    assert!(run.stderr.is_empty());

    let invalid_source = r#"import std.sql

fn main() -> Unit {
    let _value = sql.as_optional_int(42)
}
"#;
    fs::write(project.0.join("src/main.sctt"), invalid_source)
        .expect("invalid optional codec source is written");
    let invalid = scatto(&["check", "--json", "--locked"], &project.0);
    assert!(
        !invalid.status.success(),
        "as_optional_int must require SqlValue"
    );
    assert!(invalid.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&invalid.stdout)
        .expect("invalid optional codec call returns diagnostic JSON");
    let diagnostics = report["diagnostics"]
        .as_array()
        .expect("diagnostics is an array");
    let type_error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E2001")
        .expect("wrong optional decoder argument reports E2001");
    let argument_start = invalid_source
        .find("sql.as_optional_int(42)")
        .expect("invalid call exists")
        + "sql.as_optional_int(".len();
    assert_eq!(type_error["primary"]["path"], "src/main.sctt");
    assert_eq!(
        type_error["primary"]["start_byte"].as_u64(),
        Some(argument_start as u64)
    );
    assert_eq!(
        type_error["primary"]["end_byte"].as_u64(),
        Some((argument_start + 2) as u64)
    );
}
