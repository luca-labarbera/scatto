use scatto_diagnostics::{Diagnostic, DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, analyze};
use scatto_types::{CheckResult, check};

fn check_one(source: &str) -> CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn errors(result: &CheckResult) -> Vec<&Diagnostic> {
    result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect()
}

fn assert_error_at(source: &str, result: &CheckResult, code: DiagnosticCode, needle: &str) {
    let start = source
        .find(needle)
        .expect("source contains diagnostic marker");
    let end = start + needle.len();
    assert!(
        errors(result).iter().any(|diagnostic| {
            diagnostic.code == code
                && diagnostic
                    .primary
                    .as_ref()
                    .is_some_and(|span| span.start_byte() == start && span.end_byte() == end)
        }),
        "expected {code} at {needle:?}, got {:?}",
        result.diagnostics
    );
}

#[test]
fn service_profile_accepts_supported_scalars_and_public_shapes() {
    let source = r#"import std.json

pub type AccountId = distinct I64
pub type AccountIdAlias = AccountId
pub type Name = distinct String
pub type SmallId = distinct I32
pub type Port = I32 where self in 1..=65535

pub struct Envelope<T> {
    pub id: AccountIdAlias,
    pub name: Name,
    pub small_id: SmallId,
    pub port: Port,
    pub enabled: Bool,
    pub score: Float,
    pub bytes: Bytes,
    pub values: Array<T>,
    pub labels: Map<String, Option<String>>,
}

pub enum State<T> {
    Pending,
    Value(T),
}

fn encode(value: Envelope<String>) -> Result<String, JsonError> {
    return json.encode_service(value)
}

fn decode_request(text: String) -> Result<Envelope<String>, JsonError> {
    return json.decode_service_request<Envelope<String>>(text)
}

fn decode_response(text: String) -> Result<State<Bytes>, JsonError> {
    return json.decode_service_response<State<Bytes>>(text)
}

fn scalar_round_trip(text: String, boolean: Bool, integer: Int, float: F64, bytes: Bytes) -> Unit {
    let _bool = json.encode_service(boolean)
    let _int = json.encode_service<I64>(integer)
    let _float = json.encode_service(float)
    let _bytes = json.encode_service(bytes)
    let _decoded = json.decode_service_request<Option<I32>>(text)
}
"#;

    let result = check_one(source);
    assert!(
        errors(&result).is_empty(),
        "ServiceContract v1 shapes should be accepted: {:?}",
        result.diagnostics
    );
    assert!(result.program.is_some());
}

#[test]
fn service_decoders_require_one_type_argument_and_one_string() {
    for (source, call, code) in [
        (
            "import std.json\nfn main(text: String) -> Unit { let _x = json.decode_service_request(text) }\n",
            "json.decode_service_request(text)",
            DiagnosticCode::E2006,
        ),
        (
            "import std.json\nfn main(text: String) -> Unit { let _x = json.decode_service_response<Int, Bool>(text) }\n",
            "json.decode_service_response<Int, Bool>(text)",
            DiagnosticCode::E2006,
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.decode_service_request<Int>() }\n",
            "json.decode_service_request<Int>()",
            DiagnosticCode::E2006,
        ),
        (
            "import std.json\nfn main(text: String) -> Unit { let _x = json.decode_service_response<Int>(text, text) }\n",
            "json.decode_service_response<Int>(text, text)",
            DiagnosticCode::E2006,
        ),
    ] {
        let result = check_one(source);
        assert_error_at(source, &result, code, call);
    }

    let source =
        "import std.json\nfn main() -> Unit { let _x = json.decode_service_request<Int>(42) }\n";
    let result = check_one(source);
    assert_error_at(source, &result, DiagnosticCode::E2001, "42");
}

#[test]
fn service_encode_infers_or_accepts_one_type_argument() {
    let source = r#"import std.json

fn inferred(value: Int) -> Result<String, JsonError> {
    return json.encode_service(value)
}

fn explicit(value: I32) -> Result<String, JsonError> {
    return json.encode_service<I32>(value)
}
"#;
    let result = check_one(source);
    assert!(
        errors(&result).is_empty(),
        "encode_service should infer or accept a target type: {:?}",
        result.diagnostics
    );

    for (source, call) in [
        (
            "import std.json\nfn main(value: Int) -> Unit { let _x = json.encode_service<Int, Bool>(value) }\n",
            "json.encode_service<Int, Bool>(value)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode_service() }\n",
            "json.encode_service()",
        ),
        (
            "import std.json\nfn main(value: Int) -> Unit { let _x = json.encode_service(value, value) }\n",
            "json.encode_service(value, value)",
        ),
    ] {
        let result = check_one(source);
        assert_error_at(source, &result, DiagnosticCode::E2006, call);
    }

    let source = "import std.json\nfn main() -> Unit { let _x = json.encode_service<Int>(\"wrong type\") }\n";
    let result = check_one(source);
    assert_error_at(source, &result, DiagnosticCode::E2001, "\"wrong type\"");
}

#[test]
fn service_profile_rejects_dynamic_and_unsupported_types() {
    for (target, prelude) in [
        ("Unit", ""),
        ("Value", ""),
        ("(Bool, String)", ""),
        ("Result<Int, JsonError>", ""),
        ("U8", ""),
        ("U16", ""),
        ("U32", ""),
        ("U64", ""),
        ("I8", ""),
        ("I16", ""),
        ("F32", ""),
        (
            "BadDistinctBool",
            "pub type BadDistinctBool = distinct Bool\n",
        ),
        ("BadDistinctU64", "pub type BadDistinctU64 = distinct U64\n"),
        ("Map<Int, String>", ""),
        ("Option<Option<Int>>", ""),
        ("Option<Unit>", ""),
        ("HttpSession", "import std.http\n"),
        (
            "Recursive",
            "pub struct Recursive { pub next: Array<Recursive>, }\n",
        ),
        ("Hidden", "struct Hidden { pub value: Int, }\n"),
        ("PrivateField", "pub struct PrivateField { value: Int, }\n"),
        (
            "Exposed",
            "struct Hidden { pub value: Int, }\npub struct Exposed { pub hidden: Hidden, }\n",
        ),
        ("WideEnum", "pub enum WideEnum { Pair(Int, String), }\n"),
    ] {
        let source = format!(
            "import std.json\n{prelude}fn main(text: String) -> Unit {{ let _x = json.decode_service_request<{target}>(text) }}\n"
        );
        let call = format!("json.decode_service_request<{target}>(text)");
        let result = check_one(&source);
        assert_error_at(&source, &result, DiagnosticCode::E2001, &call);
    }
}

#[test]
fn service_profile_limits_expanded_type_depth_from_root_zero() {
    let nested = |levels: usize| {
        let mut ty = "I32".to_owned();
        for _ in 0..levels {
            ty = format!("Array<{ty} >");
        }
        ty
    };

    let accepted_type = nested(32);
    let accepted = format!(
        "import std.json\nfn main(text: String) -> Unit {{ let _x = json.decode_service_request<{accepted_type}>(text) }}\n"
    );
    let result = check_one(&accepted);
    assert!(
        errors(&result).is_empty(),
        "depth 32 includes the root at depth 0: {:?}",
        result.diagnostics
    );

    let rejected_type = nested(33);
    let rejected = format!(
        "import std.json\nfn main(text: String) -> Unit {{ let _x = json.decode_service_request<{rejected_type}>(text) }}\n"
    );
    let call = format!("json.decode_service_request<{rejected_type}>(text)");
    let result = check_one(&rejected);
    assert_error_at(&rejected, &result, DiagnosticCode::E2001, &call);
}

#[test]
fn service_profile_requires_contract_identifiers_and_existing_descriptor_bounds() {
    let long_identifier = "a".repeat(129);
    let field_source = format!(
        "import std.json\npub struct Bad {{ pub {long_identifier}: Int, }}\nfn main(text: String) -> Unit {{ let _x = json.decode_service_request<Bad>(text) }}\n"
    );
    let result = check_one(&field_source);
    assert_error_at(
        &field_source,
        &result,
        DiagnosticCode::E2001,
        "json.decode_service_request<Bad>(text)",
    );

    let type_source = format!(
        "import std.json\npub struct {long_identifier} {{ pub value: Int, }}\nfn main(text: String) -> Unit {{ let _x = json.decode_service_request<{long_identifier}>(text) }}\n"
    );
    let call = format!("json.decode_service_request<{long_identifier}>(text)");
    let result = check_one(&type_source);
    assert_error_at(&type_source, &result, DiagnosticCode::E2001, &call);

    let mut enum_source = String::from("import std.json\npub enum WideEnum {\n");
    for variant in 0..=128 {
        enum_source.push_str(&format!("    Variant_{variant},\n"));
    }
    enum_source.push_str(
        "}\nfn main(text: String) -> Unit { let _x = json.decode_service_request<WideEnum>(text) }\n",
    );
    let result = check_one(&enum_source);
    assert_error_at(
        &enum_source,
        &result,
        DiagnosticCode::E2001,
        "json.decode_service_request<WideEnum>(text)",
    );

    let mut source = String::from("import std.json\npub struct Wide {\n");
    for field in 0..=128 {
        source.push_str(&format!("    pub field_{field}: Int,\n"));
    }
    source.push_str(
        "}\nfn main(text: String) -> Unit { let _x = json.decode_service_request<Wide>(text) }\n",
    );
    let result = check_one(&source);
    assert_error_at(
        &source,
        &result,
        DiagnosticCode::E2001,
        "json.decode_service_request<Wide>(text)",
    );
}
