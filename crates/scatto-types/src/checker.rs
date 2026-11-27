use std::collections::{BTreeMap, BTreeSet};

use scatto_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity, Span};
use scatto_hir::{
    Analysis, BinaryOp, CallTarget, Effect, FunctionId, FunctionSignature, HirBlock, HirExpr,
    HirExprKind, HirFunction, HirStmt, LocalId, LocalKind, ModuleId, Type, UnaryOp, ValueRef,
    Visibility,
};

use crate::model::{
    CheckResult, CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFunction, CheckedLocal,
    CheckedModule, CheckedParameter, CheckedProgram, CheckedSignature, CheckedStmt,
    ElseBranch as CheckedElseBranch,
};

const MAX_DIAGNOSTICS: usize = 1_000;

pub(crate) fn check(analysis: &Analysis) -> CheckResult {
    let mut diagnostics = DiagnosticSink::default();
    if analysis.has_errors() {
        for diagnostic in &analysis.diagnostics {
            diagnostics.push(diagnostic.clone());
        }
        return finish(diagnostics, None);
    }

    let Some(signatures) = build_signatures(analysis, &mut diagnostics) else {
        return finish(diagnostics, None);
    };
    let context = CheckContext { signatures };
    let mut draft = ProgramDraft {
        modules: Vec::with_capacity(analysis.modules.len()),
    };

    for module in &analysis.modules {
        let mut functions = Vec::with_capacity(module.functions.len());
        for function in &module.functions {
            let checker = FunctionChecker::new(&context, function, &mut diagnostics);
            functions.push(checker.check());
        }
        for import in &module.imports {
            if !import.used && !import.alias.starts_with('_') {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2013,
                    format!("import `{}` is unused", import.alias),
                    Some(import.alias_span.clone()),
                ));
            }
        }
        draft.modules.push(ModuleDraft {
            id: module.id,
            source_path: module.source_path.clone(),
            path: module.path.clone(),
            functions,
        });
    }

    if diagnostics.has_errors() {
        return finish(diagnostics, None);
    }

    match draft.into_public() {
        Ok(program) => finish(diagnostics, Some(program)),
        Err(span) => {
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "checked AST contains an unresolved internal type",
                Some(span),
            ));
            finish(diagnostics, None)
        }
    }
}

fn finish(mut diagnostics: DiagnosticSink, program: Option<CheckedProgram>) -> CheckResult {
    diagnostics.sort();
    CheckResult {
        program,
        diagnostics: diagnostics.items,
    }
}

#[derive(Default)]
struct DiagnosticSink {
    items: Vec<Diagnostic>,
    limit_reported: bool,
}

impl DiagnosticSink {
    fn push(&mut self, diagnostic: Diagnostic) {
        if self.items.len() < MAX_DIAGNOSTICS {
            self.items.push(diagnostic);
        } else if !self.limit_reported {
            self.limit_reported = true;
            self.items.push(Diagnostic::error(
                DiagnosticCode::E0004,
                "type-check diagnostic limit reached",
                None,
            ));
        }
    }

    fn has_errors(&self) -> bool {
        self.items
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    fn sort(&mut self) {
        self.items
            .sort_by(|left, right| diagnostic_key(left).cmp(&diagnostic_key(right)));
    }
}

fn diagnostic_key(diagnostic: &Diagnostic) -> (&str, usize, usize, &'static str) {
    match &diagnostic.primary {
        Some(span) => (
            span.path(),
            span.start_byte(),
            span.end_byte(),
            diagnostic.code.as_str(),
        ),
        None => ("", 0, 0, diagnostic.code.as_str()),
    }
}

#[derive(Debug, Clone)]
struct SignatureInfo {
    parameter_types: Vec<Type>,
    return_type: Type,
    effects: Vec<Effect>,
    name_span: Span,
}

struct CheckContext {
    signatures: BTreeMap<FunctionId, SignatureInfo>,
}

fn build_signatures(
    analysis: &Analysis,
    diagnostics: &mut DiagnosticSink,
) -> Option<BTreeMap<FunctionId, SignatureInfo>> {
    let mut signatures = BTreeMap::new();
    for module in &analysis.modules {
        for function in &module.functions {
            let FunctionSignature {
                parameters,
                return_type,
                effects,
            } = &function.signature;

            let mut parameter_types = Vec::with_capacity(parameters.len());
            for parameter in parameters {
                let Some(ty) = parameter.ty else {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E9001,
                        format!(
                            "function `{}` reached checking without a parameter type",
                            function.name
                        ),
                        Some(parameter.span.clone()),
                    ));
                    return None;
                };
                parameter_types.push(ty);
            }
            let Some(return_type) = return_type else {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E9001,
                    format!(
                        "function `{}` reached checking without a return type",
                        function.name
                    ),
                    Some(function.name_span.clone()),
                ));
                return None;
            };
            signatures.insert(
                function.id,
                SignatureInfo {
                    parameter_types,
                    return_type: *return_type,
                    effects: effects.clone(),
                    name_span: function.name_span.clone(),
                },
            );
        }
    }
    Some(signatures)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ty {
    Unit,
    Bool,
    Int,
    Error,
}

impl Ty {
    const fn from_public(ty: Type) -> Self {
        match ty {
            Type::Unit => Self::Unit,
            Type::Bool => Self::Bool,
            Type::Int => Self::Int,
        }
    }

    const fn public(self) -> Option<Type> {
        match self {
            Self::Unit => Some(Type::Unit),
            Self::Bool => Some(Type::Bool),
            Self::Int => Some(Type::Int),
            Self::Error => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Unit => "Unit",
            Self::Bool => "Bool",
            Self::Int => "Int",
            Self::Error => "<error>",
        }
    }
}

#[derive(Clone)]
struct LocalState {
    id: LocalId,
    name: String,
    ty: Option<Ty>,
    mutable: bool,
    kind: LocalKind,
    span: Span,
    used: bool,
}

#[derive(Debug, Clone, Copy)]
struct Flow {
    falls_through: bool,
    breaks: bool,
}

impl Flow {
    const FALLS_THROUGH: Self = Self {
        falls_through: true,
        breaks: false,
    };

    const TERMINATES: Self = Self {
        falls_through: false,
        breaks: false,
    };
}

struct FunctionChecker<'a, 'd> {
    context: &'a CheckContext,
    function: &'a HirFunction,
    diagnostics: &'d mut DiagnosticSink,
    locals: Vec<Option<LocalState>>,
    declared_effects: BTreeSet<Effect>,
    actual_effects: BTreeSet<Effect>,
    loop_depth: usize,
}

impl<'a, 'd> FunctionChecker<'a, 'd> {
    fn new(
        context: &'a CheckContext,
        function: &'a HirFunction,
        diagnostics: &'d mut DiagnosticSink,
    ) -> Self {
        let mut locals = vec![None; function.locals.len()];
        for binding in &function.locals {
            let index = binding.id.as_u32() as usize;
            if index >= locals.len() || locals[index].is_some() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E9001,
                    format!(
                        "function `{}` has a non-contiguous local table",
                        function.name
                    ),
                    Some(binding.span.clone()),
                ));
                continue;
            }
            locals[index] = Some(LocalState {
                id: binding.id,
                name: binding.name.clone(),
                ty: binding.ty.map(Ty::from_public),
                mutable: binding.mutable,
                kind: binding.kind,
                span: binding.span.clone(),
                used: false,
            });
        }
        let declared_effects = function.signature.effects.iter().copied().collect();
        Self {
            context,
            function,
            diagnostics,
            locals,
            declared_effects,
            actual_effects: BTreeSet::new(),
            loop_depth: 0,
        }
    }

    fn check(mut self) -> FunctionDraft {
        let body = self.check_block(&self.function.body, true);
        let return_type = self
            .context
            .signatures
            .get(&self.function.id)
            .map_or(Ty::Error, |signature| {
                Ty::from_public(signature.return_type)
            });
        if return_type != Ty::Unit && body.flow.falls_through {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2012,
                format!(
                    "function `{}` can reach its end without returning `{}`",
                    self.function.name,
                    return_type.name()
                ),
                Some(self.function.name_span.clone()),
            ));
        }

        let mut locals = Vec::with_capacity(self.locals.len());
        for local in &self.locals {
            let Some(local) = local else {
                continue;
            };
            if !local.used && !local.name.starts_with('_') {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2013,
                    format!("local `{}` is never read", local.name),
                    Some(local.span.clone()),
                ));
            }
            locals.push(CheckedLocalDraft {
                id: local.id,
                name: local.name.clone(),
                ty: local.ty.unwrap_or(Ty::Error),
                mutable: local.mutable,
                kind: local.kind,
                span: local.span.clone(),
                used: local.used,
            });
        }

        FunctionDraft {
            id: self.function.id,
            name: self.function.name.clone(),
            visibility: self.function.visibility,
            return_type,
            effects: self.function.signature.effects.clone(),
            actual_effects: self.actual_effects.into_iter().collect(),
            locals,
            body: body.block,
            span: self.function.span.clone(),
            name_span: self.function.name_span.clone(),
        }
    }

    fn check_block(&mut self, block: &HirBlock, reachable: bool) -> BlockDraftResult {
        let mut statements = Vec::with_capacity(block.statements.len());
        let mut can_continue = reachable;
        let mut breaks = false;
        for statement in &block.statements {
            let statement_reachable = reachable && can_continue;
            if reachable && !can_continue {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E2015,
                    "statement is unreachable",
                    Some(statement_span(statement).clone()),
                ));
            }
            let flow = self.check_statement(statement, statement_reachable);
            if reachable {
                can_continue = statement_reachable && flow.flow.falls_through;
                if statement_reachable {
                    breaks |= flow.flow.breaks;
                }
            }
            statements.push(flow.statement);
        }
        BlockDraftResult {
            block: BlockDraft {
                statements,
                span: block.span.clone(),
            },
            flow: Flow {
                falls_through: reachable && can_continue,
                breaks,
            },
        }
    }

    fn check_statement(&mut self, statement: &HirStmt, reachable: bool) -> StatementResult {
        match statement {
            HirStmt::Let {
                local,
                name,
                mutable,
                annotation,
                value,
                span,
            } => {
                let value = self.check_expression(value, reachable);
                let annotated = annotation.map(Ty::from_public);
                if let Some(annotation) = annotated {
                    self.expect_type(value.ty, annotation, &value.span, "`let` initializer");
                }
                let ty = annotated.unwrap_or(value.ty);
                if let Some(local) = local
                    && let Some(state) = self.local_mut(*local)
                {
                    state.ty = Some(ty);
                    state.mutable = *mutable;
                }
                let statement = StmtDraft::Let {
                    local: *local,
                    name: name.clone(),
                    mutable: *mutable,
                    ty,
                    value,
                    span: span.clone(),
                };
                StatementResult {
                    statement,
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Assign {
                target,
                target_span,
                value,
                span,
            } => {
                let value = self.check_expression(value, reachable);
                let (local, ty) = match target {
                    ValueRef::Local(local) => {
                        let state = self.local(*local).cloned();
                        match state {
                            Some(state) => {
                                if !state.mutable {
                                    self.diagnostics.push(Diagnostic::error(
                                        DiagnosticCode::E2008,
                                        format!(
                                            "cannot assign to immutable local `{}`",
                                            state.name
                                        ),
                                        Some(target_span.clone()),
                                    ));
                                }
                                (Some(*local), state.ty.unwrap_or(Ty::Error))
                            }
                            None => {
                                self.internal_error(
                                    "assignment target has no local binding",
                                    target_span,
                                );
                                (None, Ty::Error)
                            }
                        }
                    }
                    ValueRef::Function(_) | ValueRef::Builtin(_) => {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2008,
                            "assignment target is not a mutable local",
                            Some(target_span.clone()),
                        ));
                        (None, Ty::Error)
                    }
                };
                self.expect_type(value.ty, ty, &value.span, "assignment value");
                let statement = StmtDraft::Assign {
                    target: local,
                    target_span: target_span.clone(),
                    value,
                    span: span.clone(),
                };
                StatementResult {
                    statement,
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Return { value, span } => {
                let expected = self.return_type();
                let checked = value
                    .as_ref()
                    .map(|value| self.check_expression(value, reachable));
                match &checked {
                    Some(value) => {
                        self.expect_type(value.ty, expected, &value.span, "return value")
                    }
                    None if expected != Ty::Unit => {
                        self.diagnostics.push(type_mismatch(
                            expected,
                            Ty::Unit,
                            span.clone(),
                            "`return` without a value in a non-Unit function",
                        ));
                    }
                    None => {}
                }
                StatementResult {
                    statement: StmtDraft::Return {
                        value: checked,
                        span: span.clone(),
                    },
                    flow: Flow::TERMINATES,
                }
            }
            HirStmt::If {
                condition,
                then_block,
                else_branch,
                span,
            } => self.check_if(condition, then_block, else_branch.as_ref(), span, reachable),
            HirStmt::While {
                condition,
                body,
                span,
            } => self.check_while(condition, body, span, reachable),
            HirStmt::Break { span } => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2016,
                        "`break` is only valid inside a loop",
                        Some(span.clone()),
                    ));
                }
                StatementResult {
                    statement: StmtDraft::Break { span: span.clone() },
                    flow: Flow {
                        falls_through: false,
                        breaks: self.loop_depth > 0,
                    },
                }
            }
            HirStmt::Continue { span } => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2016,
                        "`continue` is only valid inside a loop",
                        Some(span.clone()),
                    ));
                }
                StatementResult {
                    statement: StmtDraft::Continue { span: span.clone() },
                    flow: Flow::TERMINATES,
                }
            }
            HirStmt::Expr { expr, span } => {
                let expr = self.check_expression(expr, reachable);
                if reachable
                    && !(matches!(&expr.kind, ExprKindDraft::Call { .. }) && expr.ty == Ty::Unit)
                {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2014,
                        "expression statement must be a call returning Unit",
                        Some(expr.span.clone()),
                    ));
                }
                StatementResult {
                    statement: StmtDraft::Expr {
                        expr,
                        span: span.clone(),
                    },
                    flow: Flow::FALLS_THROUGH,
                }
            }
            HirStmt::Invalid { span } => {
                self.internal_error("invalid HIR statement reached type checking", span);
                StatementResult {
                    statement: StmtDraft::Invalid { span: span.clone() },
                    flow: Flow::FALLS_THROUGH,
                }
            }
        }
    }

    fn check_if(
        &mut self,
        condition: &HirExpr,
        then_block: &HirBlock,
        else_branch: Option<&scatto_hir::ElseBranch>,
        span: &Span,
        reachable: bool,
    ) -> StatementResult {
        let constant = constant_bool(condition);
        let checked_condition = self.check_expression(condition, reachable);
        self.expect_condition(checked_condition.ty, &checked_condition.span, "`if`");
        let then_reachable = reachable && constant != Some(false);
        if reachable && constant == Some(false) {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2015,
                "branch is unreachable because the condition is always false",
                Some(then_block.span.clone()),
            ));
        }
        let then_result = self.check_block(then_block, then_reachable);
        let else_result = else_branch.map(|branch| {
            let branch_reachable = reachable && constant != Some(true);
            match branch {
                scatto_hir::ElseBranch::Block(block) => {
                    if reachable && constant == Some(true) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2015,
                            "branch is unreachable because the condition is always true",
                            Some(block.span.clone()),
                        ));
                    }
                    let result = self.check_block(block, branch_reachable);
                    (ElseDraft::Block(result.block), result.flow)
                }
                scatto_hir::ElseBranch::If(statement) => {
                    if reachable && constant == Some(true) {
                        self.diagnostics.push(Diagnostic::error(
                            DiagnosticCode::E2015,
                            "branch is unreachable because the condition is always true",
                            Some(statement_span(statement).clone()),
                        ));
                    }
                    let result = self.check_statement(statement, branch_reachable);
                    (ElseDraft::If(Box::new(result.statement)), result.flow)
                }
            }
        });
        let (else_branch, else_flow) = match else_result {
            Some((branch, flow)) => (Some(branch), flow),
            None => (None, Flow::FALLS_THROUGH),
        };
        let selected_flow = match constant {
            Some(true) => then_result.flow,
            Some(false) => else_flow,
            None => Flow {
                falls_through: then_result.flow.falls_through || else_flow.falls_through,
                breaks: then_result.flow.breaks || else_flow.breaks,
            },
        };
        StatementResult {
            statement: StmtDraft::If {
                condition: checked_condition,
                then_block: then_result.block,
                else_branch,
                span: span.clone(),
            },
            flow: Flow {
                falls_through: reachable && selected_flow.falls_through,
                breaks: reachable && selected_flow.breaks,
            },
        }
    }

    fn check_while(
        &mut self,
        condition: &HirExpr,
        body: &HirBlock,
        span: &Span,
        reachable: bool,
    ) -> StatementResult {
        let constant = constant_bool(condition);
        let condition = self.check_expression(condition, reachable);
        self.expect_condition(condition.ty, &condition.span, "`while`");
        if reachable && constant == Some(false) {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E2015,
                "loop body is unreachable because the condition is always false",
                Some(body.span.clone()),
            ));
        }
        self.loop_depth += 1;
        let body_result = self.check_block(body, reachable && constant != Some(false));
        self.loop_depth -= 1;
        let falls_through = if !reachable {
            false
        } else if constant == Some(true) {
            body_result.flow.breaks
        } else {
            true
        };
        StatementResult {
            statement: StmtDraft::While {
                condition,
                body: body_result.block,
                can_fall_through: falls_through,
                span: span.clone(),
            },
            flow: Flow {
                falls_through,
                breaks: false,
            },
        }
    }

    fn check_expression(&mut self, expression: &HirExpr, reachable: bool) -> ExprDraft {
        let span = expression.span.clone();
        let kind = match &expression.kind {
            HirExprKind::Unit => ExprKindDraft::Unit,
            HirExprKind::Bool(value) => ExprKindDraft::Bool(*value),
            HirExprKind::Int(text) => match parse_int_literal(text) {
                Some(value) => ExprKindDraft::Int(value),
                None => {
                    self.diagnostics.push(Diagnostic::error(
                        DiagnosticCode::E2004,
                        format!("integer literal `{text}` is outside the Int range"),
                        Some(span.clone()),
                    ));
                    ExprKindDraft::Invalid
                }
            },
            HirExprKind::Path(ValueRef::Local(local)) => {
                let ty = self.use_local(*local, &span);
                ExprKindDraft::Local(*local, ty)
            }
            HirExprKind::Path(ValueRef::Function(_) | ValueRef::Builtin(_)) => {
                self.diagnostics.push(Diagnostic::error(
                    DiagnosticCode::E0003,
                    "first-class function values are not available in M1",
                    Some(span.clone()),
                ));
                ExprKindDraft::Invalid
            }
            HirExprKind::Group(inner) => {
                ExprKindDraft::Group(Box::new(self.check_expression(inner, reachable)))
            }
            HirExprKind::Call { target, arguments } => {
                self.check_call(target, arguments, reachable, &span)
            }
            HirExprKind::Unary(UnaryOp::Negate, operand) if is_min_int_literal(operand) => {
                ExprKindDraft::Int(i64::MIN)
            }
            HirExprKind::Unary(operator, operand) => {
                let operand = self.check_expression(operand, reachable);
                let expected = match operator {
                    UnaryOp::Negate => Ty::Int,
                    UnaryOp::Not => Ty::Bool,
                };
                self.expect_type(operand.ty, expected, &operand.span, "unary operand");
                ExprKindDraft::Unary(*operator, Box::new(operand))
            }
            HirExprKind::Binary(operator, left, right) => {
                let left_constant = constant_bool(left);
                let checked_left = self.check_expression(left, reachable);
                let right_reachable = reachable
                    && match operator {
                        BinaryOp::And => left_constant != Some(false),
                        BinaryOp::Or => left_constant != Some(true),
                        _ => true,
                    };
                let checked_right = self.check_expression(right, right_reachable);
                self.check_binary(*operator, checked_left, checked_right)
            }
            HirExprKind::Invalid => {
                self.internal_error("invalid HIR expression reached type checking", &span);
                ExprKindDraft::Invalid
            }
        };
        let ty = expression_type(&kind);
        ExprDraft { kind, ty, span }
    }

    fn check_call(
        &mut self,
        target: &Option<CallTarget>,
        arguments: &[HirExpr],
        reachable: bool,
        span: &Span,
    ) -> ExprKindDraft {
        let checked_arguments: Vec<_> = arguments
            .iter()
            .map(|argument| self.check_expression(argument, reachable))
            .collect();
        let Some(target) = target else {
            self.internal_error("checked call has no resolved target", span);
            return ExprKindDraft::Invalid;
        };
        let (parameter_types, return_type, effects, callee_span) = match target {
            CallTarget::Function(function) => {
                let Some(signature) = self.context.signatures.get(function).cloned() else {
                    self.internal_error("call target has no signature", span);
                    return ExprKindDraft::Invalid;
                };
                (
                    signature
                        .parameter_types
                        .into_iter()
                        .map(Ty::from_public)
                        .collect::<Vec<Ty>>(),
                    Ty::from_public(signature.return_type),
                    signature.effects,
                    Some(signature.name_span),
                )
            }
            CallTarget::Builtin(function) => (
                function
                    .parameter_types()
                    .iter()
                    .copied()
                    .map(Ty::from_public)
                    .collect::<Vec<Ty>>(),
                Ty::from_public(function.return_type()),
                function.effects().to_vec(),
                None,
            ),
        };
        if checked_arguments.len() != parameter_types.len() {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2006,
                format!(
                    "call expects {} argument{}, found {}",
                    parameter_types.len(),
                    if parameter_types.len() == 1 { "" } else { "s" },
                    checked_arguments.len()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some(parameter_types.len().to_string());
            diagnostic.actual = Some(checked_arguments.len().to_string());
            self.diagnostics.push(diagnostic);
        }
        for (argument, expected) in checked_arguments
            .iter()
            .zip(parameter_types.iter().copied())
        {
            self.expect_type(argument.ty, expected, &argument.span, "call argument");
        }

        if reachable {
            self.actual_effects.extend(effects.iter().copied());
            for effect in effects {
                if !self.declared_effects.contains(&effect) {
                    let mut diagnostic = Diagnostic::error(
                        DiagnosticCode::E3001,
                        format!(
                            "call requires effect `{}` which is absent from the function contract",
                            effect_name(effect)
                        ),
                        Some(span.clone()),
                    );
                    diagnostic.expected = Some(format!("effects [{}]", effect_name(effect)));
                    diagnostic.actual = Some(format!(
                        "effects [{}]",
                        self.declared_effects
                            .iter()
                            .map(|effect| effect_name(*effect))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    if let Some(callee_span) = &callee_span {
                        diagnostic.related.push(RelatedDiagnostic {
                            span: callee_span.clone(),
                            message: "called function declares this effect".to_owned(),
                        });
                    }
                    self.diagnostics.push(diagnostic);
                }
            }
        }
        ExprKindDraft::Call {
            target: *target,
            arguments: checked_arguments,
            return_type,
        }
    }

    fn check_binary(
        &mut self,
        operator: BinaryOp,
        left: ExprDraft,
        right: ExprDraft,
    ) -> ExprKindDraft {
        let expected = match operator {
            BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Remainder
            | BinaryOp::Less
            | BinaryOp::LessEqual
            | BinaryOp::Greater
            | BinaryOp::GreaterEqual => Ty::Int,
            BinaryOp::And | BinaryOp::Or => Ty::Bool,
            BinaryOp::Equal | BinaryOp::NotEqual => left.ty,
        };
        self.expect_type(left.ty, expected, &left.span, "left operand");
        if matches!(operator, BinaryOp::Equal | BinaryOp::NotEqual) {
            if left.ty != Ty::Error && right.ty != Ty::Error && left.ty != right.ty {
                self.diagnostics.push(type_mismatch(
                    left.ty,
                    right.ty,
                    right.span.clone(),
                    "equality operands must have the same type",
                ));
            }
        } else {
            self.expect_type(right.ty, expected, &right.span, "right operand");
        }
        ExprKindDraft::Binary(operator, Box::new(left), Box::new(right))
    }

    fn expect_type(&mut self, actual: Ty, expected: Ty, span: &Span, context: &str) {
        if actual != Ty::Error && expected != Ty::Error && actual != expected {
            self.diagnostics
                .push(type_mismatch(expected, actual, span.clone(), context));
        }
    }

    fn expect_condition(&mut self, actual: Ty, span: &Span, context: &str) {
        if actual != Ty::Bool && actual != Ty::Error {
            let mut diagnostic = Diagnostic::error(
                DiagnosticCode::E2003,
                format!(
                    "{context} condition must be `Bool`, found `{}`",
                    actual.name()
                ),
                Some(span.clone()),
            );
            diagnostic.expected = Some(Ty::Bool.name().to_owned());
            diagnostic.actual = Some(actual.name().to_owned());
            self.diagnostics.push(diagnostic);
        }
    }

    fn return_type(&self) -> Ty {
        self.context
            .signatures
            .get(&self.function.id)
            .map_or(Ty::Error, |signature| {
                Ty::from_public(signature.return_type)
            })
    }

    fn local(&self, id: LocalId) -> Option<&LocalState> {
        self.locals.get(id.as_u32() as usize)?.as_ref()
    }

    fn local_mut(&mut self, id: LocalId) -> Option<&mut LocalState> {
        self.locals.get_mut(id.as_u32() as usize)?.as_mut()
    }

    fn use_local(&mut self, id: LocalId, span: &Span) -> Ty {
        let ty = {
            let Some(local) = self.local_mut(id) else {
                self.internal_error("resolved local is absent from the local table", span);
                return Ty::Error;
            };
            local.used = true;
            local.ty
        };
        if let Some(ty) = ty {
            ty
        } else {
            self.diagnostics.push(Diagnostic::error(
                DiagnosticCode::E9001,
                "local read has no inferred type",
                Some(span.clone()),
            ));
            Ty::Error
        }
    }

    fn internal_error(&mut self, message: &str, span: &Span) {
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::E9001,
            message,
            Some(span.clone()),
        ));
    }
}

fn expression_type(kind: &ExprKindDraft) -> Ty {
    match kind {
        ExprKindDraft::Unit => Ty::Unit,
        ExprKindDraft::Bool(_) => Ty::Bool,
        ExprKindDraft::Int(_) => Ty::Int,
        ExprKindDraft::Local(_, ty) => *ty,
        ExprKindDraft::Group(inner) => inner.ty,
        ExprKindDraft::Call { return_type, .. } => *return_type,
        ExprKindDraft::Unary(UnaryOp::Negate, operand) => {
            if operand.ty == Ty::Int || operand.ty == Ty::Error {
                Ty::Int
            } else {
                Ty::Error
            }
        }
        ExprKindDraft::Unary(UnaryOp::Not, operand) => {
            if operand.ty == Ty::Bool || operand.ty == Ty::Error {
                Ty::Bool
            } else {
                Ty::Error
            }
        }
        ExprKindDraft::Binary(
            BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Remainder,
            left,
            right,
        ) => {
            if left.ty == Ty::Int && right.ty == Ty::Int {
                Ty::Int
            } else {
                Ty::Error
            }
        }
        ExprKindDraft::Binary(_, left, right) => {
            if left.ty == Ty::Error || right.ty == Ty::Error {
                Ty::Error
            } else {
                Ty::Bool
            }
        }
        ExprKindDraft::Invalid => Ty::Error,
    }
}

fn type_mismatch(expected: Ty, actual: Ty, span: Span, context: &str) -> Diagnostic {
    let mut diagnostic = Diagnostic::error(
        DiagnosticCode::E2001,
        format!(
            "type mismatch in {context}: expected `{}`, found `{}`",
            expected.name(),
            actual.name()
        ),
        Some(span),
    );
    diagnostic.expected = Some(expected.name().to_owned());
    diagnostic.actual = Some(actual.name().to_owned());
    diagnostic
}

fn parse_int_literal(text: &str) -> Option<i64> {
    let normalized = text.replace('_', "");
    normalized.parse::<i64>().ok()
}

fn is_min_int_literal(expression: &HirExpr) -> bool {
    matches!(
        &expression.kind,
        HirExprKind::Int(text) if text.replace('_', "") == "9223372036854775808"
    )
}

fn constant_bool(expression: &HirExpr) -> Option<bool> {
    match &expression.kind {
        HirExprKind::Bool(value) => Some(*value),
        HirExprKind::Group(inner) => constant_bool(inner),
        HirExprKind::Unary(UnaryOp::Not, operand) => constant_bool(operand).map(|value| !value),
        HirExprKind::Binary(BinaryOp::And, left, right) => match constant_bool(left)? {
            false => Some(false),
            true => constant_bool(right),
        },
        HirExprKind::Binary(BinaryOp::Or, left, right) => match constant_bool(left)? {
            true => Some(true),
            false => constant_bool(right),
        },
        HirExprKind::Binary(BinaryOp::Equal, left, right) => {
            Some(constant_bool(left)? == constant_bool(right)?)
        }
        HirExprKind::Binary(BinaryOp::NotEqual, left, right) => {
            Some(constant_bool(left)? != constant_bool(right)?)
        }
        _ => None,
    }
}

fn effect_name(effect: Effect) -> &'static str {
    match effect {
        Effect::Console => "Console",
    }
}

fn statement_span(statement: &HirStmt) -> &Span {
    match statement {
        HirStmt::Let { span, .. }
        | HirStmt::Assign { span, .. }
        | HirStmt::Return { span, .. }
        | HirStmt::If { span, .. }
        | HirStmt::While { span, .. }
        | HirStmt::Break { span }
        | HirStmt::Continue { span }
        | HirStmt::Expr { span, .. }
        | HirStmt::Invalid { span } => span,
    }
}

struct BlockDraftResult {
    block: BlockDraft,
    flow: Flow,
}

struct StatementResult {
    statement: StmtDraft,
    flow: Flow,
}

struct BlockDraft {
    statements: Vec<StmtDraft>,
    span: Span,
}

struct ExprDraft {
    kind: ExprKindDraft,
    ty: Ty,
    span: Span,
}

enum ExprKindDraft {
    Unit,
    Bool(bool),
    Int(i64),
    Local(LocalId, Ty),
    Group(Box<ExprDraft>),
    Call {
        target: CallTarget,
        arguments: Vec<ExprDraft>,
        return_type: Ty,
    },
    Unary(UnaryOp, Box<ExprDraft>),
    Binary(BinaryOp, Box<ExprDraft>, Box<ExprDraft>),
    Invalid,
}

enum StmtDraft {
    Let {
        local: Option<LocalId>,
        name: Option<String>,
        mutable: bool,
        ty: Ty,
        value: ExprDraft,
        span: Span,
    },
    Assign {
        target: Option<LocalId>,
        target_span: Span,
        value: ExprDraft,
        span: Span,
    },
    Return {
        value: Option<ExprDraft>,
        span: Span,
    },
    If {
        condition: ExprDraft,
        then_block: BlockDraft,
        else_branch: Option<ElseDraft>,
        span: Span,
    },
    While {
        condition: ExprDraft,
        body: BlockDraft,
        can_fall_through: bool,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Expr {
        expr: ExprDraft,
        span: Span,
    },
    Invalid {
        span: Span,
    },
}

enum ElseDraft {
    Block(BlockDraft),
    If(Box<StmtDraft>),
}

struct CheckedLocalDraft {
    id: LocalId,
    name: String,
    ty: Ty,
    mutable: bool,
    kind: LocalKind,
    span: Span,
    used: bool,
}

struct FunctionDraft {
    id: FunctionId,
    name: String,
    visibility: Visibility,
    return_type: Ty,
    effects: Vec<Effect>,
    actual_effects: Vec<Effect>,
    locals: Vec<CheckedLocalDraft>,
    body: BlockDraft,
    span: Span,
    name_span: Span,
}

struct ModuleDraft {
    id: ModuleId,
    source_path: String,
    path: scatto_hir::ModulePath,
    functions: Vec<FunctionDraft>,
}

struct ProgramDraft {
    modules: Vec<ModuleDraft>,
}

impl ProgramDraft {
    fn into_public(self) -> Result<CheckedProgram, Span> {
        let mut modules = Vec::with_capacity(self.modules.len());
        for module in self.modules {
            let mut functions = Vec::with_capacity(module.functions.len());
            for function in module.functions {
                functions.push(function.into_public()?);
            }
            modules.push(CheckedModule {
                id: module.id,
                source_path: module.source_path,
                path: module.path,
                functions,
            });
        }
        Ok(CheckedProgram { modules })
    }
}

impl FunctionDraft {
    fn into_public(self) -> Result<CheckedFunction, Span> {
        let mut locals = Vec::with_capacity(self.locals.len());
        let mut parameters = Vec::new();
        for local in self.locals {
            let Some(ty) = local.ty.public() else {
                return Err(local.span.clone());
            };
            if local.kind == LocalKind::Parameter {
                parameters.push(CheckedParameter {
                    local: local.id,
                    name: local.name.clone(),
                    ty,
                    span: local.span.clone(),
                });
            }
            locals.push(CheckedLocal {
                id: local.id,
                name: local.name,
                ty,
                mutable: local.mutable,
                kind: local.kind,
                span: local.span,
                used: local.used,
            });
        }
        let Some(return_type) = self.return_type.public() else {
            return Err(self.name_span);
        };
        Ok(CheckedFunction {
            id: self.id,
            name: self.name,
            visibility: self.visibility,
            signature: CheckedSignature {
                parameters,
                return_type,
                effects: self.effects,
            },
            actual_effects: self.actual_effects,
            locals,
            body: self.body.into_public()?,
            span: self.span,
            name_span: self.name_span,
        })
    }
}

impl BlockDraft {
    fn into_public(self) -> Result<CheckedBlock, Span> {
        let mut statements = Vec::with_capacity(self.statements.len());
        for statement in self.statements {
            statements.push(statement.into_public()?);
        }
        Ok(CheckedBlock {
            statements,
            span: self.span,
        })
    }
}

impl ExprDraft {
    fn into_public(self) -> Result<CheckedExpr, Span> {
        let Some(ty) = self.ty.public() else {
            return Err(self.span);
        };
        let kind = match self.kind {
            ExprKindDraft::Unit => CheckedExprKind::Unit,
            ExprKindDraft::Bool(value) => CheckedExprKind::Bool(value),
            ExprKindDraft::Int(value) => CheckedExprKind::Int(value),
            ExprKindDraft::Local(local, _) => CheckedExprKind::Local(local),
            ExprKindDraft::Group(inner) => CheckedExprKind::Group(Box::new(inner.into_public()?)),
            ExprKindDraft::Call {
                target, arguments, ..
            } => CheckedExprKind::Call {
                target,
                arguments: arguments
                    .into_iter()
                    .map(ExprDraft::into_public)
                    .collect::<Result<_, _>>()?,
            },
            ExprKindDraft::Unary(operator, operand) => {
                CheckedExprKind::Unary(operator, Box::new(operand.into_public()?))
            }
            ExprKindDraft::Binary(operator, left, right) => CheckedExprKind::Binary(
                operator,
                Box::new(left.into_public()?),
                Box::new(right.into_public()?),
            ),
            ExprKindDraft::Invalid => return Err(self.span),
        };
        Ok(CheckedExpr {
            kind,
            ty,
            span: self.span,
        })
    }
}

impl StmtDraft {
    fn into_public(self) -> Result<CheckedStmt, Span> {
        match self {
            StmtDraft::Let {
                local,
                name,
                mutable,
                ty,
                value,
                span,
            } => {
                let Some(ty) = ty.public() else {
                    return Err(span);
                };
                Ok(CheckedStmt::Let {
                    local,
                    name,
                    mutable,
                    ty,
                    value: value.into_public()?,
                    span,
                })
            }
            StmtDraft::Assign {
                target,
                target_span,
                value,
                span,
            } => {
                let Some(target) = target else {
                    return Err(target_span);
                };
                Ok(CheckedStmt::Assign {
                    target,
                    target_span,
                    value: value.into_public()?,
                    span,
                })
            }
            StmtDraft::Return { value, span } => Ok(CheckedStmt::Return {
                value: value.map(ExprDraft::into_public).transpose()?,
                span,
            }),
            StmtDraft::If {
                condition,
                then_block,
                else_branch,
                span,
            } => Ok(CheckedStmt::If {
                condition: condition.into_public()?,
                then_block: then_block.into_public()?,
                else_branch: else_branch.map(ElseDraft::into_public).transpose()?,
                span,
            }),
            StmtDraft::While {
                condition,
                body,
                can_fall_through,
                span,
            } => Ok(CheckedStmt::While {
                condition: condition.into_public()?,
                body: body.into_public()?,
                can_fall_through,
                span,
            }),
            StmtDraft::Break { span } => Ok(CheckedStmt::Break { span }),
            StmtDraft::Continue { span } => Ok(CheckedStmt::Continue { span }),
            StmtDraft::Expr { expr, span } => Ok(CheckedStmt::Expr {
                expr: expr.into_public()?,
                span,
            }),
            StmtDraft::Invalid { span } => Err(span),
        }
    }
}

impl ElseDraft {
    fn into_public(self) -> Result<CheckedElseBranch, Span> {
        match self {
            Self::Block(block) => Ok(CheckedElseBranch::Block(block.into_public()?)),
            Self::If(statement) => Ok(CheckedElseBranch::If(Box::new(statement.into_public()?))),
        }
    }
}
