use std::collections::BTreeMap;

use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};
use scatto_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

use crate::{
    AnalysisOptions, BuiltinModule, Effect, FunctionId, FunctionSignature, HirBlock, HirImport,
    LocalBinding, LocalId, ModuleId, ModulePath, ModuleTarget, Parameter, Type, Visibility,
};

#[derive(Debug, Clone)]
pub(crate) struct ModuleBuild {
    pub(crate) id: ModuleId,
    pub(crate) source_path: String,
    pub(crate) path: ModulePath,
    pub(crate) syntax: SyntaxNode,
    pub(crate) parse_ok: bool,
    pub(crate) imports: Vec<HirImport>,
    pub(crate) functions: Vec<FunctionBuild>,
}

#[derive(Debug, Clone)]
pub(crate) struct FunctionBuild {
    pub(crate) id: FunctionId,
    pub(crate) name: String,
    pub(crate) visibility: Visibility,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) return_type: Option<Type>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) body_node: Option<SyntaxNode>,
    pub(crate) body: Option<HirBlock>,
    pub(crate) locals: Vec<LocalBinding>,
    pub(crate) span: Span,
    pub(crate) name_span: Span,
}

impl FunctionBuild {
    pub(crate) fn signature(&self) -> FunctionSignature {
        FunctionSignature {
            parameters: self.parameters.clone(),
            return_type: self.return_type,
            effects: self.effects.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PathSegment {
    pub(crate) text: String,
    pub(crate) span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct PathParts {
    pub(crate) segments: Vec<PathSegment>,
    pub(crate) dots: Vec<Span>,
    pub(crate) span: Span,
}

impl PathParts {
    pub(crate) fn text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join(".")
    }
}

pub(crate) fn lower_module(
    module: &mut ModuleBuild,
    module_map: &BTreeMap<ModulePath, ModuleId>,
    options: AnalysisOptions,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut namespace = BTreeMap::<String, Span>::new();
    for import in module
        .syntax
        .children()
        .filter(|node| node.kind() == SyntaxKind::IMPORT_DECL)
    {
        lower_import(
            module,
            &import,
            module_map,
            options,
            diagnostics,
            &mut namespace,
        );
    }
    for declaration in module
        .syntax
        .children()
        .filter(|node| node.kind() == SyntaxKind::FUNCTION_DECL)
    {
        lower_function(module, &declaration, diagnostics, &mut namespace);
    }
}

fn lower_import(
    module: &mut ModuleBuild,
    import_node: &SyntaxNode,
    module_map: &BTreeMap<ModulePath, ModuleId>,
    options: AnalysisOptions,
    diagnostics: &mut Vec<Diagnostic>,
    namespace: &mut BTreeMap<String, Span>,
) {
    let Some(path_node) = direct_child(import_node, SyntaxKind::PATH) else {
        return;
    };
    let Some(parts) = path_parts(&module.source_path, &path_node) else {
        return;
    };
    let module_path = match ModulePath::from_segments(
        parts.segments.iter().map(|segment| segment.text.clone()),
    ) {
        Ok(path) => path,
        Err(error) => {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E1001,
                format!("invalid import path: {error}"),
                Some(parts.span),
            ));
            return;
        }
    };

    let (alias, alias_span) = if let Some(alias_node) = direct_child(import_node, SyntaxKind::ALIAS)
    {
        let Some(name_node) = direct_child(&alias_node, SyntaxKind::NAME) else {
            return;
        };
        let Some(name_token) = direct_token(&name_node, SyntaxKind::IDENT) else {
            return;
        };
        (
            name_token.text().to_owned(),
            span_for_token(&module.source_path, &name_token),
        )
    } else {
        let Some(last) = parts.segments.last() else {
            return;
        };
        (last.text.clone(), last.span.clone())
    };

    let target = if let Some(builtin) = BuiltinModule::from_import_path(&module_path) {
        if builtin == BuiltinModule::StdTest && !options.test_mode {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E1001,
                "module `std.test` is only available through `scatto test`",
                Some(parts.span.clone()),
            ));
            None
        } else {
            Some(ModuleTarget::Builtin(builtin))
        }
    } else if let Some(id) = module_map.get(&module_path) {
        Some(ModuleTarget::Source(*id))
    } else {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            format!("imported module `{module_path}` was not found"),
            Some(parts.span.clone()),
        ));
        None
    };

    if let Some(first_span) = namespace.get(&alias) {
        diagnostics.push(duplicate_declaration(
            format!("duplicate import alias `{alias}`"),
            alias_span.clone(),
            first_span.clone(),
        ));
    } else {
        namespace.insert(alias.clone(), alias_span.clone());
    }

    module.imports.push(HirImport {
        path: module_path,
        alias,
        alias_span,
        path_span: parts.span,
        target,
        used: false,
    });
}

fn lower_function(
    module: &mut ModuleBuild,
    function_node: &SyntaxNode,
    diagnostics: &mut Vec<Diagnostic>,
    namespace: &mut BTreeMap<String, Span>,
) {
    let Some(name_node) = direct_child(function_node, SyntaxKind::NAME) else {
        return;
    };
    let Some(name_token) = direct_token(&name_node, SyntaxKind::IDENT) else {
        return;
    };
    let name = name_token.text().to_owned();
    let name_span = span_for_token(&module.source_path, &name_token);
    if let Some(first_span) = namespace.get(&name) {
        diagnostics.push(duplicate_declaration(
            format!("duplicate declaration `{name}`"),
            name_span,
            first_span.clone(),
        ));
        return;
    }

    let mut parameters = Vec::new();
    let mut parameter_names = BTreeMap::<String, Span>::new();
    if let Some(parameter_list) = direct_child(function_node, SyntaxKind::PARAM_LIST) {
        for parameter_node in parameter_list
            .children()
            .filter(|node| node.kind() == SyntaxKind::PARAM)
        {
            let Some(parameter_name_node) = direct_child(&parameter_node, SyntaxKind::NAME) else {
                continue;
            };
            let Some(parameter_name_token) = direct_token(&parameter_name_node, SyntaxKind::IDENT)
            else {
                continue;
            };
            let parameter_name = parameter_name_token.text().to_owned();
            let parameter_span = span_for_token(&module.source_path, &parameter_name_token);
            if let Some(first_span) = parameter_names.get(&parameter_name) {
                diagnostics.push(duplicate_declaration(
                    format!("duplicate parameter `{parameter_name}`"),
                    parameter_span,
                    first_span.clone(),
                ));
                continue;
            }
            let ty = direct_child(&parameter_node, SyntaxKind::TYPE_REF)
                .and_then(|type_ref| resolve_type_ref(&module.source_path, &type_ref, diagnostics));
            let local = LocalId::from_raw(parameters.len() as u32);
            parameter_names.insert(parameter_name.clone(), parameter_span.clone());
            parameters.push(Parameter {
                local,
                name: parameter_name,
                ty,
                span: parameter_span,
            });
        }
    }

    let return_type = direct_child(function_node, SyntaxKind::TYPE_REF)
        .and_then(|type_ref| resolve_type_ref(&module.source_path, &type_ref, diagnostics));
    let effects = direct_child(function_node, SyntaxKind::EFFECT_SET)
        .map(|effect_set| resolve_effects(&module.source_path, &effect_set))
        .unwrap_or_default();
    let visibility = if direct_token(function_node, SyntaxKind::PUB).is_some() {
        Visibility::Public
    } else {
        Visibility::Private
    };
    let body_node = direct_child(function_node, SyntaxKind::BLOCK);
    let id = FunctionId::new(module.id, module.functions.len() as u32);
    namespace.insert(name.clone(), name_span.clone());
    module.functions.push(FunctionBuild {
        id,
        name,
        visibility,
        parameters,
        return_type,
        effects,
        body_node,
        body: None,
        locals: Vec::new(),
        span: span_for_node(&module.source_path, function_node),
        name_span,
    });
}

fn resolve_effects(module_path: &str, effect_set: &SyntaxNode) -> Vec<Effect> {
    let mut effects = Vec::new();
    for path in effect_set
        .children()
        .filter(|node| node.kind() == SyntaxKind::PATH)
    {
        let Some(parts) = path_parts(module_path, &path) else {
            continue;
        };
        if parts.text() == "Console" {
            effects.push(Effect::Console);
        }
    }
    effects.sort_unstable();
    effects.dedup();
    effects
}

pub(crate) fn resolve_type_ref(
    module_path: &str,
    type_ref: &SyntaxNode,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let Some(path_node) = direct_child(type_ref, SyntaxKind::PATH) else {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            "type reference has no name",
            Some(span_for_node(module_path, type_ref)),
        ));
        return None;
    };
    let Some(parts) = path_parts(module_path, &path_node) else {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            "type reference has no name",
            Some(span_for_node(module_path, type_ref)),
        ));
        return None;
    };
    let name = parts.text();
    let ty = match name.as_str() {
        "Unit" => Some(Type::Unit),
        "Bool" => Some(Type::Bool),
        "Int" => Some(Type::Int),
        _ => None,
    };
    if ty.is_none() {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            format!("unresolved type `{name}`"),
            Some(parts.span),
        ));
    }
    ty
}

pub(crate) fn path_parts(module_path: &str, path_node: &SyntaxNode) -> Option<PathParts> {
    let mut segments = Vec::new();
    let mut dots = Vec::new();
    for element in path_node.children_with_tokens() {
        let Some(token) = element.into_token() else {
            continue;
        };
        match token.kind() {
            SyntaxKind::IDENT => segments.push(PathSegment {
                text: token.text().to_owned(),
                span: span_for_token(module_path, &token),
            }),
            SyntaxKind::DOT => dots.push(span_for_token(module_path, &token)),
            _ => {}
        }
    }
    if segments.is_empty() {
        return None;
    }
    Some(PathParts {
        segments,
        dots,
        span: span_for_node(module_path, path_node),
    })
}

pub(crate) fn direct_child(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxNode> {
    node.children().find(|child| child.kind() == kind)
}

pub(crate) fn direct_token(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|element| element.into_token())
        .find(|token| token.kind() == kind)
}

pub(crate) fn span_for_node(module_path: &str, node: &SyntaxNode) -> Span {
    let range = node.text_range();
    Span::new(
        module_path,
        usize::from(range.start()),
        usize::from(range.end()),
    )
    .expect("validated module path and Rowan byte range")
}

pub(crate) fn span_for_token(module_path: &str, token: &SyntaxToken) -> Span {
    let range = token.text_range();
    Span::new(
        module_path,
        usize::from(range.start()),
        usize::from(range.end()),
    )
    .expect("validated module path and Rowan byte range")
}

pub(crate) fn duplicate_declaration(message: String, primary: Span, related: Span) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::E1002,
        severity: Severity::Error,
        message,
        primary: Some(primary),
        expected: None,
        actual: None,
        related: vec![RelatedDiagnostic {
            span: related,
            message: "earlier declaration is here".to_owned(),
        }],
        fixes: Vec::new(),
    }
}
