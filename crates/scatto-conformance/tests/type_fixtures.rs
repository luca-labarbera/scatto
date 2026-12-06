use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use scatto_hir::{Analysis, BinaryOp, CallTarget, ModuleSource, Type, UnaryOp, analyze};
use scatto_types::{
    CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFunction, CheckedPatternKind,
    CheckedProgram, CheckedStmt, ElseBranch, check,
};

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/type")
}

fn case_directories(kind: &str) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(fixture_root().join(kind))
        .expect("type fixture directory is readable")
        .map(|entry| entry.expect("type fixture entry is readable").path())
        .filter(|path| path.is_dir())
        .collect();
    paths.sort();
    paths
}

fn scatto_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).expect("fixture directory is readable") {
            let path = entry.expect("fixture entry is readable").path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "sctt")
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn analyze_case(case: &Path) -> Analysis {
    let sources = scatto_files(case).into_iter().map(|path| {
        let relative = path
            .strip_prefix(case)
            .expect("fixture source lives below its case")
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&path).expect("fixture source is UTF-8");
        ModuleSource::new(relative, text)
    });
    analyze(sources)
}

fn type_name(program: &CheckedProgram, ty: Type) -> String {
    program.types.name(ty)
}

fn call_name(program: &CheckedProgram, target: CallTarget) -> String {
    match target {
        CallTarget::Function(id) => {
            let function = program.function(id).expect("call target function");
            let module = program.module(id.module()).expect("call target module");
            format!("function {}.{}", module.path, function.name)
        }
        CallTarget::Builtin(function) => {
            format!("builtin {}.{}", function.module().name(), function.name())
        }
        CallTarget::Constructor(constructor) => format!("constructor {constructor:?}"),
        CallTarget::DistinctConstructor(declaration) => {
            format!("distinct-constructor {declaration:?}")
        }
        CallTarget::RefinedTryFrom(declaration) => {
            format!("refined-constructor {declaration:?}")
        }
    }
}

fn local_name(function: &CheckedFunction, id: scatto_hir::LocalId) -> &str {
    &function.locals[id.as_u32() as usize].name
}

fn binary_name(operator: BinaryOp) -> &'static str {
    match operator {
        BinaryOp::Add => "+",
        BinaryOp::Subtract => "-",
        BinaryOp::Multiply => "*",
        BinaryOp::Divide => "/",
        BinaryOp::Remainder => "%",
        BinaryOp::Less => "<",
        BinaryOp::LessEqual => "<=",
        BinaryOp::Greater => ">",
        BinaryOp::GreaterEqual => ">=",
        BinaryOp::Equal => "==",
        BinaryOp::NotEqual => "!=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
    }
}

fn unary_name(operator: UnaryOp) -> &'static str {
    match operator {
        UnaryOp::Negate => "-",
        UnaryOp::Not => "!",
    }
}

fn pattern_name(pattern: &CheckedPatternKind) -> String {
    match pattern {
        CheckedPatternKind::Wildcard => "_".to_owned(),
        CheckedPatternKind::Binding(local) => format!("binding({})", local.as_u32()),
        CheckedPatternKind::Bool(value) => format!("Bool({value})"),
        CheckedPatternKind::Int(value) => format!("Int({value})"),
        CheckedPatternKind::Tuple(elements) => format!(
            "tuple({})",
            elements
                .iter()
                .map(|element| pattern_name(&element.kind))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CheckedPatternKind::Constructor { target, payload } => format!(
            "constructor {target:?}({})",
            payload
                .iter()
                .map(|element| pattern_name(&element.kind))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn dump_expr(
    program: &CheckedProgram,
    function: &CheckedFunction,
    expression: &CheckedExpr,
) -> String {
    let value = match &expression.kind {
        CheckedExprKind::Unit => "()".to_owned(),
        CheckedExprKind::Bool(value) => format!("Bool({value})"),
        CheckedExprKind::Int(value) => format!("Int({value})"),
        CheckedExprKind::Float(value) => format!("Float({:016x})", value.to_bits()),
        CheckedExprKind::String(value) => format!("String({value:?})"),
        CheckedExprKind::Local(local) => format!("Local({})", local_name(function, *local)),
        CheckedExprKind::Group(inner) => {
            format!("({})", dump_expr(program, function, inner))
        }
        CheckedExprKind::Call { target, arguments } => {
            let arguments = arguments
                .iter()
                .map(|argument| dump_expr(program, function, argument))
                .collect::<Vec<_>>()
                .join(", ");
            format!("call {}({arguments})", call_name(program, *target))
        }
        CheckedExprKind::TaskIntrinsic {
            intrinsic,
            arguments,
        } => format!(
            "task {}({})",
            intrinsic.name(),
            arguments
                .iter()
                .map(|argument| dump_expr(program, function, argument))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CheckedExprKind::TimeSleep { delay } => {
            format!("task sleep({})", dump_expr(program, function, delay))
        }
        CheckedExprKind::Tuple(elements) => format!(
            "tuple({})",
            elements
                .iter()
                .map(|element| dump_expr(program, function, element))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CheckedExprKind::Struct {
            declaration,
            fields,
        } => format!(
            "struct {} {{{}}}",
            declaration.index(),
            fields
                .iter()
                .map(|field| format!(
                    "{}={}",
                    field.name,
                    dump_expr(program, function, &field.value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CheckedExprKind::Field { base, index } => format!(
            "field {}.{}:{}",
            dump_expr(program, function, base),
            index,
            type_name(program, expression.ty)
        ),
        CheckedExprKind::TupleField { base, index } => format!(
            "tuple_field {}.{}:{}",
            dump_expr(program, function, base),
            index,
            type_name(program, expression.ty)
        ),
        CheckedExprKind::DistinctValue { base } => {
            format!("distinct-value({})", dump_expr(program, function, base))
        }
        CheckedExprKind::Constructor { target, arguments } => format!(
            "constructor {target:?}({})",
            arguments
                .iter()
                .map(|argument| dump_expr(program, function, argument))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CheckedExprKind::ServerRun { server, handler } => format!(
            "server_run({}, handler={})",
            dump_expr(program, function, server),
            program
                .function(*handler)
                .map_or("<missing>", |function| function.name.as_str())
        ),
        CheckedExprKind::Try(operand) => {
            format!("try {}", dump_expr(program, function, operand))
        }
        CheckedExprKind::Await(operand) => {
            format!("await {}", dump_expr(program, function, operand))
        }
        CheckedExprKind::Match { scrutinee, arms } => format!(
            "match {} [{}]",
            dump_expr(program, function, scrutinee),
            arms.iter()
                .map(|arm| format!(
                    "{} => {}",
                    pattern_name(&arm.pattern.kind),
                    dump_expr(program, function, &arm.value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CheckedExprKind::Unary(operator, operand) => format!(
            "({}{})",
            unary_name(*operator),
            dump_expr(program, function, operand)
        ),
        CheckedExprKind::Binary(operator, left, right) => format!(
            "({} {} {})",
            dump_expr(program, function, left),
            binary_name(*operator),
            dump_expr(program, function, right)
        ),
    };
    format!("{value}:{}", type_name(program, expression.ty))
}

fn dump_block(
    program: &CheckedProgram,
    function: &CheckedFunction,
    block: &CheckedBlock,
    indent: usize,
    output: &mut String,
) {
    for statement in &block.statements {
        let prefix = " ".repeat(indent);
        match statement {
            CheckedStmt::Using {
                local,
                name,
                ty,
                value,
                ..
            } => {
                let binding = match local {
                    Some(local) => format!("local {}", local_name(function, *local)),
                    None => format!("ignored {}", name.as_deref().unwrap_or("_")),
                };
                writeln!(
                    output,
                    "{prefix}using {binding} : {} = {}",
                    type_name(program, *ty),
                    dump_expr(program, function, value)
                )
                .unwrap();
            }
            CheckedStmt::Let {
                local,
                name,
                mutable,
                ty,
                value,
                ..
            } => {
                let binding = match local {
                    Some(local) => format!("local {}", local_name(function, *local)),
                    None => format!("ignored {}", name.as_deref().unwrap_or("_")),
                };
                writeln!(
                    output,
                    "{prefix}let {binding}{} : {} = {}",
                    if *mutable { " mut" } else { "" },
                    type_name(program, *ty),
                    dump_expr(program, function, value)
                )
                .unwrap();
            }
            CheckedStmt::Assign { target, value, .. } => {
                writeln!(
                    output,
                    "{prefix}assign {} = {}",
                    local_name(function, *target),
                    dump_expr(program, function, value)
                )
                .unwrap();
            }
            CheckedStmt::Return { value, .. } => {
                let value = value.as_ref().map_or_else(
                    || "-".to_owned(),
                    |value| dump_expr(program, function, value),
                );
                writeln!(output, "{prefix}return {value}").unwrap();
            }
            CheckedStmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                writeln!(
                    output,
                    "{prefix}if {}",
                    dump_expr(program, function, condition)
                )
                .unwrap();
                writeln!(output, "{prefix}  then").unwrap();
                dump_block(program, function, then_block, indent + 4, output);
                if let Some(else_branch) = else_branch {
                    writeln!(output, "{prefix}  else").unwrap();
                    match else_branch {
                        ElseBranch::Block(block) => {
                            dump_block(program, function, block, indent + 4, output);
                        }
                        ElseBranch::If(statement) => {
                            let block = CheckedBlock {
                                statements: vec![(**statement).clone()],
                                span: statement_span(statement),
                            };
                            dump_block(program, function, &block, indent + 4, output);
                        }
                    }
                }
            }
            CheckedStmt::While {
                condition, body, ..
            } => {
                writeln!(
                    output,
                    "{prefix}while {}",
                    dump_expr(program, function, condition)
                )
                .unwrap();
                dump_block(program, function, body, indent + 2, output);
            }
            CheckedStmt::ForEach {
                local,
                iterable,
                body,
                ..
            } => {
                writeln!(
                    output,
                    "{prefix}for {} in {}",
                    local_name(function, *local),
                    dump_expr(program, function, iterable)
                )
                .unwrap();
                dump_block(program, function, body, indent + 2, output);
            }
            CheckedStmt::Break { .. } => writeln!(output, "{prefix}break").unwrap(),
            CheckedStmt::Continue { .. } => writeln!(output, "{prefix}continue").unwrap(),
            CheckedStmt::Expr { expr, .. } => {
                writeln!(
                    output,
                    "{prefix}expr {}",
                    dump_expr(program, function, expr)
                )
                .unwrap();
            }
        }
    }
}

fn statement_span(statement: &CheckedStmt) -> scatto_hir::Span {
    match statement {
        CheckedStmt::Using { span, .. }
        | CheckedStmt::Let { span, .. }
        | CheckedStmt::Assign { span, .. }
        | CheckedStmt::Return { span, .. }
        | CheckedStmt::If { span, .. }
        | CheckedStmt::While { span, .. }
        | CheckedStmt::ForEach { span, .. }
        | CheckedStmt::Break { span }
        | CheckedStmt::Continue { span }
        | CheckedStmt::Expr { span, .. } => span.clone(),
    }
}

fn dump_program(program: &CheckedProgram) -> String {
    let mut output = String::new();
    for module in &program.modules {
        writeln!(output, "module {} => {}", module.source_path, module.path).unwrap();
        for function in &module.functions {
            let parameters = function
                .signature
                .parameters
                .iter()
                .map(|parameter| {
                    format!("{}: {}", parameter.name, type_name(program, parameter.ty))
                })
                .collect::<Vec<_>>()
                .join(", ");
            let declared = function
                .signature
                .effects
                .iter()
                .map(|effect| effect.name())
                .collect::<Vec<_>>()
                .join(", ");
            let actual = function
                .actual_effects
                .iter()
                .map(|effect| effect.name())
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                output,
                "  fn {}({parameters}) -> {} declared [{declared}] actual [{actual}]",
                function.name,
                type_name(program, function.signature.return_type)
            )
            .unwrap();
            for local in &function.locals {
                writeln!(
                    output,
                    "    local {}: {} {}{}{}",
                    local.name,
                    type_name(program, local.ty),
                    match local.kind {
                        scatto_hir::LocalKind::Parameter => "parameter",
                        scatto_hir::LocalKind::Let => "let",
                        scatto_hir::LocalKind::Using => "using",
                    },
                    if local.mutable { " mut" } else { "" },
                    if local.used { " used" } else { "" }
                )
                .unwrap();
            }
            dump_block(program, function, &function.body, 4, &mut output);
        }
    }
    output
}

#[test]
fn pass_type_fixtures_match_checked_snapshots() {
    let cases = case_directories("pass");
    assert!(!cases.is_empty(), "no type pass fixtures found");
    for case in cases {
        let analysis = analyze_case(&case);
        let result = check(&analysis);
        assert!(
            result.diagnostics.is_empty(),
            "{}: {:?}",
            case.display(),
            result.diagnostics
        );
        let program = result.program.as_ref().expect("checked program");
        let actual = dump_program(program);
        let expected_path = case.join("expected.checked");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|error| panic!("{}: {error}", expected_path.display()));
        assert_eq!(
            actual,
            expected,
            "checked snapshot mismatch in {}",
            case.display()
        );
    }
}

#[test]
fn fail_type_fixtures_match_diagnostic_codes_and_spans() {
    let cases = case_directories("fail");
    assert!(!cases.is_empty(), "no type fail fixtures found");
    for case in cases {
        let analysis = analyze_case(&case);
        let result = check(&analysis);
        assert!(
            result.program.is_none(),
            "{} unexpectedly produced a checked program",
            case.display()
        );
        let mut actual = String::new();
        for diagnostic in &result.diagnostics {
            if let Some(span) = &diagnostic.primary {
                writeln!(
                    actual,
                    "{}:{}:{}..{}",
                    diagnostic.code,
                    span.path(),
                    span.start_byte(),
                    span.end_byte()
                )
                .unwrap();
            } else {
                writeln!(actual, "{}:<global>", diagnostic.code).unwrap();
            }
        }
        let expected_path = case.join("expected.diagnostics");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|error| panic!("{}: {error}", expected_path.display()));
        assert_eq!(
            actual,
            expected,
            "type diagnostic snapshot mismatch in {}",
            case.display()
        );
    }
}
