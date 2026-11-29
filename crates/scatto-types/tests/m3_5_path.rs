use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::check;

fn check_one(source: &str) -> scatto_types::CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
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
fn path_builtins_have_pure_closed_result_types() {
    let result = check_one(
        "import std.path\n\
         \n\
         fn fallback(result: Result<String, PathError>) -> String {\n\
             return match result {\n\
                 Ok(value) => value,\n\
                 Err(error) => match error {\n\
                     PathError.Invalid => \"invalid\",\n\
                     PathError.TooLong => \"too long\",\n\
                 },\n\
             }\n\
         }\n\
         \n\
         fn normalize() -> Result<String, PathError> {\n\
             return path.normalize(\"a/../b\")\n\
         }\n\
         fn join() -> Result<String, PathError> {\n\
             return path.join(\"a\", \"b\")\n\
         }\n\
         fn parent() -> Result<Option<String>, PathError> {\n\
             return path.parent(\"a/b\")\n\
         }\n\
         fn file_name() -> Result<Option<String>, PathError> {\n\
             return path.file_name(\"a/b\")\n\
         }\n\
         fn extension() -> Result<Option<String>, PathError> {\n\
             return path.extension(\"a/b\")\n\
         }\n\
         fn stem() -> Result<Option<String>, PathError> {\n\
             return path.stem(\"a/b\")\n\
         }\n\
         fn absolute() -> Result<Bool, PathError> {\n\
             return path.is_absolute(\"/a\")\n\
         }\n",
    );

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

#[test]
fn path_builtins_reject_wrong_argument_types_and_arity() {
    assert_eq!(
        error_codes(
            "import std.path\n\
             \n\
             fn main() -> Result<String, PathError> {\n\
                 return path.normalize(42)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.path\n\
             \n\
             fn main() -> Result<String, PathError> {\n\
                 return path.join(\"a\")\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
    assert_eq!(
        error_codes(
            "import std.path\n\
             \n\
             fn main() -> Result<Bool, PathError> {\n\
                 return path.is_absolute()\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn path_error_matches_require_both_closed_variants() {
    assert_eq!(
        error_codes(
            "import std.path\n\
             \n\
             fn main() -> String {\n\
                 return match path.normalize(\"a\") {\n\
                     Ok(value) => value,\n\
                     Err(PathError.Invalid) => \"invalid\",\n\
                 }\n\
             }\n",
        ),
        [DiagnosticCode::E2010]
    );
}
