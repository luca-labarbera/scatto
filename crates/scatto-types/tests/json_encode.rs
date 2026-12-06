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
fn json_encode_infers_values_and_specializes_generic_wrappers() {
    let source = r#"import std.json
import std.array

pub struct Box<T> {
    pub value: T,
}

fn encode_box<T>(value: Box<T>) -> Result<String, JsonError> {
    return json.encode(value)
}

fn encode_value<T>(value: T) -> Result<String, JsonError> {
    return json.encode<T>(value)
}

fn inferred_int() -> Result<String, JsonError> {
    return json.encode(42)
}

fn typed_u8() -> Result<String, JsonError> {
    return json.encode<U8>(255)
}

fn main() -> Unit {
    let _record = json.encode(Box { value: 7 })
    let _generic = encode_box<Int>(Box { value: 9 })
    let _explicit_generic = encode_value<Int>(13)
    let _none = json.encode<Option<Int>>(None)
    let items = array.push(array.empty<Box<Int>>(), Box { value: 11 })
    let _nested = json.encode<Array<Box<Int>>>(items)
}
"#;
    let result = check_one(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn json_encode_allows_zero_or_one_type_argument_but_requires_one_value() {
    for (source, call) in [
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode<Int>(1)\nlet _y = json.encode<Int, Bool>(1) }\n",
            "json.encode<Int, Bool>(1)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode() }\n",
            "json.encode()",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode(1, 2) }\n",
            "json.encode(1, 2)",
        ),
    ] {
        let result = check_one(source);
        assert_error_at(source, &result, DiagnosticCode::E2006, call);
    }
}

#[test]
fn json_encode_uses_explicit_type_for_literal_checking_and_rejects_mismatches() {
    let accepted = check_one(
        "import std.json\nfn main() -> Result<String, JsonError> { return json.encode<U8>(255) }\n",
    );
    assert!(
        accepted.diagnostics.is_empty(),
        "{:?}",
        accepted.diagnostics
    );

    let out_of_range =
        check_one("import std.json\nfn main() -> Unit { let _x = json.encode<U8>(256) }\n");
    assert_error_at(
        "import std.json\nfn main() -> Unit { let _x = json.encode<U8>(256) }\n",
        &out_of_range,
        DiagnosticCode::E2004,
        "256",
    );

    let mismatch_source =
        "import std.json\nfn main() -> Unit { let _x = json.encode<Int>(\"text\") }\n";
    let mismatch = check_one(mismatch_source);
    assert_error_at(
        mismatch_source,
        &mismatch,
        DiagnosticCode::E2001,
        "\"text\"",
    );
}

#[test]
fn json_encode_requires_an_inferable_type_without_an_explicit_argument() {
    let source = "import std.json\nfn main() -> Unit { let _x = json.encode(None) }\n";
    let result = check_one(source);
    assert_error_at(source, &result, DiagnosticCode::E2002, "None");
}

#[test]
fn json_encode_rejects_private_recursive_and_ambiguous_types_at_the_call() {
    for (source, call) in [
        (
            "import std.json\nstruct Secret { pub value: Int, }\nfn main() -> Unit { let _x = json.encode<Secret>(0) }\n",
            "json.encode<Secret>(0)",
        ),
        (
            "import std.json\npub struct Secret { value: Int, }\nfn main() -> Unit { let _x = json.encode<Secret>(0) }\n",
            "json.encode<Secret>(0)",
        ),
        (
            "import std.json\npub struct Recursive { pub next: Array<Recursive>, }\nfn main() -> Unit { let _x = json.encode<Recursive>(0) }\n",
            "json.encode<Recursive>(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode<Option<Option<Int>>>(0) }\n",
            "json.encode<Option<Option<Int>>>(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode<Option<Unit>>(0) }\n",
            "json.encode<Option<Unit>>(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode<Option<Value>>(0) }\n",
            "json.encode<Option<Value>>(0)",
        ),
        (
            "import std.json\nfn main() -> Unit { let _x = json.encode<Map<Int, String>>(0) }\n",
            "json.encode<Map<Int, String>>(0)",
        ),
    ] {
        let result = check_one(source);
        assert_error_at(source, &result, DiagnosticCode::E2001, call);
    }
}

#[test]
fn json_encode_enforces_the_shared_type_depth_boundary() {
    let mut source = String::from("import std.json\n");
    source.push_str("type EncodeDepth0 = Int\n");
    for depth in 1..=124 {
        source.push_str(&format!(
            "type EncodeDepth{depth} = Array<EncodeDepth{}>\n",
            depth - 1
        ));
    }

    let accepted_source = format!(
        "{source}fn main(value: EncodeDepth123) -> Unit {{ let _encoded = json.encode(value) }}\n"
    );
    let accepted = check_one(&accepted_source);
    assert!(
        errors(&accepted).is_empty(),
        "depth 123 is within the schema limit: {:?}",
        accepted.diagnostics
    );

    let rejected_source = format!(
        "{source}fn main(value: EncodeDepth124) -> Unit {{ let _encoded = json.encode(value) }}\n"
    );
    let call = "json.encode(value)";
    let rejected = check_one(&rejected_source);
    assert_error_at(&rejected_source, &rejected, DiagnosticCode::E2001, call);
}

#[test]
fn json_encode_enforces_the_shared_record_descriptor_bound() {
    let mut source = String::from("import std.json\npub struct Wide {\n");
    for field in 0..=128 {
        source.push_str(&format!("    pub field_{field}: Int,\n"));
    }
    source.push_str("}\nfn main(value: Wide) -> Unit { let _encoded = json.encode(value) }\n");
    let result = check_one(&source);
    assert_error_at(
        &source,
        &result,
        DiagnosticCode::E2001,
        "json.encode(value)",
    );
}
