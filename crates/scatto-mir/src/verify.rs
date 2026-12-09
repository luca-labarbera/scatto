use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;

use scatto_abi::json_decode::MAX_TARGET_DEPTH;
use scatto_hir::{
    HirTypeDecl, NominalTypeId, OpaqueKind, Type, TypeDeclKind, TypeKind, Visibility,
};

use crate::layout::Layouts;
use crate::model::{
    ASYNC_FRAME_MAX_ALIGN, BinaryOp, BlockId, Constant, Function, FunctionId, HttpBodyMode,
    HttpServerValueOp, Inst, JsonDecodeProfile, JsonEncodeProfile, LocalId, NumericOp, Program,
    TaskCombinator, Terminator, TextDecodeMode, UnaryOp, ValueId,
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
    verify_type_declarations(program)?;
    let layouts = Layouts::new(program)
        .map_err(|error| program_error(format!("type layout is invalid: {error}")))?;
    for (index, function) in program.functions.iter().enumerate() {
        if function.id.as_u32() as usize != index {
            return Err(program_error(
                "function IDs must be contiguous and match their vector index",
            ));
        }
        verify_function(program, &layouts, function)?;
    }
    Ok(())
}

fn verify_type_declarations(program: &Program) -> Result<(), VerifyError> {
    let mut seen = BTreeSet::new();
    for declaration in &program.type_declarations {
        if !seen.insert(declaration.id) {
            return Err(program_error(format!(
                "type declaration {} is registered more than once",
                declaration.id.index()
            )));
        }
        if declaration.name.is_empty() {
            return Err(program_error("type declaration has an empty name"));
        }
        match declaration.kind {
            TypeDeclKind::Struct => {
                if !declaration.variants.is_empty() || declaration.underlying_type.is_some() {
                    return Err(program_error(format!(
                        "struct `{}` has enum variants or a distinct underlying type",
                        declaration.name
                    )));
                }
            }
            TypeDeclKind::Enum => {
                if !declaration.fields.is_empty() || declaration.underlying_type.is_some() {
                    return Err(program_error(format!(
                        "enum `{}` has struct fields or a distinct underlying type",
                        declaration.name
                    )));
                }
            }
            TypeDeclKind::Distinct => {
                if !declaration.fields.is_empty()
                    || !declaration.variants.is_empty()
                    || !declaration.type_parameters.is_empty()
                    || !declaration
                        .underlying_type
                        .is_some_and(Type::is_distinct_underlying)
                {
                    return Err(program_error(format!(
                        "distinct type `{}` has unsupported declaration metadata",
                        declaration.name
                    )));
                }
            }
            TypeDeclKind::Alias => {
                if !declaration.fields.is_empty()
                    || !declaration.variants.is_empty()
                    || !declaration.type_parameters.is_empty()
                    || declaration.underlying_type.is_none()
                {
                    return Err(program_error(format!(
                        "type alias `{}` has unsupported declaration metadata",
                        declaration.name
                    )));
                }
            }
        }
    }
    Ok(())
}

fn verify_function(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
) -> Result<(), VerifyError> {
    verify_locals(function)?;
    verify_params(function)?;
    verify_async_frame(layouts, function)?;
    verify_blocks_shape(function)?;
    verify_reachability(function)?;
    let initialized = definite_initialization(function);
    verify_blocks(program, layouts, function, &initialized)?;
    Ok(())
}

fn verify_async_frame(layouts: &Layouts, function: &Function) -> Result<(), VerifyError> {
    let Some(frame) = &function.async_frame else {
        return if function.is_async {
            Err(function_error(
                function,
                None,
                "async function has no frame description",
            ))
        } else {
            Ok(())
        };
    };
    if !function.is_async {
        return Err(function_error(
            function,
            None,
            "synchronous function has an async frame description",
        ));
    }
    if !frame.align.is_power_of_two() || frame.align > ASYNC_FRAME_MAX_ALIGN {
        return Err(function_error(
            function,
            None,
            "async frame alignment is outside the runtime ABI",
        ));
    }
    let expected = crate::frame::describe(function, frame.payload, layouts).map_err(|error| {
        function_error(
            function,
            None,
            format!("async frame cannot be recomputed: {error}"),
        )
    })?;
    for point in &frame.resume_points {
        if point.instruction != 0 {
            return Err(function_error(
                function,
                Some(point.block),
                "async resume point must start its block",
            ));
        }
        let block = function
            .blocks
            .get(point.block.as_u32() as usize)
            .filter(|block| block.id == point.block)
            .ok_or_else(|| {
                function_error(
                    function,
                    Some(point.block),
                    "async resume point references a missing block",
                )
            })?;
        let awaits = block
            .instructions
            .iter()
            .filter(|instruction| matches!(instruction, Inst::TaskAwait { .. }))
            .count();
        if matches!(block.terminator, Terminator::Checkpoint { .. }) {
            if !block.instructions.is_empty() {
                return Err(function_error(
                    function,
                    Some(point.block),
                    "async checkpoint block must be empty",
                ));
            }
            continue;
        }
        if awaits != 1 {
            return Err(function_error(
                function,
                Some(point.block),
                "async resume block must contain exactly one await",
            ));
        }
        let (Some(first), Some(second)) = (block.instructions.first(), block.instructions.get(1))
        else {
            return Err(function_error(
                function,
                Some(point.block),
                "async resume block must begin with its task reload",
            ));
        };
        let (
            Inst::LoadLocal {
                result: reloaded, ..
            },
            Inst::TaskAwait { task, .. },
        ) = (first, second)
        else {
            return Err(function_error(
                function,
                Some(point.block),
                "async resume block must begin with a task reload and await",
            ));
        };
        if reloaded != task {
            return Err(function_error(
                function,
                Some(point.block),
                "async resume block task reload must feed its await",
            ));
        }
    }
    if *frame != expected {
        return Err(function_error(
            function,
            None,
            "async frame description does not match its function",
        ));
    }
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
        Terminator::SwitchTag { cases, default, .. } => {
            require_block(function, *default)?;
            let mut targets = Vec::with_capacity(cases.len() + 1);
            for (_, target) in cases {
                require_block(function, *target)?;
                targets.push(*target);
            }
            targets.push(*default);
            targets
        }
        Terminator::Checkpoint { next, .. } => {
            if !function.is_async {
                return Err(function_error(
                    function,
                    Some(block_id),
                    "checkpoint terminator is only valid in an async function",
                ));
            }
            require_block(function, *next)?;
            vec![*next]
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
        Terminator::SwitchTag { cases, default, .. } => {
            let mut targets = cases.iter().map(|(_, target)| *target).collect::<Vec<_>>();
            targets.push(*default);
            targets
        }
        Terminator::Checkpoint { next, .. } => vec![*next],
        Terminator::Return(_) | Terminator::Trap(_) => Vec::new(),
    }
}

fn verify_blocks(
    program: &Program,
    layouts: &Layouts,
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
                layouts,
                function,
                block.id,
                instruction,
                &mut values,
                &mut seen_values,
                &mut initialized,
            )?;
        }
        verify_terminator(
            program,
            layouts,
            function,
            block.id,
            &block.terminator,
            &values,
            &initialized,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn verify_instruction(
    program: &Program,
    layouts: &Layouts,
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
            constant_type(program, function, block, *value)?,
            values,
            seen_values,
        ),
        Inst::StringLiteral { result, .. } => {
            define_value(function, block, *result, Type::String, values, seen_values)
        }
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
            match operator {
                UnaryOp::Negate => {
                    if !is_numeric_type(program, actual) {
                        return Err(function_error(
                            function,
                            Some(block),
                            format!("unary minus requires a numeric operand, found {actual:?}"),
                        ));
                    }
                    define_value(function, block, *result, actual, values, seen_values)
                }
                UnaryOp::Not => {
                    if actual != Type::Bool {
                        return Err(function_error(
                            function,
                            Some(block),
                            format!("logical not requires Bool, found {actual:?}"),
                        ));
                    }
                    define_value(function, block, *result, Type::Bool, values, seen_values)
                }
            }
        }
        Inst::Binary {
            result,
            operator,
            left,
            right,
        } => {
            let left_ty = value_type(function, block, *left, values)?;
            let right_ty = value_type(function, block, *right, values)?;
            let result_ty = binary_result_type(
                program, layouts, function, block, *operator, left_ty, right_ty,
            )?;
            define_value(function, block, *result, result_ty, values, seen_values)
        }
        Inst::CheckedNumeric {
            result,
            operator,
            arguments,
        } => {
            let (expected_arguments, result_ty) = match operator {
                NumericOp::CheckedAdd
                | NumericOp::CheckedSub
                | NumericOp::CheckedMul
                | NumericOp::CheckedDiv => (2, Type::IntNumericResult),
                NumericOp::ToI32 => (1, Type::I32NumericResult),
            };
            if arguments.len() != expected_arguments {
                return Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "checked numeric operation expects {expected_arguments} argument(s), found {}",
                        arguments.len()
                    ),
                ));
            }
            for argument in arguments {
                let actual = value_type(function, block, *argument, values)?;
                if actual != Type::Int {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("checked numeric argument must be Int, found {actual:?}"),
                    ));
                }
            }
            define_value(function, block, *result, result_ty, values, seen_values)
        }
        Inst::Aggregate {
            result,
            ty,
            variant,
            fields,
        } => {
            let field_types =
                aggregate_field_types(program, layouts, *ty, *variant, function, block)?;
            if fields.len() != field_types.len() {
                return Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "aggregate field count mismatch: expected {}, found {}",
                        field_types.len(),
                        fields.len()
                    ),
                ));
            }
            for (field, expected) in fields.iter().zip(field_types.iter()) {
                let actual = value_type(function, block, *field, values)?;
                if actual != *expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!(
                            "aggregate field type mismatch: expected {expected:?}, found {actual:?}"
                        ),
                    ));
                }
            }
            define_value(function, block, *result, *ty, values, seen_values)
        }
        Inst::Extract {
            result,
            base,
            index,
        } => {
            let base_ty = value_type(function, block, *base, values)?;
            let fields = extractable_field_types(program, layouts, base_ty, function, block)?;
            let ty = fields.get(*index as usize).copied().ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    format!("field index {index} is outside the aggregate layout"),
                )
            })?;
            define_value(function, block, *result, ty, values, seen_values)
        }
        Inst::ExtractVariant {
            result,
            base,
            tag,
            index,
        } => {
            let base_ty = value_type(function, block, *base, values)?;
            let payload = tag_payload_types(program, layouts, base_ty, *tag, function, block)?;
            let ty = payload.get(*index as usize).copied().ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    format!("variant {tag} payload index {index} is outside the layout"),
                )
            })?;
            define_value(function, block, *result, ty, values, seen_values)
        }
        Inst::DistinctWrap {
            result,
            declaration,
            value,
        } => {
            let info = declaration_info(program, *declaration, function, block)?;
            let underlying = info
                .underlying_type
                .filter(|underlying| underlying.is_distinct_underlying())
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "distinct wrap targets an invalid declaration",
                    )
                })?;
            if info.kind != TypeDeclKind::Distinct {
                return Err(function_error(
                    function,
                    Some(block),
                    "distinct wrap targets an invalid declaration",
                ));
            }
            if value_type(function, block, *value, values)? != underlying {
                return Err(function_error(
                    function,
                    Some(block),
                    "distinct wrap input must have the exact underlying type",
                ));
            }
            let distinct = program.types.nominal_type(*declaration).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "distinct type is missing from the type table",
                )
            })?;
            define_value(function, block, *result, distinct, values, seen_values)
        }
        Inst::DistinctUnwrap {
            result,
            declaration,
            value,
        } => {
            let info = declaration_info(program, *declaration, function, block)?;
            let underlying = info
                .underlying_type
                .filter(|underlying| underlying.is_distinct_underlying())
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "distinct unwrap targets an invalid declaration",
                    )
                })?;
            if info.kind != TypeDeclKind::Distinct {
                return Err(function_error(
                    function,
                    Some(block),
                    "distinct unwrap targets an invalid declaration",
                ));
            }
            let expected = program.types.nominal_type(*declaration).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "distinct type is missing from the type table",
                )
            })?;
            if value_type(function, block, *value, values)? != expected {
                return Err(function_error(
                    function,
                    Some(block),
                    "distinct unwrap input has the wrong nominal type",
                ));
            }
            define_value(function, block, *result, underlying, values, seen_values)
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
            if target_function.is_async {
                return Err(function_error(
                    function,
                    Some(block),
                    "direct call targets an async function; use TaskCreate",
                ));
            }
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
        Inst::TaskCreate {
            result,
            function: target,
            arguments,
            payload,
        } => {
            let target_function = program
                .functions
                .get(target.as_u32() as usize)
                .filter(|candidate| candidate.id == *target)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        format!("task creation targets missing function {}", target.as_u32()),
                    )
                })?;
            if !target_function.is_async {
                return Err(function_error(
                    function,
                    Some(block),
                    "TaskCreate targets a synchronous function",
                ));
            }
            if arguments.len() != target_function.signature.parameters.len() {
                return Err(function_error(
                    function,
                    Some(block),
                    "task argument count does not match the target signature",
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
                            "task argument type mismatch: expected {:?}, found {:?}",
                            expected, actual
                        ),
                    ));
                }
            }
            let fields = layouts.fields(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "task payload has no aggregate layout",
                )
            })?;
            let mut expected_fields = vec![target_function.signature.return_type];
            expected_fields.extend(target_function.signature.parameters.iter().copied());
            if fields != expected_fields {
                return Err(function_error(
                    function,
                    Some(block),
                    "task payload fields do not match parameters plus result",
                ));
            }
            if target_function
                .async_frame
                .as_ref()
                .is_none_or(|frame| frame.payload != *payload)
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "task payload type does not match the target async frame",
                ));
            }
            let task_type = program
                .types
                .task_type(target_function.signature.return_type)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "task payload type has no matching Task type",
                    )
                })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::TaskAwait {
            result,
            task,
            destination,
        } => {
            if !function.is_async {
                return Err(function_error(
                    function,
                    Some(block),
                    "TaskAwait is only valid in an async function",
                ));
            }
            let task_type = value_type(function, block, *task, values)?;
            let payload = program.types.task_payload(task_type).ok_or_else(|| {
                function_error(function, Some(block), "TaskAwait operand is not a Task")
            })?;
            let destination = function
                .locals
                .get(destination.as_u32() as usize)
                .filter(|local| local.id == *destination)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "TaskAwait destination does not name a frame local",
                    )
                })?;
            if destination.ty != payload {
                return Err(function_error(
                    function,
                    Some(block),
                    "TaskAwait destination type does not match the awaited result",
                ));
            }
            define_value(function, block, *result, payload, values, seen_values)
        }
        Inst::TaskCombinator {
            result,
            combinator,
            destination,
            first,
            second,
            first_output,
            second_output,
            error_output,
        } => {
            if !function.is_async {
                return Err(function_error(
                    function,
                    Some(block),
                    "TaskCombinator is only valid in an async function",
                ));
            }
            let destination = function
                .locals
                .get(destination.as_u32() as usize)
                .filter(|local| local.id == *destination)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "TaskCombinator destination does not name a frame local",
                    )
                })?;
            let first_task_type = value_type(function, block, *first, values)?;
            let first_payload = program.types.task_payload(first_task_type).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "TaskCombinator first operand is not a Task",
                )
            })?;
            let second_payload = match combinator {
                TaskCombinator::Timeout => {
                    let value = second.ok_or_else(|| {
                        function_error(
                            function,
                            Some(block),
                            "TaskCombinator timeout has no timeout value",
                        )
                    })?;
                    if value_type(function, block, value, values)? != Type::Int {
                        return Err(function_error(
                            function,
                            Some(block),
                            "TaskCombinator timeout value is not Int",
                        ));
                    }
                    None
                }
                TaskCombinator::Join2 | TaskCombinator::TryJoin2 => {
                    let value = second.ok_or_else(|| {
                        function_error(
                            function,
                            Some(block),
                            "TaskCombinator join has no second task",
                        )
                    })?;
                    let second_task_type = value_type(function, block, value, values)?;
                    Some(
                        program
                            .types
                            .task_payload(second_task_type)
                            .ok_or_else(|| {
                                function_error(
                                    function,
                                    Some(block),
                                    "TaskCombinator second operand is not a Task",
                                )
                            })?,
                    )
                }
            };
            let first_output = function
                .locals
                .get(first_output.as_u32() as usize)
                .filter(|local| local.id == *first_output)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "TaskCombinator first output is not a frame local",
                    )
                })?;
            if first_output.ty != first_payload {
                return Err(function_error(
                    function,
                    Some(block),
                    "TaskCombinator first output type does not match its payload",
                ));
            }
            match (combinator, second_output, second_payload) {
                (TaskCombinator::Timeout, None, None) => {}
                (
                    TaskCombinator::Join2 | TaskCombinator::TryJoin2,
                    Some(second_output),
                    Some(second_payload),
                ) => {
                    let second_output = function
                        .locals
                        .get(second_output.as_u32() as usize)
                        .filter(|local| local.id == *second_output)
                        .ok_or_else(|| {
                            function_error(
                                function,
                                Some(block),
                                "TaskCombinator second output is not a frame local",
                            )
                        })?;
                    if second_output.ty != second_payload {
                        return Err(function_error(
                            function,
                            Some(block),
                            "TaskCombinator second output type does not match its payload",
                        ));
                    }
                }
                _ => {
                    return Err(function_error(
                        function,
                        Some(block),
                        "TaskCombinator output shape is inconsistent",
                    ));
                }
            }
            match (combinator, error_output) {
                (TaskCombinator::TryJoin2, Some(error_output)) => {
                    let scatto_hir::TypeKind::Result(_, error) = program.types.kind(first_payload)
                    else {
                        return Err(function_error(
                            function,
                            Some(block),
                            "TaskCombinator try_join2 first payload is not a Result",
                        ));
                    };
                    let error_output = function
                        .locals
                        .get(error_output.as_u32() as usize)
                        .filter(|local| local.id == *error_output)
                        .ok_or_else(|| {
                            function_error(
                                function,
                                Some(block),
                                "TaskCombinator error output is not a frame local",
                            )
                        })?;
                    if error_output.ty != *error {
                        return Err(function_error(
                            function,
                            Some(block),
                            "TaskCombinator error output type does not match the Result error",
                        ));
                    }
                }
                (TaskCombinator::Join2 | TaskCombinator::Timeout, None) => {}
                _ => {
                    return Err(function_error(
                        function,
                        Some(block),
                        "TaskCombinator error output shape is inconsistent",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                destination.ty,
                values,
                seen_values,
            )
        }
        Inst::TimeSleep {
            result,
            delay,
            payload,
        } => {
            if !function.is_async {
                return Err(function_error(
                    function,
                    Some(block),
                    "TimeSleep is only valid in an async function",
                ));
            }
            if value_type(function, block, *delay, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "time.sleep delay must be Int",
                ));
            }
            if !matches!(
                program.types.kind(*payload),
                TypeKind::Result(Type::Unit, Type::TaskError)
            ) {
                return Err(function_error(
                    function,
                    Some(block),
                    "time.sleep payload must be Result<Unit,TaskError>",
                ));
            }
            if layouts
                .layout(*payload)
                .is_none_or(|layout| layout.size() != 8)
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "time.sleep payload must have an 8-byte native layout",
                ));
            }
            let task_type = program.types.task_type(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "time.sleep payload has no matching Task type",
                )
            })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::HttpDefaults { result } => define_value(
            function,
            block,
            *result,
            Type::RequestOptions,
            values,
            seen_values,
        ),
        Inst::HttpOptions {
            result,
            timeout,
            redirects,
            body_limit,
        } => {
            for (value, label) in [
                (timeout, "timeout"),
                (redirects, "redirects"),
                (body_limit, "body limit"),
            ] {
                if value_type(function, block, *value, values)? != Type::Int {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("http.options {label} must be Int"),
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::RequestOptions,
                values,
                seen_values,
            )
        }
        Inst::HttpHeader {
            result,
            name,
            value,
        } => {
            if value_type(function, block, *name, values)? != Type::String
                || value_type(function, block, *value, values)? != Type::String
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.header name and value must be String",
                ));
            }
            define_value(function, block, *result, Type::Header, values, seen_values)
        }
        Inst::HttpWithHeader {
            result,
            options,
            header,
        } => {
            if value_type(function, block, *options, values)? != Type::RequestOptions {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.with_header options must be RequestOptions",
                ));
            }
            if value_type(function, block, *header, values)? != Type::Header {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.with_header header must be Header",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::RequestOptions,
                values,
                seen_values,
            )
        }
        Inst::HttpSessionOptions {
            result,
            max_idle_connections,
            max_idle_connections_per_host,
            max_idle_age_ms,
            cookie_jar,
        } => {
            for (value, label) in [
                (max_idle_connections, "max idle connections"),
                (
                    max_idle_connections_per_host,
                    "max idle connections per host",
                ),
                (max_idle_age_ms, "max idle age"),
            ] {
                if value_type(function, block, *value, values)? != Type::Int {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("http.session_options {label} must be Int"),
                    ));
                }
            }
            if value_type(function, block, *cookie_jar, values)? != Type::Bool {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.session_options cookie jar flag must be Bool",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::SessionOptionsResult,
                values,
                seen_values,
            )
        }
        Inst::HttpWithRedirectOrigin {
            result,
            options,
            origin,
        } => {
            if value_type(function, block, *options, values)? != Type::SessionOptions {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.with_redirect_origin options must be SessionOptions",
                ));
            }
            if value_type(function, block, *origin, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.with_redirect_origin origin must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::SessionOptionsResult,
                values,
                seen_values,
            )
        }
        Inst::HttpRequest {
            result,
            session,
            method_and_body,
            url,
            options,
            stream,
            payload,
        } => {
            if *stream && session.is_none() {
                return Err(function_error(
                    function,
                    Some(block),
                    "HTTP stream requires an HttpSession",
                ));
            }
            if let Some(session) = session
                && value_type(function, block, *session, values)? != Type::HttpSession
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "HTTP session must be HttpSession",
                ));
            }
            if let Some((method, body)) = method_and_body
                && (value_type(function, block, *method, values)? != Type::HttpMethod
                    || value_type(function, block, *body, values)? != Type::Bytes)
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "HTTP request needs an HttpMethod and Bytes",
                ));
            }
            if value_type(function, block, *url, values)? != Type::String
                || value_type(function, block, *options, values)? != Type::RequestOptions
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "HTTP request needs a String URL and RequestOptions",
                ));
            }
            let awaited = if *stream {
                Type::ResponseStreamHttpResult
            } else {
                Type::ResponseHttpResult
            };
            if layouts.fields(*payload).as_deref() != Some(&[awaited, Type::U64]) {
                return Err(function_error(
                    function,
                    Some(block),
                    "HTTP request task payload must contain its Result and request id",
                ));
            }
            let task_type = program.types.task_type(awaited).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "HTTP request awaited Result has no Task type",
                )
            })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::HttpValue {
            result,
            builtin,
            arguments,
        } => {
            let parameters = builtin.parameter_types();
            if !builtin.is_http_value() || arguments.len() != parameters.len() {
                return Err(function_error(
                    function,
                    Some(block),
                    "invalid HTTP value operation",
                ));
            }
            for (argument, expected) in arguments.iter().zip(parameters) {
                if value_type(function, block, *argument, values)? != *expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "HTTP value operand has the wrong type",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                builtin.return_type(),
                values,
                seen_values,
            )
        }
        Inst::ProcessCall { result, arguments } => {
            let builtin = scatto_hir::BuiltinFunction::ProcessCall;
            for (argument, expected) in arguments.iter().zip(builtin.parameter_types()) {
                if value_type(function, block, *argument, values)? != *expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "process.call operand has the wrong type",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                builtin.return_type(),
                values,
                seen_values,
            )
        }
        Inst::HttpBody {
            result,
            mode,
            response,
            max_bytes,
            payload,
        } => {
            if value_type(function, block, *response, values)? != Type::Response {
                return Err(function_error(
                    function,
                    Some(block),
                    "http body operation response must be Response",
                ));
            }
            if value_type(function, block, *max_bytes, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "http body limit must be Int",
                ));
            }
            let awaited = match mode {
                HttpBodyMode::Bytes => Type::BytesHttpResult,
                HttpBodyMode::Text => Type::StringHttpResult,
            };
            let fields = layouts.fields(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http body payload has no aggregate layout",
                )
            })?;
            if fields != [awaited, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http body payload must contain its Result and request id",
                ));
            }
            let task_type = program.types.task_type(awaited).ok_or_else(|| {
                function_error(function, Some(block), "http body Result has no Task type")
            })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::HttpClose { result, response } => {
            if value_type(function, block, *response, values)? != Type::Response {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.close argument must be Response",
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::SqliteCall {
            result,
            builtin,
            arguments,
            result_type,
        } => {
            let expected = builtin.parameter_types();
            if arguments.len() != expected.len() {
                return Err(function_error(
                    function,
                    Some(block),
                    "SQLite builtin has wrong arity",
                ));
            }
            for (argument, expected) in arguments.iter().zip(expected) {
                if value_type(function, block, *argument, values)? != *expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "SQLite builtin argument has wrong type",
                    ));
                }
            }
            if builtin.return_type() != *result_type {
                return Err(function_error(
                    function,
                    Some(block),
                    "SQLite builtin result type mismatch",
                ));
            }
            define_value(function, block, *result, *result_type, values, seen_values)
        }
        Inst::HttpResponseHeaderValues {
            result,
            response,
            name,
        } => {
            if value_type(function, block, *response, values)? != Type::Response {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.response_header_values argument must be Response",
                ));
            }
            if value_type(function, block, *name, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.response_header_values name must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringArray,
                values,
                seen_values,
            )
        }
        Inst::HttpResponseStatus { result, response } => {
            if value_type(function, block, *response, values)? != Type::Response {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.response_status argument must be Response",
                ));
            }
            define_value(function, block, *result, Type::Int, values, seen_values)
        }
        Inst::HttpSessionCreate { result, options } => {
            if value_type(function, block, *options, values)? != Type::SessionOptions {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.session options must be SessionOptions",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::HttpSessionResult,
                values,
                seen_values,
            )
        }
        Inst::HttpStreamNext {
            result,
            stream,
            max_chunk_bytes,
            payload,
        } => {
            if value_type(function, block, *stream, values)? != Type::ResponseStream {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_next stream must be ResponseStream",
                ));
            }
            if value_type(function, block, *max_chunk_bytes, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_next chunk limit must be Int",
                ));
            }
            let fields = layouts.fields(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http.stream_next payload has no aggregate layout",
                )
            })?;
            if fields != [Type::StreamChunkHttpResult, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_next payload must contain its Result and request id",
                ));
            }
            let task_type = program
                .types
                .task_type(Type::StreamChunkHttpResult)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "http.stream_next awaited Result has no Task type",
                    )
                })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::HttpStreamStatus { result, stream } => {
            if value_type(function, block, *stream, values)? != Type::ResponseStream {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_status argument must be ResponseStream",
                ));
            }
            define_value(function, block, *result, Type::Int, values, seen_values)
        }
        Inst::HttpStreamHeaderValues {
            result,
            stream,
            name,
        } => {
            if value_type(function, block, *stream, values)? != Type::ResponseStream {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_header_values stream must be ResponseStream",
                ));
            }
            if value_type(function, block, *name, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_header_values name must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringArray,
                values,
                seen_values,
            )
        }
        Inst::HttpStreamClose { result, stream } => {
            if value_type(function, block, *stream, values)? != Type::ResponseStream {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.stream_close argument must be ResponseStream",
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::HttpSessionClose { result, session } => {
            if value_type(function, block, *session, values)? != Type::HttpSession {
                return Err(function_error(
                    function,
                    Some(block),
                    "http.session_close argument must be HttpSession",
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::HttpServerValue {
            result,
            op,
            arguments,
        } => {
            if arguments.len() != op.arity() {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server value operation has the wrong argument count",
                ));
            }
            for argument in arguments {
                let _ = value_type(function, block, *argument, values)?;
            }
            if (*op == HttpServerValueOp::ActionReply || *op == HttpServerValueOp::ActionStop)
                && value_type(function, block, arguments[0], values)? != Type::ServerResponse
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "server action payload must be ServerResponse",
                ));
            }
            define_value(
                function,
                block,
                *result,
                op.result_type(),
                values,
                seen_values,
            )
        }
        Inst::HttpServerStartTask {
            result,
            options,
            routes,
            payload,
        } => {
            if value_type(function, block, *options, values)? != Type::ServerOptions {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.start options must be ServerOptions",
                ));
            }
            if value_type(function, block, *routes, values)? != Type::ServerRouteArray {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.start routes must be Array<ServerRoute>",
                ));
            }
            let fields = layouts.fields(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http_server.start payload has no layout",
                )
            })?;
            if fields != [Type::ServerHandleResult, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.start payload has an invalid layout",
                ));
            }
            let task_type = program
                .types
                .task_type(Type::ServerHandleResult)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "http_server.start result has no Task type",
                    )
                })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::HttpServerStopTask {
            result,
            server,
            payload,
        } => {
            if value_type(function, block, *server, values)? != Type::Server {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.stop argument must be Server",
                ));
            }
            let fields = layouts.fields(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http_server.stop payload has no layout",
                )
            })?;
            if fields != [Type::ServerUnitResult, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.stop payload has an invalid layout",
                ));
            }
            let task_type = program
                .types
                .task_type(Type::ServerUnitResult)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "http_server.stop result has no Task type",
                    )
                })?;
            define_value(function, block, *result, task_type, values, seen_values)
        }
        Inst::HttpServerRunTask {
            result,
            server,
            handler,
            payload,
            next_payload,
            reply_payload,
        } => {
            if value_type(function, block, *server, values)? != Type::Server {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.run argument must be Server",
                ));
            }
            let Some(handler) = program
                .functions
                .get(handler.as_u32() as usize)
                .filter(|function| function.id == *handler)
            else {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.run handler is missing",
                ));
            };
            if !handler.is_async
                || handler.signature.parameters != [Type::Int, Type::ServerRequest]
                || handler.signature.return_type != Type::ServerActionResult
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.run handler has an invalid signature",
                ));
            }
            let fields = layouts.fields(*payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http_server.run payload has no layout",
                )
            })?;
            if fields != [Type::ServerUnitResult, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.run payload has an invalid layout",
                ));
            }
            let next_fields = layouts.fields(*next_payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http_server.run next payload has no layout",
                )
            })?;
            if next_fields != [Type::ServerRequestResult, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.run next payload has an invalid layout",
                ));
            }
            let reply_fields = layouts.fields(*reply_payload).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "http_server.run reply payload has no layout",
                )
            })?;
            if reply_fields != [Type::ServerUnitResult, Type::U64] {
                return Err(function_error(
                    function,
                    Some(block),
                    "http_server.run reply payload has an invalid layout",
                ));
            }
            let task_type = program
                .types
                .task_type(Type::ServerUnitResult)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "http_server.run result has no Task type",
                    )
                })?;
            define_value(function, block, *result, task_type, values, seen_values)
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
        Inst::ConsolePrintString { result, argument } => {
            let argument_type = value_type(function, block, *argument, values)?;
            if argument_type != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("string print argument must be String, found {argument_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::TextCharCount { result, argument } => {
            let argument_type = value_type(function, block, *argument, values)?;
            if argument_type != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("character count argument must be String, found {argument_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Int, values, seen_values)
        }
        Inst::TextFromUtf8 { result, argument } => {
            let argument_type = value_type(function, block, *argument, values)?;
            if argument_type != Type::Bytes {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("UTF-8 conversion argument must be Bytes, found {argument_type:?}"),
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringTextResult,
                values,
                seen_values,
            )
        }
        Inst::TextDecode {
            result,
            input,
            encoding,
            mode,
        } => {
            if value_type(function, block, *input, values)? != Type::Bytes {
                return Err(function_error(
                    function,
                    Some(block),
                    "text decoding input must be Bytes",
                ));
            }
            let encoding_type = match mode {
                TextDecodeMode::Charset => Type::String,
                TextDecodeMode::HttpContentType | TextDecodeMode::Html => Type::StringArray,
            };
            if value_type(function, block, *encoding, values)? != encoding_type {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("text decoding metadata must be {encoding_type:?}"),
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringCharsetResult,
                values,
                seen_values,
            )
        }
        Inst::TextToUtf8 { result, argument } => {
            let argument_type = value_type(function, block, *argument, values)?;
            if argument_type != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("UTF-8 export argument must be String, found {argument_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Bytes, values, seen_values)
        }
        Inst::TextSlice {
            result,
            string,
            start,
            end,
        } => {
            let string_type = value_type(function, block, *string, values)?;
            if string_type != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("text slice source must be String, found {string_type:?}"),
                ));
            }
            for index in [start, end] {
                let index_type = value_type(function, block, *index, values)?;
                if index_type != Type::Int {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("text slice bound must be Int, found {index_type:?}"),
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::StringTextResult,
                values,
                seen_values,
            )
        }
        Inst::ArrayEmpty { result, element } => {
            let ty = program.types.array_type(*element).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "array element type has no registered array type",
                )
            })?;
            define_value(function, block, *result, ty, values, seen_values)
        }
        Inst::ArrayLen { result, array } => {
            let array_type = value_type(function, block, *array, values)?;
            if !matches!(program.types.kind(array_type), TypeKind::Array(_)) {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("array.len argument must be Array, found {array_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Int, values, seen_values)
        }
        Inst::ArrayGet {
            result,
            array,
            index,
        } => {
            let array_type = value_type(function, block, *array, values)?;
            let TypeKind::Array(element) = program.types.kind(array_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("array.get argument must be Array, found {array_type:?}"),
                ));
            };
            if value_type(function, block, *index, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.get index must be Int",
                ));
            }
            let result_type = program.types.option_type(*element).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "array.get result type is not registered",
                )
            })?;
            define_value(function, block, *result, result_type, values, seen_values)
        }
        Inst::ArrayPush {
            result,
            array,
            value,
        } => {
            let array_type = value_type(function, block, *array, values)?;
            let TypeKind::Array(element) = program.types.kind(array_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("array.push argument must be Array, found {array_type:?}"),
                ));
            };
            if value_type(function, block, *value, values)? != *element {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.push value type does not match the element type",
                ));
            }
            define_value(function, block, *result, array_type, values, seen_values)
        }
        Inst::ArraySet {
            result,
            array,
            index,
            value,
        } => {
            let array_type = value_type(function, block, *array, values)?;
            let TypeKind::Array(element) = program.types.kind(array_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("array.set argument must be Array, found {array_type:?}"),
                ));
            };
            if value_type(function, block, *index, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.set index must be Int",
                ));
            }
            if value_type(function, block, *value, values)? != *element {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.set value type does not match the element type",
                ));
            }
            let result_type = program
                .types
                .result_type(array_type, Type::IndexError)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "array.set result type is not registered",
                    )
                })?;
            define_value(function, block, *result, result_type, values, seen_values)
        }
        Inst::ArraySlice {
            result,
            array,
            start,
            end,
        } => {
            let array_type = value_type(function, block, *array, values)?;
            if !matches!(program.types.kind(array_type), TypeKind::Array(_)) {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.slice argument must be Array",
                ));
            }
            if value_type(function, block, *start, values)? != Type::Int
                || value_type(function, block, *end, values)? != Type::Int
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.slice bounds must be Int",
                ));
            }
            let result_type = program
                .types
                .result_type(array_type, Type::IndexError)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "array.slice result type is not registered",
                    )
                })?;
            define_value(function, block, *result, result_type, values, seen_values)
        }
        Inst::ArrayReverse { result, array } => {
            let array_type = value_type(function, block, *array, values)?;
            if !matches!(program.types.kind(array_type), TypeKind::Array(_)) {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.reverse argument must be Array",
                ));
            }
            define_value(function, block, *result, array_type, values, seen_values)
        }
        Inst::ArrayConcat {
            result,
            left,
            right,
        } => {
            let array_type = value_type(function, block, *left, values)?;
            if !matches!(program.types.kind(array_type), TypeKind::Array(_))
                || value_type(function, block, *right, values)? != array_type
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "array.concat requires two arrays of the same type",
                ));
            }
            let result_type = program
                .types
                .result_type(array_type, Type::CollectionError)
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        "array.concat result type is not registered",
                    )
                })?;
            define_value(function, block, *result, result_type, values, seen_values)
        }
        Inst::MapEmpty { result, key, value } => {
            if !is_hash_capable(program, *key) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.empty key type is not Hash-capable",
                ));
            }
            let ty = program.types.map_type(*key, *value).ok_or_else(|| {
                function_error(function, Some(block), "map.empty type is not registered")
            })?;
            define_value(function, block, *result, ty, values, seen_values)
        }
        Inst::MapLen { result, map } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key_type, _) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("map.len argument must be Map, found {map_type:?}"),
                ));
            };
            if !is_hash_capable(program, *key_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.len key type is not Hash-capable",
                ));
            }
            define_value(function, block, *result, Type::Int, values, seen_values)
        }
        Inst::MapKeys { result, map } | Inst::MapValues { result, map, .. } => {
            let keys = matches!(instruction, Inst::MapKeys { .. });
            let name = if keys { "map.keys" } else { "map.values" };
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key_type, element_type) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("{name} argument must be Map, found {map_type:?}"),
                ));
            };
            if !is_hash_capable(program, *key_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("{name} key type is not Hash-capable"),
                ));
            }
            let element_type = if keys { *key_type } else { *element_type };
            let array_type = program.types.array_type(element_type).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    format!("{name} result Array type is not registered"),
                )
            })?;
            if let Inst::MapValues {
                array_type: declared,
                ..
            } = instruction
                && *declared != array_type
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.values result type does not match the Map value type",
                ));
            }
            define_value(function, block, *result, array_type, values, seen_values)
        }
        Inst::MapEntries {
            result,
            map,
            array_type,
        } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key, value) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.entries argument must be Map",
                ));
            };
            if !is_hash_capable(program, *key) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.entries key type is not Hash-capable",
                ));
            }
            if !matches!(
                program.types.kind(*array_type),
                TypeKind::Array(pair)
                    if matches!(program.types.kind(*pair), TypeKind::Tuple(fields) if fields.as_slice() == [*key, *value])
            ) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.entries result must be Array<(K, V)>",
                ));
            }
            define_value(function, block, *result, *array_type, values, seen_values)
        }
        Inst::MapEntryAt {
            result,
            map,
            index,
            pair_type,
        } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key, value) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    "Map iteration requires a Map",
                ));
            };
            if !is_hash_capable(program, *key)
                || !matches!(program.types.kind(*pair_type), TypeKind::Tuple(fields) if fields.as_slice() == [*key, *value])
            {
                return Err(function_error(
                    function,
                    Some(block),
                    "Map iteration requires a Hash key and matching tuple",
                ));
            }
            if value_type(function, block, *index, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "Map iteration index must be Int",
                ));
            }
            define_value(function, block, *result, *pair_type, values, seen_values)
        }
        Inst::MapGet { result, map, key } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key_type, map_value_type) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("map.get argument must be Map, found {map_type:?}"),
                ));
            };
            if value_type(function, block, *key, values)? != *key_type {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.get key type does not match the map key type",
                ));
            }
            if !is_hash_capable(program, *key_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.get key type is not Hash-capable",
                ));
            }
            let result_type = program.types.option_type(*map_value_type).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "map.get result type is not registered",
                )
            })?;
            define_value(function, block, *result, result_type, values, seen_values)
        }
        Inst::MapContainsKey { result, map, key } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key_type, _) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.contains_key argument must be Map",
                ));
            };
            if value_type(function, block, *key, values)? != *key_type {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.contains_key key type does not match the map key type",
                ));
            }
            if !is_hash_capable(program, *key_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.contains_key key type is not Hash-capable",
                ));
            }
            define_value(function, block, *result, Type::Bool, values, seen_values)
        }
        Inst::MapRemove { result, map, key } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key_type, _) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("map.remove argument must be Map, found {map_type:?}"),
                ));
            };
            if value_type(function, block, *key, values)? != *key_type {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.remove key type does not match the map key type",
                ));
            }
            if !is_hash_capable(program, *key_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.remove key type is not Hash-capable",
                ));
            }
            define_value(function, block, *result, map_type, values, seen_values)
        }
        Inst::MapInsert {
            result,
            map,
            key,
            value,
        }
        | Inst::MapInsertUnique {
            result,
            map,
            key,
            value,
        } => {
            let map_type = value_type(function, block, *map, values)?;
            let TypeKind::Map(key_type, map_value_type) = program.types.kind(map_type) else {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("map.insert argument must be Map, found {map_type:?}"),
                ));
            };
            if value_type(function, block, *key, values)? != *key_type {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.insert key type does not match the map key type",
                ));
            }
            if value_type(function, block, *value, values)? != *map_value_type {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.insert value type does not match the map value type",
                ));
            }
            if !is_hash_capable(program, *key_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    "map.insert key type is not Hash-capable",
                ));
            }
            define_value(function, block, *result, map_type, values, seen_values)
        }
        Inst::FsOpen { result, path } => {
            if value_type(function, block, *path, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.open path must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::ReadFileResult,
                values,
                seen_values,
            )
        }
        Inst::FsRead {
            result,
            path,
            max_bytes,
        } => {
            if value_type(function, block, *path, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.read path must be String",
                ));
            }
            if value_type(function, block, *max_bytes, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.read max_bytes must be Int",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::BytesFsResult,
                values,
                seen_values,
            )
        }
        Inst::FsReadChunk {
            result,
            file,
            max_bytes,
        } => {
            if value_type(function, block, *file, values)? != Type::ReadFile {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.read_chunk file must be ReadFile",
                ));
            }
            if value_type(function, block, *max_bytes, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.read_chunk max_bytes must be Int",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::BytesFsResult,
                values,
                seen_values,
            )
        }
        Inst::ResourceClose { result, resource } => {
            let resource_type = value_type(function, block, *resource, values)?;
            if !program.types.is_generic_resource_close(resource_type) {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("resource close requires a closable resource, found {resource_type:?}"),
                ));
            }
            define_value(function, block, *result, Type::Unit, values, seen_values)
        }
        Inst::FsWriteAtomic { result, path, data } => {
            if value_type(function, block, *path, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.write_atomic path must be String",
                ));
            }
            if value_type(function, block, *data, values)? != Type::Bytes {
                return Err(function_error(
                    function,
                    Some(block),
                    "fs.write_atomic data must be Bytes",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::UnitFsResult,
                values,
                seen_values,
            )
        }
        Inst::EnvGet { result, name } => {
            if value_type(function, block, *name, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "env.get name must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::EnvGetResult,
                values,
                seen_values,
            )
        }
        Inst::EnvArgs { result } => define_value(
            function,
            block,
            *result,
            Type::StringArray,
            values,
            seen_values,
        ),
        Inst::PathNormalize { result, input } => {
            require_path_input(function, block, *input, values)?;
            define_value(
                function,
                block,
                *result,
                Type::PathStringResult,
                values,
                seen_values,
            )
        }
        Inst::PathJoin {
            result,
            base,
            child,
        } => {
            require_path_input(function, block, *base, values)?;
            require_path_input(function, block, *child, values)?;
            define_value(
                function,
                block,
                *result,
                Type::PathStringResult,
                values,
                seen_values,
            )
        }
        Inst::PathParent { result, input }
        | Inst::PathFileName { result, input }
        | Inst::PathExtension { result, input }
        | Inst::PathStem { result, input } => {
            require_path_input(function, block, *input, values)?;
            define_value(
                function,
                block,
                *result,
                Type::PathOptionStringResult,
                values,
                seen_values,
            )
        }
        Inst::PathIsAbsolute { result, input } => {
            require_path_input(function, block, *input, values)?;
            define_value(
                function,
                block,
                *result,
                Type::PathBoolResult,
                values,
                seen_values,
            )
        }
        Inst::TimeMonotonicMs { result } | Inst::TimeUnixMs { result } => {
            define_value(function, block, *result, Type::Int, values, seen_values)
        }
        Inst::RandomSecureBytes { result, length } => {
            if value_type(function, block, *length, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "random.secure_bytes length must be Int",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::BytesRandomResult,
                values,
                seen_values,
            )
        }
        Inst::JsonParse { result, input } => {
            if value_type(function, block, *input, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.parse input must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::JsonValueResult,
                values,
                seen_values,
            )
        }
        Inst::JsonDecode {
            result,
            input,
            target,
            result_type,
            profile,
        } => {
            if value_type(function, block, *input, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.decode input must be String",
                ));
            }
            if !matches!(
                layouts.kind(*result_type),
                TypeKind::Result(ok, error) if ok == target && *error == Type::JsonError
            ) {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.decode result type must be Result<target, JsonError>",
                ));
            }
            verify_json_decode_target(program, layouts, function, block, *target, *profile)?;
            define_value(function, block, *result, *result_type, values, seen_values)
        }
        Inst::JsonEncode {
            result,
            input,
            target,
            profile,
        } => {
            let actual = value_type(function, block, *input, values)?;
            if actual != *target {
                return Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "json.encode input type must match target `{}`, found `{}`",
                        layouts.name(*target),
                        layouts.name(actual)
                    ),
                ));
            }
            verify_json_encode_target(program, layouts, function, block, *target, *profile)?;
            define_value(
                function,
                block,
                *result,
                Type::StringJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonBuild {
            result,
            operation,
            arguments,
        } => {
            let expected = operation.argument_types();
            if arguments.len() != expected.len() {
                return Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "json build operation {operation:?} expects {} argument(s), found {}",
                        expected.len(),
                        arguments.len()
                    ),
                ));
            }
            for (argument, expected) in arguments.iter().zip(expected) {
                let actual = value_type(function, block, *argument, values)?;
                if actual != *expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!(
                            "json build operation {operation:?} argument must be {}, found {}",
                            program.types.name(*expected),
                            program.types.name(actual)
                        ),
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::JsonValueResult,
                values,
                seen_values,
            )
        }
        Inst::TomlParse { result, input } => {
            if value_type(function, block, *input, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.parse input must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::TomlDocumentResult,
                values,
                seen_values,
            )
        }
        Inst::TomlGetString {
            result,
            document,
            path,
        } => {
            if value_type(function, block, *document, values)? != Type::TomlDocument {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.get_string document must be TomlDocument",
                ));
            }
            if value_type(function, block, *path, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.get_string path must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::TomlStringResult,
                values,
                seen_values,
            )
        }
        Inst::TomlGetInt {
            result,
            document,
            path,
        } => {
            if value_type(function, block, *document, values)? != Type::TomlDocument {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.get_int document must be TomlDocument",
                ));
            }
            if value_type(function, block, *path, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.get_int path must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::TomlIntResult,
                values,
                seen_values,
            )
        }
        Inst::TomlGetBool {
            result,
            document,
            path,
        } => {
            if value_type(function, block, *document, values)? != Type::TomlDocument {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.get_bool document must be TomlDocument",
                ));
            }
            if value_type(function, block, *path, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.get_bool path must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::TomlBoolResult,
                values,
                seen_values,
            )
        }
        Inst::TomlApplySchema {
            result,
            document,
            schema,
        } => {
            if value_type(function, block, *document, values)? != Type::TomlDocument {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.apply_schema document must be TomlDocument",
                ));
            }
            if value_type(function, block, *schema, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "toml.apply_schema schema must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::TomlSchemaResult,
                values,
                seen_values,
            )
        }
        Inst::RegexCompile { result, source } => {
            for (argument, expected) in [(*source, Type::String)] {
                if value_type(function, block, argument, values)? != expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "invalid operand type for regex_compile",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::RegexPatternResult,
                values,
                seen_values,
            )
        }
        Inst::RegexIsMatch {
            result,
            pattern,
            input,
        } => {
            for (argument, expected) in [(*pattern, Type::RegexPattern), (*input, Type::String)] {
                if value_type(function, block, argument, values)? != expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "invalid operand type for regex_is_match",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::RegexBoolResult,
                values,
                seen_values,
            )
        }
        Inst::RegexFind {
            result,
            pattern,
            input,
        } => {
            for (argument, expected) in [(*pattern, Type::RegexPattern), (*input, Type::String)] {
                if value_type(function, block, argument, values)? != expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "invalid operand type for regex_find",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::RegexFindResult,
                values,
                seen_values,
            )
        }
        Inst::RegexReplaceAll {
            result,
            pattern,
            input,
            replacement,
        } => {
            for (argument, expected) in [
                (*pattern, Type::RegexPattern),
                (*input, Type::String),
                (*replacement, Type::String),
            ] {
                if value_type(function, block, argument, values)? != expected {
                    return Err(function_error(
                        function,
                        Some(block),
                        "invalid operand type for regex_replace_all",
                    ));
                }
            }
            define_value(
                function,
                block,
                *result,
                Type::RegexStringResult,
                values,
                seen_values,
            )
        }
        Inst::HtmlParse { result, input } => {
            if value_type(function, block, *input, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "html.parse input must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::HtmlDocumentResult,
                values,
                seen_values,
            )
        }
        Inst::HtmlSelect {
            result,
            document,
            selector,
        } => {
            if value_type(function, block, *document, values)? != Type::HtmlDocument {
                return Err(function_error(
                    function,
                    Some(block),
                    "html.select document must be HtmlDocument",
                ));
            }
            if value_type(function, block, *selector, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "html.select selector must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::HtmlNodeArrayResult,
                values,
                seen_values,
            )
        }
        Inst::HtmlText { result, node } => {
            if value_type(function, block, *node, values)? != Type::HtmlNode {
                return Err(function_error(
                    function,
                    Some(block),
                    "html.text argument must be HtmlNode",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::HtmlStringResult,
                values,
                seen_values,
            )
        }
        Inst::HtmlAttribute { result, node, name } => {
            if value_type(function, block, *node, values)? != Type::HtmlNode {
                return Err(function_error(
                    function,
                    Some(block),
                    "html.attribute node must be HtmlNode",
                ));
            }
            if value_type(function, block, *name, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "html.attribute name must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::OptionString,
                values,
                seen_values,
            )
        }
        Inst::JsonStringify { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.stringify value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringJsonResult,
                values,
                seen_values,
            )
        }
        Inst::CompressCall {
            result,
            input,
            max_output,
            ..
        } => {
            if value_type(function, block, *input, values)? != Type::Bytes {
                return Err(function_error(
                    function,
                    Some(block),
                    "std.compress input must be Bytes",
                ));
            }
            if value_type(function, block, *max_output, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "std.compress output limit must be Int",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::BytesCompressResult,
                values,
                seen_values,
            )
        }
        Inst::JsonField {
            result,
            value,
            name,
        } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.field value must be Value",
                ));
            }
            if value_type(function, block, *name, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.field name must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::JsonValueResult,
                values,
                seen_values,
            )
        }
        Inst::JsonHasField {
            result,
            value,
            name,
        } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.has_field value must be Value",
                ));
            }
            if value_type(function, block, *name, values)? != Type::String {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.has_field name must be String",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::BoolJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonArrayLen { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.array_len value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::IntJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonObjectLen { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.object_len value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::IntJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonObjectKeys { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.object_keys value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringArrayJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonArrayGet {
            result,
            value,
            index,
        } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.array_get value must be Value",
                ));
            }
            if value_type(function, block, *index, values)? != Type::Int {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.array_get index must be Int",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::JsonValueResult,
                values,
                seen_values,
            )
        }
        Inst::JsonAsString { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.as_string value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::StringJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonAsInt { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.as_int value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::IntJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonAsBool { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.as_bool value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::BoolJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonAsFloat { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.as_float value must be Value",
                ));
            }
            define_value(
                function,
                block,
                *result,
                Type::FloatJsonResult,
                values,
                seen_values,
            )
        }
        Inst::JsonIsNull { result, value } => {
            if value_type(function, block, *value, values)? != Type::JsonValue {
                return Err(function_error(
                    function,
                    Some(block),
                    "json.is_null value must be Value",
                ));
            }
            define_value(function, block, *result, Type::Bool, values, seen_values)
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
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    block: BlockId,
    terminator: &Terminator,
    values: &BTreeMap<ValueId, Type>,
    initialized: &BTreeSet<LocalId>,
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
        Terminator::SwitchTag {
            value,
            cases,
            default,
        } => {
            require_block(function, *default)?;
            let ty = value_type(function, block, *value, values)?;
            let mut seen_tags = BTreeSet::new();
            for (tag, target) in cases {
                require_block(function, *target)?;
                if !seen_tags.insert(*tag) {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("SwitchTag repeats case tag {tag}"),
                    ));
                }
                let _ = tag_payload_types(program, layouts, ty, *tag, function, block)?;
            }
        }
        Terminator::Checkpoint { next, cleanup } => {
            if !function.is_async {
                return Err(function_error(
                    function,
                    Some(block),
                    "checkpoint terminator is only valid in an async function",
                ));
            }
            require_block(function, *next)?;
            let mut seen = BTreeSet::new();
            for local in cleanup {
                let target = find_local(function, *local).ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        format!(
                            "checkpoint cleanup references missing local {}",
                            local.as_u32()
                        ),
                    )
                })?;
                if !seen.insert(*local) {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!("checkpoint repeats cleanup local {}", local.as_u32()),
                    ));
                }
                if !initialized.contains(local) {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!(
                            "checkpoint cleanup uses uninitialized local {}",
                            local.as_u32()
                        ),
                    ));
                }
                if !program.types.is_closable_resource(target.ty) {
                    return Err(function_error(
                        function,
                        Some(block),
                        format!(
                            "checkpoint cleanup local {} has no reviewed close path",
                            local.as_u32()
                        ),
                    ));
                }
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
    program: &Program,
    layouts: &Layouts,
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
            if left != right {
                Err(function_error(
                    function,
                    Some(block),
                    format!("arithmetic operands have different types: {left:?} and {right:?}"),
                ))
            } else if !is_numeric_type(program, left) {
                Err(function_error(
                    function,
                    Some(block),
                    format!("arithmetic operand is not numeric: {left:?}"),
                ))
            } else if operator == BinaryOp::Remainder && !is_integer_type(program, left) {
                Err(function_error(
                    function,
                    Some(block),
                    "remainder requires integer operands",
                ))
            } else {
                Ok(left)
            }
        }
        BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual => {
            if left == right && is_numeric_type(program, left) {
                Ok(Type::Bool)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "ordering comparison requires equal numeric types, found {left:?} and {right:?}"
                    ),
                ))
            }
        }
        BinaryOp::Equal | BinaryOp::NotEqual => {
            if left == right && is_equality_capable(program, layouts, left, 0) {
                Ok(Type::Bool)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!(
                        "equality requires equal equality-capable types, found {left:?} and {right:?}"
                    ),
                ))
            }
        }
    }
}

fn constant_type(
    program: &Program,
    function: &Function,
    block: BlockId,
    value: Constant,
) -> Result<Type, VerifyError> {
    match value {
        Constant::Unit => Ok(Type::Unit),
        Constant::Bool(_) => Ok(Type::Bool),
        Constant::Integer { value, ty } => {
            let TypeKind::Integer { bits, signed } = program.types.kind(ty) else {
                return Err(function_error(
                    function,
                    Some(block),
                    "integer constant has a non-integer type",
                ));
            };
            let in_range = if *signed {
                let min = -(1_i128 << (bits - 1));
                let max = (1_i128 << (bits - 1)) - 1;
                (min..=max).contains(&value)
            } else {
                let max = (1_u128 << bits) - 1;
                value >= 0 && (value as u128) <= max
            };
            if !in_range {
                return Err(function_error(
                    function,
                    Some(block),
                    format!("integer constant {value} is outside the declared type"),
                ));
            }
            Ok(ty)
        }
        Constant::Float { bits, ty } => {
            let TypeKind::Float { bits: width } = program.types.kind(ty) else {
                return Err(function_error(
                    function,
                    Some(block),
                    "float constant has a non-float type",
                ));
            };
            let value = f64::from_bits(bits);
            if !value.is_finite() || (*width == 32 && !(value as f32).is_finite()) {
                return Err(function_error(
                    function,
                    Some(block),
                    "float constant is not finite in its declared type",
                ));
            }
            Ok(ty)
        }
        Constant::HttpError(tag) => {
            if tag <= 9 {
                Ok(Type::HttpError)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("HttpError constant tag {tag} is outside the closed tag set"),
                ))
            }
        }
        Constant::DbError(tag) => {
            if tag < scatto_hir::DbErrorVariant::ALL.len() as u32 {
                Ok(Type::DbError)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("DbError constant tag {tag} is outside the closed tag set"),
                ))
            }
        }
        Constant::RefinementError(tag) => {
            if tag == 0 {
                Ok(Type::RefinementError)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("RefinementError constant tag {tag} is outside the closed tag set"),
                ))
            }
        }
        Constant::HttpMethod(tag) => {
            if tag <= 6 {
                Ok(Type::HttpMethod)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("HttpMethod constant tag {tag} is outside the closed tag set"),
                ))
            }
        }
        Constant::ServerMethod(tag) => {
            if tag <= 6 {
                Ok(Type::ServerMethod)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("ServerMethod constant tag {tag} is outside the closed tag set"),
                ))
            }
        }
        Constant::ServerError(tag) => {
            if tag <= 10 {
                Ok(Type::ServerError)
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("ServerError constant tag {tag} is outside the closed tag set"),
                ))
            }
        }
    }
}

fn aggregate_field_types(
    program: &Program,
    layouts: &Layouts,
    ty: Type,
    variant: Option<u32>,
    function: &Function,
    block: BlockId,
) -> Result<Vec<Type>, VerifyError> {
    match layouts.kind(ty) {
        TypeKind::Tuple(elements) => {
            if variant.is_some() {
                return Err(function_error(
                    function,
                    Some(block),
                    "tuple construction must not carry a variant tag",
                ));
            }
            Ok(elements.clone())
        }
        TypeKind::Option(payload) => match variant {
            Some(0) => Ok(Vec::new()),
            Some(1) => Ok(vec![*payload]),
            _ => Err(function_error(
                function,
                Some(block),
                "Option construction requires tag 0 (None) or tag 1 (Some)",
            )),
        },
        TypeKind::Result(ok, error) => match variant {
            Some(0) => Ok(vec![*error]),
            Some(1) => Ok(vec![*ok]),
            _ => Err(function_error(
                function,
                Some(block),
                "Result construction requires tag 0 (Err) or tag 1 (Ok)",
            )),
        },
        TypeKind::NumericError => match variant {
            Some(tag) if (tag as usize) < 4 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "NumericError construction requires tag 0..=3",
            )),
        },
        TypeKind::TextError | TypeKind::CharsetError => match variant {
            Some(tag) if (tag as usize) < 3 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "TextError or CharsetError construction requires tag 0..=2",
            )),
        },
        TypeKind::IndexError | TypeKind::CollectionError => match variant {
            Some(0) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "IndexError or CollectionError construction requires tag 0",
            )),
        },
        TypeKind::FsError => match variant {
            Some(tag) if (tag as usize) < 5 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "FsError construction requires tag 0..=4",
            )),
        },
        TypeKind::EnvError => match variant {
            Some(0) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "EnvError construction requires tag 0",
            )),
        },
        TypeKind::RandomError => match variant {
            Some(tag) if (tag as usize) < 2 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "RandomError construction requires tag 0..=1",
            )),
        },
        TypeKind::JsonError => match variant {
            Some(tag) if (tag as usize) < 6 => Ok(vec![Type::String]),
            _ => Err(function_error(
                function,
                Some(block),
                "JsonError construction requires tag 0..=5",
            )),
        },
        TypeKind::TomlError => match variant {
            Some(0) => Ok(vec![Type::Int]),
            Some(1..=4) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "TomlError construction requires tag 0..=4",
            )),
        },
        TypeKind::TomlSchemaError => match variant {
            Some(0) => Ok(vec![Type::Int]),
            Some(1..=4) => Ok(vec![Type::String]),
            Some(5) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "TomlSchemaError construction requires tag 0..=5",
            )),
        },
        TypeKind::RegexError => match variant {
            Some(0..=5) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "RegexError construction requires tag 0..=5",
            )),
        },
        TypeKind::CompressError => match variant {
            Some(0..=1) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "CompressError construction requires tag 0..=1",
            )),
        },
        TypeKind::ProcessError => match variant {
            Some(0..=scatto_abi::process_bridge::PROCESS_REMOTE) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "ProcessError construction requires tag 0..=8",
            )),
        },
        TypeKind::HtmlError => match variant {
            Some(4) => Ok(vec![Type::Int]),
            Some(0..=3 | 5..=7) => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "HtmlError construction requires tag 0..=7",
            )),
        },
        TypeKind::PathError => match variant {
            Some(tag) if (tag as usize) < 2 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "PathError construction requires tag 0..=1",
            )),
        },
        TypeKind::TaskError => match variant {
            Some(tag) if (tag as usize) < 4 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                "TaskError construction requires tag 0..=3",
            )),
        },
        TypeKind::Nominal {
            declaration: id, ..
        } => {
            let declaration = declaration_info(program, *id, function, block)?;
            match declaration.kind {
                TypeDeclKind::Struct => {
                    if variant.is_some() {
                        return Err(function_error(
                            function,
                            Some(block),
                            "struct construction must not carry a variant tag",
                        ));
                    }
                    layouts.fields(ty).ok_or_else(|| {
                        function_error(
                            function,
                            Some(block),
                            "generic struct layout is unavailable",
                        )
                    })
                }
                TypeDeclKind::Enum => {
                    let variant = variant.ok_or_else(|| {
                        function_error(
                            function,
                            Some(block),
                            "enum construction requires a variant tag",
                        )
                    })?;
                    layouts
                        .variants(ty)
                        .and_then(|variants| variants.get(variant as usize).cloned())
                        .ok_or_else(|| {
                            function_error(
                                function,
                                Some(block),
                                format!("enum variant tag {variant} does not exist"),
                            )
                        })
                }
                TypeDeclKind::Distinct => Err(function_error(
                    function,
                    Some(block),
                    "distinct types do not support aggregate construction",
                )),
                TypeDeclKind::Alias => Err(function_error(
                    function,
                    Some(block),
                    "type aliases are transparent and do not support construction",
                )),
            }
        }
        _ => Err(function_error(
            function,
            Some(block),
            format!(
                "aggregate construction for {ty:?} ({:?}) requires a tuple, struct, enum, Option or Result type",
                program.types.kind(ty)
            ),
        )),
    }
}

fn extractable_field_types(
    program: &Program,
    layouts: &Layouts,
    ty: Type,
    function: &Function,
    block: BlockId,
) -> Result<Vec<Type>, VerifyError> {
    match program.types.kind(ty) {
        TypeKind::Tuple(elements) => Ok(elements.clone()),
        TypeKind::Nominal { declaration, .. } => {
            let declaration = declaration_info(program, *declaration, function, block)?;
            if declaration.kind != TypeDeclKind::Struct {
                return Err(function_error(
                    function,
                    Some(block),
                    "field extraction requires a struct, not an enum or distinct type",
                ));
            }
            layouts.fields(ty).ok_or_else(|| {
                function_error(
                    function,
                    Some(block),
                    "generic struct layout is unavailable",
                )
            })
        }
        _ => Err(function_error(
            function,
            Some(block),
            "field extraction requires a tuple or struct value",
        )),
    }
}

fn tag_payload_types(
    program: &Program,
    layouts: &Layouts,
    ty: Type,
    tag: u32,
    function: &Function,
    block: BlockId,
) -> Result<Vec<Type>, VerifyError> {
    match program.types.kind(ty) {
        TypeKind::Option(payload) => match tag {
            0 => Ok(Vec::new()),
            1 => Ok(vec![*payload]),
            _ => Err(function_error(
                function,
                Some(block),
                format!("Option tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::Result(ok, error) => match tag {
            0 => Ok(vec![*error]),
            1 => Ok(vec![*ok]),
            _ => Err(function_error(
                function,
                Some(block),
                format!("Result tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::NumericError => match tag {
            0..=3 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("NumericError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::TextError | TypeKind::CharsetError => match tag {
            0..=2 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("TextError or CharsetError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::IndexError | TypeKind::CollectionError => match tag {
            0 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("IndexError or CollectionError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::FsError => match tag {
            0..=4 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("FsError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::EnvError => match tag {
            0 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("EnvError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::RandomError => match tag {
            0..=1 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("RandomError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::JsonError => match tag {
            0..=5 => Ok(vec![Type::String]),
            _ => Err(function_error(
                function,
                Some(block),
                format!("JsonError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::TomlError => match tag {
            0 => Ok(vec![Type::Int]),
            1..=4 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("TomlError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::TomlSchemaError => match tag {
            0 => Ok(vec![Type::Int]),
            1..=4 => Ok(vec![Type::String]),
            5 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("TomlSchemaError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::RegexError => match tag {
            0..=5 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("RegexError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::CompressError => match tag {
            0..=1 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("CompressError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::ProcessError => match tag {
            0..=scatto_abi::process_bridge::PROCESS_REMOTE => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("ProcessError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::HtmlError => match tag {
            4 => Ok(vec![Type::Int]),
            0..=3 | 5..=7 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("HtmlError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::PathError => match tag {
            0..=1 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("PathError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::TaskError => match tag {
            0..=3 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("TaskError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::Opaque(OpaqueKind::HttpError) => match tag {
            0..=9 => Ok(Vec::new()),
            _ => Err(function_error(
                function,
                Some(block),
                format!("HttpError tag {tag} is outside the closed tag set"),
            )),
        },
        TypeKind::Opaque(OpaqueKind::HttpMethod) if tag <= 6 => Ok(Vec::new()),
        TypeKind::Opaque(OpaqueKind::DbError) => {
            if scatto_hir::DbErrorVariant::ALL
                .iter()
                .any(|variant| variant.index() == tag)
            {
                Ok(Vec::new())
            } else {
                Err(function_error(
                    function,
                    Some(block),
                    format!("DbError tag {tag} is outside the closed tag set"),
                ))
            }
        }
        TypeKind::Nominal {
            declaration: id, ..
        } => {
            let declaration = declaration_info(program, *id, function, block)?;
            if declaration.kind != TypeDeclKind::Enum {
                return Err(function_error(
                    function,
                    Some(block),
                    "tag inspection requires an enum, Option or Result value",
                ));
            }
            layouts
                .variants(ty)
                .and_then(|variants| variants.get(tag as usize).cloned())
                .ok_or_else(|| {
                    function_error(
                        function,
                        Some(block),
                        format!("enum variant tag {tag} does not exist"),
                    )
                })
        }
        _ => Err(function_error(
            function,
            Some(block),
            "tag inspection requires an enum, Option or Result value",
        )),
    }
}

fn declaration_info<'a>(
    program: &'a Program,
    id: NominalTypeId,
    function: &Function,
    block: BlockId,
) -> Result<&'a HirTypeDecl, VerifyError> {
    program
        .type_declarations
        .iter()
        .find(|declaration| declaration.id == id)
        .ok_or_else(|| {
            function_error(
                function,
                Some(block),
                format!("nominal type declaration {} is missing", id.index()),
            )
        })
}

fn is_numeric_type(program: &Program, ty: Type) -> bool {
    matches!(
        program.types.kind(ty),
        TypeKind::Integer { .. } | TypeKind::Float { .. }
    )
}

fn is_integer_type(program: &Program, ty: Type) -> bool {
    matches!(program.types.kind(ty), TypeKind::Integer { .. })
}

fn require_path_input(
    function: &Function,
    block: BlockId,
    value: ValueId,
    values: &BTreeMap<ValueId, Type>,
) -> Result<(), VerifyError> {
    if value_type(function, block, value, values)? != Type::String {
        return Err(function_error(
            function,
            Some(block),
            "path input must be String",
        ));
    }
    Ok(())
}

fn is_hash_capable(program: &Program, ty: Type) -> bool {
    if program.types.is_hash_capable(ty) {
        return true;
    }
    let Some(id) = program.types.declaration(ty) else {
        return false;
    };
    program
        .type_declarations
        .iter()
        .find(|declaration| declaration.id == id)
        .is_some_and(|declaration| {
            declaration.kind == TypeDeclKind::Distinct
                && declaration.underlying_type.is_some_and(|underlying| {
                    underlying.is_distinct_underlying() && program.types.is_hash_capable(underlying)
                })
        })
}

fn is_equality_capable(program: &Program, layouts: &Layouts, ty: Type, depth: usize) -> bool {
    if depth >= 128 {
        return false;
    }
    match program.types.kind(ty) {
        TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::String
        | TypeKind::Bytes
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::PathError
        | TypeKind::Opaque(scatto_hir::OpaqueKind::HttpMethod)
        | TypeKind::TaskError => true,
        TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::RegexPattern
        | TypeKind::Array(_)
        | TypeKind::Map(_, _)
        | TypeKind::JsonValue
        | TypeKind::Task(_)
        | TypeKind::Opaque(_)
        | TypeKind::Resource(_) => false,
        TypeKind::Error => false,
        TypeKind::Tuple(elements) => elements
            .iter()
            .all(|element| is_equality_capable(program, layouts, *element, depth + 1)),
        TypeKind::Option(payload) => is_equality_capable(program, layouts, *payload, depth + 1),
        TypeKind::Result(ok, error) => {
            is_equality_capable(program, layouts, *ok, depth + 1)
                && is_equality_capable(program, layouts, *error, depth + 1)
        }
        TypeKind::Parameter(_) => false,
        TypeKind::Nominal {
            declaration: id,
            arguments: _,
        } => {
            let Some(declaration) = program
                .type_declarations
                .iter()
                .find(|declaration| declaration.id == *id)
            else {
                return false;
            };
            match declaration.kind {
                TypeDeclKind::Struct => declaration
                    .fields
                    .iter()
                    .zip(layouts.fields(ty).unwrap_or_default())
                    .all(|(_, field)| is_equality_capable(program, layouts, field, depth + 1)),
                TypeDeclKind::Enum => layouts
                    .variants(ty)
                    .unwrap_or_default()
                    .iter()
                    .flatten()
                    .all(|payload| is_equality_capable(program, layouts, *payload, depth + 1)),
                TypeDeclKind::Distinct => declaration.underlying_type.is_some_and(|underlying| {
                    is_equality_capable(program, layouts, underlying, depth + 1)
                }),
                TypeDeclKind::Alias => declaration.underlying_type.is_some_and(|underlying| {
                    is_equality_capable(program, layouts, underlying, depth + 1)
                }),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonTargetProfile {
    Scatto,
    ServiceContract,
}

impl From<JsonDecodeProfile> for JsonTargetProfile {
    fn from(profile: JsonDecodeProfile) -> Self {
        match profile {
            JsonDecodeProfile::Scatto => Self::Scatto,
            JsonDecodeProfile::ServiceRequest | JsonDecodeProfile::ServiceResponse => {
                Self::ServiceContract
            }
        }
    }
}

impl From<JsonEncodeProfile> for JsonTargetProfile {
    fn from(profile: JsonEncodeProfile) -> Self {
        match profile {
            JsonEncodeProfile::Scatto => Self::Scatto,
            JsonEncodeProfile::ServiceContract => Self::ServiceContract,
        }
    }
}

fn verify_json_decode_target(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    block: BlockId,
    target: Type,
    profile: JsonDecodeProfile,
) -> Result<(), VerifyError> {
    verify_json_decode_type(
        program,
        layouts,
        (function, block),
        target,
        profile.into(),
        0,
        &mut JsonTypeVerification::default(),
    )?;
    Ok(())
}

fn verify_json_encode_target(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    block: BlockId,
    target: Type,
    profile: JsonEncodeProfile,
) -> Result<(), VerifyError> {
    verify_json_decode_type(
        program,
        layouts,
        (function, block),
        target,
        profile.into(),
        0,
        &mut JsonTypeVerification::default(),
    )
    .map(|_| ())
    .map_err(|mut error| {
        error.message = error
            .message
            .replace("json.decode target", "json.encode target");
        error
    })
}

#[derive(Default)]
struct JsonTypeVerification {
    visiting: BTreeSet<Type>,
    heights: BTreeMap<Type, usize>,
}

fn verify_json_decode_type(
    program: &Program,
    layouts: &Layouts,
    location: (&Function, BlockId),
    ty: Type,
    profile: JsonTargetProfile,
    depth: usize,
    state: &mut JsonTypeVerification,
) -> Result<usize, VerifyError> {
    let (function, block) = location;
    let depth_limit = match profile {
        JsonTargetProfile::Scatto => MAX_TARGET_DEPTH - 1,
        JsonTargetProfile::ServiceContract => scatto_abi::json_service::MAX_DEPTH,
    };
    if let Some(height) = state.heights.get(&ty).copied() {
        if depth.saturating_add(height) > depth_limit {
            return Err(json_decode_type_error(
                layouts,
                function,
                block,
                ty,
                profile,
                "exceeds the descriptor depth limit",
            ));
        }
        return Ok(height);
    }
    if depth > depth_limit {
        return Err(json_decode_type_error(
            layouts,
            function,
            block,
            ty,
            profile,
            "exceeds the descriptor depth limit",
        ));
    }
    if !state.visiting.insert(ty) {
        return Err(json_decode_type_error(
            layouts,
            function,
            block,
            ty,
            profile,
            "contains a recursive type graph",
        ));
    }

    let mut children = Vec::new();
    match layouts.kind(ty) {
        TypeKind::Bool | TypeKind::String | TypeKind::Bytes => {}
        TypeKind::Unit | TypeKind::JsonValue if profile == JsonTargetProfile::Scatto => {}
        TypeKind::Integer { bits, signed }
            if match profile {
                JsonTargetProfile::Scatto => matches!(*bits, 8 | 16 | 32 | 64),
                JsonTargetProfile::ServiceContract => *signed && matches!(*bits, 32 | 64),
            } => {}
        TypeKind::Float { bits }
            if match profile {
                JsonTargetProfile::Scatto => matches!(*bits, 32 | 64),
                JsonTargetProfile::ServiceContract => *bits == 64,
            } => {}
        TypeKind::Array(element) => children.push(*element),
        TypeKind::Map(key, value) => {
            if *key != Type::String {
                return Err(json_decode_type_error(
                    layouts,
                    function,
                    block,
                    ty,
                    profile,
                    "requires Map keys to be String",
                ));
            }
            children.push(*value);
        }
        TypeKind::Tuple(elements) if profile == JsonTargetProfile::Scatto => {
            children.extend(elements.iter().copied())
        }
        TypeKind::Option(payload) => {
            let wire_payload = json_decode_transparent_type(program, layouts, *payload);
            if matches!(
                layouts.kind(wire_payload),
                TypeKind::Unit | TypeKind::JsonValue | TypeKind::Option(_)
            ) {
                return Err(json_decode_type_error(
                    layouts,
                    function,
                    block,
                    ty,
                    profile,
                    "has a wire-ambiguous Option payload",
                ));
            }
            children.push(*payload);
        }
        TypeKind::Result(ok, error) if profile == JsonTargetProfile::Scatto => {
            children.extend([*ok, *error])
        }
        TypeKind::Nominal { declaration, .. } => {
            let source = program
                .type_declarations
                .iter()
                .find(|candidate| candidate.id == *declaration)
                .ok_or_else(|| {
                    json_decode_type_error(
                        layouts,
                        function,
                        block,
                        ty,
                        profile,
                        "references a missing nominal declaration",
                    )
                })?;
            if source.visibility != Visibility::Public {
                return Err(json_decode_type_error(
                    layouts,
                    function,
                    block,
                    ty,
                    profile,
                    "must be a public nominal type",
                ));
            }
            match source.kind {
                TypeDeclKind::Struct => {
                    if source
                        .fields
                        .iter()
                        .any(|field| field.visibility != Visibility::Public)
                    {
                        return Err(json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "must have only public fields",
                        ));
                    }
                    children.extend(layouts.fields(ty).ok_or_else(|| {
                        json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "has no concrete struct field layout",
                        )
                    })?);
                }
                TypeDeclKind::Enum => {
                    let variants = layouts.variants(ty).ok_or_else(|| {
                        json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "has no concrete enum variant layout",
                        )
                    })?;
                    if variants.is_empty() {
                        return Err(json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "must have at least one variant",
                        ));
                    }
                    if profile == JsonTargetProfile::ServiceContract
                        && variants.iter().any(|payload| payload.len() > 1)
                    {
                        return Err(json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "must have at most one payload field per enum variant in the ServiceContract profile",
                        ));
                    }
                    children.extend(variants.into_iter().flatten());
                }
                TypeDeclKind::Distinct => {
                    let underlying = source.underlying_type.ok_or_else(|| {
                        json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "has no distinct underlying type",
                        )
                    })?;
                    if profile == JsonTargetProfile::ServiceContract
                        && !matches!(
                            layouts.kind(underlying),
                            TypeKind::String
                                | TypeKind::Integer {
                                    bits: 32 | 64,
                                    signed: true
                                }
                        )
                    {
                        return Err(json_decode_type_error(
                            layouts,
                            function,
                            block,
                            ty,
                            profile,
                            "must be a distinct String, I32, I64, or an integer refinement over I32/I64 in the ServiceContract profile",
                        ));
                    }
                    if let Some(refinement) = &source.refinement {
                        let supported_integer = matches!(
                            (profile, layouts.kind(underlying)),
                            (JsonTargetProfile::Scatto, TypeKind::Integer { .. })
                                | (
                                    JsonTargetProfile::ServiceContract,
                                    TypeKind::Integer {
                                        bits: 32 | 64,
                                        signed: true,
                                    }
                                )
                        );
                        if !supported_integer {
                            return Err(json_decode_type_error(
                                layouts,
                                function,
                                block,
                                ty,
                                profile,
                                "has a refinement over a non-integer type",
                            ));
                        }
                        if refinement.constraints.is_empty()
                            || refinement.constraints.iter().any(|constraint| {
                                constraint.subject != scatto_hir::RefinementSubject::Value
                            })
                        {
                            return Err(json_decode_type_error(
                                layouts,
                                function,
                                block,
                                ty,
                                profile,
                                "has unsupported refinement constraints",
                            ));
                        }
                    }
                    children.push(underlying);
                }
                TypeDeclKind::Alias => {
                    return Err(json_decode_type_error(
                        layouts,
                        function,
                        block,
                        ty,
                        profile,
                        "must be resolved before MIR lowering",
                    ));
                }
            }
        }
        _ => {
            return Err(json_decode_type_error(
                layouts,
                function,
                block,
                ty,
                profile,
                "uses a type that has no supported JSON representation",
            ));
        }
    }

    let mut height = 0;
    for child in children {
        let child_height =
            verify_json_decode_type(program, layouts, location, child, profile, depth + 1, state)?;
        height = height.max(child_height.saturating_add(1));
    }
    if depth.saturating_add(height) > depth_limit {
        return Err(json_decode_type_error(
            layouts,
            function,
            block,
            ty,
            profile,
            "exceeds the descriptor depth limit",
        ));
    }
    state.visiting.remove(&ty);
    state.heights.insert(ty, height);
    Ok(height)
}

fn json_decode_transparent_type(program: &Program, layouts: &Layouts, mut ty: Type) -> Type {
    let mut visited = BTreeSet::new();
    loop {
        if !visited.insert(ty) {
            return ty;
        }
        let TypeKind::Nominal {
            declaration,
            arguments,
        } = layouts.kind(ty)
        else {
            return ty;
        };
        if !arguments.is_empty() {
            return ty;
        }
        let Some(source) = program
            .type_declarations
            .iter()
            .find(|candidate| candidate.id == *declaration)
        else {
            return ty;
        };
        if !matches!(source.kind, TypeDeclKind::Alias | TypeDeclKind::Distinct) {
            return ty;
        }
        let Some(underlying) = source.underlying_type else {
            return ty;
        };
        ty = underlying;
    }
}

fn json_decode_type_error(
    layouts: &Layouts,
    function: &Function,
    block: BlockId,
    ty: Type,
    profile: JsonTargetProfile,
    reason: &str,
) -> VerifyError {
    let profile_note = if profile == JsonTargetProfile::ServiceContract {
        " in ServiceContract profile"
    } else {
        ""
    };
    function_error(
        function,
        Some(block),
        format!(
            "json.decode target `{}`{profile_note} {reason}",
            layouts.name(ty)
        ),
    )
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
