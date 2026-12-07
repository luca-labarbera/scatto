use std::sync::Arc;

use scatto_diagnostics::DiagnosticCode;
use scatto_effects::Effect;
use scatto_hir::{
    Analysis, AnalysisOptions, BuiltinFunction, BuiltinModule, CallTarget, ElseBranch, HirExpr,
    HirExprKind, HirFunction, HirModule, HirStmt, LocalKind, ModuleSource, ParsedModuleSource,
    Type, TypeDeclKind, ValueRef, analyze, analyze_parsed, analyze_with_options,
};
use scatto_syntax::{ParseSnapshot, parse};

fn analyze_sources(sources: &[(&str, &str)]) -> Analysis {
    analyze(
        sources
            .iter()
            .map(|(path, text)| ModuleSource::new(*path, *text)),
    )
}

#[test]
fn pre_parsed_inputs_do_not_reparse_and_match_text_analysis() {
    let source = "fn main() -> Unit {\n    let value = 42\n}\n";
    let direct = analyze([ModuleSource::new("src/main.sctt", source)]);
    assert_eq!(direct.stats.syntax_parses, 1);

    let parsed = Arc::new(ParseSnapshot::new(parse(source)));
    let supplied = analyze_parsed([ParsedModuleSource::from_parse("src/main.sctt", parsed)]);
    assert_eq!(supplied.stats.syntax_parses, 0);
    assert_eq!(supplied.diagnostics, direct.diagnostics);
    assert_eq!(supplied.modules.len(), direct.modules.len());
}

#[test]
fn m5_1_distinct_int_keeps_nominal_identity_and_resolves_constructor_calls() {
    let source = "\
pub type UserId = distinct Int
fn make(value: Int) -> UserId {
    return UserId(value)
}
fn unwrap(id: UserId) -> Int {
    return id.value
}
";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );

    let main_module = module(&analysis, "src/main.sctt");
    let declaration = main_module.types.first().expect("distinct declaration");
    assert_eq!(declaration.kind, TypeDeclKind::Distinct);
    assert_eq!(declaration.underlying_type, Some(Type::Int));
    assert!(declaration.type_parameters.is_empty());

    let make = function(&analysis, "src/main.sctt", "make");
    let calls = make
        .body
        .statements
        .iter()
        .flat_map(|statement| {
            let mut calls = Vec::new();
            collect_stmt_calls(statement, &mut calls);
            calls
        })
        .collect::<Vec<_>>();
    assert_eq!(calls, [CallTarget::DistinctConstructor(declaration.id)]);

    let imported = analyze_sources(&[
        ("src/ids.sctt", "pub type UserId = distinct Int\n"),
        (
            "src/main.sctt",
            "import ids\nfn make() -> ids.UserId { return ids.UserId(42) }\n",
        ),
    ]);
    assert!(
        imported.diagnostics.is_empty(),
        "{:?}",
        imported.diagnostics
    );
    let imported_declaration = module(&imported, "src/ids.sctt")
        .types
        .first()
        .expect("imported distinct declaration");
    let imported_calls = function(&imported, "src/main.sctt", "make")
        .body
        .statements
        .iter()
        .flat_map(|statement| {
            let mut calls = Vec::new();
            collect_stmt_calls(statement, &mut calls);
            calls
        })
        .collect::<Vec<_>>();
    assert_eq!(
        imported_calls,
        [CallTarget::DistinctConstructor(imported_declaration.id)]
    );
}

#[test]
fn typed_holes_receive_unique_module_local_ids() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "fn first() -> Int {\n    return ??alpha\n}\n\nfn second() -> Int {\n    return ??beta\n}\n",
    )]);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );

    let first = function(&analysis, "src/main.sctt", "first");
    let second = function(&analysis, "src/main.sctt", "second");
    let first_hole = match first.body.statements.last() {
        Some(HirStmt::Return {
            value:
                Some(HirExpr {
                    kind: HirExprKind::Hole { id, name },
                    ..
                }),
            ..
        }) => (*id, name.as_str()),
        other => panic!("expected first return hole, got {other:?}"),
    };
    let second_hole = match second.body.statements.last() {
        Some(HirStmt::Return {
            value:
                Some(HirExpr {
                    kind: HirExprKind::Hole { id, name },
                    ..
                }),
            ..
        }) => (*id, name.as_str()),
        other => panic!("expected second return hole, got {other:?}"),
    };

    assert_eq!(first_hole.1, "alpha");
    assert_eq!(second_hole.1, "beta");
    assert_eq!(first_hole.0.module(), second_hole.0.module());
    assert_eq!(first_hole.0.index(), 0);
    assert_eq!(second_hole.0.index(), 1);
    assert_ne!(first_hole.0, second_hole.0);
}

fn module<'a>(analysis: &'a Analysis, path: &str) -> &'a HirModule {
    analysis
        .module_by_source_path(path)
        .unwrap_or_else(|| panic!("missing module {path}"))
}

fn function<'a>(analysis: &'a Analysis, module_path: &str, name: &str) -> &'a HirFunction {
    module(analysis, module_path)
        .function(name)
        .unwrap_or_else(|| panic!("missing function {name}"))
}

fn collect_expr_calls(expression: &HirExpr, calls: &mut Vec<CallTarget>) {
    match &expression.kind {
        HirExprKind::Call {
            target, arguments, ..
        } => {
            if let Some(target) = target {
                calls.push(*target);
            }
            for argument in arguments {
                collect_expr_calls(argument, calls);
            }
        }
        HirExprKind::Group(expression) => collect_expr_calls(expression, calls),
        HirExprKind::Tuple(elements) => {
            for element in elements {
                collect_expr_calls(element, calls);
            }
        }
        HirExprKind::Struct { fields, .. } => {
            for field in fields {
                collect_expr_calls(&field.value, calls);
            }
        }
        HirExprKind::Field { base, .. } | HirExprKind::TupleField { base, .. } => {
            collect_expr_calls(base, calls);
        }
        HirExprKind::Await(expression) | HirExprKind::Try(expression) => {
            collect_expr_calls(expression, calls);
        }
        HirExprKind::Match { scrutinee, arms } => {
            collect_expr_calls(scrutinee, calls);
            for arm in arms {
                collect_expr_calls(&arm.value, calls);
            }
        }
        HirExprKind::Unary(_, operand) => collect_expr_calls(operand, calls),
        HirExprKind::Binary(_, left, right) => {
            collect_expr_calls(left, calls);
            collect_expr_calls(right, calls);
        }
        HirExprKind::Unit
        | HirExprKind::Bool(_)
        | HirExprKind::Int(_)
        | HirExprKind::Float(_)
        | HirExprKind::String(_)
        | HirExprKind::Hole { .. }
        | HirExprKind::Path(_)
        | HirExprKind::Invalid => {}
    }
}

fn collect_stmt_calls(statement: &HirStmt, calls: &mut Vec<CallTarget>) {
    match statement {
        HirStmt::Using { value, .. }
        | HirStmt::Let { value, .. }
        | HirStmt::Assign { value, .. } => {
            collect_expr_calls(value, calls);
        }
        HirStmt::Return { value, .. } => {
            if let Some(value) = value {
                collect_expr_calls(value, calls);
            }
        }
        HirStmt::If {
            condition,
            then_block,
            else_branch,
            ..
        } => {
            collect_expr_calls(condition, calls);
            for statement in &then_block.statements {
                collect_stmt_calls(statement, calls);
            }
            if let Some(else_branch) = else_branch {
                match else_branch {
                    ElseBranch::Block(block) => {
                        for statement in &block.statements {
                            collect_stmt_calls(statement, calls);
                        }
                    }
                    ElseBranch::If(statement) => collect_stmt_calls(statement, calls),
                }
            }
        }
        HirStmt::While {
            condition, body, ..
        } => {
            collect_expr_calls(condition, calls);
            for statement in &body.statements {
                collect_stmt_calls(statement, calls);
            }
        }
        HirStmt::ForEach { iterable, body, .. } => {
            collect_expr_calls(iterable, calls);
            for statement in &body.statements {
                collect_stmt_calls(statement, calls);
            }
        }
        HirStmt::Expr { expr, .. } => collect_expr_calls(expr, calls),
        HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Invalid { .. } => {}
    }
}

fn calls(function: &HirFunction) -> Vec<CallTarget> {
    let mut calls = Vec::new();
    for statement in &function.body.statements {
        collect_stmt_calls(statement, &mut calls);
    }
    calls
}

fn range_of(source: &str, needle: &str) -> (usize, usize) {
    let start = source
        .find(needle)
        .expect("fixture contains the expected text");
    (start, start + needle.len())
}

#[test]
fn forward_function_calls_resolve_before_their_declaration() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Int {
    return add(20, 22)
}

fn add(a: Int, b: Int) -> Int {
    return a + b
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    let main_calls = calls(main);
    let [CallTarget::Function(target)] = main_calls.as_slice() else {
        panic!("expected one module call, got {main_calls:?}");
    };
    assert_eq!(analysis.function(*target).unwrap().name, "add");
}

#[test]
fn let_bindings_are_visible_only_after_initialization() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Int {
    let value = missing
    let missing = 1
    return value
}
",
    )]);

    assert!(analysis.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::E1001 && diagnostic.message.contains("`missing`")
    }));
}

#[test]
fn active_outer_bindings_cannot_be_shadowed_but_sibling_scopes_can_reuse_names() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Int {
    let outer = 1
    if true {
        let outer = 2
    }
    if true {
        let sibling = 1
    }
    if true {
        let sibling = 2
    }
    return outer
}
",
    )]);

    assert_eq!(
        analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1002)
            .count(),
        1
    );
}

#[test]
fn duplicate_functions_and_parameters_are_rejected() {
    let duplicate_functions = analyze_sources(&[(
        "src/main.sctt",
        "\
fn duplicate() -> Unit {}
fn duplicate() -> Unit {}
",
    )]);
    assert!(
        duplicate_functions
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1002)
    );

    let duplicate_parameters = analyze_sources(&[(
        "src/main.sctt",
        "fn main(value: Int, value: Int) -> Unit {}",
    )]);
    assert!(
        duplicate_parameters
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1002)
    );
}

#[test]
fn imported_public_functions_resolve_and_private_ones_do_not() {
    let public = analyze_sources(&[
        (
            "src/app/math.sctt",
            "\
pub fn add(a: Int, b: Int) -> Int {
    return a + b
}
",
        ),
        (
            "src/main.sctt",
            "\
import app.math as math

fn main() -> Int {
    return math.add(1, 2)
}
",
        ),
    ]);
    assert!(public.diagnostics.is_empty(), "{:?}", public.diagnostics);
    let main = function(&public, "src/main.sctt", "main");
    let main_calls = calls(main);
    let [CallTarget::Function(target)] = main_calls.as_slice() else {
        panic!("expected one imported call, got {main_calls:?}");
    };
    assert_eq!(public.function(*target).unwrap().name, "add");

    let private_source = "\
import app.math as math

fn main() -> Int {
    return math.hidden()
}
";
    let expected_reference = range_of(private_source, "math.hidden");
    let private = analyze_sources(&[
        ("src/app/math.sctt", "fn hidden() -> Int { return 1 }"),
        ("src/main.sctt", private_source),
    ]);
    assert!(
        private.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::E1003
                && diagnostic.primary.as_ref().is_some_and(|span| {
                    span.path() == "src/main.sctt"
                        && span.start_byte() == expected_reference.0
                        && span.end_byte() == expected_reference.1
                })
        }),
        "{:?}",
        private.diagnostics
    );
}

#[test]
fn missing_imports_and_cycles_have_distinct_diagnostics() {
    let missing = analyze_sources(&[("src/main.sctt", "import app.missing\nfn main() -> Unit {}")]);
    assert!(
        missing
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
    );

    let cycle = analyze_sources(&[
        ("src/a.sctt", "import b\nfn a() -> Unit {}"),
        ("src/b.sctt", "import a\nfn b() -> Unit {}"),
    ]);
    let cycle_diagnostics: Vec<_> = cycle
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1004)
        .collect();
    assert_eq!(cycle_diagnostics.len(), 2);
    assert!(
        cycle_diagnostics
            .iter()
            .any(|diagnostic| diagnostic.primary.as_ref().unwrap().path() == "src/a.sctt")
    );
    assert!(
        cycle_diagnostics
            .iter()
            .any(|diagnostic| diagnostic.primary.as_ref().unwrap().path() == "src/b.sctt")
    );
}

#[test]
fn std_io_print_int_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.io

fn main() -> Unit effects [Console] {
    io.print_int(42)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [CallTarget::Builtin(BuiltinFunction::ConsolePrintInt)]
    );
    assert_eq!(
        BuiltinFunction::ConsolePrintInt.parameter_types(),
        &[Type::Int]
    );
    assert_eq!(BuiltinFunction::ConsolePrintInt.return_type(), Type::Unit);
}

#[test]
fn std_num_resolves_all_documented_builtin_signatures() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.num

fn main() -> Result<Int, NumericError> {
    let added = num.checked_add(20, 22)
    let subtracted = num.checked_sub(42, 0)
    let multiplied = num.checked_mul(21, 2)
    let divided = num.checked_div(42, 1)
    let converted = num.to_i32(42)
    return added
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [
            CallTarget::Builtin(BuiltinFunction::NumericCheckedAdd),
            CallTarget::Builtin(BuiltinFunction::NumericCheckedSub),
            CallTarget::Builtin(BuiltinFunction::NumericCheckedMul),
            CallTarget::Builtin(BuiltinFunction::NumericCheckedDiv),
            CallTarget::Builtin(BuiltinFunction::NumericToI32),
        ]
    );
    assert_eq!(
        BuiltinFunction::NumericCheckedAdd.parameter_types(),
        &[Type::Int, Type::Int]
    );
    assert_eq!(
        BuiltinFunction::NumericCheckedAdd.return_type(),
        Type::IntNumericResult
    );
    assert_eq!(
        BuiltinFunction::NumericToI32.parameter_types(),
        &[Type::Int]
    );
    assert_eq!(
        BuiltinFunction::NumericToI32.return_type(),
        Type::I32NumericResult
    );
    assert_eq!(
        analysis
            .types
            .name(BuiltinFunction::NumericCheckedAdd.return_type()),
        "Result<I64, NumericError>"
    );
}

#[test]
fn std_fs_read_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.fs

fn main() -> Result<Bytes, FsError> effects [FileRead] {
    return fs.read(\"data.txt\", 16)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(calls(main), [CallTarget::Builtin(BuiltinFunction::FsRead)]);
    assert_eq!(
        BuiltinFunction::FsRead.parameter_types(),
        &[Type::String, Type::Int]
    );
    assert_eq!(BuiltinFunction::FsRead.return_type(), Type::BytesFsResult);
    assert_eq!(BuiltinFunction::FsRead.effects(), &[Effect::FileRead]);
}

#[test]
fn std_fs_write_atomic_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.fs

fn main(data: Bytes) -> Result<Unit, FsError> effects [FileWrite] {
    return fs.write_atomic(\"out.txt\", data)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [CallTarget::Builtin(BuiltinFunction::FsWriteAtomic)]
    );
    assert_eq!(
        BuiltinFunction::FsWriteAtomic.parameter_types(),
        &[Type::String, Type::Bytes]
    );
    assert_eq!(
        BuiltinFunction::FsWriteAtomic.return_type(),
        Type::UnitFsResult
    );
    assert_eq!(
        BuiltinFunction::FsWriteAtomic.effects(),
        &[Effect::FileWrite]
    );
}

#[test]
fn std_time_resolves_to_the_documented_builtin_signatures() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.time

fn main() -> Unit effects [Clock] {
    let _monotonic = time.monotonic_ms()
    let _wall = time.unix_ms()
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [
            CallTarget::Builtin(BuiltinFunction::TimeMonotonicMs),
            CallTarget::Builtin(BuiltinFunction::TimeUnixMs),
        ]
    );
    assert_eq!(BuiltinFunction::TimeMonotonicMs.parameter_types(), &[]);
    assert_eq!(BuiltinFunction::TimeUnixMs.return_type(), Type::Int);
    assert_eq!(BuiltinFunction::TimeMonotonicMs.effects(), &[Effect::Clock]);
}

#[test]
fn std_random_secure_bytes_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.random

fn main() -> Result<Bytes, RandomError> effects [Random] {
    return random.secure_bytes(32)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [CallTarget::Builtin(BuiltinFunction::RandomSecureBytes)]
    );
    assert_eq!(
        BuiltinFunction::RandomSecureBytes.parameter_types(),
        &[Type::Int]
    );
    assert_eq!(
        BuiltinFunction::RandomSecureBytes.return_type(),
        Type::BytesRandomResult
    );
    assert_eq!(
        BuiltinFunction::RandomSecureBytes.effects(),
        &[Effect::Random]
    );
}

#[test]
fn std_json_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        r#"import std.json

fn main() -> Result<Value, JsonError> {
    return json.parse("null")
}
"#,
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [CallTarget::Builtin(BuiltinFunction::JsonParse)]
    );
    assert_eq!(
        BuiltinFunction::JsonParse.parameter_types(),
        &[Type::String]
    );
    assert_eq!(
        BuiltinFunction::JsonParse.return_type(),
        Type::JsonValueResult
    );
    assert!(BuiltinFunction::JsonParse.effects().is_empty());
    assert_eq!(
        BuiltinFunction::JsonField.parameter_types(),
        &[Type::JsonValue, Type::String]
    );
    assert_eq!(
        BuiltinFunction::JsonStringify.return_type(),
        Type::StringJsonResult
    );
    assert_eq!(
        BuiltinFunction::JsonAsInt.return_type(),
        Type::IntJsonResult
    );
}

#[test]
fn std_json_decode_resolves_to_a_pure_generic_builtin() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        r#"import std.json

fn main(text: String) -> Result<Int, JsonError> {
    return json.decode<Int>(text)
}
"#,
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [CallTarget::Builtin(BuiltinFunction::JsonDecode)]
    );
    assert_eq!(BuiltinFunction::JsonDecode.module(), BuiltinModule::StdJson);
    assert_eq!(BuiltinFunction::JsonDecode.name(), "decode");
    assert_eq!(
        BuiltinFunction::JsonDecode.parameter_types(),
        &[Type::String]
    );
    assert_eq!(BuiltinFunction::JsonDecode.return_type(), Type::Error);
    assert_eq!(BuiltinFunction::JsonDecode.effects(), &[]);
}

#[test]
fn std_json_encode_resolves_to_a_pure_inferable_generic_builtin() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        r#"import std.json

fn main(value: Int) -> Unit {
    let _explicit = json.encode<Int>(value)
    let _inferred = json.encode(value)
}
"#,
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [
            CallTarget::Builtin(BuiltinFunction::JsonEncode),
            CallTarget::Builtin(BuiltinFunction::JsonEncode),
        ]
    );
    assert_eq!(BuiltinFunction::JsonEncode.module(), BuiltinModule::StdJson);
    assert_eq!(BuiltinFunction::JsonEncode.name(), "encode");
    assert_eq!(
        BuiltinFunction::JsonEncode.parameter_types(),
        &[Type::Error]
    );
    assert_eq!(
        BuiltinFunction::JsonEncode.return_type(),
        Type::StringJsonResult
    );
    assert_eq!(BuiltinFunction::JsonEncode.effects(), &[]);
    assert_eq!(BuiltinFunction::JsonEncode.parameter_modes(), &[]);
}

#[test]
fn std_json_service_codecs_resolve_to_distinct_pure_builtins() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        r#"import std.json

fn main(body: String, value: Int) -> Unit {
    let _encoded = json.encode_service(value)
    let _request = json.decode_service_request<Int>(body)
    let _response = json.decode_service_response<Int>(body)
}
"#,
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [
            CallTarget::Builtin(BuiltinFunction::JsonEncodeService),
            CallTarget::Builtin(BuiltinFunction::JsonDecodeServiceRequest),
            CallTarget::Builtin(BuiltinFunction::JsonDecodeServiceResponse),
        ]
    );
    for (builtin, name) in [
        (BuiltinFunction::JsonEncodeService, "encode_service"),
        (
            BuiltinFunction::JsonDecodeServiceRequest,
            "decode_service_request",
        ),
        (
            BuiltinFunction::JsonDecodeServiceResponse,
            "decode_service_response",
        ),
    ] {
        assert_eq!(builtin.module(), BuiltinModule::StdJson);
        assert_eq!(builtin.name(), name);
        assert_eq!(builtin.effects(), &[]);
        assert_eq!(builtin.parameter_modes(), &[]);
    }
    assert_eq!(
        BuiltinFunction::JsonEncodeService.parameter_types(),
        &[Type::Error]
    );
    assert_eq!(
        BuiltinFunction::JsonEncodeService.return_type(),
        Type::StringJsonResult
    );
    for builtin in [
        BuiltinFunction::JsonDecodeServiceRequest,
        BuiltinFunction::JsonDecodeServiceResponse,
    ] {
        assert_eq!(builtin.parameter_types(), &[Type::String]);
        assert_eq!(builtin.return_type(), Type::Error);
    }
}

#[test]
fn std_json_constructors_resolve_to_pure_json_value_results() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        r#"import std.json

fn construct(value: Value, key: String) -> Unit {
    let _null = json.null_value()
    let _bool = json.bool_value(true)
    let _int = json.int_value(7)
    let _float = json.float_value(1.5)
    let _string = json.string_value("value")
    let _array = json.array()
    let _object = json.object()
    let _appended = json.array_append(value, value)
    let _updated = json.object_set(value, key, value)
}
"#,
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let construct = function(&analysis, "src/main.sctt", "construct");
    assert_eq!(
        calls(construct),
        [
            CallTarget::Builtin(BuiltinFunction::JsonNull),
            CallTarget::Builtin(BuiltinFunction::JsonBoolValue),
            CallTarget::Builtin(BuiltinFunction::JsonIntValue),
            CallTarget::Builtin(BuiltinFunction::JsonFloatValue),
            CallTarget::Builtin(BuiltinFunction::JsonStringValue),
            CallTarget::Builtin(BuiltinFunction::JsonArray),
            CallTarget::Builtin(BuiltinFunction::JsonObject),
            CallTarget::Builtin(BuiltinFunction::JsonArrayAppend),
            CallTarget::Builtin(BuiltinFunction::JsonObjectSet),
        ]
    );

    let signatures = [
        (BuiltinFunction::JsonNull, &[][..]),
        (BuiltinFunction::JsonBoolValue, &[Type::Bool][..]),
        (BuiltinFunction::JsonIntValue, &[Type::Int][..]),
        (BuiltinFunction::JsonFloatValue, &[Type::Float][..]),
        (BuiltinFunction::JsonStringValue, &[Type::String][..]),
        (BuiltinFunction::JsonArray, &[][..]),
        (BuiltinFunction::JsonObject, &[][..]),
        (
            BuiltinFunction::JsonArrayAppend,
            &[Type::JsonValue, Type::JsonValue][..],
        ),
        (
            BuiltinFunction::JsonObjectSet,
            &[Type::JsonValue, Type::String, Type::JsonValue][..],
        ),
    ];
    for (builtin, parameters) in signatures {
        assert!(BuiltinFunction::ALL.contains(&builtin));
        assert_eq!(
            BuiltinFunction::from_member(BuiltinModule::StdJson, builtin.name()),
            Some(builtin)
        );
        assert_eq!(builtin.module(), BuiltinModule::StdJson);
        assert_eq!(builtin.parameter_types(), parameters);
        assert_eq!(builtin.return_type(), Type::JsonValueResult);
        assert!(builtin.parameter_modes().is_empty());
        assert!(builtin.effects().is_empty());
    }
}

#[test]
fn std_html_resolves_to_the_bounded_builtin_signatures() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.html

fn parse(source: String) -> Result<HtmlDocument, HtmlError> {
    return html.parse(source)
}

fn inspect(document: HtmlDocument, node: HtmlNode) -> Result<String, HtmlError> {
    let selected = html.select(document, \"article.card\")?
    let _text = html.text(node)?
    let _attribute = html.attribute(node, \"href\")
    let _selected = selected
    return html.text(node)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );

    let module = module(&analysis, "src/main.sctt");
    let parse = function(&analysis, "src/main.sctt", "parse");
    assert_eq!(
        calls(parse),
        [CallTarget::Builtin(BuiltinFunction::HtmlParse)]
    );
    let inspect = function(&analysis, "src/main.sctt", "inspect");
    assert_eq!(
        calls(inspect),
        [
            CallTarget::Builtin(BuiltinFunction::HtmlSelect),
            CallTarget::Builtin(BuiltinFunction::HtmlText),
            CallTarget::Builtin(BuiltinFunction::HtmlAttribute),
            CallTarget::Builtin(BuiltinFunction::HtmlText),
        ]
    );
    assert_eq!(
        module.imports[0].target,
        Some(scatto_hir::ModuleTarget::Builtin(
            scatto_hir::BuiltinModule::StdHtml
        ))
    );
    assert_eq!(
        BuiltinFunction::HtmlParse.parameter_types(),
        &[Type::String]
    );
    assert_eq!(
        BuiltinFunction::HtmlParse.return_type(),
        Type::HtmlDocumentResult
    );
    assert_eq!(
        BuiltinFunction::HtmlSelect.parameter_types(),
        &[Type::HtmlDocument, Type::String]
    );
    assert_eq!(
        BuiltinFunction::HtmlSelect.return_type(),
        Type::HtmlNodeArrayResult
    );
    assert_eq!(
        BuiltinFunction::HtmlText.parameter_types(),
        &[Type::HtmlNode]
    );
    assert_eq!(
        BuiltinFunction::HtmlText.return_type(),
        Type::HtmlStringResult
    );
    assert_eq!(
        BuiltinFunction::HtmlAttribute.parameter_types(),
        &[Type::HtmlNode, Type::String]
    );
    assert_eq!(
        BuiltinFunction::HtmlAttribute.return_type(),
        Type::OptionString
    );
    for builtin in [
        BuiltinFunction::HtmlParse,
        BuiltinFunction::HtmlSelect,
        BuiltinFunction::HtmlText,
        BuiltinFunction::HtmlAttribute,
    ] {
        assert_eq!(builtin.module(), scatto_hir::BuiltinModule::StdHtml);
        assert!(builtin.effects().is_empty());
    }
}

#[test]
fn std_env_get_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.env

fn main() -> Result<Option<String>, EnvError> effects [Env] {
    return env.get(\"APP_MODE\")
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(calls(main), [CallTarget::Builtin(BuiltinFunction::EnvGet)]);
    assert_eq!(BuiltinFunction::EnvGet.parameter_types(), &[Type::String]);
    assert_eq!(BuiltinFunction::EnvGet.return_type(), Type::EnvGetResult);
    assert_eq!(BuiltinFunction::EnvGet.effects(), &[Effect::Env]);
}

#[test]
fn std_env_args_resolves_to_the_documented_builtin_signature() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.env

fn main() -> Array<String> effects [Env] {
    return env.args()
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(calls(main), [CallTarget::Builtin(BuiltinFunction::EnvArgs)]);
    assert!(BuiltinFunction::EnvArgs.parameter_types().is_empty());
    assert_eq!(BuiltinFunction::EnvArgs.return_type(), Type::StringArray);
    assert_eq!(BuiltinFunction::EnvArgs.effects(), &[Effect::Env]);
}

#[test]
fn std_test_assertions_are_available_only_in_test_analysis() {
    let sources = [
        ("src/main.sctt", "fn main() -> Unit {\n}\n"),
        (
            "tests/smoke.sctt",
            "\
import std.test

fn test_values() -> Unit {
    test.assert_eq_int(42, 42)
    test.assert_bool(true)
}
",
        ),
    ];
    let test_analysis = analyze_with_options(
        sources
            .iter()
            .map(|(path, text)| ModuleSource::new(*path, *text)),
        AnalysisOptions { test_mode: true },
    );

    assert!(
        test_analysis.diagnostics.is_empty(),
        "{:?}",
        test_analysis.diagnostics
    );
    let test_function = function(&test_analysis, "tests/smoke.sctt", "test_values");
    assert_eq!(
        calls(test_function),
        [
            CallTarget::Builtin(BuiltinFunction::TestAssertEqInt),
            CallTarget::Builtin(BuiltinFunction::TestAssertBool),
        ]
    );
    assert_eq!(
        BuiltinFunction::TestAssertEqInt.parameter_types(),
        &[Type::Int, Type::Int]
    );
    assert!(BuiltinFunction::TestAssertEqInt.effects().is_empty());

    let production_analysis = analyze_sources(&sources);
    assert!(production_analysis.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::E1001
            && diagnostic
                .message
                .contains("only available through `scatto test`")
    }));
}

#[test]
fn unknown_types_and_module_values_are_rejected_but_field_access_resolves() {
    let unknown_type =
        analyze_sources(&[("src/main.sctt", "fn main(value: LocalType) -> Unit {}")]);
    assert!(
        unknown_type
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
    );

    let module_value = analyze_sources(&[(
        "src/main.sctt",
        "import std.io\nfn main() -> Unit { let value = io }",
    )]);
    assert!(
        module_value
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
    );

    let field_access = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Int {
    let value = 1
    return value.field
}
",
    )]);
    assert!(
        field_access
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::E1001)
    );
    let main = function(&field_access, "src/main.sctt", "main");
    let HirStmt::Return {
        value: Some(expression),
        ..
    } = &main.body.statements[1]
    else {
        panic!("expected return expression");
    };
    assert!(matches!(
        expression.kind,
        HirExprKind::Field { ref field, .. } if field == "field"
    ));
}

#[test]
fn local_binding_can_shadow_a_module_function_for_lexical_resolution() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn value() -> Int {
    return 1
}

fn main() -> Int {
    let value = 2
    return value
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    let HirStmt::Return {
        value: Some(expression),
        ..
    } = main.body.statements.last().unwrap()
    else {
        panic!("expected final return");
    };
    assert!(matches!(
        expression.kind,
        HirExprKind::Path(ValueRef::Local(_))
    ));
    assert!(matches!(main.locals.last().unwrap().kind, LocalKind::Let));
}

#[test]
fn syntax_diagnostics_stop_hir_lowering_for_that_module() {
    let analysis = analyze_sources(&[("src/main.sctt", "fn main() -> Unit { spawn 1 }")]);

    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003)
    );
    assert!(module(&analysis, "src/main.sctt").functions.is_empty());
}

#[test]
fn imports_record_usage_and_assignments_keep_target_spans() {
    let source = "\
import std.io

fn main() -> Unit {
    let mut value = 0
    value = 1
    io.print_int(value)
}
";
    let analysis = analyze_sources(&[("src/main.sctt", source)]);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let module = module(&analysis, "src/main.sctt");

    assert!(module.imports[0].used);
    let function = module.function("main").expect("main function");
    let HirStmt::Assign { target_span, .. } = &function.body.statements[1] else {
        panic!("assignment statement");
    };
    assert_eq!(
        &source[target_span.start_byte()..target_span.end_byte()],
        "value"
    );
}

#[test]
fn unused_imports_remain_explicitly_marked_as_unused() {
    let source = "import std.io as unused\n\nfn main() -> Unit {\n    return\n}\n";
    let analysis = analyze_sources(&[("src/main.sctt", source)]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert!(!module(&analysis, "src/main.sctt").imports[0].used);
}

#[test]
fn signatures_expose_parameters_return_type_effects_and_visibility() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "pub fn report(value: Int, enabled: Bool) -> Unit effects [Console] {}",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let function = function(&analysis, "src/main.sctt", "report");
    assert_eq!(
        function
            .signature
            .parameters
            .iter()
            .map(|parameter| parameter.ty)
            .collect::<Vec<_>>(),
        [Some(Type::Int), Some(Type::Bool)]
    );
    assert_eq!(function.signature.return_type, Some(Type::Unit));
    assert_eq!(function.signature.effects, [scatto_hir::Effect::Console]);
    assert_eq!(function.visibility, scatto_hir::Visibility::Public);
}

#[test]
fn effect_sets_are_resolved_in_canonical_finite_order() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "fn main() -> Unit effects [Task, Native, Trap, Env, Random, Clock, Process, Database, FileWrite, FileRead, Network, Console] {}",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let function = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        function.signature.effects,
        [
            scatto_hir::Effect::Console,
            scatto_hir::Effect::Network,
            scatto_hir::Effect::FileRead,
            scatto_hir::Effect::FileWrite,
            scatto_hir::Effect::Database,
            scatto_hir::Effect::Process,
            scatto_hir::Effect::Clock,
            scatto_hir::Effect::Random,
            scatto_hir::Effect::Env,
            scatto_hir::Effect::Trap,
            scatto_hir::Effect::Native,
            scatto_hir::Effect::Task,
        ]
    );
}

#[test]
fn duplicate_effects_are_rejected_with_the_first_occurrence_related() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "fn main() -> Unit effects [Network, Console, Network] {}",
    )]);

    assert_eq!(analysis.diagnostics.len(), 1);
    assert_eq!(analysis.diagnostics[0].code, DiagnosticCode::E1002);
    assert_eq!(analysis.diagnostics[0].related.len(), 1);
}

#[test]
fn control_flow_mutations_and_loop_edges_lower_to_local_targets() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Int {
    let mut total: Int = 0
    while total < 3 {
        total = total + 1
        if total == 2 {
            continue
        }
        if total == 3 {
            break
        }
    }
    return total
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    let total = main
        .locals
        .iter()
        .find(|local| local.name == "total")
        .expect("total local exists");
    assert!(total.mutable);
    assert_eq!(total.ty, Some(Type::Int));

    let HirStmt::While { body, .. } = &main.body.statements[1] else {
        panic!("expected while statement");
    };
    let HirStmt::Assign { target, .. } = &body.statements[0] else {
        panic!("expected assignment");
    };
    assert_eq!(*target, ValueRef::Local(total.id));
    let HirStmt::If { then_block, .. } = &body.statements[1] else {
        panic!("expected continue branch");
    };
    assert!(matches!(
        then_block.statements.as_slice(),
        [HirStmt::Continue { .. }]
    ));
    let HirStmt::If { then_block, .. } = &body.statements[2] else {
        panic!("expected break branch");
    };
    assert!(matches!(
        then_block.statements.as_slice(),
        [HirStmt::Break { .. }]
    ));
}

#[test]
fn for_each_binding_is_scoped_to_its_loop_body() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "fn main(items: Array<Int>) -> Int {\n    let mut total = 0\n    for item in items {\n        total = total + item\n    }\n    return total\n}\n",
    )]);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    let HirStmt::ForEach {
        local: Some(item),
        body,
        ..
    } = &main.body.statements[1]
    else {
        panic!("expected for-each statement");
    };
    assert_eq!(main.locals[item.as_u32() as usize].name, "item");
    assert!(matches!(
        body.statements.as_slice(),
        [HirStmt::Assign { .. }]
    ));
}

#[test]
fn else_if_and_sibling_branch_scopes_are_independent() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Unit {
    if true {
        let branch = 1
    } else if false {
        let branch = 2
    } else {
        let branch = 3
    }
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    let HirStmt::If { else_branch, .. } = &main.body.statements[0] else {
        panic!("expected if statement");
    };
    assert!(matches!(else_branch, Some(ElseBranch::If(_))));
}

#[test]
fn branch_locals_do_not_escape_and_parameters_cannot_be_shadowed() {
    let leaked = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Int {
    if true {
        let inner = 1
    }
    return inner
}
",
    )]);
    assert!(
        leaked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
    );

    let parameter_shadow = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main(value: Int) -> Int {
    let value = 1
    return value
}
",
    )]);
    assert!(
        parameter_shadow
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1002)
    );
}

#[test]
fn import_aliases_missing_members_and_local_calls_fail_without_cascades() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.io

fn main() -> Unit {
    let callable = 1
    io.missing()
    io.print_int.value
    callable(1)
}
",
    )]);

    assert_eq!(
        analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
            .count(),
        1
    );
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E0003)
    );

    let failed_import = analyze_sources(&[(
        "src/main.sctt",
        "\
import app.missing

fn main() -> Unit {
    missing.call()
}
",
    )]);
    assert_eq!(
        failed_import
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
            .count(),
        1
    );
}

#[test]
fn import_and_declaration_namespace_collisions_are_rejected() {
    let analysis = analyze_sources(&[
        ("src/app/math.sctt", "pub fn add() -> Unit {}"),
        ("src/app/other.sctt", "pub fn add() -> Unit {}"),
        (
            "src/main.sctt",
            "\
import app.math as shared
import app.other as shared
import app.math as value

fn value() -> Unit {}
",
        ),
    ]);

    assert_eq!(
        analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1002)
            .count(),
        2
    );
}

#[test]
fn self_import_and_three_module_cycles_report_every_member() {
    let self_cycle = analyze_sources(&[("src/a.sctt", "import a\nfn a() -> Unit {}")]);
    assert_eq!(
        self_cycle
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1004)
            .count(),
        1
    );

    let cycle = analyze_sources(&[
        ("src/a.sctt", "import b\nfn a() -> Unit {}"),
        ("src/b.sctt", "import c\nfn b() -> Unit {}"),
        ("src/c.sctt", "import a\nfn c() -> Unit {}"),
    ]);
    assert_eq!(
        cycle
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == DiagnosticCode::E1004)
            .count(),
        3
    );
}

#[test]
fn private_functions_remain_callable_inside_their_own_module() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn hidden() -> Int {
    return 1
}

fn main() -> Int {
    return hidden()
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn diagnostics_are_sorted_and_can_be_rendered_as_the_schema_report() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
fn main() -> Unit {
    missing_one()
    missing_two()
    missing_three()
}
",
    )]);

    assert!(analysis.diagnostics.windows(2).all(|pair| {
        pair[0]
            .primary
            .as_ref()
            .map(|span| span.start_byte())
            .unwrap_or(0)
            <= pair[1]
                .primary
                .as_ref()
                .map(|span| span.start_byte())
                .unwrap_or(0)
    }));
    let report = analysis.diagnostic_report("revision").unwrap();
    assert!(!report.success());
    assert_eq!(report.diagnostics().len(), 3);
}

#[test]
fn duplicate_source_paths_and_invalid_source_paths_are_reported() {
    let duplicate = analyze_sources(&[
        ("src/main.sctt", "fn main() -> Unit {}"),
        ("src/main.sctt", "fn main() -> Unit {}"),
    ]);
    assert_eq!(duplicate.modules.len(), 1);
    assert!(
        duplicate
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1002)
    );

    let invalid = analyze_sources(&[("main.sctt", "fn main() -> Unit {}")]);
    assert!(invalid.modules.is_empty());
    assert!(
        invalid
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::E1001)
    );
}

#[test]
fn modules_are_sorted_and_builtin_import_aliases_work() {
    let analysis = analyze_sources(&[
        ("src/z.sctt", "pub fn z() -> Unit {}"),
        (
            "src/main.sctt",
            "\
import std.io as console

fn main() -> Unit effects [Console] {
    console.print_int(7)
}
",
        ),
    ]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_eq!(
        analysis
            .modules
            .iter()
            .map(|module| module.source_path.as_str())
            .collect::<Vec<_>>(),
        ["src/main.sctt", "src/z.sctt"]
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [CallTarget::Builtin(BuiltinFunction::ConsolePrintInt)]
    );
}

#[test]
fn string_literals_and_text_builtins_are_resolved_as_m3_values() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.io as console
import std.text as text

fn main() -> Unit effects [Console] {
    let message = \"h\\u{e9}llo\"
    console.print(message)
    console.print_int(text.char_count(message))
    let part = text.slice_bytes(message, 0, 1)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    let HirStmt::Let { value: message, .. } = &main.body.statements[0] else {
        panic!("expected string binding");
    };
    assert!(matches!(
        &message.kind,
        HirExprKind::String(value) if value == "héllo"
    ));
    assert_eq!(
        calls(main),
        [
            CallTarget::Builtin(BuiltinFunction::ConsolePrintString),
            CallTarget::Builtin(BuiltinFunction::ConsolePrintInt),
            CallTarget::Builtin(BuiltinFunction::TextCharCount),
            CallTarget::Builtin(BuiltinFunction::TextSlice),
        ]
    );
}

#[test]
fn std_path_calls_resolve_to_the_documented_pure_builtins() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.path as path

fn main() -> Unit {
    let _ = path.normalize(\"a/../b\")
    let _ = path.join(\"a\", \"b\")
    let _ = path.parent(\"a/b\")
    let _ = path.file_name(\"a/b.txt\")
    let _ = path.extension(\"a/b.txt\")
    let _ = path.stem(\"a/b.txt\")
    let _ = path.is_absolute(\"/a\")
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let main = function(&analysis, "src/main.sctt", "main");
    assert_eq!(
        calls(main),
        [
            CallTarget::Builtin(BuiltinFunction::PathNormalize),
            CallTarget::Builtin(BuiltinFunction::PathJoin),
            CallTarget::Builtin(BuiltinFunction::PathParent),
            CallTarget::Builtin(BuiltinFunction::PathFileName),
            CallTarget::Builtin(BuiltinFunction::PathExtension),
            CallTarget::Builtin(BuiltinFunction::PathStem),
            CallTarget::Builtin(BuiltinFunction::PathIsAbsolute),
        ]
    );
    assert_eq!(
        BuiltinFunction::PathNormalize.parameter_types(),
        &[Type::String]
    );
    assert_eq!(
        BuiltinFunction::PathJoin.parameter_types(),
        &[Type::String, Type::String]
    );
    assert_eq!(
        BuiltinFunction::PathNormalize.return_type(),
        Type::PathStringResult
    );
    assert_eq!(
        BuiltinFunction::PathParent.return_type(),
        Type::PathOptionStringResult
    );
    assert_eq!(
        BuiltinFunction::PathIsAbsolute.return_type(),
        Type::PathBoolResult
    );
    assert!(BuiltinFunction::PathNormalize.effects().is_empty());
}

#[test]
fn std_toml_resolves_to_the_documented_pure_signatures() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.toml

fn parse(source: String) -> Result<TomlDocument, TomlError> {
    return toml.parse(source)
}

fn read_string(document: TomlDocument, path: String) -> Result<String, TomlError> {
    return toml.get_string(document, path)
}

fn read_int(document: TomlDocument, path: String) -> Result<Int, TomlError> {
    return toml.get_int(document, path)
}

fn read_bool(document: TomlDocument, path: String) -> Result<Bool, TomlError> {
    return toml.get_bool(document, path)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );

    let main_module = module(&analysis, "src/main.sctt");
    assert_eq!(
        main_module.imports[0].target,
        Some(scatto_hir::ModuleTarget::Builtin(
            scatto_hir::BuiltinModule::StdToml
        ))
    );
    assert_eq!(
        analysis.types.kind(Type::TomlDocument),
        &scatto_hir::TypeKind::Opaque(scatto_hir::OpaqueKind::TomlDocument)
    );
    assert_eq!(
        scatto_hir::TomlErrorVariant::ALL.map(scatto_hir::TomlErrorVariant::index),
        [0, 1, 2, 3, 4]
    );

    let expected = [
        (
            BuiltinFunction::TomlParse,
            &[Type::String][..],
            Type::TomlDocumentResult,
        ),
        (
            BuiltinFunction::TomlGetString,
            &[Type::TomlDocument, Type::String][..],
            Type::TomlStringResult,
        ),
        (
            BuiltinFunction::TomlGetInt,
            &[Type::TomlDocument, Type::String][..],
            Type::TomlIntResult,
        ),
        (
            BuiltinFunction::TomlGetBool,
            &[Type::TomlDocument, Type::String][..],
            Type::TomlBoolResult,
        ),
    ];
    for (builtin, parameters, result) in expected {
        assert_eq!(builtin.module(), scatto_hir::BuiltinModule::StdToml);
        assert_eq!(builtin.parameter_types(), parameters);
        assert_eq!(builtin.return_type(), result);
        assert!(builtin.effects().is_empty());
    }
    assert_eq!(
        calls(function(&analysis, "src/main.sctt", "parse")),
        [CallTarget::Builtin(BuiltinFunction::TomlParse)]
    );
    assert_eq!(
        calls(function(&analysis, "src/main.sctt", "read_string")),
        [CallTarget::Builtin(BuiltinFunction::TomlGetString)]
    );
    assert_eq!(
        calls(function(&analysis, "src/main.sctt", "read_int")),
        [CallTarget::Builtin(BuiltinFunction::TomlGetInt)]
    );
    assert_eq!(
        calls(function(&analysis, "src/main.sctt", "read_bool")),
        [CallTarget::Builtin(BuiltinFunction::TomlGetBool)]
    );
}

#[test]
fn std_toml_apply_schema_resolves_with_closed_schema_errors() {
    let analysis = analyze_sources(&[(
        "src/main.sctt",
        "\
import std.toml

fn apply(document: TomlDocument, schema: String) -> Result<TomlDocument, TomlSchemaError> {
    return toml.apply_schema(document, schema)
}
",
    )]);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_eq!(
        analysis.types.kind(Type::TomlSchemaError),
        &scatto_hir::TypeKind::TomlSchemaError
    );
    assert_eq!(
        analysis.types.kind(Type::TomlSchemaResult),
        &scatto_hir::TypeKind::Result(Type::TomlDocument, Type::TomlSchemaError)
    );
    assert_eq!(
        scatto_hir::TomlSchemaErrorVariant::ALL.map(scatto_hir::TomlSchemaErrorVariant::index),
        [0, 1, 2, 3, 4, 5]
    );

    let builtin = BuiltinFunction::TomlApplySchema;
    assert_eq!(builtin.module(), scatto_hir::BuiltinModule::StdToml);
    assert_eq!(
        builtin.parameter_types(),
        &[Type::TomlDocument, Type::String]
    );
    assert_eq!(builtin.return_type(), Type::TomlSchemaResult);
    assert!(builtin.effects().is_empty());
    assert_eq!(
        calls(function(&analysis, "src/main.sctt", "apply")),
        [CallTarget::Builtin(BuiltinFunction::TomlApplySchema)]
    );
}
