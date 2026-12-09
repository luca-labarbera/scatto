use std::collections::BTreeMap;

use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};
use scatto_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

use crate::{
    AnalysisOptions, BuiltinModule, Effect, FunctionId, FunctionSignature, HirBlock, HirImport,
    LocalBinding, LocalId, ModuleId, ModulePath, ModuleTarget, NominalTypeId, Parameter, Type,
    TypeDeclKind, TypeParamId, TypeParamOwner, TypeParameter, TypeTable, Visibility,
};

const MAX_AGGREGATE_MEMBERS: usize = 256;

#[derive(Debug, Clone)]
pub(crate) struct ModuleBuild {
    pub(crate) id: ModuleId,
    pub(crate) source_path: String,
    pub(crate) path: ModulePath,
    pub(crate) syntax: SyntaxNode,
    pub(crate) parse_ok: bool,
    pub(crate) imports: Vec<HirImport>,
    pub(crate) types: Vec<TypeDeclBuild>,
    pub(crate) functions: Vec<FunctionBuild>,
}

#[derive(Debug, Clone)]
pub(crate) struct TypeDeclBuild {
    pub(crate) id: NominalTypeId,
    pub(crate) name: String,
    pub(crate) visibility: Visibility,
    pub(crate) type_parameters: Vec<TypeParameterBuild>,
    pub(crate) kind: TypeDeclKind,
    pub(crate) underlying_type_node: Option<SyntaxNode>,
    pub(crate) underlying_type: Option<Type>,
    pub(crate) refinement: Option<crate::RefinementPredicate>,
    pub(crate) fields: Vec<FieldBuild>,
    pub(crate) variants: Vec<VariantBuild>,
    pub(crate) span: Span,
    pub(crate) name_span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct FieldBuild {
    pub(crate) name: String,
    pub(crate) visibility: Visibility,
    pub(crate) type_node: Option<SyntaxNode>,
    pub(crate) ty: Option<Type>,
    pub(crate) span: Span,
    pub(crate) name_span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct VariantBuild {
    pub(crate) name: String,
    pub(crate) payload_nodes: Vec<SyntaxNode>,
    pub(crate) payload: Vec<Type>,
    pub(crate) span: Span,
    pub(crate) name_span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct TypeParameterBuild {
    pub(crate) name: String,
    pub(crate) ty: Option<Type>,
    pub(crate) span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct FunctionBuild {
    pub(crate) id: FunctionId,
    pub(crate) name: String,
    pub(crate) visibility: Visibility,
    pub(crate) is_async: bool,
    pub(crate) type_parameters: Vec<TypeParameterBuild>,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) parameter_type_nodes: Vec<Option<SyntaxNode>>,
    pub(crate) return_type_node: Option<SyntaxNode>,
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
            is_async: self.is_async,
            type_parameters: self
                .type_parameters
                .iter()
                .enumerate()
                .map(|(index, parameter)| TypeParameter {
                    id: TypeParamId::new(TypeParamOwner::Function(self.id), index as u16),
                    name: parameter.name.clone(),
                    ty: parameter.ty,
                    span: parameter.span.clone(),
                })
                .collect(),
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
    types: &mut TypeTable,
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
    for declaration in module.syntax.children() {
        let kind = match declaration.kind() {
            SyntaxKind::STRUCT_DECL => TypeDeclKind::Struct,
            SyntaxKind::ENUM_DECL => TypeDeclKind::Enum,
            SyntaxKind::TYPE_ALIAS_DECL => {
                if direct_child(&declaration, SyntaxKind::REFINEMENT_PREDICATE).is_some() {
                    TypeDeclKind::Distinct
                } else {
                    TypeDeclKind::Alias
                }
            }
            SyntaxKind::DISTINCT_TYPE_DECL => TypeDeclKind::Distinct,
            _ => continue,
        };
        lower_type_decl(
            module,
            &declaration,
            kind,
            types,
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
        span: span_for_node(&module.source_path, import_node),
        alias_span,
        path_span: parts.span,
        target,
        used: false,
    });
}

fn lower_type_decl(
    module: &mut ModuleBuild,
    declaration_node: &SyntaxNode,
    kind: TypeDeclKind,
    types: &mut TypeTable,
    diagnostics: &mut Vec<Diagnostic>,
    namespace: &mut BTreeMap<String, Span>,
) {
    let Some(name_node) = direct_child(declaration_node, SyntaxKind::NAME) else {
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
    namespace.insert(name.clone(), name_span.clone());

    let id = NominalTypeId::new(module.id, module.types.len() as u32);
    types.register_nominal(id, format!("{}.{name}", module.path));
    let visibility = if direct_token(declaration_node, SyntaxKind::PUB).is_some() {
        Visibility::Public
    } else {
        Visibility::Private
    };
    let type_parameters =
        lower_type_parameters(module, declaration_node, "type declaration", diagnostics);

    let mut fields = Vec::new();
    let mut variants = Vec::new();
    let underlying_type_node = matches!(kind, TypeDeclKind::Distinct | TypeDeclKind::Alias)
        .then(|| direct_child(declaration_node, SyntaxKind::TYPE_REF))
        .flatten();
    let mut member_names = BTreeMap::<String, Span>::new();
    match kind {
        TypeDeclKind::Struct => {
            for field_node in declaration_node
                .children()
                .filter(|node| node.kind() == SyntaxKind::FIELD_DECL)
            {
                let Some(field_name_node) = direct_child(&field_node, SyntaxKind::NAME) else {
                    continue;
                };
                let Some(field_name_token) = direct_token(&field_name_node, SyntaxKind::IDENT)
                else {
                    continue;
                };
                let field_name = field_name_token.text().to_owned();
                let field_name_span = span_for_token(&module.source_path, &field_name_token);
                if let Some(first_span) = member_names.get(&field_name) {
                    diagnostics.push(duplicate_declaration(
                        format!("duplicate field `{field_name}`"),
                        field_name_span,
                        first_span.clone(),
                    ));
                    continue;
                }
                member_names.insert(field_name.clone(), field_name_span.clone());
                fields.push(FieldBuild {
                    name: field_name,
                    visibility: if direct_token(&field_node, SyntaxKind::PUB).is_some() {
                        Visibility::Public
                    } else {
                        Visibility::Private
                    },
                    type_node: direct_child(&field_node, SyntaxKind::TYPE_REF),
                    ty: None,
                    span: span_for_node(&module.source_path, &field_node),
                    name_span: field_name_span,
                });
            }
        }
        TypeDeclKind::Enum => {
            for variant_node in declaration_node
                .children()
                .filter(|node| node.kind() == SyntaxKind::VARIANT_DECL)
            {
                let Some(variant_name_node) = direct_child(&variant_node, SyntaxKind::NAME) else {
                    continue;
                };
                let Some(variant_name_token) = direct_token(&variant_name_node, SyntaxKind::IDENT)
                else {
                    continue;
                };
                let variant_name = variant_name_token.text().to_owned();
                let variant_name_span = span_for_token(&module.source_path, &variant_name_token);
                if let Some(first_span) = member_names.get(&variant_name) {
                    diagnostics.push(duplicate_declaration(
                        format!("duplicate enum variant `{variant_name}`"),
                        variant_name_span,
                        first_span.clone(),
                    ));
                    continue;
                }
                member_names.insert(variant_name.clone(), variant_name_span.clone());
                let payload_nodes = variant_node
                    .children()
                    .filter(|node| node.kind() == SyntaxKind::TYPE_REF)
                    .collect();
                variants.push(VariantBuild {
                    name: variant_name,
                    payload_nodes,
                    payload: Vec::new(),
                    span: span_for_node(&module.source_path, &variant_node),
                    name_span: variant_name_span,
                });
            }
        }
        TypeDeclKind::Distinct | TypeDeclKind::Alias => {}
    }

    match kind {
        TypeDeclKind::Struct if fields.len() > MAX_AGGREGATE_MEMBERS => {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "struct field count exceeds the 256-field limit",
                Some(name_span.clone()),
            ));
            fields.truncate(MAX_AGGREGATE_MEMBERS);
        }
        TypeDeclKind::Enum if variants.len() > MAX_AGGREGATE_MEMBERS => {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "enum variant count exceeds the 256-variant limit",
                Some(name_span.clone()),
            ));
            variants.truncate(MAX_AGGREGATE_MEMBERS);
        }
        TypeDeclKind::Distinct | TypeDeclKind::Alias => {}
        _ => {}
    }
    for variant in &mut variants {
        if variant.payload_nodes.len() > MAX_AGGREGATE_MEMBERS {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "enum variant payload exceeds the 256-field limit",
                Some(variant.name_span.clone()),
            ));
            variant.payload_nodes.truncate(MAX_AGGREGATE_MEMBERS);
        }
    }

    module.types.push(TypeDeclBuild {
        id,
        name,
        visibility,
        type_parameters,
        kind,
        underlying_type_node,
        underlying_type: None,
        refinement: lower_refinement_predicate(module, declaration_node, diagnostics),
        fields,
        variants,
        span: span_for_node(&module.source_path, declaration_node),
        name_span,
    });
}

fn lower_refinement_predicate(
    module: &ModuleBuild,
    declaration_node: &SyntaxNode,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<crate::RefinementPredicate> {
    let predicate = direct_child(declaration_node, SyntaxKind::REFINEMENT_PREDICATE)?;
    let mut constraints = Vec::new();
    for node in predicate
        .children()
        .filter(|node| node.kind() == SyntaxKind::REFINEMENT_CONSTRAINT)
    {
        let span = span_for_node(&module.source_path, &node);
        let tokens = node
            .children_with_tokens()
            .filter_map(|element| element.into_token())
            .filter(|token| !token.kind().is_trivia())
            .collect::<Vec<_>>();
        let mut cursor = 0;
        let mut subject = crate::RefinementSubject::Value;
        if let Some(token) = tokens.get(cursor)
            && token.kind() == SyntaxKind::IDENT
            && token.text() == "self"
        {
            cursor += 1;
            if token_at(&tokens, cursor).is_some_and(|token| token.kind() == SyntaxKind::DOT) {
                cursor += 1;
                if token_at(&tokens, cursor)
                    .is_some_and(|token| token.kind() == SyntaxKind::IDENT && token.text() == "len")
                {
                    subject = crate::RefinementSubject::Length;
                    cursor += 1;
                }
            }
        }
        if token_at(&tokens, cursor).is_some_and(|token| token.kind() == SyntaxKind::IN) {
            cursor += 1;
            let lower = refinement_literal(&tokens, &mut cursor);
            if !token_at(&tokens, cursor)
                .is_some_and(|token| token.kind() == SyntaxKind::DOT_DOT_EQ)
            {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0002,
                    "expected `..=` in the refinement range",
                    Some(span),
                ));
                continue;
            }
            cursor += 1;
            let upper = refinement_literal(&tokens, &mut cursor);
            match (lower, upper) {
                (Some(lower), Some(upper)) => constraints.push(crate::RefinementConstraint {
                    subject,
                    op: crate::RefinementOp::InRange,
                    constant: lower,
                    upper: Some(upper),
                    span,
                }),
                _ => diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "refinement ranges must use integer literals",
                    Some(span),
                )),
            }
            continue;
        }
        let mut op = None;
        if let Some(token) = token_at(&tokens, cursor) {
            op = match token.kind() {
                SyntaxKind::LT => Some(crate::RefinementOp::Less),
                SyntaxKind::LT_EQ => Some(crate::RefinementOp::LessEqual),
                SyntaxKind::GT => Some(crate::RefinementOp::Greater),
                SyntaxKind::GT_EQ => Some(crate::RefinementOp::GreaterEqual),
                SyntaxKind::EQ_EQ => Some(crate::RefinementOp::Equal),
                SyntaxKind::BANG_EQ => Some(crate::RefinementOp::NotEqual),
                _ => None,
            };
        }
        if let Some(operator) = op {
            cursor += 1;
            let constant = refinement_literal(&tokens, &mut cursor);
            match constant {
                Some(constant) => constraints.push(crate::RefinementConstraint {
                    subject,
                    op: operator,
                    constant,
                    upper: None,
                    span,
                }),
                None => diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "refinement constraint must compare `self` with an integer constant",
                    Some(span),
                )),
            }
        } else {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0003,
                "refinement constraint must compare `self` with an integer constant",
                Some(span),
            ));
        }
    }
    if constraints.is_empty() {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E0003,
            "refinement predicate has no supported constraints",
            Some(span_for_node(&module.source_path, &predicate)),
        ));
        None
    } else {
        Some(crate::RefinementPredicate { constraints })
    }
}

fn token_at(tokens: &[SyntaxToken], index: usize) -> Option<&SyntaxToken> {
    tokens.get(index)
}

fn refinement_literal(tokens: &[SyntaxToken], cursor: &mut usize) -> Option<i128> {
    let mut negative = false;
    if token_at(tokens, *cursor).is_some_and(|token| token.kind() == SyntaxKind::MINUS) {
        negative = true;
        *cursor += 1;
    }
    let token = token_at(tokens, *cursor)?;
    if token.kind() != SyntaxKind::INT_LITERAL {
        return None;
    }
    *cursor += 1;
    let text = token.text().replace('_', "");
    text.parse::<i128>()
        .ok()
        .map(|value| if negative { -value } else { value })
}

fn refinement_domain_is_empty(predicate: &crate::RefinementPredicate) -> bool {
    let mut lower: Option<i128> = None;
    let mut upper: Option<i128> = None;
    let mut equal: Option<i128> = None;
    let mut excluded: Vec<i128> = Vec::new();
    for constraint in &predicate.constraints {
        if constraint.subject != crate::RefinementSubject::Value {
            continue;
        }
        let constant = constraint.constant;
        match constraint.op {
            crate::RefinementOp::InRange => {
                let upper_bound = constraint.upper.unwrap_or(constant);
                if constant > upper_bound {
                    return true;
                }
                lower = Some(lower.map_or(constant, |current| current.max(constant)));
                upper = Some(upper.map_or(upper_bound, |current| current.min(upper_bound)));
            }
            crate::RefinementOp::Less => {
                if let Some(bound) = constant.checked_sub(1) {
                    upper = Some(upper.map_or(bound, |current| current.min(bound)));
                }
            }
            crate::RefinementOp::LessEqual => {
                upper = Some(upper.map_or(constant, |current| current.min(constant)));
            }
            crate::RefinementOp::Greater => {
                if let Some(bound) = constant.checked_add(1) {
                    lower = Some(lower.map_or(bound, |current| current.max(bound)));
                }
            }
            crate::RefinementOp::GreaterEqual => {
                lower = Some(lower.map_or(constant, |current| current.max(constant)));
            }
            crate::RefinementOp::Equal => match equal {
                Some(current) if current != constant => return true,
                _ => equal = Some(constant),
            },
            crate::RefinementOp::NotEqual => excluded.push(constant),
        }
    }
    if let Some(value) = equal {
        if lower.is_some_and(|bound| value < bound) || upper.is_some_and(|bound| value > bound) {
            return true;
        }
        return excluded.contains(&value);
    }
    let Some(lower) = lower else {
        return false;
    };
    if let Some(upper) = upper
        && lower > upper
    {
        return true;
    }
    if upper == Some(lower) && excluded.contains(&lower) {
        return true;
    }
    false
}

fn lower_type_parameters(
    module: &ModuleBuild,
    declaration_node: &SyntaxNode,
    owner: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<TypeParameterBuild> {
    let mut type_parameters = Vec::new();
    let mut type_parameter_names = BTreeMap::<String, Span>::new();
    let Some(parameter_list) = direct_child(declaration_node, SyntaxKind::TYPE_PARAM_LIST) else {
        return type_parameters;
    };
    for parameter_node in parameter_list
        .children()
        .filter(|node| node.kind() == SyntaxKind::TYPE_PARAM)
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
        if let Some(first_span) = type_parameter_names.get(&parameter_name) {
            diagnostics.push(duplicate_declaration(
                format!("duplicate type parameter `{parameter_name}`"),
                parameter_span,
                first_span.clone(),
            ));
            continue;
        }
        if type_parameters.len() == 64 {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                format!("{owner} exceeds the 64-type-parameter limit"),
                Some(parameter_span),
            ));
            break;
        }
        type_parameter_names.insert(parameter_name.clone(), parameter_span.clone());
        type_parameters.push(TypeParameterBuild {
            name: parameter_name,
            ty: None,
            span: parameter_span,
        });
    }
    type_parameters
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

    let type_parameters = lower_type_parameters(module, function_node, "function", diagnostics);

    let mut parameters = Vec::new();
    let mut parameter_type_nodes = Vec::new();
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
            let type_node = direct_child(&parameter_node, SyntaxKind::TYPE_REF);
            let local = LocalId::from_raw(parameters.len() as u32);
            parameter_names.insert(parameter_name.clone(), parameter_span.clone());
            parameters.push(Parameter {
                local,
                name: parameter_name,
                ty: None,
                span: parameter_span,
            });
            parameter_type_nodes.push(type_node);
        }
    }

    let return_type_node = direct_child(function_node, SyntaxKind::TYPE_REF);
    let effects = direct_child(function_node, SyntaxKind::EFFECT_SET)
        .map(|effect_set| resolve_effects(&module.source_path, &effect_set, diagnostics))
        .unwrap_or_default();
    let visibility = if direct_token(function_node, SyntaxKind::PUB).is_some() {
        Visibility::Public
    } else {
        Visibility::Private
    };
    let is_async = direct_token(function_node, SyntaxKind::ASYNC).is_some();
    let body_node = direct_child(function_node, SyntaxKind::BLOCK);
    let id = FunctionId::new(module.id, module.functions.len() as u32);
    namespace.insert(name.clone(), name_span.clone());
    module.functions.push(FunctionBuild {
        id,
        name,
        visibility,
        is_async,
        type_parameters,
        parameters,
        parameter_type_nodes,
        return_type_node,
        return_type: None,
        effects,
        body_node,
        body: None,
        locals: Vec::new(),
        span: span_for_node(&module.source_path, function_node),
        name_span,
    });
}

fn resolve_effects(
    module_path: &str,
    effect_set: &SyntaxNode,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<Effect> {
    let mut effects = BTreeMap::<Effect, Span>::new();
    for path in effect_set
        .children()
        .filter(|node| node.kind() == SyntaxKind::PATH)
    {
        let Some(parts) = path_parts(module_path, &path) else {
            continue;
        };
        let name = parts.text();
        let Some(effect) = Effect::from_name(&name) else {
            continue;
        };
        let span = span_for_node(module_path, &path);
        if let Some(first_span) = effects.get(&effect) {
            diagnostics.push(duplicate_declaration(
                format!("duplicate effect `{name}`"),
                span,
                first_span.clone(),
            ));
        } else {
            effects.insert(effect, span);
        }
    }
    effects.into_keys().collect()
}

fn is_builtin_type_name(name: &str) -> bool {
    matches!(
        name,
        "Unit"
            | "Bool"
            | "Int"
            | "I8"
            | "I16"
            | "I32"
            | "I64"
            | "U8"
            | "U16"
            | "U32"
            | "U64"
            | "Float"
            | "F32"
            | "F64"
            | "NumericError"
            | "String"
            | "Bytes"
            | "TextError"
            | "CharsetError"
            | "IndexError"
            | "CollectionError"
            | "ReadFile"
            | "Connection"
            | "Statement"
            | "Transaction"
            | "DbError"
            | "SqlValue"
            | "SqlKind"
            | "HttpSession"
            | "ResponseStream"
            | "FsError"
            | "EnvError"
            | "RandomError"
            | "Value"
            | "JsonError"
            | "TomlDocument"
            | "TomlError"
            | "TomlSchemaError"
            | "HtmlDocument"
            | "HtmlNode"
            | "HtmlError"
            | "RegexPattern"
            | "RegexError"
            | "CompressError"
            | "ProcessError"
            | "PathError"
            | "TaskError"
            | "Task"
            | "Array"
            | "Map"
            | "Option"
            | "Result"
    )
}

pub(crate) fn resolve_type_ref(
    module_path: &str,
    current_module: ModuleId,
    lookups: &[crate::analysis::ModuleLookup],
    types: &mut TypeTable,
    type_ref: &SyntaxNode,
    type_parameters: &BTreeMap<String, Type>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Type> {
    resolve_type_ref_at(
        module_path,
        current_module,
        lookups,
        types,
        type_ref,
        type_parameters,
        diagnostics,
        0,
    )
}

pub(crate) fn resolve_module_types(
    modules: &mut [ModuleBuild],
    lookups: &[crate::analysis::ModuleLookup],
    types: &mut TypeTable,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for module in modules.iter_mut() {
        let module_path = module.source_path.clone();
        let module_id = module.id;

        let declarations = module.types.clone();
        for (declaration_index, declaration) in declarations.iter().enumerate() {
            let mut type_parameters = BTreeMap::new();
            let mut resolved_parameters = declaration.type_parameters.clone();
            for (index, parameter) in resolved_parameters.iter_mut().enumerate() {
                check_type_parameter_name(
                    module_id,
                    lookups,
                    &parameter.name,
                    &parameter.span,
                    diagnostics,
                );
                let id =
                    TypeParamId::new(TypeParamOwner::Declaration(declaration.id), index as u16);
                let ty = types.parameter(id, parameter.name.clone());
                parameter.ty = Some(ty);
                type_parameters.insert(parameter.name.clone(), ty);
            }
            for field in &declaration.fields {
                if type_parameters.contains_key(&field.name) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E1002,
                        format!(
                            "field `{}` shadows type parameter `{}`",
                            field.name, field.name
                        ),
                        Some(field.name_span.clone()),
                    ));
                }
            }
            module.types[declaration_index].type_parameters = resolved_parameters;

            if declaration.kind == TypeDeclKind::Alias
                && !module.types[declaration_index].type_parameters.is_empty()
            {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "generic type aliases are not available in this M5.1 slice",
                    Some(declaration.name_span.clone()),
                ));
            }

            let underlying_type = if declaration.kind == TypeDeclKind::Alias {
                declaration.underlying_type
            } else if declaration.kind == TypeDeclKind::Distinct {
                declaration
                    .underlying_type_node
                    .as_ref()
                    .and_then(|node| {
                        resolve_type_ref(
                            &module_path,
                            module_id,
                            lookups,
                            types,
                            node,
                            &type_parameters,
                            diagnostics,
                        )
                    })
                    .and_then(|ty| {
                        if ty.is_distinct_underlying() {
                            Some(ty)
                        } else {
                            diagnostics.push(Diagnostic::error(
                                DiagnosticCode::E0003,
                                "distinct types support Bool, integer, String and Bytes underlyings",
                                declaration
                                    .underlying_type_node
                                    .as_ref()
                                    .map(|node| span_for_significant_node(&module_path, node)),
                            ));
                            None
                        }
                    })
            } else {
                None
            };
            module.types[declaration_index].underlying_type = underlying_type;
            if let Some(refinement) = &declaration.refinement {
                let underlying_kind = underlying_type.map(|ty| types.kind(ty).clone());
                match underlying_kind {
                    Some(crate::TypeKind::Integer { .. }) => {
                        if refinement.constraints.iter().any(|constraint| {
                            constraint.subject == crate::RefinementSubject::Length
                        }) {
                            diagnostics.push(Diagnostic::error(
                                DiagnosticCode::E2005,
                                "`self.len` is only available on String refinements",
                                Some(declaration.name_span.clone()),
                            ));
                        }
                    }
                    Some(crate::TypeKind::String) => {
                        diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E0003,
                            "string-length refinement predicates are staged behind the String length operator",
                            Some(declaration.name_span.clone()),
                        ));
                    }
                    Some(_) | None => {
                        diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E0003,
                            "refinement predicates currently support Int and fixed-width integer underlyings",
                            Some(declaration.name_span.clone()),
                        ));
                    }
                }
            }
            if let Some(refinement) = &declaration.refinement
                && refinement_domain_is_empty(refinement)
            {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2031,
                    "refinement predicate has an empty domain",
                    Some(declaration.name_span.clone()),
                ));
            }

            let fields = declaration.fields.clone();
            let mut resolved_fields = Vec::with_capacity(fields.len());
            for mut field in fields {
                field.ty = field.type_node.as_ref().and_then(|node| {
                    resolve_type_ref(
                        &module_path,
                        module_id,
                        lookups,
                        types,
                        node,
                        &type_parameters,
                        diagnostics,
                    )
                });
                if let Some(ty) = field.ty
                    && types.contains_resource(ty)
                {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "affine resources cannot be stored in ordinary struct fields",
                        Some(field.span.clone()),
                    ));
                }
                resolved_fields.push(field);
            }
            module.types[declaration_index].fields = resolved_fields;

            let variants = declaration.variants.clone();
            let mut resolved_variants = Vec::with_capacity(variants.len());
            for mut variant in variants {
                let mut payload = Vec::with_capacity(variant.payload_nodes.len());
                for node in &variant.payload_nodes {
                    if let Some(ty) = resolve_type_ref(
                        &module_path,
                        module_id,
                        lookups,
                        types,
                        node,
                        &type_parameters,
                        diagnostics,
                    ) {
                        if types.contains_resource(ty) {
                            diagnostics.push(Diagnostic::error(
                                DiagnosticCode::E4003,
                                "affine resources cannot be stored in enum payloads",
                                Some(variant.span.clone()),
                            ));
                        }
                        payload.push(ty);
                    }
                }
                variant.payload = payload;
                resolved_variants.push(variant);
            }
            module.types[declaration_index].variants = resolved_variants;
        }

        for function in &mut module.functions {
            let mut type_parameters = BTreeMap::new();
            for (index, parameter) in function.type_parameters.iter_mut().enumerate() {
                check_type_parameter_name(
                    module_id,
                    lookups,
                    &parameter.name,
                    &parameter.span,
                    diagnostics,
                );
                if function
                    .parameters
                    .iter()
                    .any(|value| value.name == parameter.name)
                {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E1002,
                        format!(
                            "type parameter `{}` shadows a function parameter",
                            parameter.name
                        ),
                        Some(parameter.span.clone()),
                    ));
                }
                let id = TypeParamId::new(TypeParamOwner::Function(function.id), index as u16);
                let ty = types.parameter(id, parameter.name.clone());
                parameter.ty = Some(ty);
                type_parameters.insert(parameter.name.clone(), ty);
            }
            let parameter_nodes = function.parameter_type_nodes.clone();
            for (parameter_index, node) in parameter_nodes.iter().enumerate() {
                let ty = node.as_ref().and_then(|node| {
                    resolve_type_ref(
                        &module_path,
                        module_id,
                        lookups,
                        types,
                        node,
                        &type_parameters,
                        diagnostics,
                    )
                });
                function.parameters[parameter_index].ty = ty;
            }
            let return_node = function.return_type_node.clone();
            let return_type = return_node.as_ref().and_then(|node| {
                resolve_type_ref(
                    &module_path,
                    module_id,
                    lookups,
                    types,
                    node,
                    &type_parameters,
                    diagnostics,
                )
            });
            function.return_type = return_type;
        }
    }
}

fn check_type_parameter_name(
    module_id: ModuleId,
    lookups: &[crate::analysis::ModuleLookup],
    name: &str,
    span: &Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let lookup = &lookups[module_id.as_u32() as usize];
    let shadows_value = lookup.function_map.contains_key(name)
        || lookup.imports.iter().any(|import| import.alias == name);
    let shadows_type = lookup.type_map.contains_key(name);
    if is_builtin_type_name(name) || shadows_type || shadows_value {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1002,
            format!("type parameter `{name}` shadows a visible declaration"),
            Some(span.clone()),
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_type_ref_at(
    module_path: &str,
    current_module: ModuleId,
    lookups: &[crate::analysis::ModuleLookup],
    types: &mut TypeTable,
    type_ref: &SyntaxNode,
    type_parameters: &BTreeMap<String, Type>,
    diagnostics: &mut Vec<Diagnostic>,
    depth: usize,
) -> Option<Type> {
    if depth >= 128 {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E0004,
            "type nesting limit reached",
            Some(span_for_node(module_path, type_ref)),
        ));
        return None;
    }
    let span = span_for_node(module_path, type_ref);

    if direct_token(type_ref, SyntaxKind::L_PAREN).is_some() {
        let elements: Vec<Type> = type_ref
            .children()
            .filter(|node| node.kind() == SyntaxKind::TYPE_REF)
            .filter_map(|element| {
                resolve_type_ref_at(
                    module_path,
                    current_module,
                    lookups,
                    types,
                    &element,
                    type_parameters,
                    diagnostics,
                    depth + 1,
                )
            })
            .collect();
        if elements.len() < 2 {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2001,
                "tuple types require at least two elements",
                Some(span),
            ));
            return None;
        }
        if elements.len() > MAX_AGGREGATE_MEMBERS {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "tuple type exceeds the 256-element limit",
                Some(span),
            ));
            return None;
        }
        if elements
            .iter()
            .any(|element| types.contains_resource(*element))
        {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E4003,
                "affine resources cannot be stored in tuples",
                Some(span),
            ));
            return None;
        }
        return Some(types.tuple(elements));
    }

    let Some(path_node) = direct_child(type_ref, SyntaxKind::PATH) else {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            "type reference has no name",
            Some(span),
        ));
        return None;
    };
    let Some(parts) = path_parts(module_path, &path_node) else {
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            "type reference has no name",
            Some(span),
        ));
        return None;
    };
    let name = parts.text();
    let type_arguments: Vec<SyntaxNode> = direct_child(type_ref, SyntaxKind::TYPE_ARG_LIST)
        .map(|arguments| {
            arguments
                .children()
                .filter(|node| node.kind() == SyntaxKind::TYPE_REF)
                .collect()
        })
        .unwrap_or_default();

    if parts.segments.len() == 1
        && let Some(ty) = type_parameters.get(&name)
    {
        if !type_arguments.is_empty() {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!("type parameter `{name}` does not accept type arguments"),
                Some(span),
            ));
            return None;
        }
        return Some(*ty);
    }

    let base = if matches!(
        name.as_str(),
        "Option" | "Result" | "Array" | "Map" | "Task"
    ) {
        let expected = match name.as_str() {
            "Option" | "Array" | "Task" => 1,
            "Result" | "Map" => 2,
            _ => unreachable!("matched built-in generic type"),
        };
        if type_arguments.len() != expected {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!("type `{name}` expects {expected} type argument(s)"),
                Some(span.clone()),
            ));
            return None;
        }
        let mut resolved = Vec::with_capacity(expected);
        for argument in &type_arguments {
            let argument = resolve_type_ref_at(
                module_path,
                current_module,
                lookups,
                types,
                argument,
                type_parameters,
                diagnostics,
                depth + 1,
            )?;
            resolved.push(argument);
        }
        Some(match name.as_str() {
            "Option" => {
                if types.contains_resource(resolved[0]) || types.contains_task(resolved[0]) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "affine resources and tasks cannot be stored in Option",
                        Some(span.clone()),
                    ));
                    return None;
                }
                types.option(resolved[0])
            }
            "Result" => {
                let result = types.result(resolved[0], resolved[1]);
                if types.contains_task(resolved[0]) || types.contains_task(resolved[1]) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "tasks cannot be stored in Result",
                        Some(span.clone()),
                    ));
                    return None;
                }
                if types.contains_resource(result) && !types.is_resource_result(result) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "the only supported resource Result is `Result<ReadFile, FsError>`",
                        Some(span.clone()),
                    ));
                    return None;
                }
                result
            }
            "Array" => {
                if types.contains_resource(resolved[0]) || types.contains_task(resolved[0]) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "affine resources and tasks cannot be stored in Array",
                        Some(span.clone()),
                    ));
                    return None;
                }
                types.array(resolved[0])
            }
            "Map" => {
                if types.contains_resource(resolved[0])
                    || types.contains_resource(resolved[1])
                    || types.contains_task(resolved[0])
                    || types.contains_task(resolved[1])
                {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E4003,
                        "affine resources and tasks cannot be stored in Map",
                        Some(span.clone()),
                    ));
                    return None;
                }
                if !types.is_hash_capable(resolved[0]) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2021,
                        "Map keys must be Bool, an integer, String or Bytes until structural hashing is enabled",
                        Some(span.clone()),
                    ));
                    return None;
                }
                types.map(resolved[0], resolved[1])
            }
            "Task" => {
                if types.contains_resource(resolved[0]) || types.contains_task(resolved[0]) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E5002,
                        "Task payload must not contain a task or affine resource",
                        Some(span.clone()),
                    ));
                    return None;
                }
                types.task(resolved[0])
            }
            _ => unreachable!("matched built-in generic type"),
        })
    } else if let Some(base) = builtin_type(&name) {
        if !type_arguments.is_empty() {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!("type `{name}` does not accept type arguments"),
                Some(span.clone()),
            ));
            return None;
        }
        Some(base)
    } else {
        let info = lookup_named_type(current_module, lookups, &parts, diagnostics, type_ref)?;
        if info.kind == TypeDeclKind::Alias {
            if !type_arguments.is_empty() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2006,
                    format!("type alias `{name}` does not accept type arguments"),
                    Some(span),
                ));
                return None;
            }
            return info.alias_type;
        }
        if type_arguments.len() != info.type_parameter_count {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "type `{name}` expects {} type argument(s), found {}",
                    info.type_parameter_count,
                    type_arguments.len()
                ),
                Some(span.clone()),
            ));
            return None;
        }
        let mut resolved = Vec::with_capacity(type_arguments.len());
        for argument in &type_arguments {
            resolved.push(resolve_type_ref_at(
                module_path,
                current_module,
                lookups,
                types,
                argument,
                type_parameters,
                diagnostics,
                depth + 1,
            )?);
        }
        if resolved
            .iter()
            .any(|argument| types.contains_resource(*argument))
        {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E4003,
                "affine resources cannot be used as generic type arguments",
                Some(span.clone()),
            ));
            return None;
        }
        Some(types.nominal(info.id, resolved))
    };

    let base = base?;
    if direct_token(type_ref, SyntaxKind::QUESTION).is_some() {
        if types.contains_task(base) {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E5002,
                "tasks cannot be wrapped in Option",
                Some(span),
            ));
            return None;
        }
        Some(types.option(base))
    } else {
        Some(base)
    }
}

fn builtin_type(name: &str) -> Option<Type> {
    match name {
        "Unit" => Some(Type::Unit),
        "Bool" => Some(Type::Bool),
        "Int" => Some(Type::Int),
        "I8" => Some(Type::I8),
        "I16" => Some(Type::I16),
        "I32" => Some(Type::I32),
        "I64" => Some(Type::I64),
        "U8" => Some(Type::U8),
        "U16" => Some(Type::U16),
        "U32" => Some(Type::U32),
        "U64" => Some(Type::U64),
        "Float" => Some(Type::Float),
        "F32" => Some(Type::F32),
        "F64" => Some(Type::F64),
        "NumericError" => Some(Type::NumericError),
        "String" => Some(Type::String),
        "Bytes" => Some(Type::Bytes),
        "TextError" => Some(Type::TextError),
        "CharsetError" => Some(Type::CharsetError),
        "IndexError" => Some(Type::IndexError),
        "CollectionError" => Some(Type::CollectionError),
        "ReadFile" => Some(Type::ReadFile),
        "Connection" => Some(Type::SqliteConnection),
        "Statement" => Some(Type::SqliteStatement),
        "Transaction" => Some(Type::SqliteTransaction),
        "DbError" => Some(Type::DbError),
        "SqlValue" => Some(Type::SqlValue),
        "SqlKind" => Some(Type::SqlKind),
        "FsError" => Some(Type::FsError),
        "EnvError" => Some(Type::EnvError),
        "RandomError" => Some(Type::RandomError),
        "Value" => Some(Type::JsonValue),
        "JsonError" => Some(Type::JsonError),
        "TomlDocument" => Some(Type::TomlDocument),
        "TomlError" => Some(Type::TomlError),
        "TomlSchemaError" => Some(Type::TomlSchemaError),
        "HtmlDocument" => Some(Type::HtmlDocument),
        "HtmlNode" => Some(Type::HtmlNode),
        "HtmlError" => Some(Type::HtmlError),
        "RegexPattern" => Some(Type::RegexPattern),
        "RegexError" => Some(Type::RegexError),
        "CompressError" => Some(Type::CompressError),
        "ProcessError" => Some(Type::ProcessError),
        "PathError" => Some(Type::PathError),
        "TaskError" => Some(Type::TaskError),
        "RequestOptions" => Some(Type::RequestOptions),
        "Header" => Some(Type::Header),
        "SessionOptions" => Some(Type::SessionOptions),
        "Response" => Some(Type::Response),
        "HttpError" => Some(Type::HttpError),
        "HttpMethod" => Some(Type::HttpMethod),
        "HttpSession" => Some(Type::HttpSession),
        "ResponseStream" => Some(Type::ResponseStream),
        "RefinementError" => Some(Type::RefinementError),
        "ServerOptions" => Some(Type::ServerOptions),
        "ServerRoute" => Some(Type::ServerRoute),
        "ServerHeader" => Some(Type::ServerHeader),
        "ServerResponse" => Some(Type::ServerResponse),
        "ServerRequest" => Some(Type::ServerRequest),
        "ServerMethod" => Some(Type::ServerMethod),
        "ServerError" => Some(Type::ServerError),
        "ServerAction" => Some(Type::ServerAction),
        "Server" => Some(Type::Server),
        _ => None,
    }
}

fn lookup_named_type(
    current_module: ModuleId,
    lookups: &[crate::analysis::ModuleLookup],
    parts: &PathParts,
    diagnostics: &mut Vec<Diagnostic>,
    type_ref: &SyntaxNode,
) -> Option<crate::analysis::TypeInfo> {
    let current = &lookups[current_module.as_u32() as usize];
    if parts.segments.len() == 1 {
        let name = &parts.segments[0].text;
        if let Some(info) = current.type_map.get(name) {
            return Some(info.clone());
        }
    } else if parts.segments.len() == 2 {
        let alias = &parts.segments[0].text;
        if let Some(import) = current.import(alias)
            && let Some(ModuleTarget::Source(module_id)) = import.target
        {
            let target = &lookups[module_id.as_u32() as usize];
            if let Some(info) = target.type_map.get(&parts.segments[1].text) {
                if module_id != current_module && info.visibility != Visibility::Public {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E1003,
                        format!("type `{}` is private", parts.segments[1].text),
                        Some(parts.span.clone()),
                    ));
                }
                return Some(info.clone());
            }
        }
    }
    diagnostics.push(Diagnostic::error(
        DiagnosticCode::E1001,
        format!("unresolved type `{}`", parts.text()),
        Some(span_for_node(current.source_path.as_str(), type_ref)),
    ));
    None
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

fn span_for_significant_node(module_path: &str, node: &SyntaxNode) -> Span {
    let tokens = node
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| !token.kind().is_trivia())
        .collect::<Vec<_>>();
    let start = tokens
        .first()
        .map(|token| usize::from(token.text_range().start()))
        .unwrap_or_else(|| usize::from(node.text_range().start()));
    let end = tokens
        .last()
        .map(|token| usize::from(token.text_range().end()))
        .unwrap_or_else(|| usize::from(node.text_range().end()));
    Span::new(module_path, start, end).expect("validated module path and Rowan byte range")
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
