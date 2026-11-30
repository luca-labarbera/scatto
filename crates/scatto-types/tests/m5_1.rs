use scatto_diagnostics::{Diagnostic, DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, Type, TypeKind, analyze};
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

fn assert_error(result: &CheckResult, code: DiagnosticCode, needle: &str) {
    assert!(
        errors(result)
            .iter()
            .any(|diagnostic| diagnostic.code == code && diagnostic.message.contains(needle)),
        "expected {code} mentioning {needle:?}, got {:?}",
        result.diagnostics
    );
}

#[test]
fn m5_1_distinct_int_constructor_and_value_accessor_keep_nominal_identity() {
    let source = "\
pub type UserId = distinct Int
fn echo(value: UserId) -> UserId {
    return UserId(value.value)
}
fn main() -> Int {
    let id = UserId(42)
    return id.value
}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let program = result.program.expect("checked program");
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("main module")
        .function("main")
        .expect("main function");
    let id = main
        .locals
        .iter()
        .find(|local| local.name == "id")
        .expect("distinct local");
    assert_ne!(id.ty, Type::Int);
    assert!(matches!(
        program.types.kind(id.ty),
        TypeKind::Nominal { .. }
    ));
}

#[test]
fn m5_1_distinct_constructor_requires_exact_underlying_argument() {
    let source = "type UserId = distinct Int\nfn main() -> Unit { let id = UserId(true) }\n";
    let result = check_one(source);

    assert_error_at(source, &result, DiagnosticCode::E2001, "true");
    assert!(result.program.is_none());
}

#[test]
fn m5_1_distinct_values_do_not_implicitly_convert_to_int_or_other_distinct_types() {
    let int_source = "\
type UserId = distinct Int
fn needs_id(id: UserId) -> Unit {}
fn main() -> Unit { needs_id(42) }
";
    let int_result = check_one(int_source);
    assert_error_at(int_source, &int_result, DiagnosticCode::E2001, "42");

    let other_source = "\
type UserId = distinct Int
type AccountId = distinct Int
fn needs_user(id: UserId) -> Unit {}
fn main() -> Unit { needs_user(AccountId(42)) }
";
    let other_result = check_one(other_source);
    assert_error_at(
        other_source,
        &other_result,
        DiagnosticCode::E2001,
        "AccountId(42)",
    );
}

#[test]
fn m5_1_value_accessor_is_only_available_on_distinct_types() {
    let source = "fn main() -> Int {\n    let value = 7\n    return value.value\n}\n";
    let result = check_one(source);

    assert_error_at(source, &result, DiagnosticCode::E2005, "value.value");
}

#[test]
fn m5_1_distinct_int_uses_the_underlying_hash_representation_for_map_keys() {
    let source = "\
import std.map as map
type UserId = distinct Int
fn main() -> Unit {
    let empty = map.empty<UserId, Int>()
    let filled = map.insert(empty, UserId(42), 7)
    let _found = map.get(filled, UserId(42))
}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn m5_1_distinct_scalar_underlyings_construct_unwrap_and_use_hash_representations() {
    let source = "\
import std.map as map
type Enabled = distinct Bool
type Port = distinct I32
type Offset = distinct U64
fn main() -> Unit {
    let enabled = Enabled(true)
    let port = Port(443)
    let offset = Offset(9)
    let _enabled = enabled.value
    let _port = port.value
    let _offset = offset.value
    let ports = map.empty<Port, Int>()
    let _filled = map.insert(ports, port, 1)
    let flags = map.empty<Enabled, Int>()
    let _flag = map.insert(flags, enabled, 2)
}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn m5_1_distinct_managed_underlyings_keep_equality_and_hash_capability() {
    let source = "\
import std.map as map
import std.text as txt
type Name = distinct String
type Token = distinct Bytes
fn main() -> Unit {
    let name = Name(\"agent\")
    let token = Token(txt.to_utf8(\"token\"))
    let _name = name.value
    let _token = token.value
    let names = map.empty<Name, Int>()
    let _filled = map.insert(names, name, 1)
    let tokens = map.empty<Token, Int>()
    let _token_entry = map.insert(tokens, token, 2)
    let _equal = name == Name(\"agent\")
}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn m5_1_distinct_managed_values_cross_calls_and_aggregates() {
    let source = "\
import std.text as txt
type Name = distinct String
struct User { name: Name, }
fn identity(value: Name) -> Name {
    return value
}
fn maybe(value: Name) -> Option<Name> {
    return Some(value)
}
fn main() -> Unit {
    let user = User { name: identity(Name(\"agent\")) }
    let maybe_name = maybe(user.name)
    let _length = match maybe_name {
        Some(value) => txt.char_count(value.value),
        None => 0,
    }
}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn m5_1_rejects_non_scalar_underlying_type_duplicate_and_bad_constructor_arity() {
    let invalid_underlying = "type Ratio = distinct F64\nfn main() -> Unit {}\n";
    let invalid_result = check_one(invalid_underlying);
    assert_error_at(
        invalid_underlying,
        &invalid_result,
        DiagnosticCode::E0003,
        "F64",
    );
    let invalid_with_use =
        "type Ratio = distinct F64\nfn main() -> Unit { let ratio = Ratio(1.0) }\n";
    let invalid_with_use_result = check_one(invalid_with_use);
    assert_error_at(
        invalid_with_use,
        &invalid_with_use_result,
        DiagnosticCode::E0003,
        "F64",
    );
    assert!(
        errors(&invalid_with_use_result)
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::E9001),
        "invalid user declaration must not produce an internal diagnostic: {:?}",
        invalid_with_use_result.diagnostics
    );

    let duplicate =
        "type UserId = distinct Int\ntype UserId = distinct Int\nfn main() -> Unit {}\n";
    let duplicate_result = check_one(duplicate);
    let second_name = duplicate.rfind("UserId").expect("second declaration");
    assert!(errors(&duplicate_result).iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::E1002
            && diagnostic.primary.as_ref().is_some_and(|span| {
                span.start_byte() == second_name && span.end_byte() == second_name + 6
            })
    }));

    let conflicting = "type UserId = distinct Int\nfn UserId() -> Unit {}\n";
    let conflicting_result = check_one(conflicting);
    let function_name = conflicting.rfind("UserId").expect("conflicting function");
    assert!(errors(&conflicting_result).iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::E1002
            && diagnostic.primary.as_ref().is_some_and(|span| {
                span.start_byte() == function_name && span.end_byte() == function_name + 6
            })
    }));

    let array_underlying = "type Values = distinct Array<Int>\nfn main() -> Unit {}\n";
    let array_result = check_one(array_underlying);
    assert_error_at(
        array_underlying,
        &array_result,
        DiagnosticCode::E0003,
        "Array<Int>",
    );

    let arity = "type UserId = distinct Int\nfn main() -> Unit { let id = UserId() }\n";
    let arity_result = check_one(arity);
    assert_error_at(arity, &arity_result, DiagnosticCode::E2006, "UserId()");

    let explicit_type_arguments =
        "type UserId = distinct Int\nfn main() -> Unit { let id = UserId<Int>(42) }\n";
    let explicit_result = check_one(explicit_type_arguments);
    assert_error_at(
        explicit_type_arguments,
        &explicit_result,
        DiagnosticCode::E2006,
        "UserId<Int>(42)",
    );
}

#[test]
fn m5_1_aliases_are_transparent_in_parameters_returns_structs_and_map_keys() {
    let source = "\
import std.map as map

type UserId = Int
type Key = String
type Names = Array<String>
type MaybeName = Option<String>
type Id = distinct Int
type AccountId = Id

struct User {
    id: UserId,
    key: Key,
}

fn identity(value: UserId) -> UserId {
    return value
}

fn take_names(_names: Names) -> Unit {}
fn take_maybe(_value: MaybeName) -> Unit {}

fn main() -> Unit {
    let user = User { id: identity(7), key: \"agent\" }
    let _account: AccountId = Id(1)
    let keys = map.empty<Key, Int>()
    let _filled = map.insert(keys, user.key, user.id)
}
";
    let result = check_one(source);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn m5_1_alias_chains_resolve_and_cycles_report_e0003() {
    let chained = "\
type A = Int
type B = A
fn main() -> B {
    return 7
}
";
    let chained_result = check_one(chained);
    assert!(
        chained_result.diagnostics.is_empty(),
        "{:?}",
        chained_result.diagnostics
    );
    assert!(chained_result.program.is_some());

    let cyclic = "\
type A = B
type B = A
fn main() -> Unit {}
";
    let cyclic_result = check_one(cyclic);
    assert_error_at(cyclic, &cyclic_result, DiagnosticCode::E0003, "A");

    let missing = "type A = Missing\nfn main() -> Unit {}\n";
    let missing_result = check_one(missing);
    assert!(
        errors(&missing_result)
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001),
        "{:?}",
        missing_result.diagnostics
    );
}

#[test]
fn m5_1_refined_try_from_checks_the_predicate_shape_and_argument() {
    let source = "\
type Port = Int where self in 0..=65535
fn main() -> Unit {
    let _value = match Port.try_from(80) {
        Ok(value) => value.value,
        Err(_) => 0,
    }
}
";
    let result = check_one(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());

    let wrong_argument = "\
type Port = Int where self >= 0
fn main() -> Unit {
    let _value = Port.try_from(true)
}
";
    let wrong_result = check_one(wrong_argument);
    assert_error_at(wrong_argument, &wrong_result, DiagnosticCode::E2001, "true");

    let no_predicate = "\
type Port = distinct Int
fn main() -> Unit {
    let _value = Port.try_from(1)
}
";
    let no_predicate_result = check_one(no_predicate);
    assert!(
        errors(&no_predicate_result)
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003),
        "{:?}",
        no_predicate_result.diagnostics
    );

    let string_underlying = "type Name = String where self.len > 0\nfn main() -> Unit {}\n";
    let string_result = check_one(string_underlying);
    assert_error_at(
        string_underlying,
        &string_result,
        DiagnosticCode::E0003,
        "Name",
    );
}

#[test]
fn m5_1_refined_types_reject_unchecked_construction_and_empty_domains() {
    let direct_constructor = "\
type Port = Int where self in 0..=65535
fn main() -> Unit {
    let _port = Port(80)
}
";
    let direct_result = check_one(direct_constructor);
    assert_error(&direct_result, DiagnosticCode::E2031, "Port.try_from");
    assert!(direct_result.program.is_none());

    let empty_interval = "\
type Port = Int where self > 10 && self < 5
fn main() -> Unit {}
";
    let empty_result = check_one(empty_interval);
    assert_error(&empty_result, DiagnosticCode::E2031, "empty domain");

    let conflicting_equalities = "\
type Port = Int where self == 1 && self == 2
fn main() -> Unit {}
";
    let conflicting_result = check_one(conflicting_equalities);
    assert_error(&conflicting_result, DiagnosticCode::E2031, "empty domain");

    let excluded_singleton = "\
type Port = Int where self in 5..=5 && self != 5
fn main() -> Unit {}
";
    let excluded_result = check_one(excluded_singleton);
    assert_error(&excluded_result, DiagnosticCode::E2031, "empty domain");

    let non_empty = "\
type Port = Int where self in 5..=5 && self != 6
fn main() -> Unit {}
";
    let non_empty_result = check_one(non_empty);
    assert!(
        non_empty_result.diagnostics.is_empty(),
        "{:?}",
        non_empty_result.diagnostics
    );
}

#[test]
fn m5_1_refined_values_keep_nominal_identity_and_map_key_semantics() {
    let source = "\
import std.map as map
type Port = Int where self in 0..=65535
type I32Port = I32 where self > 0
fn echo(value: Port) -> Port {
    return value
}
fn main() -> Unit {
    let ports = map.empty<Port, Int>()
    let _ports = ports
    let _value = match I32Port.try_from(443) {
        Ok(value) => value.value,
        Err(_) => 0,
    }
}
";
    let result = check_one(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}
