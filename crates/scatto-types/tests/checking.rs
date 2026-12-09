use std::fmt::Write as _;

use scatto_diagnostics::{DiagnosticCode, Severity};
use scatto_hir::{ModuleSource, Span, Type, analyze};
use scatto_types::{CheckResult, CheckedProgram, check};

fn analyze_one(text: &str) -> scatto_hir::Analysis {
    analyze([ModuleSource::new("src/main.sctt", text)])
}

fn checked(text: &str) -> (CheckResult, CheckedProgram) {
    let result = check(&analyze_one(text));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        result.diagnostics
    );
    let program = result.program.clone().expect("typed program");
    (result, program)
}

fn span_text<'a>(source: &'a str, span: &Span) -> &'a str {
    &source[span.start_byte()..span.end_byte()]
}

fn diagnostics<'a>(source: &'a str, result: &CheckResult) -> Vec<(DiagnosticCode, &'a str)> {
    result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity != Severity::Warning)
        .map(|diagnostic| {
            let span = diagnostic.primary.as_ref().expect("primary span");
            (diagnostic.code, span_text(source, span))
        })
        .collect()
}

#[test]
fn check_accepts_typed_arithmetic_and_infers_let_types() {
    let analysis = analyze_one(
        "fn main() -> Int {\n    let left = 20\n    let right = 22\n    return left + right\n}\n",
    );
    let result = check(&analysis);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let program = result.program.as_ref().expect("typed program");
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("main module")
        .function("main")
        .expect("main function");

    assert_eq!(main.signature.return_type, Type::Int);
    assert_eq!(
        main.locals
            .iter()
            .map(|local| (local.name.as_str(), local.ty))
            .collect::<Vec<_>>(),
        [("left", Type::Int), ("right", Type::Int)]
    );
}

#[test]
fn array_contains_rejects_bad_operands_and_non_eq_elements_at_exact_spans() {
    for (argument, call, code, target) in [
        (
            "values: Array<Int>",
            "array.contains(values, false)",
            DiagnosticCode::E2001,
            "false",
        ),
        (
            "values: Array<Int>",
            "array.contains(values)",
            DiagnosticCode::E2006,
            "array.contains(values)",
        ),
        (
            "items: Array<Array<Int>>",
            "array.contains(items, array.empty<Int>())",
            DiagnosticCode::E2001,
            "items",
        ),
        (
            "values: Array<Int>",
            "array.contains<Bool>(values, true)",
            DiagnosticCode::E2001,
            "values",
        ),
    ] {
        let source = format!(
            "import std.array\nfn probe({argument}) -> Unit {{\n    let _found = {call}\n}}\n"
        );
        let result = check(&analyze_one(&source));
        assert_eq!(diagnostics(&source, &result), [(code, target)], "{call}");
    }
}

#[test]
fn array_concat_rejects_mismatched_operands_and_wrong_arity() {
    for (call, code, span) in [
        (
            "array.concat(ints, array.empty<String>())",
            DiagnosticCode::E2001,
            "array.empty<String>()",
        ),
        ("array.concat(ints, false)", DiagnosticCode::E2001, "false"),
        (
            "array.concat<String>(ints, array.empty<String>())",
            DiagnosticCode::E2001,
            "ints",
        ),
        (
            "array.concat(ints)",
            DiagnosticCode::E2006,
            "array.concat(ints)",
        ),
    ] {
        let source = format!(
            "import std.array\n\nfn probe(ints: Array<Int>) -> Unit {{\n    let _test = {call}\n}}\n"
        );
        let result = check(&analyze_one(&source));
        assert_eq!(diagnostics(&source, &result), [(code, span)], "{call}");
    }
}

#[test]
fn array_reverse_reports_operand_and_arity_spans() {
    for (call, code, span) in [
        ("array.reverse(7)", DiagnosticCode::E2001, "7"),
        (
            "array.reverse<String>(values)",
            DiagnosticCode::E2001,
            "values",
        ),
        (
            "array.reverse(values, 0)",
            DiagnosticCode::E2006,
            "array.reverse(values, 0)",
        ),
    ] {
        let binding = if call.contains("values") {
            "values"
        } else {
            "_values"
        };
        let source = format!(
            "import std.array\n\nfn probe({binding}: Array<Int>) -> Unit {{\n    let _test = {call}\n}}\n"
        );
        let result = check(&analyze_one(&source));
        assert_eq!(diagnostics(&source, &result), [(code, span)], "{call}");
    }
}

#[test]
fn array_slice_reports_operand_and_arity_spans() {
    for (call, code, span) in [
        ("array.slice(wrong, 0, 1)", DiagnosticCode::E2001, "wrong"),
        (
            "array.slice(values, false, 1)",
            DiagnosticCode::E2001,
            "false",
        ),
        (
            "array.slice(values, 0, false)",
            DiagnosticCode::E2001,
            "false",
        ),
        (
            "array.slice<String>(values, 0, 1)",
            DiagnosticCode::E2001,
            "values",
        ),
        (
            "array.slice(values, 0)",
            DiagnosticCode::E2006,
            "array.slice(values, 0)",
        ),
    ] {
        let binding = if call.contains("values") {
            "values: Array<Int>"
        } else {
            "wrong: Int"
        };
        let source = format!(
            "import std.array\n\nfn probe({binding}) -> Unit {{\n    let _test = {call}\n}}\n"
        );
        let result = check(&analyze_one(&source));
        assert_eq!(diagnostics(&source, &result), [(code, span)], "{call}");
    }
}

#[test]
fn annotation_type_mismatch_is_reported_at_the_initializer() {
    let source = "fn main() -> Int {\n    let _bad: Bool = 1\n    return 0\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(diagnostics(source, &result), [(DiagnosticCode::E2001, "1")]);
    assert!(result.program.is_none());
}

#[test]
fn non_bool_if_condition_is_reported_at_the_condition() {
    let source = "fn main() -> Int {\n    if 1 {\n        return 1\n    }\n    return 0\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(diagnostics(source, &result), [(DiagnosticCode::E2003, "1")]);
}

#[test]
fn wrong_call_arity_is_reported_at_the_call() {
    let source = "fn add(a: Int, b: Int) -> Int {\n    return a + b\n}\nfn main() -> Int {\n    return add(1)\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2006, "add(1)")]
    );
}

#[test]
fn argument_type_mismatch_is_reported_at_the_argument() {
    let source = "fn id(value: Int) -> Int {\n    return value\n}\nfn main() -> Int {\n    return id(true)\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "true")]
    );
}

#[test]
fn immutable_assignment_is_reported_at_the_target() {
    let source = "fn main() -> Int {\n    let value = 1\n    value = 2\n    return value\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2008, "value")]
    );
}

#[test]
fn mutable_assignment_preserves_the_exact_local_type() {
    let source =
        "fn main() -> Int {\n    let mut value: Int = 1\n    value = 2\n    return value\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("main module")
        .function("main")
        .expect("main function");

    assert!(main.locals[0].mutable);
    assert!(main.locals[0].used);
}

#[test]
fn return_type_mismatch_is_reported_at_the_return_value() {
    let source = "fn main() -> Bool {\n    return 1\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(diagnostics(source, &result), [(DiagnosticCode::E2001, "1")]);
}

#[test]
fn missing_return_is_reported_at_the_function_name() {
    let source = "fn classify(value: Bool) -> Int {\n    if value {\n        return 1\n    }\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2012, "classify")]
    );
}

#[test]
fn both_returning_branches_satisfy_a_non_unit_function() {
    let source = "fn choose(value: Bool) -> Int {\n    if value {\n        return 1\n    } else {\n        return 2\n    }\n}\n";
    let (_, program) = checked(source);

    assert_eq!(
        program
            .module_by_source_path("src/main.sctt")
            .expect("module")
            .function("choose")
            .expect("function")
            .signature
            .return_type,
        Type::Int
    );
}

#[test]
fn out_of_range_integer_literal_is_reported() {
    let source = "fn main() -> Int {\n    return 9223372036854775808\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2004, "9223372036854775808")]
    );
}

#[test]
fn min_int_literal_is_accepted() {
    let source = "fn main() -> Int {\n    return -9223372036854775808\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");
    let scatto_types::CheckedStmt::Return {
        value: Some(value), ..
    } = &main.body.statements[0]
    else {
        panic!("return statement");
    };

    assert!(matches!(
        value.kind,
        scatto_types::CheckedExprKind::Int(-9223372036854775808i128)
    ));
}

#[test]
fn unused_parameter_and_import_are_reported_but_underscore_names_are_exempt() {
    let source = "import std.io as _io\n\nfn main(used: Int, unused: Int, _ignored: Int) -> Int {\n    return used\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2013, "unused")]
    );
}

#[test]
fn unused_import_alias_is_reported_at_its_binding() {
    let source = "import std.io\n\nfn main() -> Unit {\n    return\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2013, "io")]
    );
}

#[test]
fn aliases_to_the_same_module_have_independent_usage() {
    let source = "import std.io\nimport std.io as io2\n\nfn main() -> Unit effects [Console] {\n    io2.print_int(1)\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2013, "io")]
    );
}

#[test]
fn discarded_non_unit_call_is_reported() {
    let source = "fn value() -> Int {\n    return 1\n}\nfn main() -> Unit {\n    value()\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2014, "value()")]
    );
}

#[test]
fn result_values_cannot_be_discarded_with_a_wildcard_binding() {
    let source = "import std.num\n\nfn main() -> Unit {\n    let _ = num.checked_add(9223372036854775807, 1)\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(
            DiagnosticCode::E2014,
            "num.checked_add(9223372036854775807, 1)"
        )]
    );
    assert!(result.program.is_none());
}

#[test]
fn break_and_continue_outside_a_loop_are_rejected() {
    let source = "fn main() -> Unit {\n    break\n}\n\nfn other() -> Unit {\n    continue\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [
            (DiagnosticCode::E2016, "break"),
            (DiagnosticCode::E2016, "continue")
        ]
    );
}

#[test]
fn missing_console_effect_is_reported_at_the_call() {
    let source = "import std.io\n\nfn main() -> Unit {\n    io.print_int(1)\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E3001, "io.print_int(1)")]
    );
}

#[test]
fn declared_console_effect_is_recorded_as_an_actual_effect() {
    let source = "import std.io\n\nfn main() -> Unit effects [Console] {\n    io.print_int(1)\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert_eq!(main.actual_effects, [scatto_hir::Effect::Console]);
}

#[test]
fn unreachable_effectful_call_does_not_require_the_effect() {
    let source = "import std.io\n\nfn main() -> Unit {\n    if false {\n        io.print_int(1)\n    }\n    return\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [DiagnosticCode::E2015]
    );
}

#[test]
fn infinite_loop_returning_on_every_path_satisfies_a_non_unit_function() {
    let source = "fn main() -> Int {\n    while true {\n        return 1\n    }\n}\n";
    let (_, program) = checked(source);

    assert_eq!(
        program
            .module_by_source_path("src/main.sctt")
            .expect("module")
            .function("main")
            .expect("function")
            .signature
            .return_type,
        Type::Int
    );
}

#[test]
fn while_true_with_break_can_fall_through() {
    let source = "fn main() -> Int {\n    while true {\n        break\n    }\n    return 1\n}\n";
    let (_, program) = checked(source);

    assert_eq!(
        program
            .module_by_source_path("src/main.sctt")
            .expect("module")
            .function("main")
            .expect("function")
            .signature
            .return_type,
        Type::Int
    );
}

#[test]
fn frontend_diagnostics_prevent_a_checked_program() {
    let source = "fn main() -> Int {\n    return missing\n}\n";
    let result = check(&analyze_one(source));

    assert!(result.program.is_none());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
    );
}

#[test]
fn arithmetic_operand_mismatch_is_reported_at_the_bad_operand() {
    let source = "fn main() -> Int {\n    return 1 + true\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "true")]
    );
}

#[test]
fn equality_requires_the_same_primitive_type() {
    let source = "fn main() -> Bool {\n    return 1 == true\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "true")]
    );
}

#[test]
fn bool_logic_and_unit_equality_are_typed() {
    let source =
        "fn main() -> Bool {\n    let same = () == ()\n    return !false && true || same\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert_eq!(main.locals[0].ty, Type::Bool);
}

#[test]
fn statement_after_return_is_unreachable() {
    let source = "fn main() -> Int {\n    return 1\n    return 2\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [DiagnosticCode::E2015]
    );
}

#[test]
fn statement_after_both_branches_return_is_unreachable() {
    let source = "fn main(flag: Bool) -> Int {\n    if flag {\n        return 1\n    } else {\n        return 2\n    }\n    return 3\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2015, "return 3")]
    );
}

#[test]
fn constant_false_while_body_is_unreachable_but_the_loop_falls_through() {
    let source =
        "fn main() -> Int {\n    while false {\n        return 1\n    }\n    return 2\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [DiagnosticCode::E2015]
    );
}

#[test]
fn nested_break_only_exits_the_nearest_loop() {
    let source = "fn main() -> Int {\n    while true {\n        while true {\n            break\n        }\n        break\n    }\n    return 1\n}\n";
    let (_, program) = checked(source);

    assert_eq!(
        program
            .module_by_source_path("src/main.sctt")
            .expect("module")
            .function("main")
            .expect("function")
            .signature
            .return_type,
        Type::Int
    );
}

#[test]
fn write_only_local_is_still_unused() {
    let source = "fn main() -> Int {\n    let mut value = 0\n    value = 1\n    return 0\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2013, "value")]
    );
}

#[test]
fn declared_effects_propagate_through_user_calls() {
    let source = "import std.io\n\nfn print() -> Unit effects [Console] {\n    io.print_int(1)\n}\n\nfn main() -> Unit effects [Console] {\n    print()\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert_eq!(main.actual_effects, [scatto_hir::Effect::Console]);
}

#[test]
fn pure_caller_of_effectful_function_receives_one_effect_error() {
    let source = "fn work() -> Unit effects [Console] {\n    return\n}\n\nfn main() -> Unit {\n    work()\n}\n";
    let result = check(&analyze_one(source));
    let effect_errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == DiagnosticCode::E3001 && diagnostic.severity == Severity::Error
        })
        .collect();

    assert_eq!(effect_errors.len(), 1);
    assert_eq!(
        span_text(source, effect_errors[0].primary.as_ref().unwrap()),
        "work()"
    );
    assert_eq!(effect_errors[0].related.len(), 1);
}

#[test]
fn recursive_effect_contract_is_bounded_and_accepted() {
    let source = "fn again() -> Unit effects [Console] {\n    again()\n}\n";
    let (_, program) = checked(source);
    let function = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("again")
        .expect("function");

    assert_eq!(function.actual_effects, [scatto_hir::Effect::Console]);
}

#[test]
fn recursive_effect_violation_is_reported_at_the_effectful_edge() {
    let source = "fn first() -> Unit {\n    second()\n}\n\nfn second() -> Unit effects [Network] {\n    first()\n}\n";
    let result = check(&analyze_one(source));
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == DiagnosticCode::E3001 && diagnostic.severity == Severity::Error
        })
        .collect();

    assert_eq!(errors.len(), 1);
    assert_eq!(
        span_text(source, errors[0].primary.as_ref().unwrap()),
        "second()"
    );
    assert_eq!(errors[0].related.len(), 1);
}

#[test]
fn canonical_effect_sets_record_their_actual_union() {
    let source = "fn io() -> Unit effects [FileWrite, Console, Network] {\n    return\n}\n\nfn main() -> Unit effects [Network, Console, FileWrite] {\n    io()\n}\n";
    let (result, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert_eq!(
        main.signature.effects,
        [
            scatto_hir::Effect::Console,
            scatto_hir::Effect::Network,
            scatto_hir::Effect::FileWrite
        ]
    );
    assert_eq!(
        main.actual_effects,
        [
            scatto_hir::Effect::Console,
            scatto_hir::Effect::Network,
            scatto_hir::Effect::FileWrite
        ]
    );
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity == Severity::Warning)
    );
}

#[test]
fn unused_declared_effect_is_a_non_blocking_warning() {
    let source = "fn main() -> Unit effects [Network] {\n    return\n}\n";
    let result = check(&analyze_one(source));

    assert!(result.program.is_some());
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].code, DiagnosticCode::E3001);
    assert_eq!(result.diagnostics[0].severity, Severity::Warning);
    assert_eq!(
        span_text(
            source,
            result.diagnostics[0]
                .primary
                .as_ref()
                .expect("warning span")
        ),
        "main"
    );
}

#[test]
fn generic_instances_do_not_duplicate_unused_effect_warnings() {
    let source = "fn keep<T>(value: T) -> T effects [Network] {\n    return value\n}\n\nfn main() -> Unit effects [Network] {\n    let _ = keep(1)\n    let _ = keep(true)\n}\n";
    let result = check(&analyze_one(source));
    let warnings: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == DiagnosticCode::E3001 && diagnostic.severity == Severity::Warning
        })
        .collect();

    assert!(result.program.is_some());
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        span_text(source, warnings[0].primary.as_ref().unwrap()),
        "keep"
    );
}

#[test]
fn checked_diagnostics_can_be_rendered_as_a_schema_report() {
    let source = "fn main() -> Int {\n    return true\n}\n";
    let result = check(&analyze_one(source));
    let report = result
        .diagnostic_report("revision-1")
        .expect("diagnostic report");

    assert_eq!(report.schema_version(), 1);
    assert!(!report.success());
}

#[test]
fn short_circuited_effectful_rhs_does_not_require_its_effect() {
    let source = "fn effectful() -> Bool effects [Console] {\n    return true\n}\n\nfn main() -> Bool {\n    return false && effectful()\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert!(main.actual_effects.is_empty());
}

#[test]
fn short_circuited_or_rhs_does_not_require_its_effect() {
    let source = "fn effectful() -> Bool effects [Console] {\n    return true\n}\n\nfn main() -> Bool {\n    return true || effectful()\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert!(main.actual_effects.is_empty());
}

#[test]
fn short_circuiting_remaining_possible_rhs_keeps_the_effect() {
    let source = "fn effectful() -> Bool effects [Console] {\n    return true\n}\n\nfn main(flag: Bool) -> Bool {\n    return flag && effectful()\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E3001, "effectful()")]
    );
}

#[test]
fn assignment_value_type_mismatch_is_reported_at_the_value() {
    let source =
        "fn main() -> Int {\n    let mut value = 0\n    value = true\n    return value\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "true")]
    );
}

#[test]
fn return_forms_must_match_the_declared_type() {
    let source = "fn missing() -> Int {\n    return\n}\n\nfn extra() -> Unit {\n    return 1\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(
        result
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E2001)
            .count(),
        2
    );
}

#[test]
fn non_bool_while_condition_is_reported_at_the_condition() {
    let source = "fn main() -> Unit {\n    while 1 {\n        return\n    }\n}\n";
    let result = check(&analyze_one(source));

    assert_eq!(diagnostics(source, &result), [(DiagnosticCode::E2003, "1")]);
}

#[test]
fn for_each_checks_array_element_type_and_immutable_binding() {
    let valid = "fn main(items: Array<Int>) -> Int {\n    let mut sum = 0\n    for item in items {\n        sum = sum + item\n    }\n    return sum\n}\n";
    let (_, program) = checked(valid);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");
    let item = main
        .locals
        .iter()
        .find(|local| local.name == "item")
        .expect("iteration binding");
    assert_eq!(item.ty, Type::Int);
    assert!(!item.mutable);

    let invalid_iterable = "fn main(value: Int) -> Unit {\n    for item in value {}\n}\n";
    let result = check(&analyze_one(invalid_iterable));
    assert!(result.program.is_none());
    assert_eq!(
        diagnostics(invalid_iterable, &result),
        [(DiagnosticCode::E2001, "value")]
    );

    let mutable_binding = "fn main(items: Array<Int>) -> Unit {\n    for item in items {\n        item = 2\n    }\n}\n";
    let result = check(&analyze_one(mutable_binding));
    assert!(result.program.is_none());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E2008)
    );
}

#[test]
fn be03_iteration_reports_invalid_bounds_and_immutable_map_bindings() {
    let wrong = "fn main() -> Unit {\n    for value in range(true, 2) { let _ = value }\n}\n";
    assert_eq!(
        diagnostics(wrong, &check(&analyze_one(wrong))),
        [(DiagnosticCode::E2001, "true")]
    );
    let arity = "fn main() -> Unit {\n    for value in range(1) { let _ = value }\n}\n";
    let analysis = analyze_one(arity);
    let errors = analysis
        .diagnostics
        .iter()
        .map(|d| (d.code, span_text(arity, d.primary.as_ref().unwrap())))
        .collect::<Vec<_>>();
    assert_eq!(errors, [(DiagnosticCode::E2006, "range(1)")]);
    let immutable = "fn main(items: Map<Int, String>) -> Unit {\n    for pair in items { pair = (1, \"changed\") }\n}\n";
    assert!(
        diagnostics(immutable, &check(&analyze_one(immutable)))
            .contains(&(DiagnosticCode::E2008, "pair"))
    );
    checked(
        "import std.array\nfn range(_a: Int, _b: Int) -> Array<Int> {\n    return array.empty<Int>()\n}\nfn main() -> Unit {\n    for value in range(1, 2) { let _ = value }\n}\n",
    );
}

#[test]
fn array_is_empty_reports_argument_errors_at_the_use_site() {
    let source =
        "import std.array\nfn main(value: Int) -> Bool {\n    return array.is_empty(value)\n}\n";
    let result = check(&analyze_one(source));

    assert!(result.program.is_none());
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "value")]
    );

    let missing = "import std.array\nfn main() -> Bool {\n    return array.is_empty()\n}\n";
    let result = check(&analyze_one(missing));
    assert!(result.program.is_none());
    assert_eq!(
        diagnostics(missing, &result),
        [(DiagnosticCode::E2006, "array.is_empty()")]
    );
}

#[test]
fn function_value_is_rejected_explicitly() {
    let source = "fn value() -> Int {\n    return 1\n}\n\nfn main() -> Int {\n    let alias = value\n    return alias()\n}\n";
    let result = check(&analyze_one(source));

    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003)
    );
    assert!(result.program.is_none());
}

#[test]
fn wildcard_let_discards_an_ordinary_value_without_an_unused_local() {
    let source = "fn value() -> Int {\n    return 1\n}\n\nfn main() -> Unit {\n    let _ = value()\n    return\n}\n";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("module")
        .function("main")
        .expect("function");

    assert!(main.locals.is_empty());
}

#[test]
fn diagnostics_are_sorted_across_modules() {
    let analysis = scatto_hir::analyze([
        ModuleSource::new("src/z.sctt", "fn z() -> Int {\n    return true\n}\n"),
        ModuleSource::new("src/a.sctt", "fn a() -> Int {\n    return false\n}\n"),
    ]);
    let result = check(&analysis);

    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.primary.as_ref().unwrap().path())
            .collect::<Vec<_>>(),
        ["src/a.sctt", "src/z.sctt"]
    );
}

#[test]
fn cross_module_signatures_are_checked_from_resolved_hir() {
    let analysis = scatto_hir::analyze([
        ModuleSource::new(
            "src/app/math.sctt",
            "pub fn add(a: Int, b: Int) -> Int {\n    return a + b\n}\n",
        ),
        ModuleSource::new(
            "src/main.sctt",
            "import app.math as math\n\nfn main() -> Int {\n    return math.add(20, 22)\n}\n",
        ),
    ]);
    let result = check(&analysis);

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.program.is_some());
}

#[test]
fn checked_numeric_helpers_and_result_propagation_type_check() {
    let source = "\
import std.num

fn compute() -> Result<Int, NumericError> {
    let value = num.checked_add(20, 22)?
    let narrowed = num.to_i32(value)?
    if narrowed == 42 {
        return Ok(value)
    }
    return Err(NumericError.OutOfRange)
}

fn main() -> Int {
    return match compute() {
        Ok(value) => value,
        Err(NumericError.Overflow) => 1,
        Err(_) => 2,
    }
}
";
    let (_, program) = checked(source);
    let compute = program
        .module_by_source_path("src/main.sctt")
        .expect("main module")
        .function("compute")
        .expect("compute function");

    assert_eq!(compute.signature.return_type, Type::IntNumericResult);
    assert!(
        compute
            .locals
            .iter()
            .any(|local| local.name == "narrowed" && local.ty == Type::I32)
    );
}

#[test]
fn checked_numeric_rejects_non_int_arguments() {
    let source = "\
import std.num

fn main() -> Int {
    let _result = num.checked_add(1, true)
    return 0
}
";
    let result = check(&analyze_one(source));

    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "true")]
    );
}

#[test]
fn numeric_error_match_requires_every_variant() {
    let source = "\
fn score(error: NumericError) -> Int {
    return match error {
        NumericError.Overflow => 1,
        NumericError.DivisionByZero => 2,
        NumericError.OutOfRange => 3,
    }
}
";
    let result = check(&analyze_one(source));

    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E2010)
    );
}

#[test]
fn text_builtins_produce_the_fixed_string_bytes_and_error_types() {
    let source = "\
import std.text as txt

fn main() -> Unit {
    let message = \"héllo\"
    let _count = txt.char_count(message)
    let _bytes = txt.to_utf8(message)
    let _result = txt.from_utf8(_bytes)
}
";
    let (_, program) = checked(source);
    let main = program
        .module_by_source_path("src/main.sctt")
        .expect("main module")
        .function("main")
        .expect("main function");
    assert_eq!(
        main.locals
            .iter()
            .filter(|local| local.kind == scatto_hir::LocalKind::Let)
            .map(|local| (local.name.as_str(), local.ty))
            .collect::<Vec<_>>(),
        [
            ("message", Type::String),
            ("_count", Type::Int),
            ("_bytes", Type::Bytes),
            ("_result", Type::StringTextResult),
        ]
    );
}

#[test]
fn text_type_mismatch_is_reported_at_the_string_literal() {
    let source = "fn main() -> Unit {\n    let _bad: Bytes = \"text\"\n}\n";
    let result = check(&analyze_one(source));
    assert_eq!(
        diagnostics(source, &result),
        [(DiagnosticCode::E2001, "\"text\"")]
    );
}

#[test]
fn text_error_match_requires_every_variant() {
    let source = "\
fn describe(error: TextError) -> Int {
    return match error {
        TextError.InvalidUtf8 => 1,
        TextError.InvalidBoundary => 2,
    }
}
";
    let result = check(&analyze_one(source));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E2010)
    );
}

#[test]
fn checker_diagnostic_limit_is_bounded() {
    let mut source = String::from("fn main() -> Int {\n");
    for index in 0..1_005 {
        writeln!(source, "    let value_{index} = 0").unwrap();
    }
    source.push_str("    return 0\n}\n");

    let result = check(&analyze_one(&source));

    assert_eq!(result.diagnostics.len(), 1_001);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0004)
    );
}

#[test]
fn charset_decode_rejects_wrong_operand_types_and_arity() {
    for (call, code, span) in [
        (
            "text.decode(false, \"utf-8\")",
            DiagnosticCode::E2001,
            "false",
        ),
        ("text.decode(bytes, true)", DiagnosticCode::E2001, "true"),
        (
            "text.decode(bytes)",
            DiagnosticCode::E2006,
            "text.decode(bytes)",
        ),
    ] {
        let binding = if call.contains("bytes") {
            "bytes"
        } else {
            "_bytes"
        };
        let source = format!(
            "import std.text\n\nfn decode({binding}: Bytes) -> Unit {{\n    let _result = {call}\n}}\n"
        );
        let result = check(&analyze_one(&source));
        assert_eq!(diagnostics(&source, &result), [(code, span)]);
    }
}

#[test]
fn web_charset_decoders_require_bytes_and_string_array() {
    for decoder in ["text.decode_http", "text.decode_html"] {
        for (arguments, code, span) in [
            ("false, headers", DiagnosticCode::E2001, "false".to_owned()),
            (
                "bytes, \"text/plain\"",
                DiagnosticCode::E2001,
                "\"text/plain\"".to_owned(),
            ),
            ("bytes", DiagnosticCode::E2006, format!("{decoder}(bytes)")),
        ] {
            let bytes = if arguments.contains("bytes") {
                "bytes"
            } else {
                "_bytes"
            };
            let headers = if arguments.contains("headers") {
                "headers"
            } else {
                "_headers"
            };
            let source = format!(
                "import std.text\n\nfn decode({bytes}: Bytes, {headers}: Array<String>) -> Unit {{\n    let _result = {decoder}({arguments})\n}}\n"
            );
            let result = check(&analyze_one(&source));
            assert_eq!(diagnostics(&source, &result), [(code, span.as_str())]);
        }
    }
}
