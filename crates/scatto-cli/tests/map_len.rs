use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

fn target_root() -> PathBuf {
    std::env::current_exe()
        .expect("test executable path")
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("Cargo integration test runs under target/debug/deps")
}

fn runtime_archive() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let target = target_root();
            let output = Command::new(env!("CARGO"))
                .args([
                    "build",
                    "--offline",
                    "--locked",
                    "--manifest-path",
                    root.join("../../Cargo.toml").to_str().unwrap(),
                    "--package",
                    "scatto-runtime",
                    "--target-dir",
                    target.to_str().unwrap(),
                ])
                .output()
                .expect("native runtime archive build starts");
            assert!(
                output.status.success(),
                "runtime archive build failed:\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            target.join("debug/libscatto_runtime.a")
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
            .join(format!("cli-map-len-{}-{nonce}", std::process::id()));
        fs::create_dir_all(root.join("src")).expect("project source directory is created");
        fs::write(
            root.join("scatto.toml"),
            "[package]\nname = \"map_len\"\nversion = \"0.1.0\"\nedition = \"2026\"\nkind = \"bin\"\n",
        )
        .expect("project manifest is written");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/map-len/src/main.sctt"),
            root.join("src/main.sctt"),
        )
        .expect("project source is copied");
        Self(root)
    }

    fn scatto(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_scatto"))
            .args(args)
            .current_dir(&self.0)
            .env("SCATTO_RUNTIME_ARCHIVE", runtime_archive())
            .env("SCATTO_GC_STRESS", "1")
            .output()
            .expect("Scatto process starts")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn map_len_counts_logical_distinct_keys_under_gc_stress() {
    let project = TempProject::new();
    let run = project.scatto(&["run"]);
    assert!(
        run.status.success(),
        "map length fixture failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "0\n1\n1\n2\n1\n");
    assert!(run.stderr.is_empty());

    let wrong_type = r#"import std.array as array
import std.map as map

fn main() -> Unit {
    let _length = map.len(array.empty<Int>())
}
"#;
    fs::write(project.0.join("src/main.sctt"), wrong_type).expect("wrong-type source is written");
    let check = project.scatto(&["check", "--json"]);
    assert!(!check.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&check.stdout).expect("check report is JSON");
    assert!(
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "E2001")
    );
    assert!(check.stderr.is_empty());
}

#[test]
fn map_remove_preserves_source_and_missing_key_is_noop_under_gc_stress() {
    let project = TempProject::new();
    fs::write(
        project.0.join("src/main.sctt"),
        r#"import std.io
import std.map as map

fn main() -> Unit effects [Console] {
    let empty = map.empty<String, String>()
    let first = map.insert(empty, "first", "kept")
    let original = map.insert(first, "remove", "still-in-source")
    let removed = map.remove(original, "remove")
    io.print_int(map.len(original))
    io.print_int(map.len(removed))
    let original_value = match map.get(original, "remove") {
        Some(value) => value,
        None => "missing",
    }
    io.print(original_value)
    let removed_value = match map.get(removed, "remove") {
        Some(value) => value,
        None => "removed",
    }
    io.print(removed_value)
    let kept_value = match map.get(removed, "first") {
        Some(value) => value,
        None => "missing",
    }
    io.print(kept_value)
    let absent = map.remove(original, "absent")
    io.print_int(map.len(absent))
    let absent_value = match map.get(absent, "remove") {
        Some(value) => value,
        None => "missing",
    }
    io.print(absent_value)
    let emptied = map.remove(removed, "first")
    io.print_int(map.len(emptied))
    let after_last = match map.get(emptied, "first") {
        Some(value) => value,
        None => "empty",
    }
    io.print(after_last)
}
"#,
    )
    .expect("Map removal program is written");

    let run = project.scatto(&["run"]);
    assert!(
        run.status.success(),
        "Map removal fixture failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "2\n1\nstill-in-source\nremoved\nkept\n2\nstill-in-source\n0\nempty\n"
    );
    assert!(run.stderr.is_empty());
}

#[test]
fn map_is_empty_matches_empty_and_populated_maps_under_gc_stress() {
    let project = TempProject::new();
    fs::write(
        project.0.join("src/main.sctt"),
        r#"import std.io
import std.map as map

fn main() -> Unit effects [Console] {
    let empty = map.empty<Int, String>()
    if map.is_empty<Int, String>(empty) {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
    let populated = map.insert(empty, 7, "value")
    if map.is_empty(populated) {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
    let emptied = map.remove(populated, 7)
    if map.is_empty(emptied) {
        io.print_int(1)
    } else {
        io.print_int(0)
    }
}
"#,
    )
    .expect("Map emptiness program is written");

    let run = project.scatto(&["run"]);
    assert!(
        run.status.success(),
        "Map emptiness fixture failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n0\n1\n");
    assert!(run.stderr.is_empty());
}

#[test]
fn map_keys_returns_insertion_order_snapshots_under_gc_stress() {
    let project = TempProject::new();
    fs::write(
        project.0.join("src/main.sctt"),
        r#"import std.array as array
import std.io
import std.map as map

fn main() -> Unit effects [Console] {
    let empty = map.empty<String, Int>()
    let empty_keys = map.keys(empty)
    io.print_int(array.len(empty_keys))

    let first = map.insert(empty, "z", 10)
    let second = map.insert(first, "a", 20)
    let replaced = map.insert(second, "z", 30)
    let keys = map.keys(replaced)
    io.print_int(array.len(keys))
    let first_key = match array.get(keys, 0) {
        Some(key) => key,
        None => "missing",
    }
    let second_key = match array.get(keys, 1) {
        Some(key) => key,
        None => "missing",
    }
    io.print(first_key)
    io.print(second_key)
    io.print_int(map.len(replaced))

    let integers = map.insert(map.insert(map.empty<Int, String>(), 9, "nine"), -2, "minus")
    let integer_keys = map.keys(integers)
    let first_integer = match array.get(integer_keys, 0) {
        Some(key) => key,
        None => 0,
    }
    let second_integer = match array.get(integer_keys, 1) {
        Some(key) => key,
        None => 0,
    }
    io.print_int(first_integer)
    io.print_int(second_integer)
}
"#,
    )
    .expect("Map keys program is written");

    let run = project.scatto(&["run"]);
    assert!(
        run.status.success(),
        "Map keys fixture failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "0\n2\nz\na\n2\n9\n-2\n"
    );
    assert!(run.stderr.is_empty());
}
