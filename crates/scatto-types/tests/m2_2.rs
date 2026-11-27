use scatto_diagnostics::DiagnosticCode;
use scatto_hir::{ModuleSource, Type, analyze};
use scatto_types::{CheckedExprKind, CheckedStmt, check};

fn check_one(source: &str) -> scatto_types::CheckResult {
    check(&analyze([ModuleSource::new("src/main.scatto", source)]))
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
fn explicit_generic_call_is_monomorphized() {
    let program = assert_ok(
        "fn identity<T>(value: T) -> T {\n    return value\n}\nfn main() -> Int {\n    return identity<Int>(42)\n}\n",
    );
    let module = program
        .module_by_source_path("src/main.scatto")
        .expect("main module");
    let main = module.function("main").expect("main function");
    let scatto_types::CheckedStmt::Return {
        value: Some(expression),
        ..
    } = &main.body.statements[0]
    else {
        panic!("expected return expression");
    };
    let CheckedExprKind::Call { target, .. } = expression.kind else {
        panic!("expected monomorphized call");
    };
    let scatto_hir::CallTarget::Function(instance) = target else {
        panic!("expected function call");
    };
    assert_eq!(
        program.function(instance).expect("instance").name,
        "identity<I64>"
    );
    assert_eq!(
        program
            .function(instance)
            .expect("instance")
            .signature
            .return_type,
        Type::Int
    );
}

#[test]
fn generic_arguments_are_inferred_from_concrete_arguments() {
    let program = assert_ok(
        "fn identity<T>(value: T) -> T {\n    return value\n}\nfn main() -> U8 {\n    return identity(7)\n}\n",
    );
    let module = program
        .module_by_source_path("src/main.scatto")
        .expect("main module");
    let main = module.function("main").expect("main function");
    let CheckedStmt::Return {
        value: Some(expression),
        ..
    } = &main.body.statements[0]
    else {
        panic!("expected return expression");
    };
    let CheckedExprKind::Call { target, .. } = expression.kind else {
        panic!("expected call");
    };
    let scatto_hir::CallTarget::Function(instance) = target else {
        panic!("expected function call");
    };
    assert_eq!(
        program.function(instance).expect("instance").name,
        "identity<U8>"
    );
}

#[test]
fn generic_bodies_propagate_instantiation_requests() {
    let program = assert_ok(
        "fn identity<T>(value: T) -> T {\n    return value\n}\nfn forward<T>(value: T) -> T {\n    return identity(value)\n}\nfn main() -> Int {\n    return forward(42)\n}\n",
    );
    let module = program
        .module_by_source_path("src/main.scatto")
        .expect("main module");
    assert!(module.functions.iter().any(|function| {
        function.name == "forward<I64>"
            && function.signature.return_type == Type::Int
            && function.locals.iter().any(|local| local.name == "value")
    }));
    assert!(
        module
            .functions
            .iter()
            .any(|function| function.name == "identity<I64>")
    );
}

#[test]
fn ambiguous_generic_call_reports_e2002() {
    assert_eq!(
        codes(
            "fn make<T>() -> Option<T> {\n    return None\n}\nfn main() -> Unit {\n    let _value = make()\n}\n",
        ),
        [DiagnosticCode::E2002]
    );
}

#[test]
fn generic_struct_literals_infer_from_the_expected_type() {
    let program = assert_ok(
        "struct Box<T> {\n    value: T,\n}\nfn main() -> Box<U8> {\n    return Box { value: 7 }\n}\n",
    );
    let main = program
        .module_by_source_path("src/main.scatto")
        .expect("main module")
        .function("main")
        .expect("main function");
    assert_eq!(
        program.types.name(main.signature.return_type),
        "main.Box<U8>"
    );
}

#[test]
fn generic_field_access_substitutes_declaration_parameters() {
    let program = assert_ok(
        "struct Box<T> {\n    value: T,\n}\nfn unwrap<T>(box: Box<T>) -> T {\n    return box.value\n}\nfn main() -> U8 {\n    return unwrap(Box { value: 7 })\n}\n",
    );
    let module = program
        .module_by_source_path("src/main.scatto")
        .expect("main module");
    assert!(module.functions.iter().any(|function| {
        function.name == "unwrap<U8>" && function.signature.return_type == Type::U8
    }));
}

#[test]
fn generic_enum_constructors_and_patterns_specialize() {
    let program = assert_ok(
        "enum Maybe<T> {\n    None,\n    Some(T),\n}\nfn first<T>(value: Maybe<T>, fallback: T) -> T {\n    return match value {\n        Maybe.Some(item) => item,\n        Maybe.None => fallback,\n    }\n}\nfn main() -> U8 {\n    return first(Maybe.Some(7), 0)\n}\n",
    );
    let module = program
        .module_by_source_path("src/main.scatto")
        .expect("main module");
    assert!(
        module
            .functions
            .iter()
            .any(|function| function.name == "first<U8>")
    );
}

#[test]
fn generic_nominal_arguments_are_part_of_type_identity() {
    assert_eq!(
        codes(
            "struct Box<T> {\n    value: T,\n}\nfn convert(value: Box<U8>) -> Box<I8> {\n    return value\n}\nfn main() -> Unit {\n}\n",
        ),
        [DiagnosticCode::E2001]
    );
}

#[test]
fn partial_explicit_type_arguments_are_rejected() {
    assert_eq!(
        codes(
            "fn pair<A, B>(a: A, _b: B) -> A {\n    return a\n}\nfn main() -> Unit {\n    let _value = pair<U8>(1, true)\n}\n",
        ),
        [DiagnosticCode::E2006]
    );
}

#[test]
fn polymorphic_recursion_reports_e2020() {
    let result = check_one(
        "fn expand<T>(value: T) -> Unit {\n    expand(Some(value))\n}\nfn main() -> Unit {\n    expand(1)\n}\n",
    );
    assert_eq!(
        result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [DiagnosticCode::E2020]
    );
    assert_eq!(result.diagnostics[0].related.len(), 1);
    assert!(
        result.diagnostics[0].related[0]
            .message
            .contains("instantiated function")
    );
}

#[test]
fn recursive_generic_layout_reports_e2007() {
    assert_eq!(
        codes(
            "struct Node<T> {\n    value: T,\n    next: Node<T>,\n}\nfn main(_value: Node<U8>) -> Unit {\n}\n",
        ),
        [DiagnosticCode::E2007]
    );
}

#[test]
fn per_definition_instantiation_budget_reports_e2020() {
    let mut source =
        String::from("fn identity<T>(value: T) -> T {\n    return value\n}\nfn main() -> Unit {\n");
    for index in 0..257 {
        source.push_str(&format!(
            "    let _value_{index} = identity(S{index} {{ value: 0 }})\n"
        ));
    }
    source.push_str("}\n");
    for index in 0..257 {
        source.push_str(&format!("struct S{index} {{\n    value: U8,\n}}\n"));
    }

    assert_eq!(codes(&source), [DiagnosticCode::E2020]);
}
