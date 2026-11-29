use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::check;

fn check_one(source: &str) -> scatto_types::CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_ok(source: &str) {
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
}

fn error_codes(source: &str) -> Vec<DiagnosticCode> {
    check_one(source)
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn using_resource_is_closed_on_return_and_may_be_borrowed() {
    assert_ok(
        "import std.fs\n\
         \n\
         fn read_file() -> Result<Bytes, FsError> effects [FileRead] {\n\
             using file = fs.open(\"data.txt\")?\n\
             return Ok(fs.read_chunk(file, 16)?)\n\
         }\n",
    );
}

#[test]
fn ordinary_resource_can_be_moved_and_explicitly_closed() {
    assert_ok(
        "import std.fs\n\
         \n\
         fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
             let first = fs.open(\"data.txt\")?\n\
             let second = first\n\
             fs.close_read(second)\n\
             return Ok(())\n\
         }\n",
    );
}

#[test]
fn use_after_close_is_rejected() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
                 let file = fs.open(\"data.txt\")?\n\
                 fs.close_read(file)\n\
                 fs.close_read(file)\n\
                 return Ok(())\n\
             }\n",
        ),
        [DiagnosticCode::E4001]
    );
}

#[test]
fn live_resource_must_be_discharged_before_return() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
                 let file = fs.open(\"data.txt\")?\n\
                 let _probe = fs.read_chunk(file, 0)\n\
                 return Ok(())\n\
             }\n",
        ),
        [DiagnosticCode::E4002]
    );
}

#[test]
fn using_resource_cannot_be_moved_out_of_its_scope() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
                 using file = fs.open(\"data.txt\")?\n\
                 let escaped = file\n\
                 fs.close_read(escaped)\n\
                 return Ok(())\n\
             }\n",
        ),
        [DiagnosticCode::E4003]
    );
}

#[test]
fn every_branch_must_agree_on_resource_ownership() {
    assert_ok(
        "import std.fs\n\
         \n\
         fn main(flag: Bool) -> Result<Unit, FsError> effects [FileRead] {\n\
             let file = fs.open(\"data.txt\")?\n\
             if flag {\n\
                 fs.close_read(file)\n\
             } else {\n\
                 fs.close_read(file)\n\
             }\n\
             return Ok(())\n\
         }\n",
    );

    let codes = error_codes(
        "import std.fs\n\
         \n\
         fn main(flag: Bool) -> Result<Unit, FsError> effects [FileRead] {\n\
             let file = fs.open(\"data.txt\")?\n\
             if flag {\n\
                 fs.close_read(file)\n\
             }\n\
             return Ok(())\n\
         }\n",
    );
    assert!(codes.contains(&DiagnosticCode::E4002), "{codes:?}");
}

#[test]
fn loop_body_cannot_consume_an_outer_resource() {
    let codes = error_codes(
        "import std.fs\n\
         \n\
         fn main(flag: Bool) -> Result<Unit, FsError> effects [FileRead] {\n\
             let file = fs.open(\"data.txt\")?\n\
             while flag {\n\
                 fs.close_read(file)\n\
                 break\n\
             }\n\
             fs.close_read(file)\n\
             return Ok(())\n\
         }\n",
    );
    assert!(codes.contains(&DiagnosticCode::E4002), "{codes:?}");
}

#[test]
fn resource_payload_wildcard_is_rejected() {
    let codes = error_codes(
        "import std.fs\n\
         \n\
         fn main(input: Result<ReadFile, FsError>) -> Result<Unit, FsError> effects [FileRead] {\n\
             match input {\n\
                 Ok(_) => (),\n\
                 Err(_) => (),\n\
             }\n\
             return Ok(())\n\
         }\n",
    );
    assert!(codes.contains(&DiagnosticCode::E4003), "{codes:?}");
}

#[test]
fn resource_binding_patterns_are_exhaustive() {
    assert_ok(
        "import std.fs\n\
         \n\
         fn close_result(input: Result<ReadFile, FsError>) -> Unit effects [FileRead] {\n\
             let _ignored = match input {\n\
                 Ok(file) => fs.close_read(file),\n\
                 Err(_) => (),\n\
             }\n\
             return\n\
         }\n",
    );
}

#[test]
fn error_propagation_with_a_live_ordinary_resource_is_rejected() {
    let codes = error_codes(
        "import std.fs\n\
         \n\
         fn read_twice() -> Result<Bytes, FsError> effects [FileRead] {\n\
             let file = fs.open(\"data.txt\")?\n\
             let chunk = fs.read_chunk(file, 16)?\n\
             fs.close_read(file)\n\
             return Ok(chunk)\n\
         }\n",
    );
    assert!(codes.contains(&DiagnosticCode::E4002), "{codes:?}");
}

#[test]
fn resource_parameter_must_be_discharged_or_returned() {
    assert_ok(
        "fn transfer(file: ReadFile) -> ReadFile effects [FileRead] {\n\
             return file\n\
         }\n",
    );
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn leak(file: ReadFile) -> Unit effects [FileRead] {\n\
                 let _probe = fs.read_chunk(file, 0)\n\
                 return\n\
             }\n",
        ),
        [DiagnosticCode::E4002]
    );
}

#[test]
fn resources_cannot_be_stored_in_user_aggregates() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             struct Holder {\n\
                 file: ReadFile,\n\
             }\n\
             \n\
             fn main() -> Result<Unit, FsError> effects [FileRead] {\n\
                 return Ok(())\n\
             }\n",
        ),
        [DiagnosticCode::E4003]
    );
}

#[test]
fn resources_cannot_be_used_as_generic_arguments_or_nested_payloads() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             struct Box<T> {\n\
                 value: T,\n\
             }\n\
             \n\
             fn hold() -> Box<ReadFile> effects [FileRead] {\n\
                 let file = fs.open(\"data.txt\")?\n\
                 return Box { value: file }\n\
             }\n",
        ),
        [DiagnosticCode::E4003]
    );
}
