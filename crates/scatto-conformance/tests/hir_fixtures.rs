use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use scatto_hir::{
    Analysis, CallTarget, ElseBranch, HirExpr, HirExprKind, HirFunction, HirStmt, ModuleSource,
    Type, analyze,
};

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hir")
}

fn case_directories(kind: &str) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(fixture_root().join(kind))
        .expect("HIR fixture directory is readable")
        .map(|entry| entry.expect("HIR fixture entry is readable").path())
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

fn type_name(analysis: &Analysis, ty: Option<Type>) -> String {
    ty.map_or_else(|| "?".to_owned(), |ty| analysis.types.name(ty))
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
        HirExprKind::Await(operand) | HirExprKind::Try(operand) => {
            collect_expr_calls(operand, calls);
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

fn call_name(analysis: &Analysis, target: CallTarget) -> String {
    match target {
        CallTarget::Function(id) => {
            let function = analysis.function(id).expect("call target exists");
            let module = analysis
                .module(id.module())
                .expect("call target module exists");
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

fn dump_function(analysis: &Analysis, output: &mut String, function: &HirFunction) {
    let visibility = match function.visibility {
        scatto_hir::Visibility::Public => "public",
        scatto_hir::Visibility::Private => "private",
    };
    let parameters = function
        .signature
        .parameters
        .iter()
        .map(|parameter| format!("{}: {}", parameter.name, type_name(analysis, parameter.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let effects = function
        .signature
        .effects
        .iter()
        .map(|effect| effect.name())
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        output,
        "  fn {visibility} {}({parameters}) -> {} effects [{effects}]",
        function.name,
        type_name(analysis, function.signature.return_type)
    )
    .unwrap();
    for local in &function.locals {
        let kind = match local.kind {
            scatto_hir::LocalKind::Parameter => "parameter",
            scatto_hir::LocalKind::Let => "let",
            scatto_hir::LocalKind::Using => "using",
        };
        let mutable = if local.mutable { " mut" } else { "" };
        writeln!(
            output,
            "    local {}: {}{mutable} {kind}",
            local.name,
            type_name(analysis, local.ty)
        )
        .unwrap();
    }
    let mut calls = Vec::new();
    for statement in &function.body.statements {
        collect_stmt_calls(statement, &mut calls);
    }
    for call in calls {
        writeln!(output, "    call {}", call_name(analysis, call)).unwrap();
    }
}

fn dump_analysis(analysis: &Analysis) -> String {
    let mut output = String::new();
    for module in &analysis.modules {
        writeln!(output, "module {} => {}", module.source_path, module.path).unwrap();
        for import in &module.imports {
            let target = match import.target {
                Some(scatto_hir::ModuleTarget::Source(id)) => analysis
                    .module(id)
                    .expect("import target module exists")
                    .path
                    .to_string(),
                Some(scatto_hir::ModuleTarget::Builtin(module)) => module.name().to_owned(),
                None => "?".to_owned(),
            };
            writeln!(
                output,
                "  import {} as {} -> {target}",
                import.path, import.alias
            )
            .unwrap();
        }
        for function in &module.functions {
            dump_function(analysis, &mut output, function);
        }
    }
    output
}

#[test]
fn pass_hir_fixtures_match_semantic_snapshots() {
    let cases = case_directories("pass");
    assert!(!cases.is_empty(), "no HIR pass fixtures found");
    for case in cases {
        let analysis = analyze_case(&case);
        assert!(
            analysis.diagnostics.is_empty(),
            "{}: {:?}",
            case.display(),
            analysis.diagnostics
        );
        let actual = dump_analysis(&analysis);
        let expected_path = case.join("expected.hir");
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|error| panic!("{}: {error}", expected_path.display()));
        assert_eq!(
            actual,
            expected,
            "HIR snapshot mismatch in {}",
            case.display()
        );
    }
}

#[test]
fn fail_hir_fixtures_match_diagnostic_codes_and_spans() {
    let cases = case_directories("fail");
    assert!(!cases.is_empty(), "no HIR fail fixtures found");
    for case in cases {
        let analysis = analyze_case(&case);
        let mut actual = String::new();
        for diagnostic in &analysis.diagnostics {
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
            "HIR diagnostic snapshot mismatch in {}",
            case.display()
        );
    }
}
