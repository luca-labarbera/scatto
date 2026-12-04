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
fn whole_file_read_returns_managed_bytes_with_the_file_read_effect() {
    let result = check_one(
        "import std.fs\n\
         import std.text\n\
         \n\
         fn read_length() -> Int effects [FileRead] {\n\
             return match fs.read(\"input.txt\", 8) {\n\
                 Ok(bytes) => match text.from_utf8(bytes) {\n\
                     Ok(value) => text.char_count(value),\n\
                     Err(_) => 2,\n\
                 },\n\
                 Err(_) => 1,\n\
             }\n\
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
fn whole_file_read_requires_the_declared_effect() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Bytes, FsError> {\n\
                 return fs.read(\"input.txt\", 8)\n\
             }\n",
        ),
        [DiagnosticCode::E3001]
    );
}

#[test]
fn whole_file_read_rejects_a_non_string_path() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Bytes, FsError> effects [FileRead] {\n\
                 return fs.read(42, 8)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
}

#[test]
fn whole_file_read_rejects_wrong_arity() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Bytes, FsError> effects [FileRead] {\n\
                 return fs.read(\"input.txt\")\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn atomic_write_returns_unit_and_requires_the_file_write_effect() {
    let result = check_one(
        "import std.fs\n\
         import std.text\n\
         \n\
         fn write_output() -> Result<Unit, FsError> effects [FileWrite] {\n\
             return fs.write_atomic(\"output.txt\", text.to_utf8(\"data\"))\n\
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
fn atomic_write_requires_the_declared_effect() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main(data: Bytes) -> Result<Unit, FsError> {\n\
                 return fs.write_atomic(\"output.txt\", data)\n\
             }\n",
        ),
        [DiagnosticCode::E3001]
    );
}

#[test]
fn atomic_write_rejects_non_bytes_data() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Unit, FsError> effects [FileWrite] {\n\
                 return fs.write_atomic(\"output.txt\", 42)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
}

#[test]
fn atomic_write_rejects_wrong_arity() {
    assert_eq!(
        error_codes(
            "import std.fs\n\
             \n\
             fn main() -> Result<Unit, FsError> effects [FileWrite] {\n\
                 return fs.write_atomic(\"output.txt\")\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn unit_result_payload_wildcards_are_exhaustive() {
    let result = check_one(
        "fn status(input: Result<Unit, FsError>) -> Int {\n\
             return match input {\n\
                 Ok(_) => 1,\n\
                 Err(_) => 0,\n\
             }\n\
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
fn time_builtins_return_int_with_the_clock_effect() {
    let result = check_one(
        "import std.time\n\
         \n\
         fn elapsed() -> Int effects [Clock] {\n\
             return time.monotonic_ms() + time.unix_ms() - time.unix_ms()\n\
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
fn time_builtins_require_the_clock_effect() {
    assert_eq!(
        error_codes(
            "import std.time\n\
             \n\
             fn main() -> Int {\n\
                 return time.unix_ms()\n\
             }\n",
        ),
        [DiagnosticCode::E3001]
    );
}

#[test]
fn environment_get_distinguishes_present_missing_and_denied_results() {
    let result = check_one(
        "import std.env\n\
         \n\
         fn lookup(name: String) -> Int effects [Env] {\n\
             return match env.get(name) {\n\
                 Ok(Some(_)) => 1,\n\
                 Ok(None) => 2,\n\
                 Err(EnvError.Denied) => 3,\n\
             }\n\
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
fn environment_get_requires_the_env_effect() {
    assert_eq!(
        error_codes(
            "import std.env\n\
             \n\
             fn main() -> Result<Option<String>, EnvError> {\n\
                 return env.get(\"APP_MODE\")\n\
             }\n",
        ),
        [DiagnosticCode::E3001]
    );
}

#[test]
fn environment_get_rejects_a_non_string_name_and_wrong_arity() {
    assert_eq!(
        error_codes(
            "import std.env\n\
             \n\
             fn main() -> Result<Option<String>, EnvError> effects [Env] {\n\
                 return env.get(42)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.env\n\
             \n\
             fn main() -> Result<Option<String>, EnvError> effects [Env] {\n\
                 return env.get()\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn environment_args_returns_string_array_with_the_env_effect() {
    let result = check_one(
        "import std.env\n\
         \n\
         fn main() -> Array<String> effects [Env] {\n\
             return env.args()\n\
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
fn environment_args_requires_the_env_effect_and_zero_arguments() {
    assert_eq!(
        error_codes(
            "import std.env\n\
             \n\
             fn main() -> Array<String> {\n\
                 return env.args()\n\
             }\n",
        ),
        [DiagnosticCode::E3001]
    );
    assert_eq!(
        error_codes(
            "import std.env\n\
             \n\
             fn main() -> Array<String> effects [Env] {\n\
                 return env.args(1)\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn secure_random_bytes_returns_closed_error_variants_under_random() {
    let result = check_one(
        "import std.random\n\
         \n\
         fn outcome() -> Int effects [Random] {\n\
             return match random.secure_bytes(32) {\n\
                 Ok(_) => 1,\n\
                 Err(RandomError.Limit) => 2,\n\
                 Err(RandomError.Unavailable) => 3,\n\
             }\n\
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
fn secure_random_bytes_requires_random_and_an_int_length() {
    assert_eq!(
        error_codes(
            "import std.random\n\
             \n\
             fn main() -> Result<Bytes, RandomError> {\n\
                 return random.secure_bytes(32)\n\
             }\n",
        ),
        [DiagnosticCode::E3001]
    );
    assert_eq!(
        error_codes(
            "import std.random\n\
             \n\
             fn main() -> Result<Bytes, RandomError> effects [Random] {\n\
                 return random.secure_bytes(\"32\")\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.random\n\
             \n\
             fn main() -> Result<Bytes, RandomError> effects [Random] {\n\
                 return random.secure_bytes()\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn json_builtins_are_pure_and_path_errors_are_exhaustive() {
    let result = check_one(
        "import std.json\n\
         \n\
         fn describe(error: JsonError) -> String {\n\
             return match error {\n\
                 JsonError.Syntax(path) => path,\n\
                 JsonError.MissingField(path) => path,\n\
                 JsonError.WrongType(path) => path,\n\
                 JsonError.Range(path) => path,\n\
                 JsonError.Limit(path) => path,\n\
                 JsonError.DuplicateKey(path) => path,\n\
             }\n\
         }\n\
         \n\
         fn inspect(value: Value) -> Result<String, JsonError> {\n\
             let name = match json.as_string(value) {\n\
                 Ok(name) => name,\n\
                 Err(_) => \"field\",\n\
             }\n\
             let field = json.field(value, name)?\n\
             let count = json.array_len(field)?\n\
             let _item = json.array_get(field, count)?\n\
             let _boolean = json.as_bool(field)?\n\
             let _float = json.as_float(field)?\n\
             let _null = json.is_null(field)\n\
             let number = match json.as_int(field) {\n\
                 Ok(_) => 1,\n\
                 Err(JsonError.Range(_)) => 2,\n\
                 Err(JsonError.WrongType(_)) => 3,\n\
                 Err(JsonError.Syntax(_)) => 4,\n\
                 Err(JsonError.MissingField(_)) => 5,\n\
                 Err(JsonError.Limit(_)) => 6,\n\
                 Err(JsonError.DuplicateKey(_)) => 7,\n\
             }\n\
             if number > 0 {\n\
                 return json.stringify(field)\n\
             }\n\
             return Ok(describe(JsonError.WrongType(\"/\")))\n\
         }\n\
         \n\
         fn parse(text: String) -> Result<Value, JsonError> {\n\
             return json.parse(text)\n\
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
fn json_error_match_requires_every_variant() {
    let result = check_one(
        "fn describe(_error: JsonError) -> Int {\n\
             return match _error {\n\
                 JsonError.Syntax(_) => 1,\n\
                 JsonError.MissingField(_) => 2,\n\
                 JsonError.WrongType(_) => 3,\n\
                 JsonError.Range(_) => 4,\n\
                 JsonError.Limit(_) => 5,\n\
             }\n\
         }\n",
    );
    assert_eq!(
        result
            .diagnostics
            .into_iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [DiagnosticCode::E2010]
    );
}

#[test]
fn json_builtins_reject_wrong_argument_types_and_arity() {
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main(_value: Value) -> Result<String, JsonError> {\n\
                 return json.stringify(42)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main(_value: Value) -> Result<Value, JsonError> {\n\
                 return json.field(_value, 42)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main(_value: Value) -> Result<Value, JsonError> {\n\
                 return json.array_get(_value, \"0\")\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main(_value: Value) -> Result<Bool, JsonError> {\n\
                 return json.as_bool(42)\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main(_value: Value) -> Result<Float, JsonError> {\n\
                 return json.as_float(\"2.5\")\n\
             }\n",
        ),
        [DiagnosticCode::E2001]
    );
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main() -> Result<Value, JsonError> {\n\
                 return json.parse()\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
    assert_eq!(
        error_codes(
            "import std.json\n\
             \n\
             fn main(_value: Value) -> Result<Int, JsonError> {\n\
                 return json.array_len()\n\
             }\n",
        ),
        [DiagnosticCode::E2006]
    );
}
