use std::collections::{BTreeMap, BTreeSet};

use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};
use scatto_syntax::{SyntaxKind, SyntaxNode};

use crate::analysis::{FunctionInfo, ModuleLookup};
use crate::lower::{
    self, FunctionBuild, ModuleBuild, PathParts, direct_child, direct_token, span_for_node,
    span_for_token,
};
use crate::{
    BinaryOp, BuiltinFunction, CallTarget, CharsetErrorVariant, CompressErrorVariant, Constructor,
    DbErrorVariant, ElseBranch, EnvErrorVariant, FsErrorVariant, HirBlock, HirExpr, HirExprKind,
    HirFieldInit, HirMatchArm, HirPattern, HirPatternKind, HirStmt, HoleId, HtmlErrorVariant,
    HttpErrorVariant, IndexErrorVariant, JsonErrorVariant, LocalBinding, LocalId, LocalKind,
    ModuleId, ModuleTarget, NumericErrorVariant, Parameter, PathErrorVariant, ProcessErrorVariant,
    RandomErrorVariant, RegexErrorVariant, ServerActionVariant, ServerErrorVariant,
    ServerMethodVariant, TaskErrorVariant, TextErrorVariant, TomlErrorVariant,
    TomlSchemaErrorVariant, Type, UnaryOp, ValueRef, Visibility,
};

pub(crate) fn resolve_bodies(
    modules: &mut [ModuleBuild],
    lookups: &[ModuleLookup],
    types: &mut crate::TypeTable,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for module in modules {
        let module_id = module.id;
        let module_path = module.source_path.clone();
        let mut used_imports = BTreeSet::new();
        let inputs: Vec<FunctionInput> = module
            .functions
            .iter()
            .map(FunctionInput::from_function)
            .collect();
        let mut next_hole = 0u32;

        for (function_index, input) in inputs.into_iter().enumerate() {
            let resolver = Resolver::new(
                &module_path,
                module_id,
                lookups,
                types,
                &mut next_hole,
                input.type_parameters.clone(),
                diagnostics,
            );
            let resolution = resolver.resolve_function(&input);
            used_imports.extend(resolution.used_imports);
            module.functions[function_index].locals = resolution.locals;
            module.functions[function_index].body = Some(resolution.body);
        }
        for import in &mut module.imports {
            import.used = used_imports.contains(&import.alias);
        }
    }
}

struct FunctionInput {
    body_node: Option<SyntaxNode>,
    type_parameters: BTreeMap<String, Type>,
    parameters: Vec<Parameter>,
    span: Span,
}

impl FunctionInput {
    fn from_function(function: &FunctionBuild) -> Self {
        Self {
            body_node: function.body_node.clone(),
            type_parameters: function
                .signature()
                .type_parameters
                .into_iter()
                .filter_map(|parameter| parameter.ty.map(|ty| (parameter.name, ty)))
                .collect(),
            parameters: function.parameters.clone(),
            span: function.span.clone(),
        }
    }
}

struct Resolver<'a, 'd> {
    path: &'a str,
    current_module: ModuleId,
    lookups: &'a [ModuleLookup],
    types: &'a mut crate::TypeTable,
    next_hole: &'d mut u32,
    diagnostics: &'d mut Vec<Diagnostic>,
    type_parameters: BTreeMap<String, Type>,
    scopes: Vec<BTreeMap<String, LocalId>>,
    locals: Vec<LocalBinding>,
    next_local: u32,
    used_imports: BTreeSet<String>,
}

struct FunctionResolution {
    locals: Vec<LocalBinding>,
    body: HirBlock,
    used_imports: BTreeSet<String>,
}

impl<'a, 'd> Resolver<'a, 'd> {
    fn new(
        path: &'a str,
        current_module: ModuleId,
        lookups: &'a [ModuleLookup],
        types: &'a mut crate::TypeTable,
        next_hole: &'d mut u32,
        type_parameters: BTreeMap<String, Type>,
        diagnostics: &'d mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            path,
            current_module,
            lookups,
            types,
            next_hole,
            diagnostics,
            type_parameters,
            scopes: Vec::new(),
            locals: Vec::new(),
            next_local: 0,
            used_imports: BTreeSet::new(),
        }
    }

    fn resolve_function(mut self, input: &FunctionInput) -> FunctionResolution {
        self.push_scope();
        for parameter in &input.parameters {
            self.locals.push(LocalBinding {
                id: parameter.local,
                name: parameter.name.clone(),
                mutable: false,
                ty: parameter.ty,
                kind: LocalKind::Parameter,
                span: parameter.span.clone(),
            });
            self.scopes
                .last_mut()
                .expect("function scope exists")
                .insert(parameter.name.clone(), parameter.local);
            self.next_local = self.next_local.max(parameter.local.as_u32() + 1);
        }

        let body = input.body_node.as_ref().map_or_else(
            || HirBlock {
                statements: Vec::new(),
                span: input.span.clone(),
            },
            |body_node| self.resolve_block(body_node, false),
        );
        FunctionResolution {
            locals: self.locals,
            body,
            used_imports: self.used_imports,
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn current_lookup(&self) -> &ModuleLookup {
        &self.lookups[self.current_module.as_u32() as usize]
    }

    fn lookup_local(&self, name: &str) -> Option<LocalId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn lookup_current_function(&self, name: &str) -> Option<crate::FunctionId> {
        self.current_lookup()
            .function_map
            .get(name)
            .map(|function| function.id)
    }

    fn resolve_block(&mut self, node: &SyntaxNode, new_scope: bool) -> HirBlock {
        if new_scope {
            self.push_scope();
        }
        let mut statements = Vec::new();
        for statement in node.children() {
            let resolved = match statement.kind() {
                SyntaxKind::USING_STMT => self.resolve_using(&statement),
                SyntaxKind::LET_STMT => self.resolve_let(&statement),
                SyntaxKind::ASSIGN_STMT => self.resolve_assignment(&statement),
                SyntaxKind::RETURN_STMT => self.resolve_return(&statement),
                SyntaxKind::IF_STMT => self.resolve_if(&statement),
                SyntaxKind::WHILE_STMT => self.resolve_while(&statement),
                SyntaxKind::FOR_STMT => self.resolve_for_each(&statement),
                SyntaxKind::BREAK_STMT => Some(HirStmt::Break {
                    span: span_for_node(self.path, &statement),
                }),
                SyntaxKind::CONTINUE_STMT => Some(HirStmt::Continue {
                    span: span_for_node(self.path, &statement),
                }),
                SyntaxKind::EXPR_STMT => self.resolve_expression_statement(&statement),
                _ => None,
            };
            if let Some(statement) = resolved {
                statements.push(statement);
            }
        }
        if new_scope {
            self.pop_scope();
        }
        HirBlock {
            statements,
            span: span_for_node(self.path, node),
        }
    }

    fn resolve_using(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let name = direct_child(node, SyntaxKind::NAME).and_then(|name_node| {
            direct_token(&name_node, SyntaxKind::IDENT)
                .map(|token| (token.text().to_owned(), span_for_token(self.path, &token)))
        });
        let value_node = direct_expression_child(node)?;
        let value = self.resolve_expression(&value_node);
        let local = name
            .as_ref()
            .and_then(|(name, span)| self.declare_local(name, false, None, span, LocalKind::Using));
        Some(HirStmt::Using {
            local,
            name: name.map(|(name, _)| name),
            value,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_let(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let mutable = direct_token(node, SyntaxKind::MUT).is_some();
        let name = direct_child(node, SyntaxKind::NAME).and_then(|name_node| {
            direct_token(&name_node, SyntaxKind::IDENT)
                .map(|token| (token.text().to_owned(), span_for_token(self.path, &token)))
        });
        let annotation = direct_child(node, SyntaxKind::TYPE_REF).and_then(|type_ref| {
            lower::resolve_type_ref(
                self.path,
                self.current_module,
                self.lookups,
                self.types,
                &type_ref,
                &self.type_parameters,
                self.diagnostics,
            )
        });
        let value_node = direct_expression_child(node)?;
        let value = self.resolve_expression(&value_node);
        let local = name.as_ref().and_then(|(name, span)| {
            self.declare_local(name, mutable, annotation, span, LocalKind::Let)
        });
        Some(HirStmt::Let {
            local,
            name: name.map(|(name, _)| name),
            mutable,
            annotation,
            value,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_assignment(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let value_node = direct_expression_child(node)?;
        let value = self.resolve_expression(&value_node);
        let target = direct_child(node, SyntaxKind::NAME).and_then(|name_node| {
            let token = direct_token(&name_node, SyntaxKind::IDENT)?;
            let name = token.text();
            let span = span_for_token(self.path, &token);
            self.resolve_single_value(name, span.clone())
                .map(|target| (target, span))
        })?;
        let (target, target_span) = target;
        Some(HirStmt::Assign {
            target,
            target_span,
            value,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_return(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let value =
            direct_expression_child(node).map(|expression| self.resolve_expression(&expression));
        Some(HirStmt::Return {
            value,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_if(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let condition_node = direct_expression_child(node)?;
        let condition = self.resolve_expression(&condition_node);
        let mut blocks = node
            .children()
            .filter(|child| child.kind() == SyntaxKind::BLOCK);
        let then_node = blocks.next()?;
        let then_block = self.resolve_block(&then_node, true);
        let else_if = node
            .children()
            .find(|child| child.kind() == SyntaxKind::IF_STMT);
        let else_block = blocks.next();
        let else_branch = if let Some(else_if) = else_if {
            self.resolve_if(&else_if)
                .map(|statement| ElseBranch::If(Box::new(statement)))
        } else {
            else_block.map(|block| ElseBranch::Block(self.resolve_block(&block, true)))
        };
        Some(HirStmt::If {
            condition,
            then_block,
            else_branch,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_while(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let condition_node = direct_expression_child(node)?;
        let condition = self.resolve_expression(&condition_node);
        let body_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::BLOCK)?;
        let body = self.resolve_block(&body_node, true);
        Some(HirStmt::While {
            condition,
            body,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_for_each(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let binding = direct_child(node, SyntaxKind::NAME).and_then(|name_node| {
            direct_token(&name_node, SyntaxKind::IDENT)
                .map(|token| (token.text().to_owned(), span_for_token(self.path, &token)))
        });
        let iterable_node = direct_expression_child(node)?;
        let integer_range = self.resolve_for_range(&iterable_node);
        let is_integer_range = integer_range.is_some();
        let iterable = integer_range.unwrap_or_else(|| self.resolve_expression(&iterable_node));
        let body_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::BLOCK)?;

        self.push_scope();
        let local = binding
            .as_ref()
            .and_then(|(name, span)| self.declare_local(name, false, None, span, LocalKind::Let));
        let body = self.resolve_block(&body_node, true);
        self.pop_scope();

        let (name, _) = binding?;
        Some(HirStmt::ForEach {
            local,
            name,
            iterable,
            integer_range: is_integer_range,
            body,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_for_range(&mut self, node: &SyntaxNode) -> Option<HirExpr> {
        if node.kind() != SyntaxKind::CALL_EXPR {
            return None;
        }
        let path = direct_child(
            &direct_child(node, SyntaxKind::PATH_EXPR)?,
            SyntaxKind::PATH,
        )?;
        let parts = lower::path_parts(self.path, &path)?;
        if parts.segments.len() != 1
            || parts.segments[0].text != "range"
            || self.lookup_local("range").is_some()
            || self.lookup_current_function("range").is_some()
            || self.current_lookup().type_map.contains_key("range")
        {
            return None;
        }
        let span = span_for_node(self.path, node);
        let bounds = direct_child(node, SyntaxKind::ARG_LIST)?
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .map(|child| self.resolve_expression(&child))
            .collect::<Vec<_>>();
        let kind = if bounds.len() == 2 && direct_child(node, SyntaxKind::TYPE_ARG_LIST).is_none() {
            HirExprKind::Tuple(bounds)
        } else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2006,
                "range expects two bounds and no type arguments",
                Some(span.clone()),
            ));
            HirExprKind::Invalid
        };
        Some(HirExpr { kind, span })
    }

    fn resolve_expression_statement(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let expression_node = direct_expression_child(node)?;
        let expr = self.resolve_expression(&expression_node);
        Some(HirStmt::Expr {
            expr,
            span: span_for_node(self.path, node),
        })
    }

    fn resolve_expression(&mut self, node: &SyntaxNode) -> HirExpr {
        let span = span_for_node(self.path, node);
        let kind = match node.kind() {
            SyntaxKind::UNIT_EXPR => HirExprKind::Unit,
            SyntaxKind::LITERAL_EXPR => {
                if direct_token(node, SyntaxKind::TRUE).is_some() {
                    HirExprKind::Bool(true)
                } else if direct_token(node, SyntaxKind::FALSE).is_some() {
                    HirExprKind::Bool(false)
                } else if let Some(token) = direct_token(node, SyntaxKind::INT_LITERAL) {
                    HirExprKind::Int(token.text().to_owned())
                } else if let Some(token) = direct_token(node, SyntaxKind::FLOAT_LITERAL) {
                    HirExprKind::Float(token.text().to_owned())
                } else if let Some(token) = direct_token(node, SyntaxKind::STRING_LITERAL) {
                    match decode_string_literal(token.text()) {
                        Some(value) => HirExprKind::String(value),
                        None => {
                            self.diagnostics.push(Diagnostic::error(
                                DiagnosticCode::E0001,
                                "invalid string literal",
                                Some(span_for_token(self.path, &token)),
                            ));
                            HirExprKind::Invalid
                        }
                    }
                } else {
                    HirExprKind::Invalid
                }
            }
            SyntaxKind::HOLE_EXPR => self.resolve_hole(node),
            SyntaxKind::PATH_EXPR => self.resolve_path_expression(node),
            SyntaxKind::PAREN_EXPR => direct_expression_child(node)
                .map_or(HirExprKind::Invalid, |inner| {
                    HirExprKind::Group(Box::new(self.resolve_expression(&inner)))
                }),
            SyntaxKind::TUPLE_EXPR => HirExprKind::Tuple(
                node.children()
                    .filter(|child| is_expression_kind(child.kind()))
                    .map(|element| self.resolve_expression(&element))
                    .collect(),
            ),
            SyntaxKind::RECORD_EXPR => self.resolve_record(node),
            SyntaxKind::FIELD_EXPR => {
                let base = direct_expression_child(node)
                    .map(|base| self.resolve_expression(&base))
                    .unwrap_or(HirExpr {
                        kind: HirExprKind::Invalid,
                        span: span.clone(),
                    });
                let field = direct_child(node, SyntaxKind::NAME)
                    .and_then(|name| direct_token(&name, SyntaxKind::IDENT))
                    .map(|token| token.text().to_owned())
                    .unwrap_or_default();
                HirExprKind::Field {
                    base: Box::new(base),
                    field,
                }
            }
            SyntaxKind::TUPLE_FIELD => {
                let base = direct_expression_child(node)
                    .map(|base| self.resolve_expression(&base))
                    .unwrap_or(HirExpr {
                        kind: HirExprKind::Invalid,
                        span: span.clone(),
                    });
                let index = direct_token(node, SyntaxKind::INT_LITERAL)
                    .and_then(|token| token.text().replace('_', "").parse::<u32>().ok())
                    .unwrap_or(0);
                HirExprKind::TupleField {
                    base: Box::new(base),
                    index,
                }
            }
            SyntaxKind::CALL_EXPR => self.resolve_call(node),
            SyntaxKind::TRY_EXPR => direct_expression_child(node)
                .map_or(HirExprKind::Invalid, |inner| {
                    HirExprKind::Try(Box::new(self.resolve_expression(&inner)))
                }),
            SyntaxKind::MATCH_EXPR => self.resolve_match(node),
            SyntaxKind::UNARY_EXPR => {
                if direct_token(node, SyntaxKind::AWAIT).is_some() {
                    direct_expression_child(node).map_or(HirExprKind::Invalid, |operand| {
                        HirExprKind::Await(Box::new(self.resolve_expression(&operand)))
                    })
                } else {
                    let operator = direct_token(node, SyntaxKind::MINUS)
                        .map(|_| UnaryOp::Negate)
                        .or_else(|| direct_token(node, SyntaxKind::BANG).map(|_| UnaryOp::Not));
                    operator.zip(direct_expression_child(node)).map_or(
                        HirExprKind::Invalid,
                        |(operator, operand)| {
                            HirExprKind::Unary(
                                operator,
                                Box::new(self.resolve_expression(&operand)),
                            )
                        },
                    )
                }
            }
            SyntaxKind::BINARY_EXPR => self.resolve_binary(node),
            _ => HirExprKind::Invalid,
        };
        HirExpr { kind, span }
    }

    fn resolve_hole(&mut self, node: &SyntaxNode) -> HirExprKind {
        let name = direct_token(node, SyntaxKind::IDENT)
            .map(|token| token.text().to_owned())
            .unwrap_or_default();
        let id = HoleId::new(self.current_module, *self.next_hole);
        *self.next_hole = self.next_hole.saturating_add(1);
        HirExprKind::Hole { id, name }
    }

    fn resolve_binary(&mut self, node: &SyntaxNode) -> HirExprKind {
        let Some(operator) = binary_operator(node) else {
            return HirExprKind::Invalid;
        };
        let mut operands = node
            .children()
            .filter(|child| is_expression_kind(child.kind()));
        let Some(left) = operands.next() else {
            return HirExprKind::Invalid;
        };
        let Some(right) = operands.next() else {
            return HirExprKind::Invalid;
        };
        HirExprKind::Binary(
            operator,
            Box::new(self.resolve_expression(&left)),
            Box::new(self.resolve_expression(&right)),
        )
    }

    fn resolve_path_expression(&mut self, node: &SyntaxNode) -> HirExprKind {
        let Some(path) = direct_child(node, SyntaxKind::PATH) else {
            return HirExprKind::Invalid;
        };
        let Some(parts) = lower::path_parts(self.path, &path) else {
            return HirExprKind::Invalid;
        };
        if parts.segments.len() == 1 {
            return self
                .resolve_value_path(&parts)
                .map_or(HirExprKind::Invalid, HirExprKind::Path);
        }

        let first = &parts.segments[0];
        if let Some(local) = self.lookup_local(&first.text) {
            let mut expression = HirExpr {
                kind: HirExprKind::Path(ValueRef::Local(local)),
                span: first.span.clone(),
            };
            for segment in &parts.segments[1..] {
                expression = HirExpr {
                    kind: HirExprKind::Field {
                        base: Box::new(expression),
                        field: segment.text.clone(),
                    },
                    span: Span::new(self.path, first.span.start_byte(), segment.span.end_byte())
                        .expect("validated path span"),
                };
            }
            return expression.kind;
        }

        if let Some(constructor) = self.resolve_constructor_parts(&parts) {
            return HirExprKind::Path(ValueRef::Constructor(constructor));
        }

        if self.current_lookup().import(&first.text).is_some() {
            self.used_imports.insert(first.text.clone());
            if parts.segments.len() == 2
                && let Some(import) = self.current_lookup().import(&first.text)
                && let Some(target) = import.target
                && let Some(value) = self.resolve_member_value(target, &parts)
            {
                return HirExprKind::Path(value);
            }
            self.nested_member(&parts);
            return HirExprKind::Invalid;
        }

        self.unresolved(&parts.text(), parts.span.clone());
        HirExprKind::Invalid
    }

    fn resolve_record(&mut self, node: &SyntaxNode) -> HirExprKind {
        let Some(path_expr) = direct_child(node, SyntaxKind::PATH_EXPR) else {
            return HirExprKind::Invalid;
        };
        let Some(path) = direct_child(&path_expr, SyntaxKind::PATH) else {
            return HirExprKind::Invalid;
        };
        let Some(parts) = lower::path_parts(self.path, &path) else {
            return HirExprKind::Invalid;
        };
        let declaration = self.lookup_type_path(&parts);
        let mut names = BTreeSet::new();
        let mut fields = Vec::new();
        for field_node in node
            .children()
            .filter(|child| child.kind() == SyntaxKind::RECORD_FIELD)
        {
            let Some(name_node) = direct_child(&field_node, SyntaxKind::NAME) else {
                continue;
            };
            let Some(name_token) = direct_token(&name_node, SyntaxKind::IDENT) else {
                continue;
            };
            let name = name_token.text().to_owned();
            if !names.insert(name.clone()) {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E1002,
                    format!("duplicate record field `{name}`"),
                    Some(span_for_token(self.path, &name_token)),
                ));
            }
            let Some(value) = direct_expression_child(&field_node) else {
                continue;
            };
            fields.push(HirFieldInit {
                name,
                value: self.resolve_expression(&value),
                span: span_for_node(self.path, &field_node),
            });
        }
        HirExprKind::Struct {
            declaration,
            fields,
        }
    }

    fn resolve_match(&mut self, node: &SyntaxNode) -> HirExprKind {
        let Some(scrutinee) = direct_expression_child(node) else {
            return HirExprKind::Invalid;
        };
        let scrutinee = self.resolve_expression(&scrutinee);
        let mut arms = Vec::new();
        for arm_node in node
            .children()
            .filter(|child| child.kind() == SyntaxKind::MATCH_ARM)
        {
            self.push_scope();
            let pattern_node = arm_node
                .children()
                .find(|child| child.kind() == SyntaxKind::PATTERN);
            let pattern = pattern_node
                .as_ref()
                .map(|pattern| self.resolve_pattern(pattern, 0))
                .unwrap_or(HirPattern {
                    kind: HirPatternKind::Wildcard,
                    span: span_for_node(self.path, &arm_node),
                });
            let value = direct_expression_child(&arm_node)
                .map(|value| self.resolve_expression(&value))
                .unwrap_or(HirExpr {
                    kind: HirExprKind::Invalid,
                    span: span_for_node(self.path, &arm_node),
                });
            self.pop_scope();
            arms.push(HirMatchArm {
                pattern,
                value,
                span: span_for_node(self.path, &arm_node),
            });
        }
        HirExprKind::Match {
            scrutinee: Box::new(scrutinee),
            arms,
        }
    }

    fn resolve_pattern(&mut self, node: &SyntaxNode, depth: usize) -> HirPattern {
        let span = span_for_node(self.path, node);
        if depth >= 128 {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "pattern nesting limit reached",
                Some(span.clone()),
            ));
            return HirPattern {
                kind: HirPatternKind::Wildcard,
                span,
            };
        }
        if direct_token(node, SyntaxKind::UNDERSCORE).is_some() {
            return HirPattern {
                kind: HirPatternKind::Wildcard,
                span,
            };
        }
        if direct_token(node, SyntaxKind::TRUE).is_some() {
            return HirPattern {
                kind: HirPatternKind::Bool(true),
                span,
            };
        }
        if direct_token(node, SyntaxKind::FALSE).is_some() {
            return HirPattern {
                kind: HirPatternKind::Bool(false),
                span,
            };
        }
        if let Some(token) = direct_token(node, SyntaxKind::INT_LITERAL) {
            let prefix = if direct_token(node, SyntaxKind::MINUS).is_some() {
                "-"
            } else {
                ""
            };
            return HirPattern {
                kind: HirPatternKind::Int(format!("{prefix}{}", token.text())),
                span,
            };
        }
        if let Some(tuple) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::PATTERN_TUPLE)
        {
            let elements = tuple
                .children()
                .filter(|child| child.kind() == SyntaxKind::PATTERN)
                .map(|child| self.resolve_pattern(&child, depth + 1))
                .collect();
            return HirPattern {
                kind: HirPatternKind::Tuple(elements),
                span,
            };
        }

        let variant_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::PATTERN_VARIANT);
        let binding_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::PATTERN_BINDING);
        let path_node = node
            .descendants()
            .find(|child| child.kind() == SyntaxKind::PATH);
        if binding_node.is_some()
            && let Some(path_node) = path_node.as_ref()
            && let Some(parts) = lower::path_parts(self.path, path_node)
            && parts.segments.len() == 1
        {
            let name = parts.segments[0].text.clone();
            let name_span = parts.segments[0].span.clone();
            let local = self.declare_local(&name, false, None, &name_span, LocalKind::Let);
            return HirPattern {
                kind: HirPatternKind::Binding {
                    local,
                    name: Some(name),
                },
                span,
            };
        }
        if let Some(path_node) = path_node.as_ref()
            && let Some(parts) = lower::path_parts(self.path, path_node)
        {
            let target = self.resolve_constructor_parts(&parts);
            let payload = variant_node
                .and_then(|variant| {
                    variant
                        .children()
                        .find(|child| child.kind() == SyntaxKind::PATTERN_PAYLOAD)
                })
                .map(|payload| {
                    payload
                        .children()
                        .filter(|child| child.kind() == SyntaxKind::PATTERN)
                        .map(|child| self.resolve_pattern(&child, depth + 1))
                        .collect()
                })
                .unwrap_or_default();
            if target.is_none() {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2018,
                    format!("invalid constructor pattern `{}`", parts.text()),
                    Some(parts.span),
                ));
            }
            return HirPattern {
                kind: HirPatternKind::Constructor { target, payload },
                span,
            };
        }
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E2018,
            "invalid pattern",
            Some(span.clone()),
        ));
        HirPattern {
            kind: HirPatternKind::Wildcard,
            span,
        }
    }

    fn resolve_call(&mut self, node: &SyntaxNode) -> HirExprKind {
        let target = direct_child(node, SyntaxKind::PATH_EXPR)
            .and_then(|path_expr| direct_child(&path_expr, SyntaxKind::PATH))
            .and_then(|path| lower::path_parts(self.path, &path))
            .and_then(|parts| self.resolve_callee(&parts));
        let type_arguments = direct_child(node, SyntaxKind::TYPE_ARG_LIST)
            .map(|arguments| {
                arguments
                    .children()
                    .filter(|child| child.kind() == SyntaxKind::TYPE_REF)
                    .filter_map(|argument| {
                        lower::resolve_type_ref(
                            self.path,
                            self.current_module,
                            self.lookups,
                            self.types,
                            &argument,
                            &self.type_parameters,
                            self.diagnostics,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let arguments = direct_child(node, SyntaxKind::ARG_LIST)
            .map(|arguments| {
                arguments
                    .children()
                    .filter(|child| is_expression_kind(child.kind()))
                    .map(|argument| self.resolve_expression(&argument))
                    .collect()
            })
            .unwrap_or_default();
        HirExprKind::Call {
            target,
            type_arguments,
            arguments,
        }
    }

    fn resolve_value_path(&mut self, parts: &PathParts) -> Option<ValueRef> {
        if parts.segments.len() == 1 {
            let segment = &parts.segments[0];
            return self.resolve_single_value(&segment.text, segment.span.clone());
        }

        let first = &parts.segments[0];
        if self.lookup_local(&first.text).is_some()
            || self.lookup_current_function(&first.text).is_some()
        {
            self.field_access(parts);
            return None;
        }
        if let Some(target) = self
            .current_lookup()
            .import(&first.text)
            .map(|import| import.target)
        {
            self.used_imports.insert(first.text.clone());
            let target = target?;
            if parts.segments.len() > 2 {
                self.nested_member(parts);
                return None;
            }
            return self.resolve_member_value(target, parts);
        }
        self.unresolved(&parts.text(), parts.span.clone());
        None
    }

    fn lookup_type_path(&mut self, parts: &PathParts) -> Option<crate::NominalTypeId> {
        let current = self.current_lookup();
        if parts.segments.len() == 1
            && let Some(info) = current.type_map.get(&parts.segments[0].text)
        {
            if info.kind == crate::TypeDeclKind::Alias {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    format!(
                        "type alias `{}` is transparent and cannot be constructed",
                        parts.text()
                    ),
                    Some(parts.span.clone()),
                ));
                return None;
            }
            return Some(info.id);
        }
        if parts.segments.len() == 2 {
            let alias = &parts.segments[0].text;
            let member = &parts.segments[1].text;
            if let Some(import) = current.import(alias)
                && let Some(ModuleTarget::Source(module_id)) = import.target
            {
                let info = self.lookups[module_id.as_u32() as usize]
                    .type_map
                    .get(member)
                    .cloned();
                if let Some(info) = info {
                    if info.kind == crate::TypeDeclKind::Alias {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E0003,
                            format!(
                                "type alias `{}` is transparent and cannot be constructed",
                                parts.text()
                            ),
                            Some(parts.span.clone()),
                        ));
                        return None;
                    }
                    self.used_imports.insert(alias.clone());
                    self.check_type_visibility(module_id, &info, parts.span.clone());
                    return Some(info.id);
                }
            }
        }
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            format!("unresolved type `{}`", parts.text()),
            Some(parts.span.clone()),
        ));
        None
    }

    fn resolve_constructor_parts(&mut self, parts: &PathParts) -> Option<Constructor> {
        if parts.segments.len() == 1 {
            return match parts.segments[0].text.as_str() {
                "Some" => Some(Constructor::OptionSome),
                "None" => Some(Constructor::OptionNone),
                "Ok" => Some(Constructor::ResultOk),
                "Err" => Some(Constructor::ResultErr),
                _ => None,
            };
        }

        let current = self.current_lookup();
        if parts.segments.len() == 2 {
            let first = &parts.segments[0].text;
            if first == "NumericError"
                && let Some(variant) = NumericErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::NumericError(variant));
            }
            if first == "TextError"
                && let Some(variant) = TextErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::TextError(variant));
            }
            if first == "CharsetError"
                && let Some(variant) = CharsetErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::CharsetError(variant));
            }
            if first == "CollectionError" && parts.segments[1].text == "Limit" {
                return Some(Constructor::CollectionError);
            }
            if first == "IndexError"
                && let Some(variant) = IndexErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::IndexError(variant));
            }
            if first == "FsError"
                && let Some(variant) = FsErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::FsError(variant));
            }
            if first == "EnvError"
                && let Some(variant) = EnvErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::EnvError(variant));
            }
            if first == "RandomError"
                && let Some(variant) = RandomErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::RandomError(variant));
            }
            if first == "JsonError"
                && let Some(variant) = JsonErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::JsonError(variant));
            }
            if first == "TomlError"
                && let Some(variant) = TomlErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::TomlError(variant));
            }
            if first == "TomlSchemaError"
                && let Some(variant) = TomlSchemaErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::TomlSchemaError(variant));
            }
            if first == "HtmlError"
                && let Some(variant) = HtmlErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::HtmlError(variant));
            }
            if first == "RegexError"
                && let Some(variant) = RegexErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::RegexError(variant));
            }
            if first == "CompressError"
                && let Some(variant) = CompressErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::CompressError(variant));
            }
            if first == "ProcessError"
                && let Some(variant) = ProcessErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::ProcessError(variant));
            }
            if first == "HttpError"
                && let Some(variant) = HttpErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::HttpError(variant));
            }
            if first == "HttpMethod"
                && let Some(variant) = ServerMethodVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::HttpMethod(variant));
            }
            if first == "ServerMethod"
                && let Some(variant) = ServerMethodVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::ServerMethod(variant));
            }
            if first == "ServerAction"
                && let Some(variant) = ServerActionVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::ServerAction(variant));
            }
            if first == "ServerError"
                && let Some(variant) = ServerErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::ServerError(variant));
            }
            if first == "DbError"
                && let Some(variant) = DbErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::DbError(variant));
            }
            if first == "PathError"
                && let Some(variant) = PathErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::PathError(variant));
            }
            if first == "TaskError"
                && let Some(variant) = TaskErrorVariant::from_name(&parts.segments[1].text)
            {
                return Some(Constructor::TaskError(variant));
            }
            if let Some(info) = current.type_map.get(first).cloned()
                && let Some(variant) = info.variants.get(&parts.segments[1].text)
            {
                return Some(Constructor::Nominal {
                    declaration: info.id,
                    variant: *variant,
                });
            }
        }

        if parts.segments.len() == 3 {
            let alias = &parts.segments[0].text;
            if let Some(import) = current.import(alias)
                && let Some(ModuleTarget::Source(module_id)) = import.target
            {
                let target = &self.lookups[module_id.as_u32() as usize];
                if let Some(info) = target.type_map.get(&parts.segments[1].text).cloned()
                    && let Some(variant) = info.variants.get(&parts.segments[2].text)
                {
                    self.used_imports.insert(alias.clone());
                    self.check_type_visibility(module_id, &info, parts.span.clone());
                    return Some(Constructor::Nominal {
                        declaration: info.id,
                        variant: *variant,
                    });
                }
            }
        }
        None
    }

    fn resolve_callee(&mut self, parts: &PathParts) -> Option<CallTarget> {
        if parts.segments.len() == 1 {
            let segment = &parts.segments[0];
            let constructor = match segment.text.as_str() {
                "Some" => Some(Constructor::OptionSome),
                "None" => Some(Constructor::OptionNone),
                "Ok" => Some(Constructor::ResultOk),
                "Err" => Some(Constructor::ResultErr),
                _ => None,
            };
            if let Some(constructor) = constructor {
                return Some(CallTarget::Constructor(constructor));
            }
            if self.lookup_local(&segment.text).is_some() {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "calls through local values are not available in M1",
                    Some(segment.span.clone()),
                ));
                return None;
            }
            if let Some(function) = self.lookup_current_function(&segment.text) {
                return Some(CallTarget::Function(function));
            }
            if let Some(info) = self.current_lookup().type_map.get(&segment.text)
                && info.kind == crate::TypeDeclKind::Distinct
            {
                return Some(CallTarget::DistinctConstructor(info.id));
            }
            self.unresolved(&segment.text, segment.span.clone());
            return None;
        }

        let first = &parts.segments[0];
        if self.lookup_local(&first.text).is_some()
            || self.lookup_current_function(&first.text).is_some()
        {
            self.field_access(parts);
            return None;
        }
        if let Some(declaration) = self.resolve_refined_try_from(parts) {
            return Some(CallTarget::RefinedTryFrom(declaration));
        }
        if let Some(declaration) = self.resolve_imported_distinct_type(parts) {
            return Some(CallTarget::DistinctConstructor(declaration));
        }
        if let Some(constructor) = self.resolve_constructor_parts(parts) {
            return Some(CallTarget::Constructor(constructor));
        }
        if let Some(target) = self
            .current_lookup()
            .import(&first.text)
            .map(|import| import.target)
        {
            self.used_imports.insert(first.text.clone());
            let target = target?;
            if parts.segments.len() > 2 {
                self.nested_member(parts);
                return None;
            }
            return self.resolve_member_call(target, parts);
        }
        self.unresolved(&parts.text(), parts.span.clone());
        None
    }

    fn resolve_imported_distinct_type(
        &mut self,
        parts: &PathParts,
    ) -> Option<crate::NominalTypeId> {
        if parts.segments.len() != 2 {
            return None;
        }
        let alias = &parts.segments[0].text;
        let member = &parts.segments[1].text;
        let import = self.current_lookup().import(alias)?.clone();
        let ModuleTarget::Source(module_id) = import.target? else {
            return None;
        };
        let info = self.lookups[module_id.as_u32() as usize]
            .type_map
            .get(member)?
            .clone();
        if info.kind != crate::TypeDeclKind::Distinct {
            return None;
        }
        self.used_imports.insert(alias.clone());
        self.check_type_visibility(module_id, &info, parts.span.clone());
        Some(info.id)
    }

    fn resolve_refined_try_from(&mut self, parts: &PathParts) -> Option<crate::NominalTypeId> {
        if parts.segments.len() == 2 && parts.segments[1].text == "try_from" {
            let info = self
                .current_lookup()
                .type_map
                .get(&parts.segments[0].text)
                .cloned()?;
            if info.kind == crate::TypeDeclKind::Distinct {
                if info.has_refinement {
                    return Some(info.id);
                }
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    format!(
                        "type `{}` has no refinement predicate",
                        parts.segments[0].text
                    ),
                    Some(parts.span.clone()),
                ));
                return None;
            }
            return None;
        }
        if parts.segments.len() == 3 && parts.segments[2].text == "try_from" {
            let alias = &parts.segments[0].text;
            let import = self.current_lookup().import(alias)?.clone();
            let ModuleTarget::Source(module_id) = import.target? else {
                return None;
            };
            let info = self.lookups[module_id.as_u32() as usize]
                .type_map
                .get(&parts.segments[1].text)?
                .clone();
            if info.kind == crate::TypeDeclKind::Distinct {
                if info.has_refinement {
                    self.used_imports.insert(alias.clone());
                    self.check_type_visibility(module_id, &info, parts.span.clone());
                    return Some(info.id);
                }
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    format!(
                        "type `{}` has no refinement predicate",
                        parts.segments[1].text
                    ),
                    Some(parts.span.clone()),
                ));
                return None;
            }
        }
        None
    }

    fn resolve_single_value(&mut self, name: &str, span: Span) -> Option<ValueRef> {
        let constructor = match name {
            "Some" => Some(Constructor::OptionSome),
            "None" => Some(Constructor::OptionNone),
            "Ok" => Some(Constructor::ResultOk),
            "Err" => Some(Constructor::ResultErr),
            _ => None,
        };
        if let Some(constructor) = constructor {
            return Some(ValueRef::Constructor(constructor));
        }
        if let Some(local) = self.lookup_local(name) {
            return Some(ValueRef::Local(local));
        }
        if let Some(function) = self.lookup_current_function(name) {
            return Some(ValueRef::Function(function));
        }
        if self.current_lookup().import(name).is_some() {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E1001,
                format!("module alias `{name}` cannot be used as a value"),
                Some(span),
            ));
            return None;
        }
        self.unresolved(name, span);
        None
    }

    fn resolve_member_value(
        &mut self,
        target: ModuleTarget,
        parts: &PathParts,
    ) -> Option<ValueRef> {
        let member = &parts.segments[1];
        match target {
            ModuleTarget::Source(module_id) => {
                let Some(function) = self.lookups[module_id.as_u32() as usize]
                    .function_map
                    .get(&member.text)
                else {
                    self.unresolved(&parts.text(), parts.span.clone());
                    return None;
                };
                self.check_visibility(module_id, function, parts.span.clone());
                Some(ValueRef::Function(function.id))
            }
            ModuleTarget::Builtin(module) => {
                if let Some(function) = BuiltinFunction::from_member(module, &member.text) {
                    Some(ValueRef::Builtin(function))
                } else {
                    self.unresolved(&parts.text(), parts.span.clone());
                    None
                }
            }
        }
    }

    fn resolve_member_call(
        &mut self,
        target: ModuleTarget,
        parts: &PathParts,
    ) -> Option<CallTarget> {
        let member = &parts.segments[1];
        match target {
            ModuleTarget::Source(module_id) => {
                let Some(function) = self.lookups[module_id.as_u32() as usize]
                    .function_map
                    .get(&member.text)
                else {
                    self.unresolved(&parts.text(), parts.span.clone());
                    return None;
                };
                self.check_visibility(module_id, function, parts.span.clone());
                Some(CallTarget::Function(function.id))
            }
            ModuleTarget::Builtin(module) => {
                if let Some(function) = BuiltinFunction::from_member(module, &member.text) {
                    Some(CallTarget::Builtin(function))
                } else {
                    self.unresolved(&parts.text(), parts.span.clone());
                    None
                }
            }
        }
    }

    fn check_visibility(&mut self, module_id: ModuleId, function: &FunctionInfo, reference: Span) {
        if module_id != self.current_module && function.visibility == Visibility::Private {
            self.diagnostics.push(Diagnostic {
                code: DiagnosticCode::E1003,
                severity: Severity::Error,
                message: format!(
                    "function `{}` is private in module `{}`",
                    function.name,
                    self.lookups[module_id.as_u32() as usize].path
                ),
                primary: Some(reference),
                expected: None,
                actual: None,
                related: vec![RelatedDiagnostic {
                    span: function.name_span.clone(),
                    message: "private declaration is here".to_owned(),
                }],
                fixes: Vec::new(),
            });
        }
    }

    fn check_type_visibility(
        &mut self,
        module_id: ModuleId,
        info: &crate::analysis::TypeInfo,
        reference: Span,
    ) {
        if module_id != self.current_module && info.visibility == Visibility::Private {
            self.diagnostics.push(Diagnostic {
                code: DiagnosticCode::E1003,
                severity: Severity::Error,
                message: "referenced type is private in its module".to_owned(),
                primary: Some(reference),
                expected: None,
                actual: None,
                related: vec![RelatedDiagnostic {
                    span: info.name_span.clone(),
                    message: "private declaration is here".to_owned(),
                }],
                fixes: Vec::new(),
            });
        }
    }

    fn declare_local(
        &mut self,
        name: &str,
        mutable: bool,
        ty: Option<Type>,
        span: &Span,
        kind: LocalKind,
    ) -> Option<LocalId> {
        if let Some(existing) = self.lookup_local(name) {
            self.diagnostics.push(Diagnostic {
                code: DiagnosticCode::E1002,
                severity: Severity::Error,
                message: format!("binding `{name}` shadows an active binding"),
                primary: Some(span.clone()),
                expected: None,
                actual: None,
                related: vec![RelatedDiagnostic {
                    span: self.locals[existing.as_u32() as usize].span.clone(),
                    message: "active binding is here".to_owned(),
                }],
                fixes: Vec::new(),
            });
            return None;
        }
        let id = LocalId::from_raw(self.next_local);
        self.next_local += 1;
        self.locals.push(LocalBinding {
            id,
            name: name.to_owned(),
            mutable,
            ty,
            kind,
            span: span.clone(),
        });
        self.scopes
            .last_mut()
            .expect("body resolver has a scope")
            .insert(name.to_owned(), id);
        Some(id)
    }

    fn field_access(&mut self, parts: &PathParts) {
        let start = parts
            .dots
            .first()
            .map_or(parts.span.start_byte(), Span::start_byte);
        let span = Span::new(self.path, start, parts.span.end_byte()).ok();
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E0003,
            "field access is not available in M1",
            span,
        ));
    }

    fn nested_member(&mut self, parts: &PathParts) {
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E0003,
            "nested module members are not available in M1",
            Some(parts.span.clone()),
        ));
    }

    fn unresolved(&mut self, name: &str, span: Span) {
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E1001,
            format!("unresolved name `{name}`"),
            Some(span),
        ));
    }
}

fn direct_expression_child(node: &SyntaxNode) -> Option<SyntaxNode> {
    node.children()
        .find(|child| is_expression_kind(child.kind()))
}

fn decode_string_literal(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut chars = inner.chars().peekable();
    let mut decoded = String::with_capacity(inner.len());
    while let Some(character) = chars.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        match chars.next()? {
            'n' => decoded.push('\n'),
            'r' => decoded.push('\r'),
            't' => decoded.push('\t'),
            '\\' => decoded.push('\\'),
            '"' => decoded.push('"'),
            'u' => {
                if chars.next()? != '{' {
                    return None;
                }
                let mut digits = String::new();
                loop {
                    let character = chars.next()?;
                    if character == '}' {
                        break;
                    }
                    if !character.is_ascii_hexdigit() || digits.len() == 6 {
                        return None;
                    }
                    digits.push(character);
                }
                if digits.is_empty() {
                    return None;
                }
                let value = u32::from_str_radix(&digits, 16).ok()?;
                decoded.push(char::from_u32(value)?);
            }
            _ => return None,
        }
    }
    Some(decoded)
}

fn is_expression_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::UNIT_EXPR
            | SyntaxKind::LITERAL_EXPR
            | SyntaxKind::PATH_EXPR
            | SyntaxKind::PAREN_EXPR
            | SyntaxKind::TUPLE_EXPR
            | SyntaxKind::RECORD_EXPR
            | SyntaxKind::FIELD_EXPR
            | SyntaxKind::TUPLE_FIELD
            | SyntaxKind::CALL_EXPR
            | SyntaxKind::TRY_EXPR
            | SyntaxKind::HOLE_EXPR
            | SyntaxKind::MATCH_EXPR
            | SyntaxKind::UNARY_EXPR
            | SyntaxKind::BINARY_EXPR
    )
}

fn binary_operator(node: &SyntaxNode) -> Option<BinaryOp> {
    let token = node.children_with_tokens().find_map(|element| {
        let token = element.into_token()?;
        (!token.kind().is_trivia()).then_some(token)
    })?;
    Some(match token.kind() {
        SyntaxKind::PLUS => BinaryOp::Add,
        SyntaxKind::MINUS => BinaryOp::Subtract,
        SyntaxKind::STAR => BinaryOp::Multiply,
        SyntaxKind::SLASH => BinaryOp::Divide,
        SyntaxKind::PERCENT => BinaryOp::Remainder,
        SyntaxKind::LT => BinaryOp::Less,
        SyntaxKind::LT_EQ => BinaryOp::LessEqual,
        SyntaxKind::GT => BinaryOp::Greater,
        SyntaxKind::GT_EQ => BinaryOp::GreaterEqual,
        SyntaxKind::EQ_EQ => BinaryOp::Equal,
        SyntaxKind::BANG_EQ => BinaryOp::NotEqual,
        SyntaxKind::AMP_AMP => BinaryOp::And,
        SyntaxKind::PIPE_PIPE => BinaryOp::Or,
        _ => return None,
    })
}
