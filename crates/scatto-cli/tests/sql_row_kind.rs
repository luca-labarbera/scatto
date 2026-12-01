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
            .join(format!("cli-sql-row-kind-{}-{nonce}", std::process::id()));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::create_dir_all(root.join("data")).expect("project data directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"sql_row_kind\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n\n[permissions]\nfilesystem_read = [\"./data\"]\nfilesystem_write = [\"./data\"]\n",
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

fn run() -> Result<Unit, DbError> effects [Console, Database, FileRead, FileWrite] {
    let values_empty: Array<SqlValue> = array.empty()
    let values_null = array.push(values_empty, sql.null_value())
    let values_int = array.push(values_null, sql.int_value(7))
    let values_float = array.push(values_int, sql.float_value(2.5))
    let values_text = array.push(values_float, sql.text_value("name"))
    let blob = text.to_utf8("blob")
    let values_blob = array.push(values_text, sql.blob_value(blob))
    let values = array.push(values_blob, sql.bool_value(false))

    let kinds_empty: Array<SqlKind> = array.empty()
    let kinds_null = array.push(kinds_empty, sql.null_kind())
    let kinds_int = array.push(kinds_null, sql.int_kind())
    let kinds_float = array.push(kinds_int, sql.float_kind())
    let kinds_text = array.push(kinds_float, sql.text_kind())
    let kinds_blob = array.push(kinds_text, sql.blob_kind())
    let kinds = array.push(kinds_blob, sql.bool_kind())
    let _validated = sql.validate_row(values, kinds)?

    let short_kinds_empty: Array<SqlKind> = array.empty()
    let short_kinds = array.push(short_kinds_empty, sql.int_kind())
    if !rejected(values, short_kinds) {
        return Err(DbError.TypeMismatch)
    }
    let one_value_empty: Array<SqlValue> = array.empty()
    let one_value = array.push(one_value_empty, sql.int_value(7))
    let two_kinds_empty: Array<SqlKind> = array.empty()
    let two_kinds_first = array.push(two_kinds_empty, sql.int_kind())
    let two_kinds = array.push(two_kinds_first, sql.text_kind())
    if !rejected(one_value, two_kinds) {
        return Err(DbError.TypeMismatch)
    }
    let wrong_kind_at_0 = match array.set(kinds, 0, sql.int_kind()) {
        Ok(schema) => schema,
        Err(_) => kinds,
    }
    let wrong_kind_at_1 = match array.set(kinds, 1, sql.text_kind()) {
        Ok(schema) => schema,
        Err(_) => kinds,
    }
    let wrong_kind_at_2 = match array.set(kinds, 2, sql.int_kind()) {
        Ok(schema) => schema,
        Err(_) => kinds,
    }
    let wrong_kind_at_3 = match array.set(kinds, 3, sql.blob_kind()) {
        Ok(schema) => schema,
        Err(_) => kinds,
    }
    let wrong_kind_at_4 = match array.set(kinds, 4, sql.bool_kind()) {
        Ok(schema) => schema,
        Err(_) => kinds,
    }
    let wrong_kind_at_5 = match array.set(kinds, 5, sql.null_kind()) {
        Ok(schema) => schema,
        Err(_) => kinds,
    }
    if !rejected(values, wrong_kind_at_0) {
        return Err(DbError.TypeMismatch)
    }
    if !rejected(values, wrong_kind_at_1) {
        return Err(DbError.TypeMismatch)
    }
    if !rejected(values, wrong_kind_at_2) {
        return Err(DbError.TypeMismatch)
    }
    if !rejected(values, wrong_kind_at_3) {
        return Err(DbError.TypeMismatch)
    }
    if !rejected(values, wrong_kind_at_4) {
        return Err(DbError.TypeMismatch)
    }
    if !rejected(values, wrong_kind_at_5) {
        return Err(DbError.TypeMismatch)
    }

    let connection = sqlite.open_readwrite("./data/row-kind.sqlite")?
    using database = connection
    let bool_parameters_empty: Array<SqlValue> = array.empty()
    let bool_parameters = array.push(bool_parameters_empty, sql.bool_value(true))
    let bool_rows = sqlite.query(database, "SELECT ?1", bool_parameters)?
    let bool_row_option = array.get(bool_rows, 0)
    let bool_row = match bool_row_option {
        Some(row) => row,
        None => array.empty<SqlValue>(),
    }
    if array.is_empty(bool_row) {
        return Err(DbError.NotFound)
    }
    let int_kind_empty: Array<SqlKind> = array.empty()
    let int_kind_schema = array.push(int_kind_empty, sql.int_kind())
    let bool_kind_empty: Array<SqlKind> = array.empty()
    let bool_kind_schema = array.push(bool_kind_empty, sql.bool_kind())
    let _validated_bool_int = sql.validate_row(bool_row, int_kind_schema)?
    if !rejected(bool_row, bool_kind_schema) {
        return Err(DbError.TypeMismatch)
    }

    io.print("sql-row-kind-ok")
    return Ok(())
}

fn main() -> Unit effects [Console, Database, FileRead, FileWrite] {
    let outcome = run()
    let _reported = match outcome {
        Ok(_) => io.print("sql-row-kind-main-ok"),
        Err(_) => io.print("sql-row-kind-failed"),
    }
}
"#;

#[test]
fn sql_kind_validates_closed_tags_width_and_sqlite_bool_storage() {
    let project = TempProject::new();
    let check = scatto(&["check", "--locked"], &project.0);
    assert!(
        check.status.success(),
        "SqlKind API should type-check:\n{}",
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
        "SqlKind validator should run:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "sql-row-kind-ok\nsql-row-kind-main-ok\n"
    );
    assert!(run.stderr.is_empty());
}

#[test]
fn sql_kind_descriptor_cannot_be_forged_from_int() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/type/fail/m5_5_sql_kind_rejects_int");
    let output = Command::new(env!("CARGO_BIN_EXE_scatto"))
        .args(["check"])
        .current_dir(fixture)
        .output()
        .expect("Scatto check process must start");
    assert!(!output.status.success(), "an Int must not forge SqlKind");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("E2001"), "wrong diagnostic:\n{stderr}");
    assert!(stderr.contains("bytes 58..59"), "wrong span:\n{stderr}");
}
