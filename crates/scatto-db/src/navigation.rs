use scatto_hir::{
    Analysis, BuiltinFunction, CallTarget, Constructor, ElseBranch, FunctionId, HirBlock, HirExpr,
    HirExprKind, HirFunction, HirModule, HirStmt, LocalId, Span, Type, ValueRef,
};
use scatto_types::{CheckResult, CheckedFunction, CheckedLocal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
    pub start_byte: usize,
    pub end_byte: usize,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionInfo {
    pub source_path: String,
    pub start_byte: usize,
    pub end_byte: usize,
}

struct Candidate {
    start: usize,
    end: usize,
    markdown: String,
    definition: Option<DefinitionInfo>,
}

pub fn hover(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    source_path: &str,
    source: &str,
    byte_offset: usize,
) -> Option<HoverInfo> {
    let candidate = find_candidate(analysis, checked, source_path, source, byte_offset)?;
    Some(HoverInfo {
        start_byte: candidate.start,
        end_byte: candidate.end,
        markdown: candidate.markdown,
    })
}

pub fn definition(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    source_path: &str,
    source: &str,
    byte_offset: usize,
) -> Option<DefinitionInfo> {
    find_candidate(analysis, checked, source_path, source, byte_offset)?.definition
}

fn find_candidate(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    source_path: &str,
    source: &str,
    byte_offset: usize,
) -> Option<Candidate> {
    let module = analysis.module_by_source_path(source_path)?;
    let mut candidates = Vec::new();
    for function in &module.functions {
        if contains(
            function.name_span.start_byte(),
            function.name_span.end_byte(),
            byte_offset,
        ) {
            candidates.push(Candidate {
                start: function.name_span.start_byte(),
                end: function.name_span.end_byte(),
                markdown: function_markdown(
                    analysis,
                    checked_function(checked, function.id),
                    function,
                ),
                definition: Some(definition_of(module, &function.name_span)),
            });
        }
        collect_block(
            analysis,
            checked,
            module,
            source,
            function,
            &function.body,
            &mut candidates,
        );
    }
    for declaration in &module.types {
        if contains(
            declaration.name_span.start_byte(),
            declaration.name_span.end_byte(),
            byte_offset,
        ) {
            candidates.push(Candidate {
                start: declaration.name_span.start_byte(),
                end: declaration.name_span.end_byte(),
                markdown: format!(
                    "```scatto\ntype {}{}\n```",
                    declaration.name,
                    type_parameters_text(
                        declaration
                            .type_parameters
                            .iter()
                            .map(|parameter| parameter.name.as_str())
                    )
                ),
                definition: Some(definition_of(module, &declaration.name_span)),
            });
        }
    }
    candidates
        .into_iter()
        .filter(|candidate| contains(candidate.start, candidate.end, byte_offset))
        .min_by_key(|candidate| candidate.end.saturating_sub(candidate.start))
}

fn collect_block(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    module: &HirModule,
    source: &str,
    function: &HirFunction,
    block: &HirBlock,
    candidates: &mut Vec<Candidate>,
) {
    for statement in &block.statements {
        match statement {
            HirStmt::Using {
                local: Some(local),
                value,
                ..
            } => {
                if let Some((span, markdown)) = local_info(
                    analysis,
                    checked_function(checked, function.id),
                    function,
                    *local,
                ) {
                    candidates.push(Candidate {
                        start: span.start_byte(),
                        end: span.end_byte(),
                        markdown,
                        definition: Some(definition_of(module, &span)),
                    });
                }
                collect_expr(
                    analysis, checked, module, source, function, value, candidates,
                );
            }
            HirStmt::Let {
                local: Some(local), ..
            } => {
                if let Some((span, markdown)) = local_info(
                    analysis,
                    checked_function(checked, function.id),
                    function,
                    *local,
                ) {
                    candidates.push(Candidate {
                        start: span.start_byte(),
                        end: span.end_byte(),
                        markdown,
                        definition: Some(definition_of(module, &span)),
                    });
                }
                if let HirStmt::Let { value, .. } = statement {
                    collect_expr(
                        analysis, checked, module, source, function, value, candidates,
                    );
                }
            }
            HirStmt::Using {
                local: None, value, ..
            } => {
                collect_expr(
                    analysis, checked, module, source, function, value, candidates,
                );
            }
            HirStmt::Let { value, .. } | HirStmt::Expr { expr: value, .. } => {
                collect_expr(
                    analysis, checked, module, source, function, value, candidates,
                );
            }
            HirStmt::Assign { value, .. }
            | HirStmt::Return {
                value: Some(value), ..
            } => {
                collect_expr(
                    analysis, checked, module, source, function, value, candidates,
                );
            }
            HirStmt::Return { value: None, .. }
            | HirStmt::Break { .. }
            | HirStmt::Continue { .. }
            | HirStmt::Invalid { .. } => {}
            HirStmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                collect_expr(
                    analysis, checked, module, source, function, condition, candidates,
                );
                collect_block(
                    analysis, checked, module, source, function, then_block, candidates,
                );
                match else_branch {
                    Some(ElseBranch::Block(block)) => {
                        collect_block(
                            analysis, checked, module, source, function, block, candidates,
                        );
                    }
                    Some(ElseBranch::If(statement)) => {
                        let nested = HirBlock {
                            statements: vec![(**statement).clone()],
                            span: statement_span(statement),
                        };
                        collect_block(
                            analysis, checked, module, source, function, &nested, candidates,
                        );
                    }
                    None => {}
                }
            }
            HirStmt::While {
                condition, body, ..
            } => {
                collect_expr(
                    analysis, checked, module, source, function, condition, candidates,
                );
                collect_block(
                    analysis, checked, module, source, function, body, candidates,
                );
            }
            HirStmt::ForEach { iterable, body, .. } => {
                collect_expr(
                    analysis, checked, module, source, function, iterable, candidates,
                );
                collect_block(
                    analysis, checked, module, source, function, body, candidates,
                );
            }
        }
    }
}

fn statement_span(statement: &HirStmt) -> scatto_hir::Span {
    match statement {
        HirStmt::If { span, .. }
        | HirStmt::While { span, .. }
        | HirStmt::ForEach { span, .. }
        | HirStmt::Using { span, .. }
        | HirStmt::Let { span, .. }
        | HirStmt::Assign { span, .. }
        | HirStmt::Return { span, .. }
        | HirStmt::Break { span }
        | HirStmt::Continue { span }
        | HirStmt::Expr { span, .. }
        | HirStmt::Invalid { span } => span.clone(),
    }
}

fn collect_expr(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    module: &HirModule,
    source: &str,
    function: &HirFunction,
    expression: &HirExpr,
    candidates: &mut Vec<Candidate>,
) {
    match &expression.kind {
        HirExprKind::Unit
        | HirExprKind::Bool(_)
        | HirExprKind::Int(_)
        | HirExprKind::Float(_)
        | HirExprKind::String(_)
        | HirExprKind::Hole { .. } => {}
        HirExprKind::Path(value) => {
            if let Some(candidate) =
                value_candidate(analysis, checked, module, function, *value, expression)
            {
                candidates.push(candidate);
            }
        }
        HirExprKind::Group(inner)
        | HirExprKind::Await(inner)
        | HirExprKind::Try(inner)
        | HirExprKind::Unary(_, inner)
        | HirExprKind::Field { base: inner, .. }
        | HirExprKind::TupleField { base: inner, .. } => {
            collect_expr(
                analysis, checked, module, source, function, inner, candidates,
            );
        }
        HirExprKind::Tuple(elements) => {
            for element in elements {
                collect_expr(
                    analysis, checked, module, source, function, element, candidates,
                );
            }
        }
        HirExprKind::Struct { fields, .. } => {
            for field in fields {
                collect_expr(
                    analysis,
                    checked,
                    module,
                    source,
                    function,
                    &field.value,
                    candidates,
                );
            }
        }
        HirExprKind::Call {
            target, arguments, ..
        } => {
            if let Some(target) = target {
                let start = expression.span.start_byte();
                let end = call_target_end(expression.span.end_byte(), source, start);
                let (markdown, definition) = call_target_info(analysis, checked, *target);
                candidates.push(Candidate {
                    start,
                    end,
                    markdown,
                    definition,
                });
            }
            for argument in arguments {
                collect_expr(
                    analysis, checked, module, source, function, argument, candidates,
                );
            }
        }
        HirExprKind::Match { scrutinee, arms } => {
            collect_expr(
                analysis, checked, module, source, function, scrutinee, candidates,
            );
            for arm in arms {
                collect_expr(
                    analysis, checked, module, source, function, &arm.value, candidates,
                );
            }
        }
        HirExprKind::Binary(_, left, right) => {
            collect_expr(
                analysis, checked, module, source, function, left, candidates,
            );
            collect_expr(
                analysis, checked, module, source, function, right, candidates,
            );
        }
        HirExprKind::Invalid => {}
    }
}

fn value_candidate(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    module: &HirModule,
    function: &HirFunction,
    value: ValueRef,
    expression: &HirExpr,
) -> Option<Candidate> {
    let markdown;
    let definition;
    match value {
        ValueRef::Local(local) => {
            let (span, local_markdown) = local_info(
                analysis,
                checked_function(checked, function.id),
                function,
                local,
            )?;
            markdown = local_markdown;
            definition = Some(definition_of(module, &span));
        }
        ValueRef::Function(id) => {
            let target = analysis.function(id)?;
            markdown = function_markdown(analysis, checked_function(checked, id), target);
            definition = Some(definition_of(
                analysis.module(id.module())?,
                &target.name_span,
            ));
        }
        ValueRef::Builtin(builtin) => {
            markdown = builtin_markdown(analysis, builtin);
            definition = None;
        }
        ValueRef::Constructor(constructor) => {
            markdown = constructor_markdown(analysis, constructor);
            definition = constructor_definition(analysis, constructor);
        }
    }
    Some(Candidate {
        start: expression.span.start_byte(),
        end: expression.span.end_byte(),
        markdown,
        definition,
    })
}

fn call_target_info(
    analysis: &Analysis,
    checked: Option<&CheckResult>,
    target: CallTarget,
) -> (String, Option<DefinitionInfo>) {
    match target {
        CallTarget::Function(id) => {
            let Some(function) = analysis.function(id) else {
                return ("function".to_owned(), None);
            };
            let definition = analysis
                .module(id.module())
                .map(|target_module| definition_of(target_module, &function.name_span));
            (
                function_markdown(analysis, checked_function(checked, id), function),
                definition,
            )
        }
        CallTarget::Builtin(builtin) => (builtin_markdown(analysis, builtin), None),
        CallTarget::Constructor(constructor) => (
            constructor_markdown(analysis, constructor),
            constructor_definition(analysis, constructor),
        ),
        CallTarget::DistinctConstructor(declaration) => {
            let Some((module, type_declaration)) = analysis.modules.iter().find_map(|module| {
                module
                    .types
                    .iter()
                    .find(|candidate| candidate.id == declaration)
                    .map(|candidate| (module, candidate))
            }) else {
                return ("distinct constructor".to_owned(), None);
            };
            (
                format!(
                    "distinct constructor `{}`\n\nConstructs the nominal type from its exact underlying value.",
                    type_declaration.name
                ),
                Some(definition_of(module, &type_declaration.name_span)),
            )
        }
        CallTarget::RefinedTryFrom(declaration) => {
            let Some((module, type_declaration)) = analysis.modules.iter().find_map(|module| {
                module
                    .types
                    .iter()
                    .find(|candidate| candidate.id == declaration)
                    .map(|candidate| (module, candidate))
            }) else {
                return ("refined constructor".to_owned(), None);
            };
            (
                format!(
                    "refined constructor `{}`\n\nChecks the underlying value against the refinement predicate.",
                    type_declaration.name
                ),
                Some(definition_of(module, &type_declaration.name_span)),
            )
        }
    }
}

fn function_markdown(
    analysis: &Analysis,
    checked: Option<&CheckedFunction>,
    function: &HirFunction,
) -> String {
    let parameters = function
        .signature
        .parameters
        .iter()
        .map(|parameter| {
            let checked_type = checked
                .and_then(|function| {
                    function
                        .signature
                        .parameters
                        .iter()
                        .find(|checked| checked.local == parameter.local)
                })
                .map(|checked| checked.ty);
            format!(
                "{}: {}",
                parameter.name,
                checked_type
                    .or(parameter.ty)
                    .map(|ty| analysis.types.name(ty))
                    .unwrap_or_else(|| "<unresolved>".to_owned())
            )
        })
        .collect::<Vec<_>>();
    let return_type = checked
        .map(|checked| checked.signature.return_type)
        .or(function.signature.return_type)
        .map(|ty| analysis.types.name(ty))
        .unwrap_or_else(|| "<unresolved>".to_owned());
    let effects = function
        .signature
        .effects
        .iter()
        .map(effect_name)
        .collect::<Vec<_>>();
    let type_parameters = type_parameters_text(
        function
            .signature
            .type_parameters
            .iter()
            .map(|parameter| parameter.name.as_str()),
    );
    let effects = if effects.is_empty() {
        String::new()
    } else {
        format!(" effects [{}]", effects.join(", "))
    };
    format!(
        "```scatto\nfn {}{}({}) -> {}{}\n```",
        function.name,
        type_parameters,
        parameters.join(", "),
        return_type,
        effects
    )
}

fn checked_function(checked: Option<&CheckResult>, id: FunctionId) -> Option<&CheckedFunction> {
    checked?.program.as_ref()?.function(id)
}

fn local_info(
    analysis: &Analysis,
    checked_function: Option<&CheckedFunction>,
    function: &HirFunction,
    local: LocalId,
) -> Option<(Span, String)> {
    let binding = function.locals.iter().find(|binding| binding.id == local)?;
    let checked = checked_function
        .and_then(|function| function.locals.iter().find(|binding| binding.id == local));
    Some(local_binding_info(
        analysis,
        &binding.name,
        checked,
        binding.ty,
        binding.mutable,
        &binding.span,
    ))
}

fn local_binding_info(
    analysis: &Analysis,
    name: &str,
    checked: Option<&CheckedLocal>,
    ty: Option<Type>,
    mutable: bool,
    span: &Span,
) -> (Span, String) {
    let ty = checked.map(|checked| checked.ty).or(ty);
    let mutable = checked.map(|checked| checked.mutable).unwrap_or(mutable);
    (span.clone(), local_markdown(analysis, name, ty, mutable))
}

fn local_markdown(analysis: &Analysis, name: &str, ty: Option<Type>, mutable: bool) -> String {
    let keyword = if mutable { "mut " } else { "" };
    format!(
        "```scatto\nlet {keyword}{name}: {}\n```",
        ty.map(|ty| analysis.types.name(ty))
            .unwrap_or_else(|| "<unresolved>".to_owned())
    )
}

fn builtin_markdown(analysis: &Analysis, builtin: BuiltinFunction) -> String {
    match builtin {
        BuiltinFunction::JsonDecode
        | BuiltinFunction::JsonDecodeServiceRequest
        | BuiltinFunction::JsonDecodeServiceResponse => {
            return format!(
                "```scatto\nfn {}<T>(text: String) -> Result<T, JsonError>\n```",
                builtin.name()
            );
        }
        BuiltinFunction::JsonEncode | BuiltinFunction::JsonEncodeService => {
            return format!(
                "```scatto\nfn {}<T>(value: T) -> Result<String, JsonError>\n```",
                builtin.name()
            );
        }
        _ => {}
    }
    let parameters = builtin
        .parameter_types()
        .iter()
        .map(|ty| analysis.types.name(*ty))
        .collect::<Vec<_>>();
    let effects = builtin
        .effects()
        .iter()
        .map(effect_name)
        .collect::<Vec<_>>();
    let effects = if effects.is_empty() {
        String::new()
    } else {
        format!(" effects [{}]", effects.join(", "))
    };
    format!(
        "```scatto\nfn {}({}) -> {}{}\n```",
        builtin.name(),
        parameters.join(", "),
        analysis.types.name(builtin.return_type()),
        effects
    )
}

fn constructor_markdown(analysis: &Analysis, constructor: Constructor) -> String {
    match constructor {
        Constructor::Nominal {
            declaration,
            variant,
        } => {
            let Some(module) = analysis.module(declaration.module()) else {
                return "constructor".to_owned();
            };
            let Some(declaration) = module.type_decl_by_id(declaration) else {
                return "constructor".to_owned();
            };
            let Some(variant) = declaration.variants.get(variant as usize) else {
                return "constructor".to_owned();
            };
            let payload = variant
                .payload
                .iter()
                .map(|ty| analysis.types.name(*ty))
                .collect::<Vec<_>>();
            format!(
                "```scatto\n{}.{}({})\n```",
                declaration.name,
                variant.name,
                payload.join(", ")
            )
        }
        Constructor::OptionSome => "```scatto\nSome(T)\n```".to_owned(),
        Constructor::OptionNone => "```scatto\nNone\n```".to_owned(),
        Constructor::ResultOk => "```scatto\nOk(T)\n```".to_owned(),
        Constructor::ResultErr => "```scatto\nErr(E)\n```".to_owned(),
        Constructor::NumericError(variant) => {
            format!("```scatto\nNumericError.{variant:?}\n```")
        }
        Constructor::TextError(variant) => {
            format!("```scatto\nTextError.{variant:?}\n```")
        }
        Constructor::CharsetError(variant) => {
            format!("```scatto\nCharsetError.{variant:?}\n```")
        }
        Constructor::CollectionError => "```scatto\nCollectionError.Limit\n```".to_owned(),
        Constructor::IndexError(variant) => {
            format!("```scatto\nIndexError.{variant:?}\n```")
        }
        Constructor::FsError(variant) => {
            format!("```scatto\nFsError.{variant:?}\n```")
        }
        Constructor::EnvError(variant) => {
            format!("```scatto\nEnvError.{variant:?}\n```")
        }
        Constructor::RandomError(variant) => {
            format!("```scatto\nRandomError.{variant:?}\n```")
        }
        Constructor::JsonError(variant) => {
            format!("```scatto\nJsonError.{variant:?}(path)\n```")
        }
        Constructor::TomlError(variant) => {
            let payload = if variant == scatto_hir::TomlErrorVariant::Syntax {
                "(offset)"
            } else {
                ""
            };
            format!("```scatto\nTomlError.{variant:?}{payload}\n```")
        }
        Constructor::TomlSchemaError(variant) => {
            let payload = match variant {
                scatto_hir::TomlSchemaErrorVariant::Syntax => "(offset)",
                scatto_hir::TomlSchemaErrorVariant::Limit => "",
                _ => "(path)",
            };
            format!("```scatto\nTomlSchemaError.{variant:?}{payload}\n```")
        }
        Constructor::HtmlError(variant) => {
            if matches!(variant, scatto_hir::HtmlErrorVariant::InvalidSelector) {
                format!("```scatto\nHtmlError.{variant:?}(offset)\n```")
            } else {
                format!("```scatto\nHtmlError.{variant:?}\n```")
            }
        }
        Constructor::RegexError(variant) => {
            format!("```scatto\nRegexError.{variant:?}\n```")
        }
        Constructor::CompressError(variant) => {
            format!("```scatto\nCompressError.{variant:?}\n```")
        }
        Constructor::ProcessError(variant) => {
            format!("```scatto\nProcessError.{variant:?}\n```")
        }
        Constructor::HttpError(variant) => {
            format!("```scatto\nHttpError.{}\n```", variant.name())
        }
        Constructor::DbError(variant) => {
            format!("```scatto\nDbError.{variant:?}\n```")
        }
        Constructor::HttpMethod(variant) => {
            format!("```scatto\nHttpMethod.{variant:?}\n```")
        }
        Constructor::ServerMethod(variant) => {
            format!("```scatto\nServerMethod.{variant:?}\n```")
        }
        Constructor::ServerError(variant) => {
            format!("```scatto\nServerError.{}\n```", variant.name())
        }
        Constructor::ServerAction(variant) => {
            format!("```scatto\nServerAction.{variant:?}(ServerResponse)\n```")
        }
        Constructor::PathError(variant) => {
            format!("```scatto\nPathError.{variant:?}\n```")
        }
        Constructor::TaskError(variant) => {
            format!("```scatto\nTaskError.{variant:?}\n```")
        }
    }
}

fn constructor_definition(analysis: &Analysis, constructor: Constructor) -> Option<DefinitionInfo> {
    let Constructor::Nominal {
        declaration,
        variant,
    } = constructor
    else {
        return None;
    };
    let module = analysis.module(declaration.module())?;
    let declaration = module.type_decl_by_id(declaration)?;
    let variant = declaration.variants.get(variant as usize)?;
    Some(definition_of(module, &variant.name_span))
}

fn definition_of(module: &HirModule, span: &scatto_hir::Span) -> DefinitionInfo {
    DefinitionInfo {
        source_path: module.source_path.clone(),
        start_byte: span.start_byte(),
        end_byte: span.end_byte(),
    }
}

fn call_target_end(end: usize, source: &str, start: usize) -> usize {
    source
        .get(start..end)
        .and_then(|text| text.find('(').map(|offset| start + offset))
        .map(|end| end.max(start + 1).min(end))
        .unwrap_or(end)
}

fn type_parameters_text<'a>(parameters: impl Iterator<Item = &'a str>) -> String {
    let parameters = parameters.collect::<Vec<_>>();
    if parameters.is_empty() {
        String::new()
    } else {
        format!("<{}>", parameters.join(", "))
    }
}

fn effect_name(effect: &scatto_hir::Effect) -> &'static str {
    effect.name()
}

fn contains(start: usize, end: usize, offset: usize) -> bool {
    start <= offset && (offset < end || start == end && offset == start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scatto_hir::analyze;
    use scatto_types::check;

    fn workspace() -> (Analysis, CheckResult, &'static str, &'static str) {
        let main = "import util
fn main() -> Unit {
    let _value = util.answer()
}
";
        let util = "pub fn answer() -> Int {
    return 42
}
";
        let analysis = analyze([
            scatto_hir::ModuleSource::new("src/main.sctt", main),
            scatto_hir::ModuleSource::new("src/util.sctt", util),
        ]);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let checked = check(&analysis);
        assert!(checked.program.is_some(), "{:?}", checked.diagnostics);
        (analysis, checked, main, util)
    }

    #[test]
    fn hover_and_definition_resolve_a_cross_module_call() {
        let (analysis, checked, main, util) = workspace();
        let offset = main.find("answer").unwrap() + 2;
        let hover = hover(&analysis, Some(&checked), "src/main.sctt", main, offset).expect("hover");
        assert!(
            hover.markdown.contains("fn answer() -> I64"),
            "{}",
            hover.markdown
        );
        let definition = definition(&analysis, Some(&checked), "src/main.sctt", main, offset)
            .expect("definition");
        assert_eq!(definition.source_path, "src/util.sctt");
        assert_eq!(&util[definition.start_byte..definition.end_byte], "answer");
    }

    #[test]
    fn hover_shows_the_generic_json_codec_signatures() {
        let source = "import std.json as json\nfn main() -> Unit {\n    let _value = json.decode<Int>(\"42\")\n    let _text = json.encode(42)\n}\n";
        let analysis = analyze([scatto_hir::ModuleSource::new("src/main.sctt", source)]);
        let checked = check(&analysis);
        assert!(checked.program.is_some(), "{:?}", checked.diagnostics);
        let offset = source.find("decode").unwrap() + 2;
        let info = hover(&analysis, Some(&checked), "src/main.sctt", source, offset).unwrap();
        assert!(
            info.markdown
                .contains("fn decode<T>(text: String) -> Result<T, JsonError>")
        );
        let offset = source.find("encode").unwrap() + 2;
        let info = hover(&analysis, Some(&checked), "src/main.sctt", source, offset).unwrap();
        assert!(
            info.markdown
                .contains("fn encode<T>(value: T) -> Result<String, JsonError>")
        );
    }

    #[test]
    fn local_hover_and_definition_use_the_binding() {
        let (analysis, checked, main, _) = workspace();
        let offset = main.find("_value").unwrap() + 1;
        let hover = hover(&analysis, Some(&checked), "src/main.sctt", main, offset).expect("hover");
        assert!(hover.markdown.contains("let _value: I64"));
        let definition = definition(&analysis, Some(&checked), "src/main.sctt", main, offset)
            .expect("definition");
        assert_eq!(definition.source_path, "src/main.sctt");
        assert_eq!(&main[definition.start_byte..definition.end_byte], "_value");
    }
}
