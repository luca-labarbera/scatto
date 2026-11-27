use std::collections::{BTreeMap, BTreeSet};

use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};
use scatto_syntax::{SyntaxKind, SyntaxNode};

use crate::analysis::{FunctionInfo, ModuleLookup};
use crate::lower::{
    self, FunctionBuild, ModuleBuild, PathParts, direct_child, direct_token, span_for_node,
    span_for_token,
};
use crate::{
    BinaryOp, BuiltinFunction, CallTarget, ElseBranch, HirBlock, HirExpr, HirExprKind, HirStmt,
    LocalBinding, LocalId, LocalKind, ModuleId, ModuleTarget, Parameter, Type, UnaryOp, ValueRef,
    Visibility,
};

pub(crate) fn resolve_bodies(
    modules: &mut [ModuleBuild],
    lookups: &[ModuleLookup],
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

        for (function_index, input) in inputs.into_iter().enumerate() {
            let resolver = Resolver::new(&module_path, module_id, lookups, diagnostics);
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
    parameters: Vec<Parameter>,
    span: Span,
}

impl FunctionInput {
    fn from_function(function: &FunctionBuild) -> Self {
        Self {
            body_node: function.body_node.clone(),
            parameters: function.parameters.clone(),
            span: function.span.clone(),
        }
    }
}

struct Resolver<'a, 'd> {
    path: &'a str,
    current_module: ModuleId,
    lookups: &'a [ModuleLookup],
    diagnostics: &'d mut Vec<Diagnostic>,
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
        diagnostics: &'d mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            path,
            current_module,
            lookups,
            diagnostics,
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
                SyntaxKind::LET_STMT => self.resolve_let(&statement),
                SyntaxKind::ASSIGN_STMT => self.resolve_assignment(&statement),
                SyntaxKind::RETURN_STMT => self.resolve_return(&statement),
                SyntaxKind::IF_STMT => self.resolve_if(&statement),
                SyntaxKind::WHILE_STMT => self.resolve_while(&statement),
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

    fn resolve_let(&mut self, node: &SyntaxNode) -> Option<HirStmt> {
        let mutable = direct_token(node, SyntaxKind::MUT).is_some();
        let name = direct_child(node, SyntaxKind::NAME).and_then(|name_node| {
            direct_token(&name_node, SyntaxKind::IDENT)
                .map(|token| (token.text().to_owned(), span_for_token(self.path, &token)))
        });
        let annotation = direct_child(node, SyntaxKind::TYPE_REF)
            .and_then(|type_ref| lower::resolve_type_ref(self.path, &type_ref, self.diagnostics));
        let value_node = direct_expression_child(node)?;
        let value = self.resolve_expression(&value_node);
        let local = name
            .as_ref()
            .and_then(|(name, span)| self.declare_local(name, mutable, annotation, span));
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
                } else {
                    HirExprKind::Invalid
                }
            }
            SyntaxKind::PATH_EXPR => direct_child(node, SyntaxKind::PATH)
                .and_then(|path| lower::path_parts(self.path, &path))
                .and_then(|parts| self.resolve_value_path(&parts))
                .map_or(HirExprKind::Invalid, HirExprKind::Path),
            SyntaxKind::PAREN_EXPR => direct_expression_child(node)
                .map_or(HirExprKind::Invalid, |inner| {
                    HirExprKind::Group(Box::new(self.resolve_expression(&inner)))
                }),
            SyntaxKind::CALL_EXPR => self.resolve_call(node),
            SyntaxKind::UNARY_EXPR => {
                let operator = direct_token(node, SyntaxKind::MINUS)
                    .map(|_| UnaryOp::Negate)
                    .or_else(|| direct_token(node, SyntaxKind::BANG).map(|_| UnaryOp::Not));
                operator.zip(direct_expression_child(node)).map_or(
                    HirExprKind::Invalid,
                    |(operator, operand)| {
                        HirExprKind::Unary(operator, Box::new(self.resolve_expression(&operand)))
                    },
                )
            }
            SyntaxKind::BINARY_EXPR => self.resolve_binary(node),
            _ => HirExprKind::Invalid,
        };
        HirExpr { kind, span }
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

    fn resolve_call(&mut self, node: &SyntaxNode) -> HirExprKind {
        let target = direct_child(node, SyntaxKind::PATH_EXPR)
            .and_then(|path_expr| direct_child(&path_expr, SyntaxKind::PATH))
            .and_then(|path| lower::path_parts(self.path, &path))
            .and_then(|parts| self.resolve_callee(&parts));
        let arguments = direct_child(node, SyntaxKind::ARG_LIST)
            .map(|arguments| {
                arguments
                    .children()
                    .filter(|child| is_expression_kind(child.kind()))
                    .map(|argument| self.resolve_expression(&argument))
                    .collect()
            })
            .unwrap_or_default();
        HirExprKind::Call { target, arguments }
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

    fn resolve_callee(&mut self, parts: &PathParts) -> Option<CallTarget> {
        if parts.segments.len() == 1 {
            let segment = &parts.segments[0];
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

    fn resolve_single_value(&mut self, name: &str, span: Span) -> Option<ValueRef> {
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
            ModuleTarget::Builtin(_) => {
                if member.text == BuiltinFunction::ConsolePrintInt.name() {
                    Some(ValueRef::Builtin(BuiltinFunction::ConsolePrintInt))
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
            ModuleTarget::Builtin(_) => {
                if member.text == BuiltinFunction::ConsolePrintInt.name() {
                    Some(CallTarget::Builtin(BuiltinFunction::ConsolePrintInt))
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

    fn declare_local(
        &mut self,
        name: &str,
        mutable: bool,
        ty: Option<Type>,
        span: &Span,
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
            kind: LocalKind::Let,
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

fn is_expression_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::UNIT_EXPR
            | SyntaxKind::LITERAL_EXPR
            | SyntaxKind::PATH_EXPR
            | SyntaxKind::PAREN_EXPR
            | SyntaxKind::CALL_EXPR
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
