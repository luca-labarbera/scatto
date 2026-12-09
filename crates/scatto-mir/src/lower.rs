use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use scatto_hir::{
    BinaryOp as HirBinaryOp, BuiltinFunction, CallTarget, Constructor, FunctionId as HirFunctionId,
    HirTypeDecl, RefinementOp, Span, Type, UnaryOp as HirUnaryOp,
};
use scatto_types::{
    CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFunction, CheckedMatchArm, CheckedPattern,
    CheckedPatternKind, CheckedProgram, CheckedStmt, ElseBranch,
};

use crate::model::{
    BinaryOp, Block, BlockId, Constant, Function, FunctionId, HttpBodyMode, HttpServerValueOp,
    Inst, JsonBuildOperation, Local, LocalId, LocalKind, NumericOp, Program, Signature,
    TaskCombinator, Terminator, TextDecodeMode, TrapCode, UnaryOp, ValueId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LowerError {
    InvalidCheckedAst { message: String, span: Option<Span> },
    InvalidAsyncFrame(String),
}

impl fmt::Display for LowerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCheckedAst { message, span } => match span {
                Some(span) => write!(
                    formatter,
                    "invalid checked AST at {}:{}..{}: {message}",
                    span.path(),
                    span.start_byte(),
                    span.end_byte()
                ),
                None => write!(formatter, "invalid checked AST: {message}"),
            },
            Self::InvalidAsyncFrame(message) => {
                write!(formatter, "invalid async frame: {message}")
            }
        }
    }
}

impl Error for LowerError {}

pub fn lower(program: &CheckedProgram) -> Result<Program, LowerError> {
    lower_parts_with_condition_branches(
        &program.modules,
        program.types.clone(),
        program.type_declarations.clone(),
        condition_branches_enabled(),
    )
}

/// Lower a checked program while reusing its owned type table and declarations.
///
/// Production build paths should prefer this when the checked program is no
/// longer needed after lowering. The borrowed [`lower`] API remains available
/// for callers that retain or reuse the checked program.
pub fn lower_owned(program: CheckedProgram) -> Result<Program, LowerError> {
    let CheckedProgram {
        modules,
        types,
        type_declarations,
    } = program;
    lower_parts_with_condition_branches(
        &modules,
        types,
        type_declarations,
        condition_branches_enabled(),
    )
}

fn condition_branches_enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0" | "off" | "false"))
}

fn condition_branches_enabled() -> bool {
    condition_branches_enabled_from(std::env::var("SCATTO_OPT_CONDITION").ok().as_deref())
}

fn lower_parts_with_condition_branches(
    modules: &[scatto_types::CheckedModule],
    mut types: scatto_hir::TypeTable,
    type_declarations: Vec<HirTypeDecl>,
    condition_branches: bool,
) -> Result<Program, LowerError> {
    let mut function_ids = BTreeMap::new();
    let mut next_function = 0_u32;
    for module in modules {
        for function in &module.functions {
            function_ids.insert(function.id, FunctionId::new(next_function));
            next_function += 1;
        }
    }
    let declarations = type_declarations
        .iter()
        .map(|declaration| (declaration.id, declaration))
        .collect::<BTreeMap<_, _>>();
    let async_functions = modules
        .iter()
        .flat_map(|module| module.functions.iter())
        .filter(|function| function.signature.is_async)
        .map(|function| function.id)
        .collect::<std::collections::BTreeSet<_>>();
    let mut functions = Vec::with_capacity(function_ids.len());
    for module in modules {
        let module_path = module.path.to_string();
        for function in &module.functions {
            let lowerer = FunctionLowerer::new(
                function,
                &module.source_path,
                &module_path,
                &function_ids,
                &async_functions,
                &mut types,
                &declarations,
                LowerConfig { condition_branches },
            );
            functions.push(lowerer.lower()?);
        }
    }
    let mut frame_payloads = BTreeMap::new();
    for function in functions.iter().filter(|function| function.is_async) {
        let mut fields = vec![function.signature.return_type];
        fields.extend(function.signature.parameters.iter().copied());
        frame_payloads.insert(function.id, types.tuple(fields));
    }
    drop(declarations);
    let mut program = Program {
        types,
        type_declarations,
        functions,
    };
    let layouts =
        crate::layout::Layouts::with_extra_roots(&program, frame_payloads.values().copied())
            .map_err(|error| LowerError::InvalidAsyncFrame(error.to_string()))?;
    for function in &mut program.functions {
        if !function.is_async {
            continue;
        }
        let payload = frame_payloads
            .get(&function.id)
            .copied()
            .ok_or_else(|| LowerError::InvalidAsyncFrame("payload type is missing".to_owned()))?;
        let frame = crate::frame::describe(function, payload, &layouts)
            .map_err(|error| LowerError::InvalidAsyncFrame(error.to_string()))?;
        function.async_frame = Some(frame);
    }
    Ok(program)
}

struct FunctionLowerer<'a> {
    checked: &'a CheckedFunction,
    source_path: &'a str,
    module_path: &'a str,
    function_ids: &'a BTreeMap<HirFunctionId, FunctionId>,
    async_functions: &'a std::collections::BTreeSet<HirFunctionId>,
    types: &'a mut scatto_hir::TypeTable,
    declarations: &'a BTreeMap<scatto_hir::NominalTypeId, &'a HirTypeDecl>,
    condition_branches: bool,
    locals: Vec<Local>,
    params: Vec<LocalId>,
    blocks: Vec<BlockDraft>,
    current: Option<BlockId>,
    next_value: u32,
    loops: Vec<LoopTargets>,
    using_scopes: Vec<Vec<LocalId>>,
}

#[derive(Debug, Clone, Copy)]
struct LowerConfig {
    condition_branches: bool,
}

#[derive(Debug, Clone, Copy)]
struct LoopTargets {
    break_to: BlockId,
    continue_to: BlockId,
    using_depth: usize,
}

#[derive(Debug, Clone, Copy)]
struct PatternSubject {
    local: LocalId,
    ty: Type,
}

#[derive(Debug, Clone, Copy)]
struct PatternTargets {
    success: BlockId,
    failure: BlockId,
}

struct BlockDraft {
    id: BlockId,
    instructions: Vec<Inst>,
    terminator: Option<Terminator>,
}

impl<'a> FunctionLowerer<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        checked: &'a CheckedFunction,
        source_path: &'a str,
        module_path: &'a str,
        function_ids: &'a BTreeMap<HirFunctionId, FunctionId>,
        async_functions: &'a std::collections::BTreeSet<HirFunctionId>,
        types: &'a mut scatto_hir::TypeTable,
        declarations: &'a BTreeMap<scatto_hir::NominalTypeId, &'a HirTypeDecl>,
        config: LowerConfig,
    ) -> Self {
        let locals = checked
            .locals
            .iter()
            .map(|local| Local {
                id: LocalId::new(local.id.as_u32()),
                name: Some(local.name.clone()),
                ty: local.ty,
                kind: match local.kind {
                    scatto_hir::LocalKind::Parameter => LocalKind::Parameter,
                    scatto_hir::LocalKind::Let => LocalKind::Let,
                    scatto_hir::LocalKind::Using => LocalKind::Using,
                },
            })
            .collect();
        let params = checked
            .signature
            .parameters
            .iter()
            .map(|parameter| LocalId::new(parameter.local.as_u32()))
            .collect();
        Self {
            checked,
            source_path,
            module_path,
            function_ids,
            async_functions,
            types,
            declarations,
            condition_branches: config.condition_branches,
            locals,
            params,
            blocks: Vec::new(),
            current: None,
            next_value: 0,
            loops: Vec::new(),
            using_scopes: Vec::new(),
        }
    }

    fn lower(mut self) -> Result<Function, LowerError> {
        for (index, local) in self.locals.iter().enumerate() {
            if local.id.as_u32() as usize != index {
                return Err(self.invalid("checked local IDs are not contiguous", None));
            }
        }
        for param in &self.params {
            if param.as_u32() as usize >= self.locals.len() {
                return Err(self.invalid("parameter references a missing local", None));
            }
        }

        let entry = self.new_block();
        self.current = Some(entry);
        self.lower_block(&self.checked.body)?;
        if let Some(current) = self.current {
            if self.checked.signature.return_type == Type::Unit {
                self.terminate_in(current, Terminator::Return(None))?;
            } else {
                return Err(self.invalid(
                    "non-Unit checked function reaches lowering without a return",
                    Some(self.checked.name_span.clone()),
                ));
            }
        }

        let id = *self.function_ids.get(&self.checked.id).ok_or_else(|| {
            self.invalid(
                "checked function has no MIR function ID",
                Some(self.checked.name_span.clone()),
            )
        })?;
        let name_span = self.checked.name_span.clone();
        let drafts = std::mem::take(&mut self.blocks);
        let mut blocks = Vec::with_capacity(drafts.len());
        for block in drafts {
            let Some(terminator) = block.terminator else {
                return Err(self.invalid("MIR block has no terminator", Some(name_span.clone())));
            };
            blocks.push(Block {
                id: block.id,
                instructions: block.instructions,
                terminator,
            });
        }
        Ok(Function {
            id,
            source_path: self.source_path.to_owned(),
            module_path: self.module_path.to_owned(),
            name: self.checked.name.clone(),
            is_async: self.checked.signature.is_async,
            async_frame: None,
            signature: Signature {
                parameters: self
                    .checked
                    .signature
                    .parameters
                    .iter()
                    .map(|parameter| parameter.ty)
                    .collect(),
                return_type: self.checked.signature.return_type,
            },
            params: self.params,
            locals: self.locals,
            entry,
            blocks,
        })
    }

    fn lower_block(&mut self, block: &CheckedBlock) -> Result<bool, LowerError> {
        self.using_scopes.push(Vec::new());
        for statement in &block.statements {
            if self.current.is_none() {
                self.using_scopes.pop();
                return Err(self.invalid(
                    "checked AST contains a statement after a terminator",
                    Some(block.span.clone()),
                ));
            }
            self.lower_statement(statement)?;
        }
        if self.current.is_some() {
            self.emit_cleanup_from_scope(self.using_scopes.len().saturating_sub(1))?;
        }
        self.using_scopes.pop();
        Ok(self.current.is_some())
    }

    fn lower_statement(&mut self, statement: &CheckedStmt) -> Result<(), LowerError> {
        match statement {
            CheckedStmt::Using {
                local: Some(local),
                value,
                ..
            } => {
                let value = self.lower_expression(value)?;
                let local = LocalId::new(local.as_u32());
                self.emit(Inst::StoreLocal { local, value })?;
                let Some(scope) = self.using_scopes.last_mut() else {
                    return Err(self.invalid("using binding has no lexical scope", None));
                };
                scope.push(local);
                Ok(())
            }
            CheckedStmt::Using { local: None, .. } => {
                Err(self.invalid("using binding has no checked local", None))
            }
            CheckedStmt::Let { local, value, .. } => {
                let value = self.lower_expression(value)?;
                if let Some(local) = local {
                    self.emit(Inst::StoreLocal {
                        local: LocalId::new(local.as_u32()),
                        value,
                    })?;
                }
                Ok(())
            }
            CheckedStmt::Assign { target, value, .. } => {
                let value = self.lower_expression(value)?;
                self.emit(Inst::StoreLocal {
                    local: LocalId::new(target.as_u32()),
                    value,
                })
            }
            CheckedStmt::Return { value, span } => {
                let value = value
                    .as_ref()
                    .map(|value| self.lower_expression(value))
                    .transpose()?;
                self.emit_cleanup_from(0)?;
                let current = self.current_or_error(span)?;
                self.terminate_in(current, Terminator::Return(value))
            }
            CheckedStmt::If {
                condition,
                then_block,
                else_branch,
                span,
            } => self.lower_if(condition, then_block, else_branch.as_ref(), span),
            CheckedStmt::While {
                condition,
                body,
                can_fall_through,
                span,
            } => self.lower_while(condition, body, *can_fall_through, span),
            CheckedStmt::ForEach {
                local,
                iterable,
                integer_range,
                element,
                can_advance,
                body,
                span,
            } => self.lower_for_each(
                *local,
                iterable,
                *integer_range,
                *element,
                *can_advance,
                body,
                span,
            ),
            CheckedStmt::Break { span } => {
                let target = self
                    .loops
                    .last()
                    .map(|targets| (targets.break_to, targets.using_depth))
                    .ok_or_else(|| {
                        self.invalid("break reached lowering outside a loop", Some(span.clone()))
                    })?;
                self.emit_cleanup_from(target.1)?;
                let current = self.current_or_error(span)?;
                self.terminate_in(current, Terminator::Goto(target.0))
            }
            CheckedStmt::Continue { span } => {
                let target = self
                    .loops
                    .last()
                    .map(|targets| (targets.continue_to, targets.using_depth))
                    .ok_or_else(|| {
                        self.invalid(
                            "continue reached lowering outside a loop",
                            Some(span.clone()),
                        )
                    })?;
                self.emit_cleanup_from(target.1)?;
                let current = self.current_or_error(span)?;
                self.terminate_in(current, Terminator::Goto(target.0))
            }
            CheckedStmt::Expr { expr, .. } => {
                self.lower_expression(expr)?;
                Ok(())
            }
        }
    }

    fn lower_if(
        &mut self,
        condition: &CheckedExpr,
        then_block: &CheckedBlock,
        else_branch: Option<&ElseBranch>,
        span: &Span,
    ) -> Result<(), LowerError> {
        let then_id = self.new_block();
        let else_id = self.new_block();
        self.lower_condition(condition, then_id, else_id)?;

        self.switch_to(then_id);
        let then_falls = self.lower_block(then_block)?;
        let then_end = self.current;

        self.switch_to(else_id);
        let else_falls = match else_branch {
            Some(ElseBranch::Block(block)) => self.lower_block(block)?,
            Some(ElseBranch::If(statement)) => {
                self.lower_statement(statement)?;
                self.current.is_some()
            }
            None => true,
        };
        let else_end = self.current;

        if then_falls || else_falls {
            let join = self.new_block();
            if then_falls {
                let Some(end) = then_end else {
                    return Err(self.invalid(
                        "falling then branch has no current block",
                        Some(span.clone()),
                    ));
                };
                self.terminate_in(end, Terminator::Goto(join))?;
            }
            if else_falls {
                let Some(end) = else_end else {
                    return Err(self.invalid(
                        "falling else branch has no current block",
                        Some(span.clone()),
                    ));
                };
                self.terminate_in(end, Terminator::Goto(join))?;
            }
            self.switch_to(join);
        } else {
            self.current = None;
        }
        Ok(())
    }

    /// Lowers a condition directly into control flow, keeping short-circuit
    /// operators out of Bool temporaries when their value is only used to
    /// select a successor block.
    fn lower_condition(
        &mut self,
        condition: &CheckedExpr,
        then_block: BlockId,
        else_block: BlockId,
    ) -> Result<(), LowerError> {
        if !self.condition_branches {
            let value = self.lower_expression(condition)?;
            let branch_block = self.current_or_error(&condition.span)?;
            return self.terminate_in(
                branch_block,
                Terminator::Branch {
                    condition: value,
                    then_block,
                    else_block,
                },
            );
        }

        if let CheckedExprKind::Binary(
            operator @ (HirBinaryOp::And | HirBinaryOp::Or),
            left,
            right,
        ) = &condition.kind
        {
            let right_block = self.new_block();
            let (left_then, left_else) = match operator {
                HirBinaryOp::And => (right_block, else_block),
                HirBinaryOp::Or => (then_block, right_block),
                _ => unreachable!("matched logical short-circuit operator"),
            };
            self.lower_condition(left, left_then, left_else)?;
            self.switch_to(right_block);
            return self.lower_condition(right, then_block, else_block);
        }

        let value = self.lower_expression(condition)?;
        let branch_block = self.current_or_error(&condition.span)?;
        self.terminate_in(
            branch_block,
            Terminator::Branch {
                condition: value,
                then_block,
                else_block,
            },
        )
    }

    fn lower_while(
        &mut self,
        condition: &CheckedExpr,
        body: &CheckedBlock,
        can_fall_through: bool,
        span: &Span,
    ) -> Result<(), LowerError> {
        let header = self.new_block();
        let cleanup = self.active_using_locals();
        let checkpoint = self.checked.signature.is_async.then(|| self.new_block());
        let body_id = self.new_block();
        let exit = self.new_block();
        let current = self.current_or_error(span)?;
        let continue_to = checkpoint.unwrap_or(header);
        self.terminate_in(current, Terminator::Goto(continue_to))?;

        if let Some(checkpoint) = checkpoint {
            self.switch_to(checkpoint);
            self.terminate_in(
                checkpoint,
                Terminator::Checkpoint {
                    next: header,
                    cleanup,
                },
            )?;
        }

        self.switch_to(header);
        self.lower_condition(condition, body_id, exit)?;

        self.switch_to(body_id);
        let using_depth = self.active_using_len();
        self.loops.push(LoopTargets {
            break_to: exit,
            continue_to,
            using_depth,
        });
        let body_falls = self.lower_block(body)?;
        self.loops.pop();
        if body_falls {
            let Some(end) = self.current else {
                return Err(
                    self.invalid("falling loop body has no current block", Some(span.clone()))
                );
            };
            self.terminate_in(end, Terminator::Goto(continue_to))?;
        }

        self.switch_to(exit);
        if can_fall_through {
            self.current = Some(exit);
        } else {
            self.terminate_in(exit, Terminator::Trap(TrapCode::InternalUnreachable))?;
            self.current = None;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_for_each(
        &mut self,
        local: scatto_hir::LocalId,
        iterable: &CheckedExpr,
        integer_range: bool,
        element: Type,
        can_advance: bool,
        body: &CheckedBlock,
        span: &Span,
    ) -> Result<(), LowerError> {
        let is_map = matches!(self.types.kind(iterable.ty), scatto_hir::TypeKind::Map(..));
        let (collection, index, end) = if integer_range {
            let CheckedExprKind::Tuple(bounds) = &iterable.kind else {
                return Err(self.invalid("integer range has no checked bounds", Some(span.clone())));
            };
            let [start, end] = bounds.as_slice() else {
                return Err(
                    self.invalid("integer range does not have two bounds", Some(span.clone()))
                );
            };
            let start = self.lower_expression(start)?;
            let index = self.store_temporary(Type::Int, start)?;
            let end = self.lower_expression(end)?;
            (None, index, self.store_temporary(Type::Int, end)?)
        } else {
            let value = self.lower_expression(iterable)?;
            let collection = self.store_temporary(iterable.ty, value)?;
            let length = self.new_value();
            self.emit_value(if is_map {
                Inst::MapLen {
                    result: length,
                    map: value,
                }
            } else {
                Inst::ArrayLen {
                    result: length,
                    array: value,
                }
            })?;
            let end = self.store_temporary(Type::Int, length)?;
            let zero = self.new_value();
            self.emit_value(Inst::Const {
                result: zero,
                value: Constant::Integer {
                    value: 0,
                    ty: Type::Int,
                },
            })?;
            (
                Some(collection),
                self.store_temporary(Type::Int, zero)?,
                end,
            )
        };

        let header = self.new_block();
        let cleanup = self.active_using_locals();
        let checkpoint = self.checked.signature.is_async.then(|| self.new_block());
        let body_id = self.new_block();
        let increment = can_advance.then(|| self.new_block());
        let exit = self.new_block();
        let current = self.current_or_error(span)?;
        let continue_to = increment.unwrap_or(exit);
        self.terminate_in(current, Terminator::Goto(checkpoint.unwrap_or(header)))?;

        if let Some(checkpoint) = checkpoint {
            self.switch_to(checkpoint);
            self.terminate_in(
                checkpoint,
                Terminator::Checkpoint {
                    next: header,
                    cleanup,
                },
            )?;
        }

        self.switch_to(header);
        let current_index = self.load_temporary(index)?;
        let end = self.load_temporary(end)?;
        let condition = self.new_value();
        self.emit_value(Inst::Binary {
            result: condition,
            operator: BinaryOp::Less,
            left: current_index,
            right: end,
        })?;
        let header_block = self.current_or_error(span)?;
        self.terminate_in(
            header_block,
            Terminator::Branch {
                condition,
                then_block: body_id,
                else_block: exit,
            },
        )?;

        self.switch_to(body_id);
        let current_index = self.load_temporary(index)?;
        let item = match collection {
            Some(collection) if is_map => {
                let map = self.load_temporary(collection)?;
                let result = self.new_value();
                self.emit_value(Inst::MapEntryAt {
                    result,
                    map,
                    index: current_index,
                    pair_type: element,
                })?
            }
            Some(collection) => {
                let array = self.load_temporary(collection)?;
                self.lower_array_item(array, current_index, element, span)?
            }
            None => current_index,
        };
        self.emit(Inst::StoreLocal {
            local: LocalId::new(local.as_u32()),
            value: item,
        })?;
        let using_depth = self.active_using_len();
        self.loops.push(LoopTargets {
            break_to: exit,
            continue_to,
            using_depth,
        });
        let body_falls = self.lower_block(body)?;
        self.loops.pop();
        if body_falls {
            let end = self.current_or_error(span)?;
            self.terminate_in(end, Terminator::Goto(continue_to))?;
        }

        if let Some(increment) = increment {
            self.switch_to(increment);
            let current_index = self.load_temporary(index)?;
            let one = self.new_value();
            self.emit_value(Inst::Const {
                result: one,
                value: Constant::Integer {
                    value: 1,
                    ty: Type::Int,
                },
            })?;
            let next_index = self.new_value();
            self.emit_value(Inst::Binary {
                result: next_index,
                operator: BinaryOp::Add,
                left: current_index,
                right: one,
            })?;
            self.emit(Inst::StoreLocal {
                local: index,
                value: next_index,
            })?;
            let increment_block = self.current_or_error(span)?;
            self.terminate_in(
                increment_block,
                Terminator::Goto(checkpoint.unwrap_or(header)),
            )?;
        }

        self.switch_to(exit);
        self.current = Some(exit);
        Ok(())
    }

    fn lower_array_item(
        &mut self,
        array: ValueId,
        index: ValueId,
        element: Type,
        span: &Span,
    ) -> Result<ValueId, LowerError> {
        let option_type = self.types.option_type(element).ok_or_else(|| {
            self.invalid(
                "array iteration option type is not registered",
                Some(span.clone()),
            )
        })?;
        let result = self.new_value();
        let option = self.emit_value(Inst::ArrayGet {
            result,
            array,
            index,
        })?;
        let option_local = self.store_temporary(option_type, option)?;
        let option = self.load_temporary(option_local)?;
        let result = self.new_value();
        self.emit_value(Inst::ExtractVariant {
            result,
            base: option,
            tag: 1,
            index: 0,
        })
    }

    fn lower_array_contains(
        &mut self,
        array: ValueId,
        array_type: Type,
        needle: ValueId,
        element: Type,
        span: &Span,
    ) -> Result<ValueId, LowerError> {
        let option_type = self.types.option_type(element).ok_or_else(|| {
            self.invalid(
                "array.contains option type is not registered",
                Some(span.clone()),
            )
        })?;
        let length = self.new_value();
        self.emit_value(Inst::ArrayLen {
            result: length,
            array,
        })?;
        let array = self.store_temporary(array_type, array)?;
        let needle = self.store_temporary(element, needle)?;
        let length = self.store_temporary(Type::Int, length)?;
        let zero = self.new_value();
        self.emit_value(Inst::Const {
            result: zero,
            value: Constant::Integer {
                value: 0,
                ty: Type::Int,
            },
        })?;
        let index = self.store_temporary(Type::Int, zero)?;
        let matched = self.new_value();
        self.emit_value(Inst::Const {
            result: matched,
            value: Constant::Bool(false),
        })?;
        let matched = self.store_temporary(Type::Bool, matched)?;

        let header = self.new_block();
        let body = self.new_block();
        let found = self.new_block();
        let advance = self.new_block();
        let exit = self.new_block();
        let start = self.current_or_error(span)?;
        self.terminate_in(start, Terminator::Goto(header))?;

        self.switch_to(header);
        let current_index = self.load_temporary(index)?;
        let length = self.load_temporary(length)?;
        let has_item = self.new_value();
        self.emit_value(Inst::Binary {
            result: has_item,
            operator: BinaryOp::Less,
            left: current_index,
            right: length,
        })?;
        self.terminate_in(
            header,
            Terminator::Branch {
                condition: has_item,
                then_block: body,
                else_block: exit,
            },
        )?;

        self.switch_to(body);
        let array = self.load_temporary(array)?;
        let current_index = self.load_temporary(index)?;
        let option = self.new_value();
        self.emit_value(Inst::ArrayGet {
            result: option,
            array,
            index: current_index,
        })?;
        let option_slot = self.store_temporary(option_type, option)?;
        let option = self.load_temporary(option_slot)?;
        let value = self.new_value();
        self.emit_value(Inst::ExtractVariant {
            result: value,
            base: option,
            tag: 1,
            index: 0,
        })?;
        let needle = self.load_temporary(needle)?;
        let equal = self.new_value();
        self.emit_value(Inst::Binary {
            result: equal,
            operator: BinaryOp::Equal,
            left: value,
            right: needle,
        })?;
        self.terminate_in(
            body,
            Terminator::Branch {
                condition: equal,
                then_block: found,
                else_block: advance,
            },
        )?;

        self.switch_to(found);
        let yes = self.new_value();
        self.emit_value(Inst::Const {
            result: yes,
            value: Constant::Bool(true),
        })?;
        self.emit(Inst::StoreLocal {
            local: matched,
            value: yes,
        })?;
        self.terminate_in(found, Terminator::Goto(exit))?;

        self.switch_to(advance);
        let current_index = self.load_temporary(index)?;
        let one = self.new_value();
        self.emit_value(Inst::Const {
            result: one,
            value: Constant::Integer {
                value: 1,
                ty: Type::Int,
            },
        })?;
        let next = self.new_value();
        self.emit_value(Inst::Binary {
            result: next,
            operator: BinaryOp::Add,
            left: current_index,
            right: one,
        })?;
        self.emit(Inst::StoreLocal {
            local: index,
            value: next,
        })?;
        self.terminate_in(advance, Terminator::Goto(header))?;

        self.switch_to(exit);
        self.load_temporary(matched)
    }

    fn lower_task_intrinsic(
        &mut self,
        intrinsic: BuiltinFunction,
        arguments: &[CheckedExpr],
        result_ty: Type,
        span: &Span,
    ) -> Result<ValueId, LowerError> {
        let [first_argument, second_argument] = arguments else {
            return Err(self.invalid(
                "task intrinsic requires exactly two checked arguments",
                Some(span.clone()),
            ));
        };
        let first = self.lower_expression(first_argument)?;
        let second = self.lower_expression(second_argument)?;
        let first_payload = self.types.task_payload(first_argument.ty).ok_or_else(|| {
            self.invalid(
                "task intrinsic first argument has no task payload",
                Some(span.clone()),
            )
        })?;

        let (combinator, first_output_ty, second_output_ty, error_output_ty) = match intrinsic {
            BuiltinFunction::TaskJoin2 => {
                let second_payload =
                    self.types.task_payload(second_argument.ty).ok_or_else(|| {
                        self.invalid(
                            "task intrinsic second argument has no task payload",
                            Some(span.clone()),
                        )
                    })?;
                (
                    TaskCombinator::Join2,
                    first_payload,
                    Some(second_payload),
                    None,
                )
            }
            BuiltinFunction::TaskTryJoin2 => {
                let second_payload =
                    self.types.task_payload(second_argument.ty).ok_or_else(|| {
                        self.invalid(
                            "task intrinsic second argument has no task payload",
                            Some(span.clone()),
                        )
                    })?;
                let scatto_hir::TypeKind::Result(_, error) = self.types.kind(first_payload) else {
                    return Err(self.invalid(
                        "try_join2 first payload is not a Result",
                        Some(span.clone()),
                    ));
                };
                (
                    TaskCombinator::TryJoin2,
                    first_payload,
                    Some(second_payload),
                    Some(*error),
                )
            }
            BuiltinFunction::TaskTimeout => (TaskCombinator::Timeout, first_payload, None, None),
            _ => {
                return Err(self.invalid("unsupported task intrinsic", Some(span.clone())));
            }
        };

        let destination = self.allocate_temporary(result_ty);
        let first_output = self.allocate_temporary(first_output_ty);
        let second_output = second_output_ty.map(|ty| self.allocate_temporary(ty));
        let error_output = error_output_ty.map(|ty| self.allocate_temporary(ty));
        let result = self.new_value();
        self.emit_value(Inst::TaskCombinator {
            result,
            combinator,
            destination,
            first,
            second: Some(second),
            first_output,
            second_output,
            error_output,
        })
    }

    fn lower_time_sleep(
        &mut self,
        delay_expression: &CheckedExpr,
        result_type: Type,
        span: &Span,
    ) -> Result<ValueId, LowerError> {
        if !matches!(
            self.types.kind(result_type),
            scatto_hir::TypeKind::Result(Type::Unit, Type::TaskError)
        ) {
            return Err(self.invalid(
                "time.sleep result must be Result<Unit, TaskError>",
                Some(span.clone()),
            ));
        }

        let delay = self.lower_expression(delay_expression)?;
        let task_type = self.types.task(result_type);
        let task = self.new_value();
        self.emit_value(Inst::TimeSleep {
            result: task,
            delay,
            payload: result_type,
        })?;
        self.lower_awaited_task(task, task_type, result_type, span)
    }

    fn lower_awaited_task(
        &mut self,
        task: ValueId,
        task_type: Type,
        result_type: Type,
        span: &Span,
    ) -> Result<ValueId, LowerError> {
        let task_local = self.store_temporary(task_type, task)?;
        let resume_block = self.new_block();
        let current = self.current_or_error(span)?;
        self.terminate_in(current, Terminator::Goto(resume_block))?;
        self.switch_to(resume_block);
        let task = self.load_temporary(task_local)?;
        let result = self.new_value();
        let destination = self.allocate_temporary(result_type);
        self.emit_value(Inst::TaskAwait {
            result,
            task,
            destination,
        })
    }

    fn lower_operands<'expr>(
        &mut self,
        mut operands: impl ExactSizeIterator<Item = &'expr CheckedExpr> + Clone,
    ) -> Result<Vec<ValueId>, LowerError> {
        let mut values = Vec::with_capacity(operands.len());
        while let Some(operand) = operands.next() {
            let value = self.lower_expression(operand)?;
            // A later operand can open another block through ? or await.
            // Keep each earlier value in a typed local across that boundary.
            let temporary = if operands.clone().any(may_change_block) {
                Some(self.store_temporary(operand.ty, value)?)
            } else {
                None
            };
            values.push((value, temporary));
        }
        values
            .into_iter()
            .map(|(value, temporary)| match temporary {
                Some(temporary) => self.load_temporary(temporary),
                None => Ok(value),
            })
            .collect()
    }

    fn lower_expression(&mut self, expression: &CheckedExpr) -> Result<ValueId, LowerError> {
        match &expression.kind {
            CheckedExprKind::Unit => {
                let result = self.new_value();
                self.emit_value(Inst::Const {
                    result,
                    value: Constant::Unit,
                })
            }
            CheckedExprKind::Bool(value) => {
                let result = self.new_value();
                self.emit_value(Inst::Const {
                    result,
                    value: Constant::Bool(*value),
                })
            }
            CheckedExprKind::Int(value) => {
                let result = self.new_value();
                self.emit_value(Inst::Const {
                    result,
                    value: Constant::Integer {
                        value: *value,
                        ty: expression.ty,
                    },
                })
            }
            CheckedExprKind::Local(local) => {
                let result = self.new_value();
                self.emit_value(Inst::LoadLocal {
                    result,
                    local: LocalId::new(local.as_u32()),
                })
            }
            CheckedExprKind::Float(value) => {
                let result = self.new_value();
                self.emit_value(Inst::Const {
                    result,
                    value: Constant::Float {
                        bits: value.to_bits(),
                        ty: expression.ty,
                    },
                })
            }
            CheckedExprKind::String(value) => {
                let result = self.new_value();
                self.emit_value(Inst::StringLiteral {
                    result,
                    value: value.clone(),
                })
            }
            CheckedExprKind::Group(inner) => self.lower_expression(inner),
            CheckedExprKind::Tuple(elements) => {
                let fields = self.lower_operands(elements.iter())?;
                let result = self.new_value();
                self.emit_value(Inst::Aggregate {
                    result,
                    ty: expression.ty,
                    variant: None,
                    fields,
                })
            }
            CheckedExprKind::Struct { fields, .. } => {
                let fields = self.lower_operands(fields.iter().map(|field| &field.value))?;
                let result = self.new_value();
                self.emit_value(Inst::Aggregate {
                    result,
                    ty: expression.ty,
                    variant: None,
                    fields,
                })
            }
            CheckedExprKind::Field { base, index }
            | CheckedExprKind::TupleField { base, index } => {
                let base = self.lower_expression(base)?;
                let result = self.new_value();
                self.emit_value(Inst::Extract {
                    result,
                    base,
                    index: *index,
                })
            }
            CheckedExprKind::DistinctValue { base } => {
                let declaration = self.types.declaration(base.ty).ok_or_else(|| {
                    self.invalid(
                        "distinct value access has a non-nominal base",
                        Some(expression.span.clone()),
                    )
                })?;
                let value = self.lower_expression(base)?;
                let result = self.new_value();
                self.emit_value(Inst::DistinctUnwrap {
                    result,
                    declaration,
                    value,
                })
            }
            CheckedExprKind::Constructor { target, arguments } => {
                if matches!(
                    self.types.kind(expression.ty),
                    scatto_hir::TypeKind::Opaque(scatto_hir::OpaqueKind::HttpError)
                ) {
                    let result = self.new_value();
                    self.emit_value(Inst::Const {
                        result,
                        value: Constant::HttpError(constructor_tag(*target)),
                    })?;
                    return Ok(result);
                }
                if matches!(
                    self.types.kind(expression.ty),
                    scatto_hir::TypeKind::Opaque(scatto_hir::OpaqueKind::DbError)
                ) {
                    let result = self.new_value();
                    self.emit_value(Inst::Const {
                        result,
                        value: Constant::DbError(constructor_tag(*target)),
                    })?;
                    return Ok(result);
                }
                if matches!(
                    target,
                    Constructor::HttpMethod(_)
                        | Constructor::ServerMethod(_)
                        | Constructor::ServerError(_)
                ) {
                    let result = self.new_value();
                    let value = match target {
                        Constructor::HttpMethod(variant) => Constant::HttpMethod(variant.index()),
                        Constructor::ServerMethod(variant) => {
                            Constant::ServerMethod(variant.index())
                        }
                        Constructor::ServerError(variant) => Constant::ServerError(variant.index()),
                        _ => unreachable!(),
                    };
                    self.emit_value(Inst::Const { result, value })?;
                    return Ok(result);
                }
                if let Constructor::ServerAction(variant) = target {
                    let [argument] = arguments.as_slice() else {
                        return Err(self.invalid(
                            "server action requires exactly one response",
                            Some(expression.span.clone()),
                        ));
                    };
                    let response = self.lower_expression(argument)?;
                    let result = self.new_value();
                    self.emit_value(Inst::HttpServerValue {
                        result,
                        op: if *variant == scatto_hir::ServerActionVariant::Reply {
                            HttpServerValueOp::ActionReply
                        } else {
                            HttpServerValueOp::ActionStop
                        },
                        arguments: vec![response],
                    })?;
                    return Ok(result);
                }
                let fields = self.lower_operands(arguments.iter())?;
                let result = self.new_value();
                self.emit_value(Inst::Aggregate {
                    result,
                    ty: expression.ty,
                    variant: Some(constructor_tag(*target)),
                    fields,
                })
            }
            CheckedExprKind::TaskIntrinsic {
                intrinsic,
                arguments,
            } => self.lower_task_intrinsic(*intrinsic, arguments, expression.ty, &expression.span),
            CheckedExprKind::ServerRun { server, handler } => {
                let server = self.lower_expression(server)?;
                let handler = self.function_ids.get(handler).copied().ok_or_else(|| {
                    self.invalid(
                        "http_server.run handler is missing from MIR",
                        Some(expression.span.clone()),
                    )
                })?;
                let payload = self.http_task_payload(Type::ServerUnitResult);
                let next_payload = self.http_task_payload(Type::ServerRequestResult);
                let reply_payload = self.http_task_payload(Type::ServerUnitResult);
                let result = self.new_value();
                self.emit_value(Inst::HttpServerRunTask {
                    result,
                    server,
                    handler,
                    payload,
                    next_payload,
                    reply_payload,
                })
            }
            CheckedExprKind::Await(operand) => {
                let task_ty = self.await_task_type(operand).ok_or_else(|| {
                    self.invalid(
                        "await operand has no Task type",
                        Some(expression.span.clone()),
                    )
                })?;
                let task = self.lower_expression(operand)?;
                self.lower_awaited_task(task, task_ty, expression.ty, &expression.span)
            }
            CheckedExprKind::TimeSleep { delay } => {
                self.lower_time_sleep(delay, expression.ty, &expression.span)
            }
            CheckedExprKind::Try(operand) => self.lower_try(operand, expression.ty),
            CheckedExprKind::Match { scrutinee, arms } => {
                self.lower_match(scrutinee, arms, expression.ty)
            }
            CheckedExprKind::Call { target, arguments } => {
                let values = self.lower_operands(arguments.iter())?;
                match target {
                    CallTarget::Function(function) => {
                        let mir_function = *self.function_ids.get(function).ok_or_else(|| {
                            self.invalid(
                                "call target has no MIR function ID",
                                Some(expression.span.clone()),
                            )
                        })?;
                        let result = self.new_value();
                        if self.async_functions.contains(function) {
                            let Some(payload) = self.types.task_payload(expression.ty) else {
                                return Err(self.invalid(
                                    "async call result is not a Task",
                                    Some(expression.span.clone()),
                                ));
                            };
                            let mut fields = vec![payload];
                            fields.extend(arguments.iter().map(|argument| argument.ty));
                            let payload = self.types.tuple(fields);
                            self.emit_value(Inst::TaskCreate {
                                result,
                                function: mir_function,
                                arguments: values,
                                payload,
                            })
                        } else {
                            self.emit_value(Inst::Call {
                                result,
                                function: mir_function,
                                arguments: values,
                            })
                        }
                    }
                    CallTarget::DistinctConstructor(declaration) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "distinct constructor must have one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::DistinctWrap {
                            result,
                            declaration: *declaration,
                            value: *value,
                        })
                    }
                    CallTarget::RefinedTryFrom(declaration) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "refined constructor must have one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        self.lower_refined_try_from(
                            *declaration,
                            *value,
                            expression.ty,
                            &expression.span,
                        )
                    }
                    CallTarget::Builtin(BuiltinFunction::ConsolePrintInt) => {
                        let [argument] = values.as_slice() else {
                            return Err(self.invalid(
                                "console print requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ConsolePrintInt {
                            result,
                            argument: *argument,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ConsolePrintString) => {
                        let [argument] = values.as_slice() else {
                            return Err(self.invalid(
                                "string print requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ConsolePrintString {
                            result,
                            argument: *argument,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TextCharCount) => {
                        let [argument] = values.as_slice() else {
                            return Err(self.invalid(
                                "character count requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TextCharCount {
                            result,
                            argument: *argument,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TextFromUtf8) => {
                        let [argument] = values.as_slice() else {
                            return Err(self.invalid(
                                "UTF-8 conversion requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TextFromUtf8 {
                            result,
                            argument: *argument,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::TextDecode
                        | BuiltinFunction::TextDecodeHttp
                        | BuiltinFunction::TextDecodeHtml),
                    ) => {
                        let [input, encoding] = values.as_slice() else {
                            return Err(self.invalid(
                                "text decoding requires bytes and encoding metadata",
                                Some(expression.span.clone()),
                            ));
                        };
                        let mode = match builtin {
                            BuiltinFunction::TextDecodeHttp => TextDecodeMode::HttpContentType,
                            BuiltinFunction::TextDecodeHtml => TextDecodeMode::Html,
                            _ => TextDecodeMode::Charset,
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TextDecode {
                            result,
                            input: *input,
                            encoding: *encoding,
                            mode,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TextToUtf8) => {
                        let [argument] = values.as_slice() else {
                            return Err(self.invalid(
                                "UTF-8 export requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TextToUtf8 {
                            result,
                            argument: *argument,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TextSlice) => {
                        let [string, start, end] = values.as_slice() else {
                            return Err(self.invalid(
                                "text slice requires string, start and end arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TextSlice {
                            result,
                            string: *string,
                            start: *start,
                            end: *end,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArrayEmpty) => {
                        let scatto_hir::TypeKind::Array(element) = self.types.kind(expression.ty)
                        else {
                            return Err(self.invalid(
                                "array.empty has a non-array result type",
                                Some(expression.span.clone()),
                            ));
                        };
                        let element = *element;
                        let result = self.new_value();
                        self.emit_value(Inst::ArrayEmpty { result, element })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::ArrayLen | BuiltinFunction::ArrayIsEmpty),
                    ) => {
                        let [array] = values.as_slice() else {
                            return Err(self.invalid(
                                "array length operation requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let length = self.new_value();
                        self.emit_value(Inst::ArrayLen {
                            result: length,
                            array: *array,
                        })?;
                        if *builtin == BuiltinFunction::ArrayLen {
                            return Ok(length);
                        }
                        let zero = self.new_value();
                        self.emit_value(Inst::Const {
                            result: zero,
                            value: Constant::Integer {
                                value: 0,
                                ty: Type::Int,
                            },
                        })?;
                        let result = self.new_value();
                        self.emit_value(Inst::Binary {
                            result,
                            operator: BinaryOp::Equal,
                            left: length,
                            right: zero,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArrayContains) => {
                        let ([array, needle], [input, item]) =
                            (values.as_slice(), arguments.as_slice())
                        else {
                            return Err(self.invalid(
                                "array.contains requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        self.lower_array_contains(
                            *array,
                            input.ty,
                            *needle,
                            item.ty,
                            &expression.span,
                        )
                    }
                    CallTarget::Builtin(BuiltinFunction::ArrayGet) => {
                        let [array, index] = values.as_slice() else {
                            return Err(self.invalid(
                                "array.get requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ArrayGet {
                            result,
                            array: *array,
                            index: *index,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArrayPush) => {
                        let [array, value] = values.as_slice() else {
                            return Err(self.invalid(
                                "array.push requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ArrayPush {
                            result,
                            array: *array,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArraySet) => {
                        let [array, index, value] = values.as_slice() else {
                            return Err(self.invalid(
                                "array.set requires three checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ArraySet {
                            result,
                            array: *array,
                            index: *index,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArraySlice) => {
                        let [array, start, end] = values.as_slice() else {
                            return Err(self.invalid(
                                "array.slice requires three checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ArraySlice {
                            result,
                            array: *array,
                            start: *start,
                            end: *end,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArrayReverse) => {
                        let [array] = values.as_slice() else {
                            return Err(self.invalid(
                                "array.reverse requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ArrayReverse {
                            result,
                            array: *array,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ArrayConcat) => {
                        let [left, right] = values.as_slice() else {
                            return Err(self.invalid(
                                "array.concat requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ArrayConcat {
                            result,
                            left: *left,
                            right: *right,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapEmpty) => {
                        let scatto_hir::TypeKind::Map(key, value) = self.types.kind(expression.ty)
                        else {
                            return Err(self.invalid(
                                "map.empty has a non-map result type",
                                Some(expression.span.clone()),
                            ));
                        };
                        let (key, value) = (*key, *value);
                        let result = self.new_value();
                        self.emit_value(Inst::MapEmpty { result, key, value })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapGet) => {
                        let [map, key] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.get requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapGet {
                            result,
                            map: *map,
                            key: *key,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapContainsKey) => {
                        let [map, key] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.contains_key requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapContainsKey {
                            result,
                            map: *map,
                            key: *key,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapRemove) => {
                        let [map, key] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.remove requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapRemove {
                            result,
                            map: *map,
                            key: *key,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::MapLen | BuiltinFunction::MapIsEmpty),
                    ) => {
                        let [map] = values.as_slice() else {
                            return Err(self.invalid(
                                "map length predicate requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let length = self.new_value();
                        self.emit_value(Inst::MapLen {
                            result: length,
                            map: *map,
                        })?;
                        if *builtin == BuiltinFunction::MapLen {
                            return Ok(length);
                        }
                        let zero = self.new_value();
                        self.emit_value(Inst::Const {
                            result: zero,
                            value: Constant::Integer {
                                value: 0,
                                ty: Type::Int,
                            },
                        })?;
                        let result = self.new_value();
                        self.emit_value(Inst::Binary {
                            result,
                            operator: BinaryOp::Equal,
                            left: length,
                            right: zero,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapKeys) => {
                        let [map] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.keys requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapKeys { result, map: *map })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapValues) => {
                        let [map] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.values requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapValues {
                            result,
                            map: *map,
                            array_type: expression.ty,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapEntries) => {
                        let [map] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.entries requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapEntries {
                            result,
                            map: *map,
                            array_type: expression.ty,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::MapInsert) => {
                        let [map, key, value] = values.as_slice() else {
                            return Err(self.invalid(
                                "map.insert requires three checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::MapInsert {
                            result,
                            map: *map,
                            key: *key,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::FsOpen) => {
                        let [path] = values.as_slice() else {
                            return Err(self.invalid(
                                "fs.open requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::FsOpen {
                            result,
                            path: *path,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::FsRead) => {
                        let [path, max_bytes] = values.as_slice() else {
                            return Err(self.invalid(
                                "fs.read requires path and max_bytes arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::FsRead {
                            result,
                            path: *path,
                            max_bytes: *max_bytes,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::FsReadChunk) => {
                        let [file, max_bytes] = values.as_slice() else {
                            return Err(self.invalid(
                                "fs.read_chunk requires file and max_bytes arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::FsReadChunk {
                            result,
                            file: *file,
                            max_bytes: *max_bytes,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::FsCloseRead) => {
                        let [resource] = values.as_slice() else {
                            return Err(self.invalid(
                                "fs.close_read requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::ResourceClose {
                            result,
                            resource: *resource,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::FsWriteAtomic) => {
                        let [path, data] = values.as_slice() else {
                            return Err(self.invalid(
                                "fs.write_atomic requires path and data arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::FsWriteAtomic {
                            result,
                            path: *path,
                            data: *data,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::EnvGet) => {
                        let [name] = values.as_slice() else {
                            return Err(self.invalid(
                                "env.get requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::EnvGet {
                            result,
                            name: *name,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::EnvArgs) => {
                        if !values.is_empty() {
                            return Err(self.invalid(
                                "env.args requires no arguments",
                                Some(expression.span.clone()),
                            ));
                        }
                        let result = self.new_value();
                        self.emit_value(Inst::EnvArgs { result })
                    }
                    CallTarget::Builtin(
                        function @ (BuiltinFunction::PathNormalize
                        | BuiltinFunction::PathParent
                        | BuiltinFunction::PathFileName
                        | BuiltinFunction::PathExtension
                        | BuiltinFunction::PathStem
                        | BuiltinFunction::PathIsAbsolute),
                    ) => {
                        let [input] = values.as_slice() else {
                            return Err(self.invalid(
                                "path operation requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(path_instruction(*function, result, *input))
                    }
                    CallTarget::Builtin(BuiltinFunction::PathJoin) => {
                        let [base, child] = values.as_slice() else {
                            return Err(self.invalid(
                                "path.join requires base and child arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::PathJoin {
                            result,
                            base: *base,
                            child: *child,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TimeMonotonicMs) => {
                        let result = self.new_value();
                        self.emit_value(Inst::TimeMonotonicMs { result })
                    }
                    CallTarget::Builtin(BuiltinFunction::TimeUnixMs) => {
                        let result = self.new_value();
                        self.emit_value(Inst::TimeUnixMs { result })
                    }
                    CallTarget::Builtin(BuiltinFunction::RandomSecureBytes) => {
                        let [length] = values.as_slice() else {
                            return Err(self.invalid(
                                "random.secure_bytes requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::RandomSecureBytes {
                            result,
                            length: *length,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonParse) => {
                        let [input] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.parse requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonParse {
                            result,
                            input: *input,
                        })
                    }
                    CallTarget::Builtin(
                        function @ (BuiltinFunction::JsonDecode
                        | BuiltinFunction::JsonDecodeServiceRequest
                        | BuiltinFunction::JsonDecodeServiceResponse),
                    ) => {
                        let [input] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.decode requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let scatto_hir::TypeKind::Result(target, Type::JsonError) =
                            self.types.kind(expression.ty)
                        else {
                            return Err(self.invalid(
                                "json.decode result must be Result<T, JsonError>",
                                Some(expression.span.clone()),
                            ));
                        };
                        let target = *target;
                        let profile = match function {
                            BuiltinFunction::JsonDecode => crate::JsonDecodeProfile::Scatto,
                            BuiltinFunction::JsonDecodeServiceRequest => {
                                crate::JsonDecodeProfile::ServiceRequest
                            }
                            BuiltinFunction::JsonDecodeServiceResponse => {
                                crate::JsonDecodeProfile::ServiceResponse
                            }
                            _ => unreachable!("matched JSON decode builtin"),
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonDecode {
                            result,
                            input: *input,
                            target,
                            result_type: expression.ty,
                            profile,
                        })
                    }
                    CallTarget::Builtin(
                        function @ (BuiltinFunction::JsonEncode
                        | BuiltinFunction::JsonEncodeService),
                    ) => {
                        let [input] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.encode requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let [argument] = arguments.as_slice() else {
                            return Err(self.invalid(
                                "json.encode requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        if expression.ty != Type::StringJsonResult {
                            return Err(self.invalid(
                                "json.encode result must be Result<String, JsonError>",
                                Some(expression.span.clone()),
                            ));
                        }
                        let profile = match function {
                            BuiltinFunction::JsonEncode => crate::JsonEncodeProfile::Scatto,
                            BuiltinFunction::JsonEncodeService => {
                                crate::JsonEncodeProfile::ServiceContract
                            }
                            _ => unreachable!("matched JSON encode builtin"),
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonEncode {
                            result,
                            input: *input,
                            target: argument.ty,
                            profile,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TomlParse) => {
                        let [input] = values.as_slice() else {
                            return Err(self.invalid(
                                "toml.parse requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TomlParse {
                            result,
                            input: *input,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TomlGetString) => {
                        let [document, path] = values.as_slice() else {
                            return Err(self.invalid(
                                "toml.get_string requires a document and path",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TomlGetString {
                            result,
                            document: *document,
                            path: *path,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TomlGetInt) => {
                        let [document, path] = values.as_slice() else {
                            return Err(self.invalid(
                                "toml.get_int requires a document and path",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TomlGetInt {
                            result,
                            document: *document,
                            path: *path,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TomlGetBool) => {
                        let [document, path] = values.as_slice() else {
                            return Err(self.invalid(
                                "toml.get_bool requires a document and path",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TomlGetBool {
                            result,
                            document: *document,
                            path: *path,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TomlApplySchema) => {
                        let [document, schema] = values.as_slice() else {
                            return Err(self.invalid(
                                "toml.apply_schema requires a document and schema",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TomlApplySchema {
                            result,
                            document: *document,
                            schema: *schema,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::RegexCompile) => {
                        let [source] = values.as_slice() else {
                            return Err(self.invalid(
                                "invalid checked argument count for regex_compile",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::RegexCompile {
                            result,
                            source: *source,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::RegexIsMatch) => {
                        let [pattern, input] = values.as_slice() else {
                            return Err(self.invalid(
                                "invalid checked argument count for regex_is_match",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::RegexIsMatch {
                            result,
                            pattern: *pattern,
                            input: *input,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::RegexFind) => {
                        let [pattern, input] = values.as_slice() else {
                            return Err(self.invalid(
                                "invalid checked argument count for regex_find",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::RegexFind {
                            result,
                            pattern: *pattern,
                            input: *input,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::RegexReplaceAll) => {
                        let [pattern, input, replacement] = values.as_slice() else {
                            return Err(self.invalid(
                                "invalid checked argument count for regex_replace_all",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::RegexReplaceAll {
                            result,
                            pattern: *pattern,
                            input: *input,
                            replacement: *replacement,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HtmlParse) => {
                        let [input] = values.as_slice() else {
                            return Err(self.invalid(
                                "html.parse requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HtmlParse {
                            result,
                            input: *input,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HtmlSelect) => {
                        let [document, selector] = values.as_slice() else {
                            return Err(self.invalid(
                                "html.select requires a document and selector",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HtmlSelect {
                            result,
                            document: *document,
                            selector: *selector,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HtmlText) => {
                        let [node] = values.as_slice() else {
                            return Err(self.invalid(
                                "html.text requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HtmlText {
                            result,
                            node: *node,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HtmlAttribute) => {
                        let [node, name] = values.as_slice() else {
                            return Err(self.invalid(
                                "html.attribute requires a node and name",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HtmlAttribute {
                            result,
                            node: *node,
                            name: *name,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonStringify) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.stringify requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonStringify {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::CompressGzip
                        | BuiltinFunction::DecompressGzip
                        | BuiltinFunction::CompressZlib
                        | BuiltinFunction::DecompressZlib),
                    ) => {
                        let [input, max_output] = values.as_slice() else {
                            return Err(self.invalid(
                                "std.compress operation requires Bytes and output limit",
                                Some(expression.span.clone()),
                            ));
                        };
                        let operation = match builtin {
                            BuiltinFunction::CompressGzip => 0,
                            BuiltinFunction::DecompressGzip => 1,
                            BuiltinFunction::CompressZlib => 2,
                            BuiltinFunction::DecompressZlib => 3,
                            _ => unreachable!("matched compression builtins"),
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::CompressCall {
                            result,
                            operation,
                            input: *input,
                            max_output: *max_output,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonField) => {
                        let [value, name] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.field requires value and name arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonField {
                            result,
                            value: *value,
                            name: *name,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonHasField) => {
                        let [value, name] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.has_field requires a value and name",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonHasField {
                            result,
                            value: *value,
                            name: *name,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonArrayLen) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.array_len requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonArrayLen {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonObjectLen) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.object_len requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonObjectLen {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonObjectKeys) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.object_keys requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonObjectKeys {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonArrayGet) => {
                        let [value, index] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.array_get requires a value and index",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonArrayGet {
                            result,
                            value: *value,
                            index: *index,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonAsString) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.as_string requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonAsString {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonAsInt) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.as_int requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonAsInt {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonAsBool) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.as_bool requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonAsBool {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonAsFloat) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.as_float requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonAsFloat {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::JsonIsNull) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "json.is_null requires exactly one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::JsonIsNull {
                            result,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(
                        function @ (BuiltinFunction::JsonNull
                        | BuiltinFunction::JsonBoolValue
                        | BuiltinFunction::JsonIntValue
                        | BuiltinFunction::JsonFloatValue
                        | BuiltinFunction::JsonStringValue
                        | BuiltinFunction::JsonArray
                        | BuiltinFunction::JsonObject
                        | BuiltinFunction::JsonArrayAppend
                        | BuiltinFunction::JsonObjectSet),
                    ) => {
                        let operation = match function {
                            BuiltinFunction::JsonNull => JsonBuildOperation::Null,
                            BuiltinFunction::JsonBoolValue => JsonBuildOperation::Bool,
                            BuiltinFunction::JsonIntValue => JsonBuildOperation::Int,
                            BuiltinFunction::JsonFloatValue => JsonBuildOperation::Float,
                            BuiltinFunction::JsonStringValue => JsonBuildOperation::String,
                            BuiltinFunction::JsonArray => JsonBuildOperation::Array,
                            BuiltinFunction::JsonObject => JsonBuildOperation::Object,
                            BuiltinFunction::JsonArrayAppend => JsonBuildOperation::ArrayAppend,
                            BuiltinFunction::JsonObjectSet => JsonBuildOperation::ObjectSet,
                            _ => unreachable!("JSON build builtin match is exhaustive"),
                        };
                        if values.len() != operation.argument_types().len() {
                            return Err(self.invalid(
                                "json constructor argument count differs from its checked signature",
                                Some(expression.span.clone()),
                            ));
                        }
                        let result = self.new_value();
                        self.emit_value(Inst::JsonBuild {
                            result,
                            operation,
                            arguments: values,
                        })
                    }
                    CallTarget::Builtin(
                        function @ (BuiltinFunction::NumericCheckedAdd
                        | BuiltinFunction::NumericCheckedSub
                        | BuiltinFunction::NumericCheckedMul
                        | BuiltinFunction::NumericCheckedDiv),
                    ) => {
                        let [left, right] = values.as_slice() else {
                            return Err(self.invalid(
                                "checked numeric operation requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let operator = match function {
                            BuiltinFunction::NumericCheckedAdd => NumericOp::CheckedAdd,
                            BuiltinFunction::NumericCheckedSub => NumericOp::CheckedSub,
                            BuiltinFunction::NumericCheckedMul => NumericOp::CheckedMul,
                            BuiltinFunction::NumericCheckedDiv => NumericOp::CheckedDiv,
                            _ => unreachable!("matched checked numeric builtin"),
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::CheckedNumeric {
                            result,
                            operator,
                            arguments: vec![*left, *right],
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::NumericToI32) => {
                        let [value] = values.as_slice() else {
                            return Err(self.invalid(
                                "numeric to_i32 requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::CheckedNumeric {
                            result,
                            operator: NumericOp::ToI32,
                            arguments: vec![*value],
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TestAssertEqInt) => {
                        let [expected, actual] = values.as_slice() else {
                            return Err(self.invalid(
                                "test.assert_eq_int requires two checked arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TestAssertEqInt {
                            result,
                            expected: *expected,
                            actual: *actual,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::TestAssertBool) => {
                        let [condition] = values.as_slice() else {
                            return Err(self.invalid(
                                "test.assert_bool requires one checked argument",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::TestAssertBool {
                            result,
                            condition: *condition,
                        })
                    }
                    CallTarget::Builtin(
                        BuiltinFunction::TaskJoin2
                        | BuiltinFunction::TaskTryJoin2
                        | BuiltinFunction::TaskTimeout
                        | BuiltinFunction::TimeSleep,
                    ) => Err(self.invalid(
                        "task intrinsic reached MIR as an ordinary call",
                        Some(expression.span.clone()),
                    )),
                    CallTarget::Builtin(BuiltinFunction::HttpDefaults) => {
                        if !values.is_empty() {
                            return Err(self.invalid(
                                "http.defaults requires no arguments",
                                Some(expression.span.clone()),
                            ));
                        }
                        let result = self.new_value();
                        self.emit_value(Inst::HttpDefaults { result })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpOptions) => {
                        let [timeout, redirects, body_limit] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.options requires timeout, redirects and body limit",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpOptions {
                            result,
                            timeout: *timeout,
                            redirects: *redirects,
                            body_limit: *body_limit,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpHeader) => {
                        let [name, value] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.header requires a name and value",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpHeader {
                            result,
                            name: *name,
                            value: *value,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpWithHeader) => {
                        let [options, header] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.with_header requires options and a header",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpWithHeader {
                            result,
                            options: *options,
                            header: *header,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpSessionOptions) => {
                        let [
                            max_idle_connections,
                            max_idle_connections_per_host,
                            max_idle_age_ms,
                            cookie_jar,
                        ] = values.as_slice()
                        else {
                            return Err(self.invalid(
                                "http.session_options requires four arguments",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpSessionOptions {
                            result,
                            max_idle_connections: *max_idle_connections,
                            max_idle_connections_per_host: *max_idle_connections_per_host,
                            max_idle_age_ms: *max_idle_age_ms,
                            cookie_jar: *cookie_jar,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::ProcessCall) => {
                        let arguments = values.try_into().map_err(|_| {
                            self.invalid(
                                "process.call requires five arguments",
                                Some(expression.span.clone()),
                            )
                        })?;
                        let result = self.new_value();
                        self.emit_value(Inst::ProcessCall { result, arguments })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpWithRedirectOrigin) => {
                        let [options, origin] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.with_redirect_origin requires options and an origin",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpWithRedirectOrigin {
                            result,
                            options: *options,
                            origin: *origin,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::HttpGet
                        | BuiltinFunction::HttpPost
                        | BuiltinFunction::HttpRequest
                        | BuiltinFunction::HttpSessionGet
                        | BuiltinFunction::HttpSessionPost
                        | BuiltinFunction::HttpSessionRequest
                        | BuiltinFunction::HttpSessionStream
                        | BuiltinFunction::HttpSessionRequestStream),
                    ) => {
                        use BuiltinFunction as B;
                        let invalid = || {
                            self.invalid(
                                "invalid HTTP request operands",
                                Some(expression.span.clone()),
                            )
                        };
                        let stream =
                            matches!(builtin, B::HttpSessionStream | B::HttpSessionRequestStream);
                        let (session, operands) = if matches!(
                            builtin,
                            B::HttpSessionGet
                                | B::HttpSessionPost
                                | B::HttpSessionRequest
                                | B::HttpSessionStream
                                | B::HttpSessionRequestStream
                        ) {
                            let (session, operands) = values.split_first().ok_or_else(invalid)?;
                            (Some(*session), operands)
                        } else {
                            (None, values.as_slice())
                        };
                        let (url, options, method_and_body) = match (builtin, operands) {
                            (
                                B::HttpGet | B::HttpSessionGet | B::HttpSessionStream,
                                [url, options],
                            ) => (*url, *options, None),
                            (
                                B::HttpRequest
                                | B::HttpSessionRequest
                                | B::HttpSessionRequestStream,
                                [method, url, body, options],
                            ) => (*url, *options, Some((*method, *body))),
                            (B::HttpPost | B::HttpSessionPost, [url, body, options]) => {
                                let method = self.new_value();
                                self.emit_value(Inst::Const {
                                    result: method,
                                    value: Constant::HttpMethod(
                                        scatto_hir::ServerMethodVariant::Post.index(),
                                    ),
                                })?;
                                (*url, *options, Some((method, *body)))
                            }
                            _ => return Err(invalid()),
                        };
                        let awaited = builtin.http_awaited_result().ok_or_else(|| {
                            self.invalid(
                                "HTTP request has no awaited result type",
                                Some(expression.span.clone()),
                            )
                        })?;
                        let payload = self.http_task_payload(awaited);
                        let result = self.new_value();
                        self.emit_value(Inst::HttpRequest {
                            result,
                            session,
                            method_and_body,
                            url,
                            options,
                            stream,
                            payload,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::HttpResponseUrl
                        | BuiltinFunction::HttpStreamUrl
                        | BuiltinFunction::HttpResolveUrl
                        | BuiltinFunction::HttpFormEncode
                        | BuiltinFunction::HttpWithQuery
                        | BuiltinFunction::HttpCookieSnapshot
                        | BuiltinFunction::HttpRestoreCookies),
                    ) => {
                        let result = self.new_value();
                        self.emit_value(Inst::HttpValue {
                            result,
                            builtin: *builtin,
                            arguments: values,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::HttpBodyBytes | BuiltinFunction::HttpBodyText),
                    ) => {
                        let [response, max_bytes] = values.as_slice() else {
                            return Err(self.invalid(
                                "http body operation requires a response and byte limit",
                                Some(expression.span.clone()),
                            ));
                        };
                        let awaited = builtin.http_awaited_result().ok_or_else(|| {
                            self.invalid(
                                "http body operation has no awaited result type",
                                Some(expression.span.clone()),
                            )
                        })?;
                        let payload = self.http_task_payload(awaited);
                        let result = self.new_value();
                        self.emit_value(Inst::HttpBody {
                            result,
                            mode: match builtin {
                                BuiltinFunction::HttpBodyBytes => HttpBodyMode::Bytes,
                                BuiltinFunction::HttpBodyText => HttpBodyMode::Text,
                                _ => unreachable!("matched http body builtin"),
                            },
                            response: *response,
                            max_bytes: *max_bytes,
                            payload,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpClose) => {
                        let [response] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.close requires one response",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpClose {
                            result,
                            response: *response,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpResponseHeaderValues) => {
                        let [response, name] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.response_header_values requires a response and a name",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpResponseHeaderValues {
                            result,
                            response: *response,
                            name: *name,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpResponseStatus) => {
                        let [response] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.response_status requires one response",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpResponseStatus {
                            result,
                            response: *response,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpSessionCreate) => {
                        let [options] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.session requires session options",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpSessionCreate {
                            result,
                            options: *options,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpStreamNext) => {
                        let [stream, max_chunk_bytes] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.stream_next requires a stream and a chunk limit",
                                Some(expression.span.clone()),
                            ));
                        };
                        let awaited = BuiltinFunction::HttpStreamNext
                            .http_awaited_result()
                            .ok_or_else(|| {
                                self.invalid(
                                    "http.stream_next has no awaited result type",
                                    Some(expression.span.clone()),
                                )
                            })?;
                        let payload = self.http_task_payload(awaited);
                        let result = self.new_value();
                        self.emit_value(Inst::HttpStreamNext {
                            result,
                            stream: *stream,
                            max_chunk_bytes: *max_chunk_bytes,
                            payload,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpStreamStatus) => {
                        let [stream] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.stream_status requires one stream",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpStreamStatus {
                            result,
                            stream: *stream,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpStreamHeaderValues) => {
                        let [stream, name] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.stream_header_values requires a stream and a header name",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpStreamHeaderValues {
                            result,
                            stream: *stream,
                            name: *name,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpStreamClose) => {
                        let [stream] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.stream_close requires one stream",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpStreamClose {
                            result,
                            stream: *stream,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpSessionClose) => {
                        let [session] = values.as_slice() else {
                            return Err(self.invalid(
                                "http.session_close requires one session",
                                Some(expression.span.clone()),
                            ));
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpSessionClose {
                            result,
                            session: *session,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::SqliteOpenReadOnly
                        | BuiltinFunction::SqliteOpenReadWrite
                        | BuiltinFunction::SqliteQuery
                        | BuiltinFunction::SqliteQueryInt
                        | BuiltinFunction::SqliteQueryInt2
                        | BuiltinFunction::SqliteExecute
                        | BuiltinFunction::SqliteClose
                        | BuiltinFunction::SqlitePrepare
                        | BuiltinFunction::SqliteBegin
                        | BuiltinFunction::SqliteCommit
                        | BuiltinFunction::SqliteRollback
                        | BuiltinFunction::SqliteStatementQuery
                        | BuiltinFunction::SqliteStatementQueryInt2
                        | BuiltinFunction::SqliteStatementExecute
                        | BuiltinFunction::SqliteCloseStatement
                        | BuiltinFunction::SqlValueNull
                        | BuiltinFunction::SqlValueInt
                        | BuiltinFunction::SqlValueFloat
                        | BuiltinFunction::SqlValueText
                        | BuiltinFunction::SqlValueBlob
                        | BuiltinFunction::SqlValueBool
                        | BuiltinFunction::SqlValueAsInt
                        | BuiltinFunction::SqlValueAsFloat
                        | BuiltinFunction::SqlValueAsText
                        | BuiltinFunction::SqlValueAsBlob
                        | BuiltinFunction::SqlValueAsBool
                        | BuiltinFunction::SqlValueAsOptionalInt
                        | BuiltinFunction::SqlValueAsOptionalFloat
                        | BuiltinFunction::SqlValueAsOptionalText
                        | BuiltinFunction::SqlValueAsOptionalBlob
                        | BuiltinFunction::SqlValueAsOptionalBool
                        | BuiltinFunction::SqlValueIsNull
                        | BuiltinFunction::SqlKindNull
                        | BuiltinFunction::SqlKindInt
                        | BuiltinFunction::SqlKindFloat
                        | BuiltinFunction::SqlKindText
                        | BuiltinFunction::SqlKindBlob
                        | BuiltinFunction::SqlKindBool
                        | BuiltinFunction::SqlKindNullable
                        | BuiltinFunction::SqlValidateRow),
                    ) => {
                        let result = self.new_value();
                        self.emit_value(Inst::SqliteCall {
                            result,
                            builtin: *builtin,
                            arguments: values,
                            result_type: expression.ty,
                        })
                    }
                    CallTarget::Builtin(
                        builtin @ (BuiltinFunction::HttpServerDefaults
                        | BuiltinFunction::HttpServerOptions
                        | BuiltinFunction::HttpServerRoute
                        | BuiltinFunction::HttpServerHeader
                        | BuiltinFunction::HttpServerResponse
                        | BuiltinFunction::HttpServerMethod
                        | BuiltinFunction::HttpServerPath
                        | BuiltinFunction::HttpServerQuery
                        | BuiltinFunction::HttpServerHeaders
                        | BuiltinFunction::HttpServerBody
                        | BuiltinFunction::HttpServerHeaderName
                        | BuiltinFunction::HttpServerHeaderValue
                        | BuiltinFunction::HttpServerHeaderValues),
                    ) => {
                        let op = match builtin {
                            BuiltinFunction::HttpServerDefaults => HttpServerValueOp::Defaults,
                            BuiltinFunction::HttpServerOptions => HttpServerValueOp::Options,
                            BuiltinFunction::HttpServerRoute => HttpServerValueOp::Route,
                            BuiltinFunction::HttpServerHeader => HttpServerValueOp::Header,
                            BuiltinFunction::HttpServerResponse => HttpServerValueOp::Response,
                            BuiltinFunction::HttpServerMethod => HttpServerValueOp::Method,
                            BuiltinFunction::HttpServerPath => HttpServerValueOp::Path,
                            BuiltinFunction::HttpServerQuery => HttpServerValueOp::Query,
                            BuiltinFunction::HttpServerHeaders => HttpServerValueOp::Headers,
                            BuiltinFunction::HttpServerBody => HttpServerValueOp::Body,
                            BuiltinFunction::HttpServerHeaderName => HttpServerValueOp::HeaderName,
                            BuiltinFunction::HttpServerHeaderValue => {
                                HttpServerValueOp::HeaderValue
                            }
                            BuiltinFunction::HttpServerHeaderValues => {
                                HttpServerValueOp::HeaderValues
                            }
                            _ => unreachable!("matched server value builtin"),
                        };
                        let result = self.new_value();
                        self.emit_value(Inst::HttpServerValue {
                            result,
                            op,
                            arguments: values,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpServerStart) => {
                        let [options, routes] = values.as_slice() else {
                            return Err(self.invalid(
                                "http_server.start requires options and routes",
                                Some(expression.span.clone()),
                            ));
                        };
                        let payload = self.http_task_payload(Type::ServerHandleResult);
                        let result = self.new_value();
                        self.emit_value(Inst::HttpServerStartTask {
                            result,
                            options: *options,
                            routes: *routes,
                            payload,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpServerStop) => {
                        let [server] = values.as_slice() else {
                            return Err(self.invalid(
                                "http_server.stop requires one server",
                                Some(expression.span.clone()),
                            ));
                        };
                        let payload = self.http_task_payload(Type::ServerUnitResult);
                        let result = self.new_value();
                        self.emit_value(Inst::HttpServerStopTask {
                            result,
                            server: *server,
                            payload,
                        })
                    }
                    CallTarget::Builtin(BuiltinFunction::HttpServerRun) => Err(self.invalid(
                        "http_server.run static dispatch is not implemented yet",
                        Some(expression.span.clone()),
                    )),
                    CallTarget::Constructor(_) => Err(self.invalid(
                        "constructor call was not lowered as a constructor expression",
                        Some(expression.span.clone()),
                    )),
                }
            }
            CheckedExprKind::Unary(operator, operand) => {
                let operand = self.lower_expression(operand)?;
                let result = self.new_value();
                self.emit_value(Inst::Unary {
                    result,
                    operator: match operator {
                        HirUnaryOp::Negate => UnaryOp::Negate,
                        HirUnaryOp::Not => UnaryOp::Not,
                    },
                    operand,
                })
            }
            CheckedExprKind::Binary(operator, left, right) => match operator {
                HirBinaryOp::And | HirBinaryOp::Or => {
                    self.lower_short_circuit(*operator, left, right)
                }
                _ => {
                    let left_value = self.lower_expression(left)?;
                    let left_temporary = if may_change_block(right) {
                        Some(self.store_temporary(left.ty, left_value)?)
                    } else {
                        None
                    };
                    let right = self.lower_expression(right)?;
                    let left = match left_temporary {
                        Some(temporary) => self.load_temporary(temporary)?,
                        None => left_value,
                    };
                    let operator = lower_binary_operator(*operator).ok_or_else(|| {
                        self.invalid(
                            "logical operator reached scalar MIR",
                            Some(expression.span.clone()),
                        )
                    })?;
                    let result = self.new_value();
                    self.emit_value(Inst::Binary {
                        result,
                        operator,
                        left,
                        right,
                    })
                }
            },
        }
    }

    fn lower_try(
        &mut self,
        operand: &CheckedExpr,
        result_type: Type,
    ) -> Result<ValueId, LowerError> {
        let operand_value = self.lower_expression(operand)?;
        let operand_local = self.store_temporary(operand.ty, operand_value)?;
        let error_block = self.new_block();
        let success_block = self.new_block();
        let join = self.new_block();
        let current = self.current_or_error(&operand.span)?;
        let tag_value = self.load_temporary(operand_local)?;
        self.terminate_in(
            current,
            Terminator::SwitchTag {
                value: tag_value,
                cases: vec![(1, success_block)],
                default: error_block,
            },
        )?;

        self.switch_to(error_block);
        let error_base = self.load_temporary(operand_local)?;
        let error_value = self.new_value();
        self.emit_value(Inst::ExtractVariant {
            result: error_value,
            base: error_base,
            tag: 0,
            index: 0,
        })?;
        self.emit_cleanup_from(0)?;
        let returned = self.new_value();
        self.emit_value(Inst::Aggregate {
            result: returned,
            ty: self.checked.signature.return_type,
            variant: Some(0),
            fields: vec![error_value],
        })?;
        self.terminate_in(error_block, Terminator::Return(Some(returned)))?;

        self.switch_to(success_block);
        let success_base = self.load_temporary(operand_local)?;
        let success_value = self.new_value();
        self.emit_value(Inst::ExtractVariant {
            result: success_value,
            base: success_base,
            tag: 1,
            index: 0,
        })?;
        let temporary = self.store_temporary(result_type, success_value)?;
        let Some(success_end) = self.current else {
            return Err(self.invalid(
                "try success path has no current block",
                Some(operand.span.clone()),
            ));
        };
        self.terminate_in(success_end, Terminator::Goto(join))?;

        self.switch_to(join);
        self.load_temporary(temporary)
    }

    fn lower_refinement_comparison(
        &mut self,
        value_local: LocalId,
        underlying: Type,
        operator: BinaryOp,
        constant: i128,
    ) -> Result<ValueId, LowerError> {
        let left = self.load_temporary(value_local)?;
        let right = self.new_value();
        self.emit_value(Inst::Const {
            result: right,
            value: Constant::Integer {
                value: constant,
                ty: underlying,
            },
        })?;
        let condition = self.new_value();
        self.emit_value(Inst::Binary {
            result: condition,
            operator,
            left,
            right,
        })?;
        Ok(condition)
    }

    fn lower_refined_try_from(
        &mut self,
        declaration: scatto_hir::NominalTypeId,
        value: ValueId,
        result_type: Type,
        span: &Span,
    ) -> Result<ValueId, LowerError> {
        let declaration_info = self
            .declarations
            .get(&declaration)
            .ok_or_else(|| self.invalid("refined declaration is missing", Some(span.clone())))?;
        let predicate = declaration_info.refinement.as_ref().ok_or_else(|| {
            self.invalid("refined declaration has no predicate", Some(span.clone()))
        })?;
        let underlying = declaration_info.underlying_type.ok_or_else(|| {
            self.invalid(
                "refined declaration has no underlying type",
                Some(span.clone()),
            )
        })?;
        let value_local = self.store_temporary(underlying, value)?;
        let result_local = self.allocate_temporary(result_type);
        let success = self.new_block();
        let error = self.new_block();
        let join = self.new_block();
        let mut current = self.current_or_error(span)?;

        let checks = predicate
            .constraints
            .iter()
            .flat_map(refinement_checks)
            .collect::<Vec<_>>();
        if checks.is_empty() {
            return Err(self.invalid(
                "refined declaration has no executable predicate",
                Some(span.clone()),
            ));
        }
        for (index, (operator, constant)) in checks.iter().enumerate() {
            let condition =
                self.lower_refinement_comparison(value_local, underlying, *operator, *constant)?;
            let next = if index + 1 == checks.len() {
                success
            } else {
                self.new_block()
            };
            self.terminate_in(
                current,
                Terminator::Branch {
                    condition,
                    then_block: next,
                    else_block: error,
                },
            )?;
            if index + 1 < checks.len() {
                self.switch_to(next);
                current = next;
            }
        }

        self.switch_to(success);
        let value = self.load_temporary(value_local)?;
        let refined = self.new_value();
        self.emit_value(Inst::DistinctWrap {
            result: refined,
            declaration,
            value,
        })?;
        let ok = self.new_value();
        self.emit_value(Inst::Aggregate {
            result: ok,
            ty: result_type,
            variant: Some(1),
            fields: vec![refined],
        })?;
        self.emit(Inst::StoreLocal {
            local: result_local,
            value: ok,
        })?;
        let Some(success_end) = self.current else {
            return Err(self.invalid(
                "refined success path has no current block",
                Some(span.clone()),
            ));
        };
        self.terminate_in(success_end, Terminator::Goto(join))?;

        self.switch_to(error);
        let error_value = self.new_value();
        self.emit_value(Inst::Const {
            result: error_value,
            value: Constant::RefinementError(0),
        })?;
        let error_result = self.new_value();
        self.emit_value(Inst::Aggregate {
            result: error_result,
            ty: result_type,
            variant: Some(0),
            fields: vec![error_value],
        })?;
        self.emit(Inst::StoreLocal {
            local: result_local,
            value: error_result,
        })?;
        let Some(error_end) = self.current else {
            return Err(self.invalid(
                "refined error path has no current block",
                Some(span.clone()),
            ));
        };
        self.terminate_in(error_end, Terminator::Goto(join))?;

        self.switch_to(join);
        self.load_temporary(result_local)
    }

    fn lower_match(
        &mut self,
        scrutinee: &CheckedExpr,
        arms: &[CheckedMatchArm],
        result_type: Type,
    ) -> Result<ValueId, LowerError> {
        let scrutinee_value = self.lower_expression(scrutinee)?;
        let scrutinee_local = self.store_temporary(scrutinee.ty, scrutinee_value)?;
        let result_local = self.allocate_temporary(result_type);
        let join = self.new_block();
        let last_arm = arms.len().saturating_sub(1);
        for (index, arm) in arms.iter().enumerate() {
            let body = self.new_block();
            let irrefutable_last = index == last_arm && pattern_is_irrefutable(&arm.pattern);
            let failure = if irrefutable_last {
                join
            } else {
                self.new_block()
            };
            self.lower_pattern(
                &arm.pattern,
                scrutinee_local,
                scrutinee.ty,
                body,
                failure,
                0,
            )?;
            self.switch_to(body);
            let value = self.lower_expression(&arm.value)?;
            self.emit(Inst::StoreLocal {
                local: result_local,
                value,
            })?;
            let Some(body_end) = self.current else {
                return Err(self.invalid("match arm has no current block", Some(arm.span.clone())));
            };
            self.terminate_in(body_end, Terminator::Goto(join))?;
            if !irrefutable_last {
                self.switch_to(failure);
            }
        }
        if arms
            .last()
            .is_some_and(|arm| !pattern_is_irrefutable(&arm.pattern))
        {
            self.terminate_in(
                self.current_or_error(&scrutinee.span)?,
                Terminator::Trap(TrapCode::InternalUnreachable),
            )?;
        }
        self.switch_to(join);
        self.load_temporary(result_local)
    }

    fn lower_pattern(
        &mut self,
        pattern: &CheckedPattern,
        subject: LocalId,
        subject_ty: Type,
        success: BlockId,
        failure: BlockId,
        depth: usize,
    ) -> Result<(), LowerError> {
        if depth >= 128 {
            return Err(self.invalid(
                "pattern nesting limit reached during MIR lowering",
                Some(pattern.span.clone()),
            ));
        }
        let current = self.current_or_error(&pattern.span)?;
        match &pattern.kind {
            CheckedPatternKind::Wildcard => self.terminate_in(current, Terminator::Goto(success)),
            CheckedPatternKind::Binding(local) => {
                let value = self.load_temporary(subject)?;
                self.emit(Inst::StoreLocal {
                    local: LocalId::new(local.as_u32()),
                    value,
                })?;
                self.terminate_in(current, Terminator::Goto(success))
            }
            CheckedPatternKind::Bool(value) => {
                let left = self.load_temporary(subject)?;
                let constant = self.new_value();
                self.emit_value(Inst::Const {
                    result: constant,
                    value: Constant::Bool(*value),
                })?;
                let condition = self.new_value();
                self.emit_value(Inst::Binary {
                    result: condition,
                    operator: BinaryOp::Equal,
                    left,
                    right: constant,
                })?;
                self.terminate_in(
                    current,
                    Terminator::Branch {
                        condition,
                        then_block: success,
                        else_block: failure,
                    },
                )
            }
            CheckedPatternKind::Int(value) => {
                let left = self.load_temporary(subject)?;
                let constant = self.new_value();
                self.emit_value(Inst::Const {
                    result: constant,
                    value: Constant::Integer {
                        value: *value,
                        ty: subject_ty,
                    },
                })?;
                let condition = self.new_value();
                self.emit_value(Inst::Binary {
                    result: condition,
                    operator: BinaryOp::Equal,
                    left,
                    right: constant,
                })?;
                self.terminate_in(
                    current,
                    Terminator::Branch {
                        condition,
                        then_block: success,
                        else_block: failure,
                    },
                )
            }
            CheckedPatternKind::Tuple(elements) => self.lower_tuple_pattern(
                elements,
                PatternSubject {
                    local: subject,
                    ty: subject_ty,
                },
                PatternTargets { success, failure },
                depth,
                &pattern.span,
            ),
            CheckedPatternKind::Constructor { target, payload } => self.lower_constructor_pattern(
                *target,
                payload,
                PatternSubject {
                    local: subject,
                    ty: subject_ty,
                },
                PatternTargets { success, failure },
                depth,
                &pattern.span,
            ),
        }
    }

    fn lower_tuple_pattern(
        &mut self,
        patterns: &[CheckedPattern],
        subject: PatternSubject,
        targets: PatternTargets,
        depth: usize,
        span: &Span,
    ) -> Result<(), LowerError> {
        let elements = match self.types.kind(subject.ty) {
            scatto_hir::TypeKind::Tuple(elements) => elements.clone(),
            _ => {
                return Err(self.invalid(
                    "tuple pattern lowered against a non-tuple type",
                    patterns.first().map(|pattern| pattern.span.clone()),
                ));
            }
        };
        if elements.len() != patterns.len() {
            return Err(self.invalid(
                "tuple pattern arity changed after checking",
                patterns.first().map(|pattern| pattern.span.clone()),
            ));
        }
        for (index, element_pattern) in patterns.iter().enumerate() {
            let element_ty = elements[index];
            let base = self.load_temporary(subject.local)?;
            let element = self.new_value();
            self.emit_value(Inst::Extract {
                result: element,
                base,
                index: index as u32,
            })?;
            let local = self.store_temporary(element_ty, element)?;
            let next = self.new_block();
            self.lower_pattern(
                element_pattern,
                local,
                element_ty,
                next,
                targets.failure,
                depth + 1,
            )?;
            self.switch_to(next);
        }
        let current = self.current_or_error(span)?;
        self.terminate_in(current, Terminator::Goto(targets.success))
    }

    fn lower_constructor_pattern(
        &mut self,
        target: Constructor,
        patterns: &[CheckedPattern],
        subject: PatternSubject,
        targets: PatternTargets,
        depth: usize,
        span: &Span,
    ) -> Result<(), LowerError> {
        let tag = constructor_tag(target);
        let payload_types = self.payload_types_for_tag(subject.ty, tag)?;
        if payload_types.len() != patterns.len() {
            return Err(self.invalid(
                "constructor pattern payload arity changed after checking",
                patterns.first().map(|pattern| pattern.span.clone()),
            ));
        }
        let payload_block = self.new_block();
        let current = self.current_or_error(span)?;
        let base = self.load_temporary(subject.local)?;
        self.terminate_in(
            current,
            Terminator::SwitchTag {
                value: base,
                cases: vec![(tag, payload_block)],
                default: targets.failure,
            },
        )?;
        self.switch_to(payload_block);
        for (index, payload_pattern) in patterns.iter().enumerate() {
            let payload_ty = payload_types[index];
            let base = self.load_temporary(subject.local)?;
            let payload = self.new_value();
            self.emit_value(Inst::ExtractVariant {
                result: payload,
                base,
                tag,
                index: index as u32,
            })?;
            let local = self.store_temporary(payload_ty, payload)?;
            let next = self.new_block();
            self.lower_pattern(
                payload_pattern,
                local,
                payload_ty,
                next,
                targets.failure,
                depth + 1,
            )?;
            self.switch_to(next);
        }
        let current = self.current_or_error(span)?;
        self.terminate_in(current, Terminator::Goto(targets.success))
    }

    fn payload_types_for_tag(&mut self, ty: Type, tag: u32) -> Result<Vec<Type>, LowerError> {
        let kind = self.types.kind(ty).clone();
        match kind {
            scatto_hir::TypeKind::Option(payload) => match tag {
                0 => Ok(Vec::new()),
                1 => Ok(vec![payload]),
                _ => Err(self.invalid("invalid Option tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::Result(ok, error) => match tag {
                0 => Ok(vec![error]),
                1 => Ok(vec![ok]),
                _ => Err(self.invalid("invalid Result tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::NumericError => match tag {
                0..=3 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid NumericError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::TextError | scatto_hir::TypeKind::CharsetError => match tag {
                0..=2 => Ok(Vec::new()),
                _ => Err(self.invalid(
                    "invalid text or charset error tag during MIR lowering",
                    None,
                )),
            },
            scatto_hir::TypeKind::IndexError | scatto_hir::TypeKind::CollectionError => match tag {
                0 => Ok(Vec::new()),
                _ => Err(self.invalid(
                    "invalid IndexError or CollectionError tag during MIR lowering",
                    None,
                )),
            },
            scatto_hir::TypeKind::FsError => match tag {
                0..=4 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid FsError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::EnvError => match tag {
                0 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid EnvError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::RandomError => match tag {
                0..=1 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid RandomError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::JsonError => match tag {
                0..=5 => Ok(vec![Type::String]),
                _ => Err(self.invalid("invalid JsonError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::TomlError => match tag {
                0 => Ok(vec![Type::Int]),
                1..=4 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid TomlError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::TomlSchemaError => match tag {
                0 => Ok(vec![Type::Int]),
                1..=4 => Ok(vec![Type::String]),
                5 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid TomlSchemaError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::RegexError => match tag {
                0..=5 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid RegexError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::CompressError => match tag {
                0..=1 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid CompressError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::ProcessError => match tag {
                0..=scatto_abi::process_bridge::PROCESS_REMOTE => Ok(Vec::new()),
                _ => Err(self.invalid("invalid ProcessError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::HtmlError => match tag {
                4 => Ok(vec![Type::Int]),
                0..=3 | 5..=7 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid HtmlError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::PathError => match tag {
                0..=1 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid PathError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::TaskError => match tag {
                0..=3 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid TaskError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::Opaque(scatto_hir::OpaqueKind::DbError) => {
                if tag < scatto_hir::DbErrorVariant::ALL.len() as u32 {
                    Ok(Vec::new())
                } else {
                    Err(self.invalid("invalid DbError tag during MIR lowering", None))
                }
            }
            scatto_hir::TypeKind::Opaque(scatto_hir::OpaqueKind::HttpError) => match tag {
                0..=9 => Ok(Vec::new()),
                _ => Err(self.invalid("invalid HttpError tag during MIR lowering", None)),
            },
            scatto_hir::TypeKind::Opaque(scatto_hir::OpaqueKind::HttpMethod) => {
                if tag < scatto_hir::ServerMethodVariant::ALL.len() as u32 {
                    Ok(Vec::new())
                } else {
                    Err(self.invalid("invalid HttpMethod tag during MIR lowering", None))
                }
            }
            scatto_hir::TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                let source = self
                    .declarations
                    .get(&declaration)
                    .copied()
                    .ok_or_else(|| {
                        self.invalid("invalid enum variant during MIR lowering", None)
                    })?;
                if source.type_parameters.len() != arguments.len() {
                    return Err(self.invalid("generic enum arity changed after checking", None));
                }
                let mut substitutions = BTreeMap::new();
                for (parameter, argument) in source.type_parameters.iter().zip(arguments) {
                    let Some(parameter_type) = parameter.ty else {
                        return Err(
                            self.invalid("generic enum parameter has no type identity", None)
                        );
                    };
                    let scatto_hir::TypeKind::Parameter(parameter_id) =
                        self.types.kind(parameter_type)
                    else {
                        return Err(self
                            .invalid("generic enum parameter has an invalid type identity", None));
                    };
                    substitutions.insert(*parameter_id, argument);
                }
                source
                    .variants
                    .get(tag as usize)
                    .map(|variant| {
                        variant
                            .payload
                            .iter()
                            .map(|payload| self.types.substitute(*payload, &substitutions))
                            .collect()
                    })
                    .ok_or_else(|| self.invalid("invalid enum variant during MIR lowering", None))
            }
            _ => Err(self.invalid("tagged pattern lowered against a non-tagged type", None)),
        }
    }

    fn lower_short_circuit(
        &mut self,
        operator: HirBinaryOp,
        left: &CheckedExpr,
        right: &CheckedExpr,
    ) -> Result<ValueId, LowerError> {
        let temporary = self.allocate_temporary(Type::Bool);
        let left_value = self.lower_expression(left)?;
        self.emit(Inst::StoreLocal {
            local: temporary,
            value: left_value,
        })?;
        let left_block = self.current_or_error(&left.span)?;

        let right_block = self.new_block();
        let short_block = self.new_block();
        let join_block = self.new_block();
        let (then_block, else_block) = match operator {
            HirBinaryOp::And => (right_block, short_block),
            HirBinaryOp::Or => (short_block, right_block),
            _ => {
                return Err(self.invalid(
                    "non-logical operator reached short-circuit lowering",
                    Some(left.span.clone()),
                ));
            }
        };
        self.terminate_in(
            left_block,
            Terminator::Branch {
                condition: left_value,
                then_block,
                else_block,
            },
        )?;

        self.switch_to(right_block);
        let right_value = self.lower_expression(right)?;
        self.emit(Inst::StoreLocal {
            local: temporary,
            value: right_value,
        })?;
        let Some(right_end) = self.current else {
            return Err(self.invalid(
                "short-circuit RHS has no current block",
                Some(right.span.clone()),
            ));
        };
        self.terminate_in(right_end, Terminator::Goto(join_block))?;

        self.switch_to(short_block);
        let result = self.new_value();
        let short_value = self.emit_value(Inst::Const {
            result,
            value: Constant::Bool(operator == HirBinaryOp::Or),
        })?;
        self.emit(Inst::StoreLocal {
            local: temporary,
            value: short_value,
        })?;
        let Some(short_end) = self.current else {
            return Err(self.invalid(
                "short-circuit fallback has no current block",
                Some(left.span.clone()),
            ));
        };
        self.terminate_in(short_end, Terminator::Goto(join_block))?;

        self.switch_to(join_block);
        let result = self.new_value();
        self.emit_value(Inst::LoadLocal {
            result,
            local: temporary,
        })
    }

    fn active_using_locals(&self) -> Vec<LocalId> {
        self.using_scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect()
    }

    fn active_using_len(&self) -> usize {
        self.using_scopes.iter().map(Vec::len).sum()
    }

    fn emit_cleanup_from(&mut self, depth: usize) -> Result<(), LowerError> {
        let active = self
            .using_scopes
            .iter()
            .flat_map(|scope| scope.iter().copied())
            .collect::<Vec<_>>();
        for local in active.into_iter().skip(depth).rev() {
            self.emit_resource_close(local)?;
        }
        Ok(())
    }

    fn emit_cleanup_from_scope(&mut self, scope: usize) -> Result<(), LowerError> {
        let Some(locals) = self.using_scopes.get(scope).cloned() else {
            return Ok(());
        };
        for local in locals.into_iter().rev() {
            self.emit_resource_close(local)?;
        }
        Ok(())
    }

    fn emit_resource_close(&mut self, local: LocalId) -> Result<(), LowerError> {
        let resource = self.new_value();
        self.emit_value(Inst::LoadLocal {
            result: resource,
            local,
        })?;
        let local_type = self
            .locals
            .get(local.as_u32() as usize)
            .map(|local| local.ty)
            .ok_or_else(|| LowerError::InvalidCheckedAst {
                message: "cleanup local is missing".to_owned(),
                span: None,
            })?;
        let result = self.new_value();
        if local_type == Type::HttpSession {
            self.emit_value(Inst::HttpSessionClose {
                result,
                session: resource,
            })?;
        } else if local_type == Type::ResponseStream {
            self.emit_value(Inst::HttpStreamClose {
                result,
                stream: resource,
            })?;
        } else {
            self.emit_value(Inst::ResourceClose { result, resource })?;
        }
        Ok(())
    }

    fn allocate_temporary(&mut self, ty: Type) -> LocalId {
        let id = LocalId::new(self.locals.len() as u32);
        self.locals.push(Local {
            id,
            name: None,
            ty,
            kind: LocalKind::Temporary,
        });
        id
    }

    fn store_temporary(&mut self, ty: Type, value: ValueId) -> Result<LocalId, LowerError> {
        let local = self.allocate_temporary(ty);
        self.emit(Inst::StoreLocal { local, value })?;
        Ok(local)
    }

    fn load_temporary(&mut self, local: LocalId) -> Result<ValueId, LowerError> {
        let result = self.new_value();
        self.emit_value(Inst::LoadLocal { result, local })
    }

    fn new_block(&mut self) -> BlockId {
        let id = BlockId::new(self.blocks.len() as u32);
        self.blocks.push(BlockDraft {
            id,
            instructions: Vec::new(),
            terminator: None,
        });
        id
    }

    fn switch_to(&mut self, block: BlockId) {
        self.current = Some(block);
    }

    fn current_or_error(&self, span: &Span) -> Result<BlockId, LowerError> {
        self.current.ok_or_else(|| {
            self.invalid(
                "expression or statement has no current MIR block",
                Some(span.clone()),
            )
        })
    }

    fn emit(&mut self, instruction: Inst) -> Result<(), LowerError> {
        let current = self
            .current
            .ok_or_else(|| self.invalid("instruction emitted after a terminator", None))?;
        self.blocks[current.as_u32() as usize]
            .instructions
            .push(instruction);
        Ok(())
    }

    fn emit_value(&mut self, instruction: Inst) -> Result<ValueId, LowerError> {
        let result = match &instruction {
            Inst::Const { result, .. }
            | Inst::StringLiteral { result, .. }
            | Inst::LoadLocal { result, .. }
            | Inst::Unary { result, .. }
            | Inst::Binary { result, .. }
            | Inst::CheckedNumeric { result, .. }
            | Inst::Aggregate { result, .. }
            | Inst::Extract { result, .. }
            | Inst::ExtractVariant { result, .. }
            | Inst::DistinctWrap { result, .. }
            | Inst::DistinctUnwrap { result, .. }
            | Inst::Call { result, .. }
            | Inst::TaskCreate { result, .. }
            | Inst::TaskAwait { result, .. }
            | Inst::TaskCombinator { result, .. }
            | Inst::TimeSleep { result, .. }
            | Inst::HttpDefaults { result }
            | Inst::HttpOptions { result, .. }
            | Inst::HttpHeader { result, .. }
            | Inst::HttpWithHeader { result, .. }
            | Inst::HttpSessionOptions { result, .. }
            | Inst::HttpWithRedirectOrigin { result, .. }
            | Inst::HttpRequest { result, .. }
            | Inst::ProcessCall { result, .. }
            | Inst::HttpValue { result, .. }
            | Inst::HttpBody { result, .. }
            | Inst::HttpClose { result, .. }
            | Inst::SqliteCall { result, .. }
            | Inst::HttpResponseHeaderValues { result, .. }
            | Inst::HttpResponseStatus { result, .. }
            | Inst::HttpSessionCreate { result, .. }
            | Inst::HttpStreamNext { result, .. }
            | Inst::HttpStreamStatus { result, .. }
            | Inst::HttpStreamHeaderValues { result, .. }
            | Inst::HttpStreamClose { result, .. }
            | Inst::HttpSessionClose { result, .. }
            | Inst::HttpServerValue { result, .. }
            | Inst::HttpServerStartTask { result, .. }
            | Inst::HttpServerStopTask { result, .. }
            | Inst::HttpServerRunTask { result, .. }
            | Inst::ConsolePrintInt { result, .. }
            | Inst::ConsolePrintString { result, .. }
            | Inst::TextCharCount { result, .. }
            | Inst::TextFromUtf8 { result, .. }
            | Inst::TextDecode { result, .. }
            | Inst::TextToUtf8 { result, .. }
            | Inst::TextSlice { result, .. }
            | Inst::ArrayEmpty { result, .. }
            | Inst::ArrayLen { result, .. }
            | Inst::ArrayGet { result, .. }
            | Inst::ArrayPush { result, .. }
            | Inst::ArraySet { result, .. }
            | Inst::ArraySlice { result, .. }
            | Inst::ArrayReverse { result, .. }
            | Inst::ArrayConcat { result, .. }
            | Inst::MapEmpty { result, .. }
            | Inst::MapGet { result, .. }
            | Inst::MapLen { result, .. }
            | Inst::MapKeys { result, .. }
            | Inst::MapValues { result, .. }
            | Inst::MapEntries { result, .. }
            | Inst::MapEntryAt { result, .. }
            | Inst::MapContainsKey { result, .. }
            | Inst::MapRemove { result, .. }
            | Inst::MapInsert { result, .. }
            | Inst::MapInsertUnique { result, .. }
            | Inst::FsOpen { result, .. }
            | Inst::FsRead { result, .. }
            | Inst::FsReadChunk { result, .. }
            | Inst::ResourceClose { result, .. }
            | Inst::FsWriteAtomic { result, .. }
            | Inst::EnvGet { result, .. }
            | Inst::EnvArgs { result }
            | Inst::PathNormalize { result, .. }
            | Inst::PathJoin { result, .. }
            | Inst::PathParent { result, .. }
            | Inst::PathFileName { result, .. }
            | Inst::PathExtension { result, .. }
            | Inst::PathStem { result, .. }
            | Inst::PathIsAbsolute { result, .. }
            | Inst::TimeMonotonicMs { result }
            | Inst::TimeUnixMs { result }
            | Inst::RandomSecureBytes { result, .. }
            | Inst::JsonParse { result, .. }
            | Inst::JsonDecode { result, .. }
            | Inst::JsonEncode { result, .. }
            | Inst::JsonStringify { result, .. }
            | Inst::CompressCall { result, .. }
            | Inst::JsonField { result, .. }
            | Inst::JsonHasField { result, .. }
            | Inst::JsonArrayLen { result, .. }
            | Inst::JsonObjectLen { result, .. }
            | Inst::JsonObjectKeys { result, .. }
            | Inst::JsonArrayGet { result, .. }
            | Inst::JsonAsString { result, .. }
            | Inst::JsonAsInt { result, .. }
            | Inst::JsonAsBool { result, .. }
            | Inst::JsonAsFloat { result, .. }
            | Inst::JsonIsNull { result, .. }
            | Inst::JsonBuild { result, .. }
            | Inst::TomlParse { result, .. }
            | Inst::TomlGetString { result, .. }
            | Inst::TomlGetInt { result, .. }
            | Inst::TomlGetBool { result, .. }
            | Inst::TomlApplySchema { result, .. }
            | Inst::RegexCompile { result, .. }
            | Inst::RegexIsMatch { result, .. }
            | Inst::RegexFind { result, .. }
            | Inst::RegexReplaceAll { result, .. }
            | Inst::HtmlParse { result, .. }
            | Inst::HtmlSelect { result, .. }
            | Inst::HtmlText { result, .. }
            | Inst::HtmlAttribute { result, .. }
            | Inst::TestAssertEqInt { result, .. }
            | Inst::TestAssertBool { result, .. } => *result,
            Inst::StoreLocal { .. } => {
                return Err(self.invalid("store instruction has no value result", None));
            }
        };
        self.emit(instruction)?;
        Ok(result)
    }

    fn terminate_in(&mut self, block: BlockId, terminator: Terminator) -> Result<(), LowerError> {
        let draft = &mut self.blocks[block.as_u32() as usize];
        if draft.terminator.is_some() {
            return Err(self.invalid("MIR block has multiple terminators", None));
        }
        draft.terminator = Some(terminator);
        if self.current == Some(block) {
            self.current = None;
        }
        Ok(())
    }

    fn http_task_payload(&mut self, result: Type) -> Type {
        self.types.tuple(vec![result, Type::U64])
    }

    fn await_task_type(&mut self, operand: &CheckedExpr) -> Option<Type> {
        if let CheckedExprKind::Call {
            target: CallTarget::Builtin(intrinsic),
            ..
        } = &operand.kind
            && intrinsic.is_http_task()
        {
            return intrinsic
                .http_awaited_result()
                .map(|payload| self.types.task(payload));
        }
        self.types.task_payload(operand.ty).map(|_| operand.ty)
    }

    fn new_value(&mut self) -> ValueId {
        let value = ValueId::new(self.next_value);
        self.next_value += 1;
        value
    }

    fn invalid(&self, message: &str, span: Option<Span>) -> LowerError {
        LowerError::InvalidCheckedAst {
            message: message.to_owned(),
            span,
        }
    }
}

fn refinement_checks(constraint: &scatto_hir::RefinementConstraint) -> Vec<(BinaryOp, i128)> {
    match constraint.op {
        RefinementOp::InRange => {
            let upper = constraint.upper.unwrap_or(constraint.constant);
            vec![
                (BinaryOp::GreaterEqual, constraint.constant),
                (BinaryOp::LessEqual, upper),
            ]
        }
        RefinementOp::Less => vec![(BinaryOp::Less, constraint.constant)],
        RefinementOp::LessEqual => vec![(BinaryOp::LessEqual, constraint.constant)],
        RefinementOp::Greater => vec![(BinaryOp::Greater, constraint.constant)],
        RefinementOp::GreaterEqual => vec![(BinaryOp::GreaterEqual, constraint.constant)],
        RefinementOp::Equal => vec![(BinaryOp::Equal, constraint.constant)],
        RefinementOp::NotEqual => vec![(BinaryOp::NotEqual, constraint.constant)],
    }
}

fn lower_binary_operator(operator: HirBinaryOp) -> Option<BinaryOp> {
    Some(match operator {
        HirBinaryOp::Add => BinaryOp::Add,
        HirBinaryOp::Subtract => BinaryOp::Subtract,
        HirBinaryOp::Multiply => BinaryOp::Multiply,
        HirBinaryOp::Divide => BinaryOp::Divide,
        HirBinaryOp::Remainder => BinaryOp::Remainder,
        HirBinaryOp::Less => BinaryOp::Less,
        HirBinaryOp::LessEqual => BinaryOp::LessEqual,
        HirBinaryOp::Greater => BinaryOp::Greater,
        HirBinaryOp::GreaterEqual => BinaryOp::GreaterEqual,
        HirBinaryOp::Equal => BinaryOp::Equal,
        HirBinaryOp::NotEqual => BinaryOp::NotEqual,
        HirBinaryOp::And | HirBinaryOp::Or => return None,
    })
}

fn path_instruction(function: BuiltinFunction, result: ValueId, input: ValueId) -> Inst {
    match function {
        BuiltinFunction::PathNormalize => Inst::PathNormalize { result, input },
        BuiltinFunction::PathParent => Inst::PathParent { result, input },
        BuiltinFunction::PathFileName => Inst::PathFileName { result, input },
        BuiltinFunction::PathExtension => Inst::PathExtension { result, input },
        BuiltinFunction::PathStem => Inst::PathStem { result, input },
        BuiltinFunction::PathIsAbsolute => Inst::PathIsAbsolute { result, input },
        _ => unreachable!("path_instruction is restricted to path builtins"),
    }
}

fn pattern_is_irrefutable(pattern: &CheckedPattern) -> bool {
    match &pattern.kind {
        CheckedPatternKind::Wildcard | CheckedPatternKind::Binding(_) => true,
        CheckedPatternKind::Tuple(elements) => elements.iter().all(pattern_is_irrefutable),
        CheckedPatternKind::Bool(_)
        | CheckedPatternKind::Int(_)
        | CheckedPatternKind::Constructor { .. } => false,
    }
}

fn constructor_tag(constructor: Constructor) -> u32 {
    match constructor {
        Constructor::Nominal { variant, .. } => variant,
        Constructor::NumericError(variant) => variant.index(),
        Constructor::TextError(variant) => variant.index(),
        Constructor::CharsetError(variant) => variant.index(),
        Constructor::IndexError(variant) => variant.index(),
        Constructor::CollectionError => 0,
        Constructor::FsError(variant) => variant.index(),
        Constructor::EnvError(variant) => variant.index(),
        Constructor::RandomError(variant) => variant.index(),
        Constructor::JsonError(variant) => variant.index(),
        Constructor::TomlError(variant) => variant.index(),
        Constructor::TomlSchemaError(variant) => variant.index(),
        Constructor::RegexError(variant) => variant.index(),
        Constructor::CompressError(variant) => variant.index(),
        Constructor::ProcessError(variant) => variant.index(),
        Constructor::HtmlError(variant) => variant.index(),
        Constructor::HttpError(variant) => variant.index(),
        Constructor::DbError(variant) => variant.index(),
        Constructor::HttpMethod(variant) | Constructor::ServerMethod(variant) => variant.index(),
        Constructor::ServerError(variant) => variant.index(),
        Constructor::ServerAction(variant) => variant.index(),
        Constructor::PathError(variant) => variant.index(),
        Constructor::TaskError(variant) => variant.index(),
        Constructor::OptionNone | Constructor::ResultErr => 0,
        Constructor::OptionSome | Constructor::ResultOk => 1,
    }
}

fn may_change_block(expression: &CheckedExpr) -> bool {
    match &expression.kind {
        CheckedExprKind::Unit
        | CheckedExprKind::Bool(_)
        | CheckedExprKind::Int(_)
        | CheckedExprKind::Float(_)
        | CheckedExprKind::String(_)
        | CheckedExprKind::Local(_) => false,
        CheckedExprKind::Group(inner) => may_change_block(inner),
        CheckedExprKind::Tuple(elements) => elements.iter().any(may_change_block),
        CheckedExprKind::Struct { fields, .. } => {
            fields.iter().any(|field| may_change_block(&field.value))
        }
        CheckedExprKind::Field { base, .. }
        | CheckedExprKind::DistinctValue { base }
        | CheckedExprKind::TupleField { base, .. } => may_change_block(base),
        CheckedExprKind::Call {
            target: CallTarget::Builtin(BuiltinFunction::ArrayContains),
            ..
        } => true,
        CheckedExprKind::Constructor { arguments, .. }
        | CheckedExprKind::Call { arguments, .. } => arguments.iter().any(may_change_block),
        CheckedExprKind::TaskIntrinsic { .. }
        | CheckedExprKind::TimeSleep { .. }
        | CheckedExprKind::ServerRun { .. }
        | CheckedExprKind::Try(_)
        | CheckedExprKind::Match { .. } => true,
        CheckedExprKind::Await(_) => true,
        CheckedExprKind::Unary(_, operand) => may_change_block(operand),
        CheckedExprKind::Binary(HirBinaryOp::And | HirBinaryOp::Or, _, _) => true,
        CheckedExprKind::Binary(_, left, right) => {
            may_change_block(left) || may_change_block(right)
        }
    }
}

#[cfg(test)]
mod condition_branch_tests {
    use super::*;

    fn lower_condition_config(source: &str, enabled: bool) -> Program {
        let analysis =
            scatto_hir::analyze([scatto_hir::ModuleSource::new("src/main.sctt", source)]);
        let checked = scatto_types::check(&analysis);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        let checked = checked.program.expect("checked program");
        lower_parts_with_condition_branches(
            &checked.modules,
            checked.types.clone(),
            checked.type_declarations.clone(),
            enabled,
        )
        .expect("MIR lowering")
    }

    fn function<'a>(program: &'a Program, name: &str) -> &'a Function {
        program
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect("named function")
    }

    #[test]
    fn condition_switch_defaults_on_and_accepts_disable_values() {
        assert!(condition_branches_enabled_from(None));
        assert!(condition_branches_enabled_from(Some("1")));
        assert!(condition_branches_enabled_from(Some("true")));
        assert!(!condition_branches_enabled_from(Some("0")));
        assert!(!condition_branches_enabled_from(Some("off")));
        assert!(!condition_branches_enabled_from(Some("false")));
    }

    #[test]
    fn disabling_condition_branches_restores_value_producing_condition_lowering() {
        let source = "\
fn choose(left: Bool, right: Bool) -> Int {
    if left && right {
        return 1
    } else {
        return 0
    }
}
fn value(left: Bool, right: Bool) -> Bool {
    return left && right
}
";
        let enabled = lower_condition_config(source, true);
        let disabled = lower_condition_config(source, false);

        let enabled_choose = function(&enabled, "choose");
        let disabled_choose = function(&disabled, "choose");
        assert!(
            !enabled_choose
                .locals
                .iter()
                .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
        );
        assert!(
            disabled_choose
                .locals
                .iter()
                .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
        );
        assert!(crate::verify(&enabled).is_ok());
        assert!(crate::verify(&disabled).is_ok());

        for program in [&enabled, &disabled] {
            assert!(
                function(program, "value")
                    .locals
                    .iter()
                    .any(|local| local.kind == LocalKind::Temporary && local.ty == Type::Bool)
            );
        }
    }
}
