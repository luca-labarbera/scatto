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
fn json_decode_accepts_supported_types_and_concrete_generic_wrappers() {
    let source = r#"import std.json

pub struct Box<T> {
    pub value: T,
    pub note: Option<String>,
}

pub enum Choice<T> {
    Empty,
    Value(T),
}

pub type UserId = distinct U64
pub type Port = U64 where self in 1..=65535

fn decode_box<T>(text: String) -> Result<Box<T>, JsonError> {
    return json.decode<Box<T> >(text)
}

fn main(text: String) -> Unit {
    let _unit = json.decode<Unit>(text)
    let _bool = json.decode<Bool>(text)
    let _signed = json.decode<I64>(text)
    let _unsigned = json.decode<U64>(text)
    let _f32 = json.decode<F32>(text)
    let _f64 = json.decode<F64>(text)
    let _string = json.decode<String>(text)
    let _bytes = json.decode<Bytes>(text)
    let _value = json.decode<Value>(text)
    let _array = json.decode<Array<Array<UserId> > >(text)
    let _map = json.decode<Map<String, Option<Port> > >(text)
    let _tuple = json.decode<(Bool, String, U8)>(text)
    let _option = json.decode<Option<I32>>(text)
    let _result = json.decode<Result<I32, Choice<String> > >(text)
    let _record = json.decode<Box<Array<UserId> > >(text)
    let _choice = json.decode<Choice<Port> >(text)
    let _generic = decode_box<Choice<Port> >(text)
}
"#;
    let result = check_one(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn json_decode_requires_one_explicit_type_argument_and_one_string() {
    for (source, call) in [
        (
            "import std.json\nfn main(text: String) -> Unit { let _x = json.decode(text) }\n",
            "json.decode(text)",
        ),
        (
            "import std.json\nfn main(text: String) -> Unit { let _x = json.decode<Int, Bool>(text) }\n",
            "json.decode<Int, Bool>(text)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.decode<Int>() }\n",
            "json.decode<Int>()",
        ),
        (
            "import std.json\nfn main(text: String) -> Unit { let _x = json.decode<Int>(text, text) }\n",
            "json.decode<Int>(text, text)",
        ),
    ] {
        let result = check_one(source);
        assert_error_at(source, &result, DiagnosticCode::E2006, call);
    }
}

#[test]
fn json_decode_rejects_non_string_input_at_the_argument_span() {
    let source = "import std.json\nfn main() -> Unit { let _x = json.decode<Int>(42) }\n";
    let result = check_one(source);
    assert_error_at(source, &result, DiagnosticCode::E2001, "42");
}

#[test]
fn json_decode_rejects_private_nominals_and_fields_at_the_call_span() {
    for (source, call) in [
        (
            "import std.json\nstruct Secret { pub value: Int, }\nfn main(text: String) -> Unit { let _x = json.decode<Secret>(text) }\n",
            "json.decode<Secret>(text)",
        ),
        (
            "import std.json\npub struct Secret { value: Int, }\nfn main(text: String) -> Unit { let _x = json.decode<Secret>(text) }\n",
            "json.decode<Secret>(text)",
        ),
        (
            "import std.json\nstruct Secret { pub value: Int, }\npub struct Envelope { pub secret: Secret, }\nfn main(text: String) -> Unit { let _x = json.decode<Envelope>(text) }\n",
            "json.decode<Envelope>(text)",
        ),
    ] {
        let result = check_one(source);
        assert_error_at(source, &result, DiagnosticCode::E2001, call);
    }
}

#[test]
fn json_decode_rejects_ambiguous_or_unsupported_targets() {
    for (target, prelude) in [
        ("Option<Option<Int> >", ""),
        ("Option<Unit>", ""),
        ("Option<Value>", ""),
        ("Map<Int, String>", ""),
        ("HttpSession", "import std.http\n"),
        (
            "Recursive",
            "pub struct Recursive { pub next: Array<Recursive>, }\n",
        ),
    ] {
        let source = format!(
            "import std.json\n{prelude}fn main(text: String) -> Unit {{ let _x = json.decode<{target}>(text) }}\n"
        );
        let result = check_one(&source);
        let call = format!("json.decode<{target}>(text)");
        assert_error_at(&source, &result, DiagnosticCode::E2001, &call);
    }
}

#[test]
fn json_decode_enforces_the_target_depth_boundary_at_the_call_span() {
    let mut source = String::from("import std.json\n");
    source.push_str("type DecodeDepth0 = Int\n");
    for depth in 1..=124 {
        source.push_str(&format!(
            "type DecodeDepth{depth} = Array<DecodeDepth{}>\n",
            depth - 1
        ));
    }

    let accepted_source = format!(
        "{source}fn main(text: String) -> Unit {{ let _x = json.decode<DecodeDepth123>(text) }}\n"
    );
    let accepted_result = check_one(&accepted_source);
    assert!(
        errors(&accepted_result).is_empty(),
        "depth 123 is within the schema limit: {:?}",
        accepted_result.diagnostics
    );

    let rejected_source = format!(
        "{source}fn main(text: String) -> Unit {{ let _x = json.decode<DecodeDepth124>(text) }}\n"
    );
    let call = "json.decode<DecodeDepth124>(text)";
    let result = check_one(&rejected_source);
    assert_error_at(&rejected_source, &result, DiagnosticCode::E2001, call);
}

#[test]
fn json_decode_bounds_record_descriptor_size_at_the_call_span() {
    let mut source = String::from("import std.json\npub struct Wide {\n");
    for field in 0..=128 {
        source.push_str(&format!("    pub field_{field}: Int,\n"));
    }
    source.push_str("}\nfn main(text: String) -> Unit { let _x = json.decode<Wide>(text) }\n");
    let result = check_one(&source);
    assert_error_at(
        &source,
        &result,
        DiagnosticCode::E2001,
        "json.decode<Wide>(text)",
    );
}
