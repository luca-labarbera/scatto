use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;

use scatto_hir::Type;

use crate::model::{
    BinaryOp, BlockId, Constant, Function, FunctionId, Inst, LocalId, Program, Terminator, UnaryOp,
    ValueId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyError {
    pub function: Option<FunctionId>,
    pub block: Option<BlockId>,
    pub message: String,
}

impl fmt::Display for VerifyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.function, self.block) {
            (Some(function), Some(block)) => write!(
                formatter,
                "invalid MIR in function {} block {}: {}",
                function.as_u32(),
                block.as_u32(),
                self.message
            ),
            (Some(function), None) => write!(
                formatter,
                "invalid MIR in function {}: {}",
                function.as_u32(),
                self.message
            ),
            _ => write!(formatter, "invalid MIR program: {}", self.message),
        }
    }
}

impl Error for VerifyError {}

pub fn verify(program: &Program) -> Result<(), VerifyError> {
    for (index, function) in program.functions.iter().enumerate() {
        if function.id.as_u32() as usize != index {
            return Err(program_error(
                "function IDs must be contiguous and match their vector index",
            ));
        }
        verify_function(program, function)?;
    }
    Ok(())
}

fn verify_function(program: &Program, function: &Function) -> Result<(), VerifyError> {
    verify_locals(function)?;
    verify_params(function)?;
    verify_blocks_shape(function)?;
    verify_reachability(function)?;
    let initialized = definite_initialization(function);
    verify_blocks(program, function, &initialized)?;
    Ok(())
}

fn verify_locals(function: &Function) -> Result<(), VerifyError> {
    for (index, local) in function.locals.iter().enumerate() {
        if local.id.as_u32() as usize != index {
            return Err(function_error(
                function,
                None,
                "local IDs must be contiguous and match their vector index",
            ));
        }
    }
    Ok(())
}

fn verify_params(function: &Function) -> Result<(), VerifyError> {
    if function.params.len() != function.signature.parameters.len() {
        return Err(function_error(
            function,
            None,
            "parameter-local count does not match the signature",
        ));
    }
    for (param, expected) in function
        .params
        .iter()
        .zip(function.signature.parameters.iter())
    {
        let Some(local) = find_local(function, *param) else {
            return Err(function_error(
                function,
                None,
                "parameter references a missing local",
            ));
        };
        if local.ty != *expected {
            return Err(function_error(
                function,
                None,
                "parameter local type does not match the signature",
            ));
        }
    }
    Ok(())
}

fn verify_blocks_shape(function: &Function) -> Result<(), VerifyError> {
    if function.entry.as_u32() as usize >= function.blocks.len() {
        return Err(function_error(
            function,
            None,
            "entry block is outside the block table",
        ));
    }
    for (index, block) in function.blocks.iter().enumerate() {
        if block.id.as_u32() as usize != index {
            return Err(function_error(
                function,
                Some(block.id),
                "block IDs must be contiguous and match their vector index",
            ));
        }
    }
    Ok(())
}

fn verify_reachability(function: &Function) -> Result<(), VerifyError> {
    let mut reachable = vec![false; function.blocks.len()];
    let mut pending = VecDeque::from([function.entry]);
    while let Some(block) = pending.pop_front() {
        if reachable[block.as_u32() as usize] {
            continue;
        }
        reachable[block.as_u32() as usize] = true;
        for successor in successors(function, block)? {
            pending.push_back(successor);
        }
    }
    for (index, is_reachable) in reachable.into_iter().enumerate() {
        if !is_reachable {
            return Err(function_error(
                function,
                Some(BlockId::new(index as u32)),
                "unreachable MIR block",
            ));
        }
    }
    Ok(())
}

fn successors(function: &Function, block_id: BlockId) -> Result<Vec<BlockId>, VerifyError> {
    let block = block(function, block_id)?;
    Ok(match &block.terminator {
        Terminator::Goto(target) => {
            require_block(function, *target)?;
            vec![*target]
        }
        Terminator::Branch {
            then_block,
            else_block,
            ..
        } => {
            require_block(function, *then_block)?;
            require_block(function, *else_block)?;
            vec![*then_block, *else_block]
        }
        Terminator::Return(_) | Terminator::Trap(_) => Vec::new(),
    })
}

fn definite_initialization(function: &Function) -> Vec<BTreeSet<LocalId>> {
    let count = function.blocks.len();
    let params: BTreeSet<_> = function.params.iter().copied().collect();
    let all: BTreeSet<_> = function.locals.iter().map(|local| local.id).collect();
    let mut incoming = vec![all.clone(); count];
    incoming[function.entry.as_u32() as usize] = params.clone();
    let mut outgoing = vec![params.clone(); count];

    loop {
        let mut changed = false;
        for block in &function.blocks {
            let mut local_set = incoming[block.id.as_u32() as usize].clone();
            for instruction in &block.instructions {
                if let Inst::StoreLocal { local, .. } = instruction {
                    local_set.insert(*local);
                }
            }
            if outgoing[block.id.as_u32() as usize] != local_set {
                outgoing[block.id.as_u32() as usize] = local_set;
            }
        }

        let mut next_incoming = incoming.clone();
        for block in &function.blocks {
            for target in block_successors(function, block.id) {
                let mut value = if target == function.entry {
                    params.clone()
                } else {
                    all.clone()
                };
                for predecessor in &function.blocks {
                    if block_successors(function, predecessor.id).contains(&target) {
                        value = value
                            .intersection(&outgoing[predecessor.id.as_u32() as usize])
                            .copied()
                            .collect();
                    }
                }
                if target != function.entry {
                    value.extend(params.iter().copied());
                }
                if next_incoming[target.as_u32() as usize] != value {
                    next_incoming[target.as_u32() as usize] = value;
                    changed = true;
                }
            }
        }
        incoming = next_incoming;
        if !changed {
            break;
        }
    }
    incoming
}

fn block_successors(function: &Function, block_id: BlockId) -> Vec<BlockId> {
    let Some(block) = function
        .blocks
        .get(block_id.as_u32() as usize)
        .filter(|block| block.id == block_id)
    else {
        return Vec::new();
    };
    match &block.terminator {
        Terminator::Goto(target) => vec![*target],
        Terminator::Branch {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        Terminator::Return(_) | Terminator::Trap(_) => Vec::new(),
    }
}

fn verify_blocks(
    program: &Program,
    function: &Function,
    initialized: &[BTreeSet<LocalId>],
) -> Result<(), VerifyError> {
    let mut seen_values = BTreeSet::new();
    for block in &function.blocks {
        let mut values = BTreeMap::<ValueId, Type>::new();
        let mut initialized = initialized[block.id.as_u32() as usize].clone();
        for instruction in &block.instructions {
            verify_instruction(
                program,
                function,
                block.id,
                instruction,
                &mut values,
                &mut seen_values,
                &mut initialized,
            )?;
        }
        verify_terminator(function, block.id, &block.terminator, &values)?;
    }
    Ok(())
}

fn verify_instruction(
    program: &Program,
    function: &Function,
    block: BlockId,
    instruction: &Inst,
    values: &mut BTreeMap<ValueId, Type>,
    seen_values: &mut BTreeSet<ValueId>,
    initialized: &mut BTreeSet<LocalId>,
) -> Result<(), VerifyError> {
    match instruction {
        Inst::Const { result, value } => define_value(
            function,
            block,
            *result,
            constant_type(*value),
            values,
            seen_values,
        ),
        Inst::LoadLocal { result, local } => {
            require_local(function, block, *local)?;
            if !initialized.contains(local) {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("load of uninitialized local {}", local.as_u32()),
                ));
            }
            let ty = find_local(function, *local)
                .ok_or_else(|| function_error(function, Some(block), "missing local"))?
                .ty;
            define_value(function, block, *result, ty, values, seen_values)
        }
        Inst::StoreLocal { local, value } => {
            let target = find_local(function, *local).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    format!("store to missing local {}", local.as_u32()),
                )
            })?;
            let actual = value_type(function, block, *value, values)?;
            if actual != target.ty {
                return Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "store type mismatch for local {}: expected {:?}, found {:?}",
                        local.as_u32(),
                        target.ty,
                        actual
                    ),
                ));
            }
            initialized.insert(*local);
            Ok(())
        }
        Inst::Unary {
            result,
            operator,
            operand,
        } => {
            let actual = value_type(function, block, *operand, values)?;
            let (expected, result_ty) = match operator {
                UnaryOp::Negate => (Type::Int, Type::Int),
                UnaryOp::Not => (Type::Bool, Type::Bool),
            };
            if actual != expected {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("unary operand type mismatch: expected {expected:?}, found {actual:?}"),
                ));
            }
            define_value(function, block, *result, result_ty, values, seen_values)
        }
        Inst::Binary {
            result,
            operator,
            left,
            right,
        } => {
            let left_ty = value_type(function, block, *left, values)?;
            let right_ty = value_type(function, block, *right, values)?;
            let result_ty = binary_result_type(function, block, *operator, left_ty, right_ty)?;
            define_value(function, block, *result, result_ty, values, seen_values)
        }
        Inst::Call {
            result,
            function: target,
            arguments,
        } => {
            let target_function = program
                .functions
                .get(target.as_u32() as usize)
                .filter(|candidate| candidate.id == *target)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        format!("call targets missing function {}", target.as_u32()),
                    )
                })?;
            if arguments.len() != target_function.signature.parameters.len() {
                return Err(function_error(
                    function,
                    Some(block),
                    "call argument count does not match the target signature",
                ));
            }
            for (argument, expected) in arguments
                .iter()
                .zip(target_function.signature.parameters.iter())
            {
                let actual = value_type(function, block, *argument, values)?;
                if actual != *expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!(
                            "call argument type mismatch: expected {:?}, found {:?}",
                            expected, actual
                        ),
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                target_function.signature.return_type,
                values,
                seen_values,
            )
        }
        Inst::ConsolePrintInt { result, argument } => {
            let argument_type = value_type(function, block, *argument, values)?;
            if argument_type != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("console print argument must be Int, found {argument_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::TestAssertEqInt {
            result,
            expected,
            actual,
        } => {
            for operand in [expected, actual] {
                let operand_type = value_type(function, block, *operand, values)?;
                if operand_type != Type::Int {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("test assert_eq_int operand must be Int, found {operand_type:?}"),
                    ));
                }
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::TestAssertBool { result, condition } => {
            let condition_type = value_type(function, block, *condition, values)?;
            if condition_type != Type::Bool {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("test assert_bool condition must be Bool, found {condition_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
    }
}

fn verify_terminator(
    function: &Function,
    block: BlockId,
    terminator: &Terminator,
    values: &BTreeMap<ValueId, Type>,
) -> Result<(), VerifyError> {
    match terminator {
        Terminator::Goto(target) => {
            require_block(function, *target)?;
        }
        Terminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            require_block(function, *then_block)?;
            require_block(function, *else_block)?;
            let ty = value_type(function, block, *condition, values)?;
            if ty != Type::Bool {
                return Err(function_error(
                    function,
                    Some(block),
                    "branch condition is not Bool",
                ));
            }
        }
        Terminator::Return(value) => match (function.signature.return_type, value) {
            (Type::Unit, None) => {}
            (Type::Unit, Some(value)) => {
                let ty = value_type(function, block, *value, values)?;
                if ty != Type::Unit {
                    return Err(function_error(
                        function,
                        Some(block),
                        "Unit return carries a non-Unit value",
                    ));
                }
            }
            (expected, Some(value)) => {
                let ty = value_type(function, block, *value, values)?;
                if ty != expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("return type mismatch: expected {expected:?}, found {ty:?}"),
                    ));
                }
            }
            (expected, None) => {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("non-Unit function returns no {expected:?} value"),
                ));
            }
        },
        Terminator::Trap(_) => {}
    }
    Ok(())
}

fn define_value(
    function: &Function,
    block: BlockId,
    result: ValueId,
    ty: Type,
    values: &mut BTreeMap<ValueId, Type>,
    seen_values: &mut BTreeSet<ValueId>,
) -> Result<(), VerifyError> {
    if values.contains_key(&result) || !seen_values.insert(result) {
        return Err(function_error(
            function,
            Some(block),
            format!("value {} is defined more than once", result.as_u32()),
        ));
    }
    values.insert(result, ty);
    Ok(())
}

fn value_type(
    function: &Function,
    block: BlockId,
    value: ValueId,
    values: &BTreeMap<ValueId, Type>,
) -> Result<Type, VerifyError> {
    values.get(&value).copied().ok_or_else(|| {
        function_error(
            function,
            Some(block),
            format!(
                "value {} is used before definition in this block",
                value.as_u32()
            ),
        )
    })
}

fn binary_result_type(
    function: &Function,
    block: BlockId,
    operator: BinaryOp,
    left: Type,
    right: Type,
) -> Result<Type, VerifyError> {
    match operator {
        BinaryOp::Add
        | BinaryOp::Subtract
        | BinaryOp::Multiply
        | BinaryOp::Divide
        | BinaryOp::Remainder => {
            if left == Type::Int && right == Type::Int {
                Ok(Type::Int)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("arithmetic operands must be Int, found {left:?} and {right:?}"),
                ))
            }
        }
        BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual => {
            if left == Type::Int && right == Type::Int {
                Ok(Type::Bool)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    "comparison operands must be Int",
                ))
            }
        }
        BinaryOp::Equal | BinaryOp::NotEqual => {
            if left == right {
                Ok(Type::Bool)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    "equality operands must have the same type",
                ))
            }
        }
    }
}

const fn constant_type(value: Constant) -> Type {
    match value {
        Constant::Unit => Type::Unit,
        Constant::Bool(_) => Type::Bool,
        Constant::Int(_) => Type::Int,
    }
}

fn require_local(function: &Function, block: BlockId, id: LocalId) -> Result<(), VerifyError> {
    if find_local(function, id).is_none() {
        return Err(function_error(
            function,
            Some(block),
            format!("instruction references missing local {}", id.as_u32()),
        ));
    }
    Ok(())
}

fn find_local(function: &Function, id: LocalId) -> Option<&crate::model::Local> {
    function
        .locals
        .get(id.as_u32() as usize)
        .filter(|local| local.id == id)
}

fn require_block(function: &Function, id: BlockId) -> Result<(), VerifyError> {
    if id.as_u32() as usize >= function.blocks.len()
        || function.blocks[id.as_u32() as usize].id != id
    {
        return Err(function_error(
            function,
            None,
            format!("terminator references missing block {}", id.as_u32()),
        ));
    }
    Ok(())
}

fn block(function: &Function, id: BlockId) -> Result<&crate::model::Block, VerifyError> {
    require_block(function, id)?;
    Ok(&function.blocks[id.as_u32() as usize])
}

fn program_error(message: impl Into<String>) -> VerifyError {
    VerifyError {
        function: None,
        block: None,
        message: message.into(),
    }
}

fn function_error(
    function: &Function,
    block: Option<BlockId>,
    message: impl Into<String>,
) -> VerifyError {
    VerifyError {
        function: Some(function.id),
        block,
        message: message.into(),
    }
}
