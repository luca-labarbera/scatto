use scatto_diagnostics::DiagnosticCode;
use scatto_hir::{ModuleSource, Type, analyze};
use scatto_types::{CheckedExprKind, check};

fn check_one(source: &str) -> scatto_types::CheckResult {
    check(&analyze([ModuleSource::new("src/main.sctt", source)]))
}

fn assert_ok(source: &str) -> scatto_types::CheckedProgram {
    let result = check_one(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.program.expect("checked program")
}

fn codes(source: &str) -> Vec<DiagnosticCode> {
    check_one(source)
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn fixed_width_literals_specialize_and_report_their_own_range() {
    let program = assert_ok("fn main() -> U8 {\n    let value: U8 = 255\n    return value\n}\n");
    assert_eq!(
        program
            .module_by_source_path("src/main.sctt")
            .unwrap()
            .function("main")
            .unwrap()
            .signature
            .return_type,
        Type::U8
    );

    assert_eq!(
        codes("fn main() -> U8 {\n    let value: U8 = 256\n    return value\n}\n"),
        [DiagnosticCode::E2004]
    );
    assert!(
        check_one("fn main() -> I8 {\n    return -128\n}\n")
            .diagnostics
            .is_empty()
    );
    assert_eq!(
        codes("fn main() -> I8 {\n    return -129\n}\n"),
        [DiagnosticCode::E2004]
    );
}

#[test]
fn unary_minus_preserves_an_inferred_fixed_width_type() {
    let program = assert_ok(
        "fn negate(value: I8) -> I8 {\n    let signed = -value\n    return signed\n}\nfn zero(value: U8) -> U8 {\n    let unsigned = -value\n    return unsigned\n}\nfn main() -> Unit {\n}\n",
    );
    let module = program.module_by_source_path("src/main.sctt").unwrap();
    let negate = module.function("negate").unwrap();
    assert_eq!(
        negate
            .locals
            .iter()
            .find(|local| local.name == "signed")
            .unwrap()
            .ty,
        Type::I8
    );
    let zero = module.function("zero").unwrap();
    assert_eq!(
        zero.locals
            .iter()
            .find(|local| local.name == "unsigned")
            .unwrap()
            .ty,
        Type::U8
    );
}

#[test]
fn tuple_struct_field_access_is_typed_and_read_only() {
    let program = assert_ok(
        "struct Point {\n    x: I32,\n    y: I32,\n}\n\nfn main(point: Point) -> I32 {\n    let pair = (point.x, point.y)\n    return pair.0\n}\n",
    );
    let main = program
        .module_by_source_path("src/main.sctt")
        .unwrap()
        .function("main")
        .unwrap();
    assert_eq!(main.signature.return_type, Type::I32);
    let scatto_types::CheckedStmt::Return {
        value: Some(expression),
        ..
    } = &main.body.statements[1]
    else {
        panic!("expected return expression");
    };
    assert!(matches!(
        expression.kind,
        CheckedExprKind::TupleField { index: 0, .. }
    ));
}

#[test]
fn nominal_types_with_identical_layout_are_not_interchangeable() {
    assert_eq!(
        codes(
            "struct A {\n    x: I32,\n}\nstruct B {\n    x: I32,\n}\nfn main(value: A) -> B {\n    return value\n}\n",
        ),
        [DiagnosticCode::E2001]
    );
}

#[test]
fn enum_match_requires_every_variant_and_rejects_duplicates() {
    assert_ok(
        "enum Color {\n    Red,\n    Green,\n    Blue,\n}\nfn score(color: Color) -> I32 {\n    return match color {\n        Color.Red => 1,\n        Color.Green => 2,\n        Color.Blue => 3,\n    }\n}\n",
    );
    assert_eq!(
        codes(
            "enum Color {\n    Red,\n    Green,\n}\nfn score(color: Color) -> I32 {\n    return match color {\n        Color.Red => 1,\n    }\n}\n",
        ),
        [DiagnosticCode::E2010]
    );
    assert_eq!(
        codes(
            "enum Choice {\n    Yes,\n    No,\n}\nfn score(choice: Choice) -> I32 {\n    return match choice {\n        Choice.Yes => 1,\n        Choice.Yes => 2,\n        Choice.No => 0,\n    }\n}\n",
        ),
        [DiagnosticCode::E2011]
    );
}

#[test]
fn option_payload_patterns_are_exhaustive() {
    assert_ok(
        "fn value(input: Option<U16>) -> U16 {\n    return match input {\n        Some(item) => item,\n        None => 0,\n    }\n}\n",
    );
    assert_eq!(
        codes(
            "fn value(input: Option<U16>) -> U16 {\n    return match input {\n        None => 0,\n    }\n}\n",
        ),
        [DiagnosticCode::E2010]
    );
}

#[test]
fn invalid_pattern_binding_recovers_without_cascading_diagnostics() {
    let source = "\
fn recover(input: Option<String>) -> String {
    return match input {
        Ok(value) => value,
        None => \"\",
    }
}
";
    let result = check_one(source);
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [DiagnosticCode::E2018]
    );
    let span = result.diagnostics[0]
        .primary
        .as_ref()
        .expect("invalid pattern span");
    assert_eq!(&source[span.start_byte()..span.end_byte()], "Ok(value)");
}

#[test]
fn result_propagation_requires_the_exact_error_type() {
    assert_ok(
        "fn twice(value: Result<I32, U8>) -> Result<I32, U8> {\n    let number = value?\n    return Ok(number * 2)\n}\n",
    );
    assert_eq!(
        codes(
            "fn twice(value: Result<I32, U8>) -> Result<I32, U16> {\n    let number = value?\n    return Ok(number)\n}\n",
        ),
        [DiagnosticCode::E2017]
    );
}

#[test]
fn missing_record_fields_and_recursive_layout_are_rejected() {
    assert_eq!(
        codes(
            "struct Point {\n    x: I32,\n    y: I32,\n}\nfn main() -> I32 {\n    let point = Point { x: 1 }\n    return point.x\n}\n",
        ),
        [DiagnosticCode::E2005]
    );
    assert_eq!(
        codes("struct Loop {\n    next: Loop,\n}\nfn main() -> Unit {\n}\n"),
        [DiagnosticCode::E2007]
    );
}

#[test]
fn float_arithmetic_preserves_the_fixed_width_type() {
    let program = assert_ok(
        "fn interpolate(left: F32, right: F32) -> F32 {\n    return left * 0.5 + right * 0.5\n}\nfn main() -> Unit {\n}\n",
    );
    let function = program
        .module_by_source_path("src/main.sctt")
        .unwrap()
        .function("interpolate")
        .unwrap();
    assert_eq!(function.signature.return_type, Type::F32);
}

#[test]
fn enum_constructor_payloads_specialize_numeric_literals() {
    assert_ok(
        "enum Choice {\n    Value(I32),\n    Empty,\n}\nfn make() -> Choice {\n    return Choice.Value(1)\n}\nfn main() -> Unit {\n}\n",
    );
}

#[test]
fn aggregate_member_limits_report_e0004() {
    let fields = (0..257)
        .map(|index| format!("    field_{index}: U8,\n"))
        .collect::<String>();
    assert_eq!(
        codes(&format!("struct Wide {{\n{fields}}}\n")),
        [DiagnosticCode::E0004]
    );

    let variants = (0..257)
        .map(|index| format!("    Variant{index},\n"))
        .collect::<String>();
    assert_eq!(
        codes(&format!("enum Wide {{\n{variants}}}\n")),
        [DiagnosticCode::E0004]
    );

    let payload = std::iter::repeat_n("U8", 257)
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(
        codes(&format!("enum Wide {{\n    Data({payload}),\n}}\n")),
        [DiagnosticCode::E0004]
    );
}

#[test]
fn match_matrix_budget_reports_e0004_not_nonexhaustive() {
    let tuple = std::iter::repeat_n("Bool", 13)
        .collect::<Vec<_>>()
        .join(", ");
    let pattern = std::iter::repeat_n("_", 13).collect::<Vec<_>>().join(", ");
    let source = format!(
        "fn main(value: ({tuple})) -> Int {{\n    return match value {{\n        ({pattern}) => 0,\n    }}\n}}\n"
    );
    assert_eq!(codes(&source), [DiagnosticCode::E0004]);
}

#[test]
fn excessive_nominal_layout_depth_reports_e0004() {
    let mut source = String::new();
    for index in 0..70 {
        if index == 69 {
            source.push_str(&format!("struct Type{index} {{\n    value: U8,\n}}\n"));
        } else {
            source.push_str(&format!(
                "struct Type{index} {{\n    next: Type{},\n}}\n",
                index + 1
            ));
        }
    }
    assert_eq!(codes(&source), [DiagnosticCode::E0004]);
}
