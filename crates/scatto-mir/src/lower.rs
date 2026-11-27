use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use scatto_hir::{
    BinaryOp as HirBinaryOp, BuiltinFunction, CallTarget, FunctionId as HirFunctionId, Span, Type,
    UnaryOp as HirUnaryOp,
};
use scatto_types::{
    CheckedBlock, CheckedExpr, CheckedExprKind, CheckedFunction, CheckedProgram, CheckedStmt,
    ElseBranch,
};

use crate::model::{
    BinaryOp, Block, BlockId, Constant, Function, FunctionId, Inst, Local, LocalId, LocalKind,
    Program, Signature, Terminator, TrapCode, UnaryOp, ValueId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LowerError {
    InvalidCheckedAst { message: String, span: Option<Span> },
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
        }
    }
}

impl Error for LowerError {}

pub fn lower(program: &CheckedProgram) -> Result<Program, LowerError> {
    let mut function_ids = BTreeMap::new();
    let mut next_function = 0_u32;
    for module in &program.modules {
        for function in &module.functions {
            function_ids.insert(function.id, FunctionId::new(next_function));
            next_function += 1;
        }
    }

    let mut functions = Vec::with_capacity(function_ids.len());
    for module in &program.modules {
        let module_path = module.path.to_string();
        for function in &module.functions {
            let lowerer =
                FunctionLowerer::new(function, &module.source_path, &module_path, &function_ids);
            functions.push(lowerer.lower()?);
        }
    }
    Ok(Program { functions })
}

struct FunctionLowerer<'a> {
    checked: &'a CheckedFunction,
    source_path: &'a str,
    module_path: &'a str,
    function_ids: &'a BTreeMap<HirFunctionId, FunctionId>,
    locals: Vec<Local>,
    params: Vec<LocalId>,
    blocks: Vec<BlockDraft>,
    current: Option<BlockId>,
    next_value: u32,
    loops: Vec<LoopTargets>,
}

#[derive(Debug, Clone, Copy)]
struct LoopTargets {
    break_to: BlockId,
    continue_to: BlockId,
}

struct BlockDraft {
    id: BlockId,
    instructions: Vec<Inst>,
    terminator: Option<Terminator>,
}

impl<'a> FunctionLowerer<'a> {
    fn new(
        checked: &'a CheckedFunction,
        source_path: &'a str,
        module_path: &'a str,
        function_ids: &'a BTreeMap<HirFunctionId, FunctionId>,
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
            locals,
            params,
            blocks: Vec::new(),
            current: None,
            next_value: 0,
            loops: Vec::new(),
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
        for statement in &block.statements {
            if self.current.is_none() {
                return Err(self.invalid(
                    "checked AST contains a statement after a terminator",
                    Some(block.span.clone()),
                ));
            }
            self.lower_statement(statement)?;
        }
        Ok(self.current.is_some())
    }

    fn lower_statement(&mut self, statement: &CheckedStmt) -> Result<(), LowerError> {
        match statement {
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
            CheckedStmt::Break { span } => {
                let target = self
                    .loops
                    .last()
                    .map(|targets| targets.break_to)
                    .ok_or_else(|| {
                        self.invalid("break reached lowering outside a loop", Some(span.clone()))
                    })?;
                let current = self.current_or_error(span)?;
                self.terminate_in(current, Terminator::Goto(target))
            }
            CheckedStmt::Continue { span } => {
                let target = self
                    .loops
                    .last()
                    .map(|targets| targets.continue_to)
                    .ok_or_else(|| {
                        self.invalid(
                            "continue reached lowering outside a loop",
                            Some(span.clone()),
                        )
                    })?;
                let current = self.current_or_error(span)?;
                self.terminate_in(current, Terminator::Goto(target))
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
        let condition = self.lower_expression(condition)?;
        let then_id = self.new_block();
        let else_id = self.new_block();
        let branch_block = self.current_or_error(span)?;
        self.terminate_in(
            branch_block,
            Terminator::Branch {
                condition,
                then_block: then_id,
                else_block: else_id,
            },
        )?;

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

    fn lower_while(
        &mut self,
        condition: &CheckedExpr,
        body: &CheckedBlock,
        can_fall_through: bool,
        span: &Span,
    ) -> Result<(), LowerError> {
        let header = self.new_block();
        let body_id = self.new_block();
        let exit = self.new_block();
        let current = self.current_or_error(span)?;
        self.terminate_in(current, Terminator::Goto(header))?;

        self.switch_to(header);
        let condition = self.lower_expression(condition)?;
        let condition_block = self.current_or_error(span)?;
        self.terminate_in(
            condition_block,
            Terminator::Branch {
                condition,
                then_block: body_id,
                else_block: exit,
            },
        )?;

        self.switch_to(body_id);
        self.loops.push(LoopTargets {
            break_to: exit,
            continue_to: header,
        });
        let body_falls = self.lower_block(body)?;
        self.loops.pop();
        if body_falls {
            let Some(end) = self.current else {
                return Err(
                    self.invalid("falling loop body has no current block", Some(span.clone()))
                );
            };
            self.terminate_in(end, Terminator::Goto(header))?;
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
                    value: Constant::Int(*value),
                })
            }
            CheckedExprKind::Local(local) => {
                let result = self.new_value();
                self.emit_value(Inst::LoadLocal {
                    result,
                    local: LocalId::new(local.as_u32()),
                })
            }
            CheckedExprKind::Group(inner) => self.lower_expression(inner),
            CheckedExprKind::Call { target, arguments } => {
                let mut values = Vec::with_capacity(arguments.len());
                let mut temporaries = Vec::with_capacity(arguments.len());
                for (index, argument) in arguments.iter().enumerate() {
                    let value = self.lower_expression(argument)?;
                    let temporary = if arguments[index + 1..].iter().any(may_change_block) {
                        Some(self.store_temporary(argument.ty, value)?)
                    } else {
                        None
                    };
                    values.push(value);
                    temporaries.push(temporary);
                }
                for (value, temporary) in values.iter_mut().zip(temporaries) {
                    if let Some(temporary) = temporary {
                        *value = self.load_temporary(temporary)?;
                    }
                }
                match target {
                    CallTarget::Function(function) => {
                        let function = *self.function_ids.get(function).ok_or_else(|| {
                            self.invalid(
                                "call target has no MIR function ID",
                                Some(expression.span.clone()),
                            )
                        })?;
                        let result = self.new_value();
                        self.emit_value(Inst::Call {
                            result,
                            function,
                            arguments: values,
                        })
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
            | Inst::LoadLocal { result, .. }
            | Inst::Unary { result, .. }
            | Inst::Binary { result, .. }
            | Inst::Call { result, .. }
            | Inst::ConsolePrintInt { result, .. }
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

fn may_change_block(expression: &CheckedExpr) -> bool {
    match &expression.kind {
        CheckedExprKind::Unit
        | CheckedExprKind::Bool(_)
        | CheckedExprKind::Int(_)
        | CheckedExprKind::Local(_) => false,
        CheckedExprKind::Group(inner) => may_change_block(inner),
        CheckedExprKind::Call { arguments, .. } => arguments.iter().any(may_change_block),
        CheckedExprKind::Unary(_, operand) => may_change_block(operand),
        CheckedExprKind::Binary(HirBinaryOp::And | HirBinaryOp::Or, _, _) => true,
        CheckedExprKind::Binary(_, left, right) => {
            may_change_block(left) || may_change_block(right)
        }
    }
}
