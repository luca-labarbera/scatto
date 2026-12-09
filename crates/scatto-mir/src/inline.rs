//! Bounded direct-call inlining for scalar MIR (optimization gate O4).
//!
//! The pass is intentionally conservative. It inlines only same-module,
//! non-async calls to small functions whose parameters, locals and return type
//! are scalar and whose bodies contain nothing but constants, scalar local
//! traffic and checked arithmetic/control flow.
//!
//! Why this subset is safe:
//!
//! - Scalar locals never participate in GC rooting, so an inlined body cannot
//!   change root or safepoint state.
//! - The native backend does not emit a poll at a plain `Inst::Call`, so
//!   removing the call removes no cancellation opportunity.
//! - Call arguments are already evaluated `ValueId`s in the caller block, so
//!   left-to-right evaluation and single evaluation are preserved: the pass
//!   only copies the resulting values into fresh local slots.
//! - Each pass snapshots call-free callees, so inlining introduces no
//!   recursion. Two bounded passes reach depth two without a call-graph fixed
//!   point.
//! - Trap terminators and trapping arithmetic are cloned verbatim, so trap
//!   codes and their order relative to the continuation are preserved.
//!
//! MIR values are block-local (no phi nodes). Splitting a caller block at a
//! call therefore requires carrying the values defined before the call and
//! still used by the tail into fresh locals. Those slots are the only
//! structural change; the reference Debug pipeline never runs this pass, so a
//! differential test can always compare optimized output against the checked
//! baseline.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::Type;
use crate::model::{
    BinaryOp, Block, BlockId, Constant, Function, Inst, Local, LocalId, LocalKind, NumericOp,
    Program, Terminator, UnaryOp, ValueId,
};

/// Maximum original MIR instructions in an eligible scalar callee.
pub const DEFAULT_MAX_CALLEE_INSTRUCTIONS: usize = 64;

/// Maximum instruction growth allowed per caller across all passes.
pub const DEFAULT_MAX_ADDED_PER_CALLER: usize = 128;

const MAX_CALL_SITES_PER_CALLER: usize = 64;
const MAX_INLINE_PASSES: usize = 2;
const MAX_HOT_CALL_BLOCKS: usize = 64;
const MAX_HOT_CFG_BLOCKS: usize = 2_048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineConfig {
    pub max_callee_instructions: usize,
    pub max_added_per_caller: usize,
}

impl Default for InlineConfig {
    fn default() -> Self {
        Self {
            max_callee_instructions: DEFAULT_MAX_CALLEE_INSTRUCTIONS,
            max_added_per_caller: DEFAULT_MAX_ADDED_PER_CALLER,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InlineStats {
    /// Functions whose initial body satisfied the inlining predicate.
    pub eligible_callees: usize,
    /// Call sites actually inlined.
    pub call_sites: usize,
    /// Net instruction growth across all inlined call sites.
    pub added_instructions: usize,
    /// Call sites left out because the caller hit its growth budget.
    pub skipped_budget: usize,
    /// Call sites left out because the cut could not be proven safe.
    pub skipped_shape: usize,
}

/// Inline eligible direct calls in `program` within the bounded per-caller budget.
///
/// Deterministic: callers are visited in function-id order, call sites in
/// innermost-loop-first block order, and callee blocks in body order. No map
/// iteration order or wall-clock measurement influences the result.
pub fn inline_program(program: &mut Program, config: InlineConfig) -> InlineStats {
    let mut total = InlineStats::default();
    let mut remaining_growth = vec![config.max_added_per_caller; program.functions.len()];
    let mut remaining_sites = vec![MAX_CALL_SITES_PER_CALLER; program.functions.len()];

    for pass_index in 0..MAX_INLINE_PASSES {
        let pass =
            inline_program_pass(program, config, &mut remaining_growth, &mut remaining_sites);
        if pass_index == 0 {
            total.eligible_callees = pass.eligible_callees;
        }
        total.call_sites += pass.call_sites;
        total.added_instructions += pass.added_instructions;
        total.skipped_budget += pass.skipped_budget;
        total.skipped_shape += pass.skipped_shape;
        if pass.call_sites == 0 {
            break;
        }
    }
    total
}

fn inline_program_pass(
    program: &mut Program,
    config: InlineConfig,
    remaining_growth: &mut [usize],
    remaining_sites: &mut [usize],
) -> InlineStats {
    let mut stats = InlineStats::default();
    // Snapshot eligible callee bodies. They are call-free, so they are never
    // modified by this pass and can be reused across every caller.
    let callees: Vec<Option<Function>> = program
        .functions
        .iter()
        .map(|function| {
            callee_is_eligible(program, function, config.max_callee_instructions)
                .then(|| function.clone())
        })
        .collect();
    stats.eligible_callees = callees.iter().filter(|entry| entry.is_some()).count();

    for index in 0..program.functions.len() {
        let mut caller = program.functions[index].clone();
        inline_caller(
            &mut caller,
            program,
            &callees,
            &mut remaining_growth[index],
            &mut remaining_sites[index],
            &mut stats,
        );
        program.functions[index] = caller;
    }

    stats
}

fn callee_is_eligible(program: &Program, function: &Function, max_instructions: usize) -> bool {
    if function.is_async || function.async_frame.is_some() {
        return false;
    }
    if function
        .locals
        .iter()
        .any(|local| local.kind == LocalKind::Using)
    {
        return false;
    }
    let signature_is_scalar = function
        .signature
        .parameters
        .iter()
        .copied()
        .chain(std::iter::once(function.signature.return_type))
        .all(|ty| program.types.kind(ty).is_scalar());
    if !signature_is_scalar {
        return false;
    }
    if !function
        .locals
        .iter()
        .all(|local| program.types.kind(local.ty).is_scalar())
    {
        return false;
    }

    let mut instruction_count = 0usize;
    let mut returns = 0usize;
    for block in &function.blocks {
        for instruction in &block.instructions {
            if !is_inlinable_instruction(instruction) {
                return false;
            }
            instruction_count += 1;
        }
        if matches!(block.terminator, Terminator::Return(_)) {
            returns += 1;
        }
    }

    instruction_count > 0 && instruction_count <= max_instructions && returns > 0
}

fn is_inlinable_instruction(instruction: &Inst) -> bool {
    matches!(
        instruction,
        Inst::Const { .. }
            | Inst::LoadLocal { .. }
            | Inst::StoreLocal { .. }
            | Inst::Unary { .. }
            | Inst::Binary { .. }
    )
}

fn inline_caller(
    caller: &mut Function,
    program: &Program,
    callees: &[Option<Function>],
    remaining_growth: &mut usize,
    remaining_sites: &mut usize,
    stats: &mut InlineStats,
) {
    if caller.is_async || caller.async_frame.is_some() {
        return;
    }

    // Only blocks whose last call is eligible are worth visiting. This keeps
    // the pass linear on functions without inlinable calls instead of running
    // cycle detection over every block.
    let mut call_blocks: Vec<usize> = caller
        .blocks
        .iter()
        .enumerate()
        .filter(|(index, _)| last_inlinable_call(caller, *index, callees).is_some())
        .map(|(index, _)| index)
        .collect();
    if call_blocks.is_empty() {
        return;
    }

    // Keep the expensive per-start reachability heuristic bounded. Large
    // functions retain deterministic block order and still get inlining.
    let hot = hot_call_blocks(caller, &call_blocks);
    call_blocks.sort_by(|left, right| {
        (!hot.contains(left))
            .cmp(&!hot.contains(right))
            .then_with(|| left.cmp(right))
    });
    let call_block_set: BTreeSet<usize> = call_blocks.iter().copied().collect();
    let mut order = call_blocks;
    order.extend((0..caller.blocks.len()).filter(|index| !call_block_set.contains(index)));

    let mut added = 0usize;

    for block_index in order {
        while *remaining_sites > 0 {
            if added >= *remaining_growth {
                break;
            }
            let Some((call_index, callee)) = last_inlinable_call(caller, block_index, callees)
            else {
                break;
            };
            let plan = match plan_one_call(caller, program, block_index, call_index, callee) {
                Ok(plan) => plan,
                Err(InlineSkip) => {
                    stats.skipped_shape += 1;
                    break;
                }
            };
            if added + plan.added > *remaining_growth {
                stats.skipped_budget += 1;
                break;
            }
            added += plan.added;
            *remaining_sites -= 1;
            stats.call_sites += 1;
            stats.added_instructions += plan.added;
            apply_plan(caller, plan);
        }
    }
    *remaining_growth -= added;
}

/// Return the last direct call in `block_index` whose callee is inlinable.
///
/// Only the last call is considered so the tail copied into the continuation
/// contains no further calls. Multiple calls in one block are handled by
/// repeating the pass on the same block.
fn last_inlinable_call<'a>(
    caller: &Function,
    block_index: usize,
    callees: &'a [Option<Function>],
) -> Option<(usize, &'a Function)> {
    let block = caller.blocks.get(block_index)?;
    let (call_index, target) =
        block
            .instructions
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, instruction)| match instruction {
                Inst::Call { function, .. } => Some((index, *function)),
                _ => None,
            })?;
    if target == caller.id {
        return None;
    }
    let callee = callees.get(target.as_u32() as usize)?.as_ref()?;
    if callee.id != target || callee.module_path != caller.module_path {
        return None;
    }
    Some((call_index, callee))
}

struct InlineSkip;

struct InlinePlan {
    block_index: usize,
    block: Block,
    continuation: Block,
    cloned_blocks: Vec<Block>,
    new_locals: Vec<Local>,
    added: usize,
}

struct ValueAllocator {
    next: u32,
}

impl ValueAllocator {
    fn alloc(&mut self) -> ValueId {
        let id = ValueId::new(self.next);
        self.next += 1;
        id
    }
}

fn plan_one_call(
    caller: &Function,
    program: &Program,
    block_index: usize,
    call_index: usize,
    callee: &Function,
) -> Result<InlinePlan, InlineSkip> {
    let block = caller.blocks.get(block_index).ok_or(InlineSkip)?;
    let Inst::Call {
        result: call_result,
        arguments,
        ..
    } = &block.instructions[call_index]
    else {
        return Err(InlineSkip);
    };
    if arguments.len() != callee.params.len() {
        return Err(InlineSkip);
    }

    let pre = &block.instructions[..call_index];
    let tail = &block.instructions[call_index + 1..];
    let pre_types = infer_value_types(program, caller, pre);

    for (argument, parameter) in arguments.iter().zip(&callee.params) {
        let expected = find_local(callee, *parameter).ok_or(InlineSkip)?.ty;
        let actual = pre_types.get(argument).copied().ok_or(InlineSkip)?;
        if actual != expected {
            return Err(InlineSkip);
        }
    }

    let tail_defs: BTreeSet<ValueId> = tail.iter().filter_map(inst_result).collect();
    let tail_uses: Vec<ValueId> = tail
        .iter()
        .flat_map(inst_uses)
        .chain(terminator_uses(&block.terminator))
        .collect();
    let result_used = tail_uses.iter().any(|value| value == call_result);

    let mut live_out = BTreeSet::new();
    for value in &tail_uses {
        if value == call_result || tail_defs.contains(value) {
            continue;
        }
        let Some(ty) = pre_types.get(value).copied() else {
            // A value defined before the call whose type we cannot prove would
            // need an untyped spill slot. Skip instead of guessing.
            return Err(InlineSkip);
        };
        if !program.types.kind(ty).is_scalar() {
            // Spilling a managed or aggregate value would add a new GC root
            // slot to the caller frame. Root-frame layout is owned by M/P, so
            // the pass never introduces one.
            return Err(InlineSkip);
        }
        live_out.insert(*value);
    }

    let mut next_local = caller.locals.len() as u32;
    let mut new_locals = Vec::new();
    let mut param_locals = Vec::with_capacity(callee.params.len());
    for parameter in &callee.params {
        let local = find_local(callee, *parameter).ok_or(InlineSkip)?;
        let id = LocalId::new(next_local);
        next_local += 1;
        new_locals.push(Local {
            id,
            name: None,
            ty: local.ty,
            kind: LocalKind::Let,
        });
        param_locals.push(id);
    }

    let mut spill_locals = BTreeMap::new();
    for value in &live_out {
        let ty = pre_types.get(value).copied().ok_or(InlineSkip)?;
        let id = LocalId::new(next_local);
        next_local += 1;
        new_locals.push(Local {
            id,
            name: None,
            ty,
            kind: LocalKind::Let,
        });
        spill_locals.insert(*value, id);
    }

    let result_local = if callee.signature.return_type != Type::Unit && result_used {
        let id = LocalId::new(next_local);
        next_local += 1;
        new_locals.push(Local {
            id,
            name: None,
            ty: callee.signature.return_type,
            kind: LocalKind::Let,
        });
        Some(id)
    } else {
        None
    };

    let base_block = caller.blocks.len() as u32;
    let mut block_map = BTreeMap::new();
    for (index, callee_block) in callee.blocks.iter().enumerate() {
        block_map.insert(callee_block.id, BlockId::new(base_block + index as u32));
    }
    let continuation_id = BlockId::new(base_block + callee.blocks.len() as u32);
    let callee_entry = *block_map.get(&callee.entry).ok_or(InlineSkip)?;

    let mut values = ValueAllocator {
        next: next_value_id(caller),
    };
    let mut pre_instructions = pre.to_vec();
    let mut continuation_prefix = Vec::new();
    let mut remap: BTreeMap<ValueId, ValueId> = BTreeMap::new();

    for (argument, local) in arguments.iter().zip(&param_locals) {
        pre_instructions.push(Inst::StoreLocal {
            local: *local,
            value: *argument,
        });
    }
    for (value, local) in &spill_locals {
        pre_instructions.push(Inst::StoreLocal {
            local: *local,
            value: *value,
        });
        let loaded = values.alloc();
        continuation_prefix.push(Inst::LoadLocal {
            result: loaded,
            local: *local,
        });
        remap.insert(*value, loaded);
    }
    if result_used {
        if let Some(local) = result_local {
            let loaded = values.alloc();
            continuation_prefix.push(Inst::LoadLocal {
                result: loaded,
                local,
            });
            remap.insert(*call_result, loaded);
        } else {
            let unit = values.alloc();
            continuation_prefix.push(Inst::Const {
                result: unit,
                value: Constant::Unit,
            });
            remap.insert(*call_result, unit);
        }
    }

    let mut local_map: BTreeMap<LocalId, LocalId> = callee
        .params
        .iter()
        .copied()
        .zip(param_locals.iter().copied())
        .collect();
    for local in &callee.locals {
        if local_map.contains_key(&local.id) {
            continue;
        }
        let id = LocalId::new(next_local);
        next_local += 1;
        new_locals.push(Local {
            id,
            name: None,
            ty: local.ty,
            kind: local.kind,
        });
        local_map.insert(local.id, id);
    }

    let mut value_map: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let mut cloned_blocks = Vec::with_capacity(callee.blocks.len());
    for callee_block in &callee.blocks {
        let mut instructions = Vec::with_capacity(callee_block.instructions.len() + 1);
        for instruction in &callee_block.instructions {
            instructions.push(clone_callee_instruction(
                instruction,
                &mut values,
                &mut value_map,
                &local_map,
            )?);
        }
        let terminator = match &callee_block.terminator {
            Terminator::Goto(target) => Terminator::Goto(*block_map.get(target).ok_or(InlineSkip)?),
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => Terminator::Branch {
                condition: *value_map.get(condition).ok_or(InlineSkip)?,
                then_block: *block_map.get(then_block).ok_or(InlineSkip)?,
                else_block: *block_map.get(else_block).ok_or(InlineSkip)?,
            },
            Terminator::SwitchTag {
                value,
                cases,
                default,
            } => {
                let mut mapped_cases = Vec::with_capacity(cases.len());
                for (tag, target) in cases {
                    mapped_cases.push((*tag, *block_map.get(target).ok_or(InlineSkip)?));
                }
                Terminator::SwitchTag {
                    value: *value_map.get(value).ok_or(InlineSkip)?,
                    cases: mapped_cases,
                    default: *block_map.get(default).ok_or(InlineSkip)?,
                }
            }
            Terminator::Return(value) => {
                if let (Some(value), Some(local)) = (value, result_local) {
                    let mapped = *value_map.get(value).ok_or(InlineSkip)?;
                    instructions.push(Inst::StoreLocal {
                        local,
                        value: mapped,
                    });
                }
                Terminator::Goto(continuation_id)
            }
            Terminator::Trap(code) => Terminator::Trap(*code),
            Terminator::Checkpoint { .. } => return Err(InlineSkip),
        };
        cloned_blocks.push(Block {
            id: block_map[&callee_block.id],
            instructions,
            terminator,
        });
    }

    let mut continuation_instructions = continuation_prefix;
    continuation_instructions.extend(
        tail.iter()
            .map(|instruction| remap_instruction(instruction.clone(), &remap)),
    );
    let continuation = Block {
        id: continuation_id,
        instructions: continuation_instructions,
        terminator: remap_terminator(block.terminator.clone(), &remap),
    };

    let split_block = Block {
        id: block.id,
        instructions: pre_instructions,
        terminator: Terminator::Goto(callee_entry),
    };

    let original_count = block.instructions.len();
    let new_count = split_block.instructions.len()
        + continuation.instructions.len()
        + cloned_blocks
            .iter()
            .map(|block| block.instructions.len())
            .sum::<usize>();
    let added = new_count.saturating_sub(original_count);

    Ok(InlinePlan {
        block_index,
        block: split_block,
        continuation,
        cloned_blocks,
        new_locals,
        added,
    })
}

fn apply_plan(caller: &mut Function, plan: InlinePlan) {
    caller.locals.extend(plan.new_locals);
    caller.blocks[plan.block_index] = plan.block;
    caller.blocks.extend(plan.cloned_blocks);
    caller.blocks.push(plan.continuation);
}

fn clone_callee_instruction(
    instruction: &Inst,
    values: &mut ValueAllocator,
    value_map: &mut BTreeMap<ValueId, ValueId>,
    local_map: &BTreeMap<LocalId, LocalId>,
) -> Result<Inst, InlineSkip> {
    let map_result = |values: &mut ValueAllocator,
                      value_map: &mut BTreeMap<ValueId, ValueId>,
                      result: ValueId| {
        let fresh = values.alloc();
        value_map.insert(result, fresh);
        fresh
    };
    Ok(match instruction {
        Inst::Const { result, value } => Inst::Const {
            result: map_result(values, value_map, *result),
            value: *value,
        },
        Inst::LoadLocal { result, local } => Inst::LoadLocal {
            result: map_result(values, value_map, *result),
            local: *local_map.get(local).ok_or(InlineSkip)?,
        },
        Inst::StoreLocal { local, value } => Inst::StoreLocal {
            local: *local_map.get(local).ok_or(InlineSkip)?,
            value: *value_map.get(value).ok_or(InlineSkip)?,
        },
        Inst::Unary {
            result,
            operator,
            operand,
        } => Inst::Unary {
            result: map_result(values, value_map, *result),
            operator: *operator,
            operand: *value_map.get(operand).ok_or(InlineSkip)?,
        },
        Inst::Binary {
            result,
            operator,
            left,
            right,
        } => Inst::Binary {
            result: map_result(values, value_map, *result),
            operator: *operator,
            left: *value_map.get(left).ok_or(InlineSkip)?,
            right: *value_map.get(right).ok_or(InlineSkip)?,
        },
        _ => return Err(InlineSkip),
    })
}

fn find_local(function: &Function, id: LocalId) -> Option<&Local> {
    function
        .locals
        .get(id.as_u32() as usize)
        .filter(|local| local.id == id)
}

fn next_value_id(function: &Function) -> u32 {
    let mut max: Option<u32> = None;
    let mut observe = |value: ValueId| {
        let id = value.as_u32();
        max = Some(max.map_or(id, |current| current.max(id)));
    };
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let Some(result) = inst_result(instruction) {
                observe(result);
            }
            for value in inst_uses(instruction) {
                observe(value);
            }
        }
        for value in terminator_uses(&block.terminator) {
            observe(value);
        }
    }
    max.map_or(0, |current| current + 1)
}

fn infer_value_types(
    program: &Program,
    function: &Function,
    instructions: &[Inst],
) -> BTreeMap<ValueId, Type> {
    let mut types = BTreeMap::new();
    for instruction in instructions {
        let inferred = match instruction {
            Inst::Const { value, .. } => Some(constant_type(*value)),
            Inst::StringLiteral { .. } => Some(Type::String),
            Inst::LoadLocal { local, .. } => find_local(function, *local).map(|local| local.ty),
            Inst::Unary {
                operator, operand, ..
            } => match operator {
                UnaryOp::Negate => types.get(operand).copied(),
                UnaryOp::Not => Some(Type::Bool),
            },
            Inst::Binary { operator, left, .. } => match operator {
                BinaryOp::Less
                | BinaryOp::LessEqual
                | BinaryOp::Greater
                | BinaryOp::GreaterEqual
                | BinaryOp::Equal
                | BinaryOp::NotEqual => Some(Type::Bool),
                BinaryOp::Add
                | BinaryOp::Subtract
                | BinaryOp::Multiply
                | BinaryOp::Divide
                | BinaryOp::Remainder => types.get(left).copied(),
            },
            Inst::CheckedNumeric { operator, .. } => Some(match operator {
                NumericOp::CheckedAdd
                | NumericOp::CheckedSub
                | NumericOp::CheckedMul
                | NumericOp::CheckedDiv => Type::IntNumericResult,
                NumericOp::ToI32 => Type::I32NumericResult,
            }),
            Inst::Aggregate { ty, .. } => Some(*ty),
            Inst::Call {
                function: target, ..
            } => program
                .functions
                .get(target.as_u32() as usize)
                .filter(|function| function.id == *target)
                .map(|function| function.signature.return_type),
            Inst::HttpSessionCreate { .. } => Some(Type::HttpSessionResult),
            Inst::HttpRequest { stream, .. } => program.types.task_type(if *stream {
                Type::ResponseStreamHttpResult
            } else {
                Type::ResponseHttpResult
            }),
            Inst::HttpValue { builtin, .. } => Some(builtin.return_type()),
            Inst::ProcessCall { .. } => Some(Type::ProcessCallTask),
            Inst::TimeSleep { payload, .. } => program.types.task_type(*payload),
            Inst::HttpStreamNext { .. } => program.types.task_type(Type::StreamChunkHttpResult),
            Inst::HttpStreamStatus { .. } => Some(Type::Int),
            Inst::HttpResponseStatus { .. } => Some(Type::Int),
            Inst::HttpStreamHeaderValues { .. } | Inst::HttpResponseHeaderValues { .. } => {
                Some(Type::StringArray)
            }
            Inst::HttpStreamClose { .. } | Inst::HttpSessionClose { .. } => Some(Type::Unit),
            Inst::SqliteCall { result_type, .. } => Some(*result_type),
            Inst::RegexCompile { .. } => Some(Type::RegexPatternResult),
            Inst::RegexIsMatch { .. } => Some(Type::RegexBoolResult),
            Inst::RegexFind { .. } => Some(Type::RegexFindResult),
            Inst::RegexReplaceAll { .. } => Some(Type::RegexStringResult),
            Inst::HtmlParse { .. } => Some(Type::HtmlDocumentResult),
            Inst::HtmlSelect { .. } => Some(Type::HtmlNodeArrayResult),
            Inst::HtmlText { .. } => Some(Type::HtmlStringResult),
            Inst::HtmlAttribute { .. } => Some(Type::OptionString),
            Inst::TomlParse { .. } => Some(Type::TomlDocumentResult),
            Inst::TomlGetString { .. } => Some(Type::TomlStringResult),
            Inst::TomlGetInt { .. } => Some(Type::TomlIntResult),
            Inst::TomlGetBool { .. } => Some(Type::TomlBoolResult),
            Inst::TomlApplySchema { .. } => Some(Type::TomlSchemaResult),
            Inst::JsonBuild { .. } => Some(Type::JsonValueResult),
            Inst::JsonDecode { result_type, .. } => Some(*result_type),
            Inst::JsonEncode { .. } => Some(Type::StringJsonResult),
            _ => None,
        };
        if let (Some(result), Some(ty)) = (inst_result(instruction), inferred) {
            types.insert(result, ty);
        }
    }
    types
}

fn constant_type(value: Constant) -> Type {
    match value {
        Constant::Unit => Type::Unit,
        Constant::Bool(_) => Type::Bool,
        Constant::Integer { ty, .. } | Constant::Float { ty, .. } => ty,
        Constant::HttpError(_) => Type::HttpError,
        Constant::DbError(_) => Type::DbError,
        Constant::RefinementError(_) => Type::RefinementError,
        Constant::HttpMethod(_) => Type::HttpMethod,
        Constant::ServerMethod(_) => Type::ServerMethod,
        Constant::ServerError(_) => Type::ServerError,
    }
}

fn inst_result(instruction: &Inst) -> Option<ValueId> {
    Some(match instruction {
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
        | Inst::HttpSessionCreate { result, .. }
        | Inst::HttpStreamNext { result, .. }
        | Inst::HttpStreamStatus { result, .. }
        | Inst::HttpStreamHeaderValues { result, .. }
        | Inst::HttpStreamClose { result, .. }
        | Inst::HttpSessionClose { result, .. }
        | Inst::HttpResponseHeaderValues { result, .. }
        | Inst::HttpResponseStatus { result, .. }
        | Inst::SqliteCall { result, .. }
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
        | Inst::MapLen { result, .. }
        | Inst::MapKeys { result, .. }
        | Inst::MapValues { result, .. }
        | Inst::MapEntries { result, .. }
        | Inst::MapEntryAt { result, .. }
        | Inst::MapGet { result, .. }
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
        | Inst::TimeMonotonicMs { result }
        | Inst::TimeUnixMs { result }
        | Inst::PathNormalize { result, .. }
        | Inst::PathJoin { result, .. }
        | Inst::PathParent { result, .. }
        | Inst::PathFileName { result, .. }
        | Inst::PathExtension { result, .. }
        | Inst::PathStem { result, .. }
        | Inst::PathIsAbsolute { result, .. }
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
        Inst::StoreLocal { .. } => return None,
    })
}

fn inst_uses(instruction: &Inst) -> Vec<ValueId> {
    match instruction {
        Inst::Const { .. } | Inst::StringLiteral { .. } | Inst::LoadLocal { .. } => Vec::new(),
        Inst::StoreLocal { value, .. } => vec![*value],
        Inst::Unary { operand, .. } => vec![*operand],
        Inst::Binary { left, right, .. } => vec![*left, *right],
        Inst::CheckedNumeric { arguments, .. } => arguments.clone(),
        Inst::Aggregate { fields, .. } => fields.clone(),
        Inst::Extract { base, .. } | Inst::ExtractVariant { base, .. } => vec![*base],
        Inst::DistinctWrap { value, .. } | Inst::DistinctUnwrap { value, .. } => vec![*value],
        Inst::Call { arguments, .. } | Inst::TaskCreate { arguments, .. } => arguments.clone(),
        Inst::TaskAwait { task, .. } => vec![*task],
        Inst::TimeSleep { delay, .. } => vec![*delay],
        Inst::TaskCombinator { first, second, .. } => second
            .iter()
            .copied()
            .chain(std::iter::once(*first))
            .collect(),
        Inst::HttpDefaults { .. } | Inst::ArrayEmpty { .. } | Inst::MapEmpty { .. } => Vec::new(),
        Inst::HttpOptions {
            timeout,
            redirects,
            body_limit,
            ..
        } => {
            vec![*timeout, *redirects, *body_limit]
        }
        Inst::HttpHeader { name, value, .. } => vec![*name, *value],
        Inst::HttpWithHeader {
            options, header, ..
        } => vec![*options, *header],
        Inst::HttpSessionOptions {
            max_idle_connections,
            max_idle_connections_per_host,
            max_idle_age_ms,
            cookie_jar,
            ..
        } => vec![
            *max_idle_connections,
            *max_idle_connections_per_host,
            *max_idle_age_ms,
            *cookie_jar,
        ],
        Inst::HttpWithRedirectOrigin {
            options, origin, ..
        } => vec![*options, *origin],
        Inst::HttpBody {
            response,
            max_bytes,
            ..
        } => vec![*response, *max_bytes],
        Inst::HttpClose { response, .. } => vec![*response],
        Inst::HttpSessionCreate { options, .. } => vec![*options],
        Inst::HttpRequest {
            session,
            method_and_body,
            url,
            options,
            ..
        } => {
            let mut args = vec![*url, *options];
            args.extend(session);
            if let Some((method, body)) = method_and_body {
                args.extend([*method, *body]);
            }
            args
        }
        Inst::HttpValue { arguments, .. } => arguments.clone(),
        Inst::ProcessCall { arguments, .. } => arguments.to_vec(),
        Inst::HttpStreamNext {
            stream,
            max_chunk_bytes,
            ..
        } => vec![*stream, *max_chunk_bytes],
        Inst::HttpStreamStatus { stream, .. } | Inst::HttpStreamClose { stream, .. } => {
            vec![*stream]
        }
        Inst::HttpStreamHeaderValues { stream, name, .. } => vec![*stream, *name],
        Inst::HttpSessionClose { session, .. } => vec![*session],
        Inst::HttpResponseHeaderValues { response, name, .. } => vec![*response, *name],
        Inst::HttpResponseStatus { response, .. } => vec![*response],
        Inst::SqliteCall { arguments, .. } => arguments.clone(),
        Inst::HttpServerValue { arguments, .. } => arguments.clone(),
        Inst::HttpServerStartTask {
            options, routes, ..
        } => vec![*options, *routes],
        Inst::HttpServerStopTask { server, .. } | Inst::HttpServerRunTask { server, .. } => {
            vec![*server]
        }
        Inst::PathNormalize { input, .. }
        | Inst::PathParent { input, .. }
        | Inst::PathFileName { input, .. }
        | Inst::PathExtension { input, .. }
        | Inst::PathStem { input, .. }
        | Inst::PathIsAbsolute { input, .. } => vec![*input],
        Inst::PathJoin { base, child, .. } => vec![*base, *child],
        Inst::ConsolePrintInt { argument, .. }
        | Inst::ConsolePrintString { argument, .. }
        | Inst::TextCharCount { argument, .. }
        | Inst::TextFromUtf8 { argument, .. }
        | Inst::TextToUtf8 { argument, .. } => vec![*argument],
        Inst::TextDecode {
            input, encoding, ..
        } => vec![*input, *encoding],
        Inst::TextSlice {
            string, start, end, ..
        } => vec![*string, *start, *end],
        Inst::EnvArgs { .. } => Vec::new(),
        Inst::TimeMonotonicMs { .. } | Inst::TimeUnixMs { .. } => Vec::new(),
        Inst::ArrayLen { array, .. } | Inst::ArrayReverse { array, .. } => vec![*array],
        Inst::ArrayConcat { left, right, .. } => vec![*left, *right],
        Inst::MapLen { map, .. } => vec![*map],
        Inst::MapKeys { map, .. } | Inst::MapValues { map, .. } | Inst::MapEntries { map, .. } => {
            vec![*map]
        }
        Inst::ArrayGet { array, index, .. } => vec![*array, *index],
        Inst::ArrayPush { array, value, .. } => vec![*array, *value],
        Inst::ArraySet {
            array,
            index,
            value,
            ..
        } => vec![*array, *index, *value],
        Inst::ArraySlice {
            array, start, end, ..
        } => vec![*array, *start, *end],
        Inst::MapEntryAt { map, index, .. } => vec![*map, *index],
        Inst::MapGet { map, key, .. } => vec![*map, *key],
        Inst::MapContainsKey { map, key, .. } => vec![*map, *key],
        Inst::MapRemove { map, key, .. } => vec![*map, *key],
        Inst::MapInsert {
            map, key, value, ..
        }
        | Inst::MapInsertUnique {
            map, key, value, ..
        } => vec![*map, *key, *value],
        Inst::FsOpen { path, .. } => vec![*path],
        Inst::FsRead {
            path, max_bytes, ..
        } => vec![*path, *max_bytes],
        Inst::FsReadChunk {
            file, max_bytes, ..
        } => vec![*file, *max_bytes],
        Inst::ResourceClose { resource, .. } => vec![*resource],
        Inst::FsWriteAtomic { path, data, .. } => vec![*path, *data],
        Inst::EnvGet { name, .. } => vec![*name],
        Inst::RandomSecureBytes { length, .. } => vec![*length],
        Inst::JsonParse { input, .. } => vec![*input],
        Inst::JsonDecode { input, .. } | Inst::JsonEncode { input, .. } => vec![*input],
        Inst::JsonBuild { arguments, .. } => arguments.clone(),
        Inst::TomlParse { input, .. } => vec![*input],
        Inst::TomlGetString { document, path, .. }
        | Inst::TomlGetInt { document, path, .. }
        | Inst::TomlGetBool { document, path, .. } => vec![*document, *path],
        Inst::TomlApplySchema {
            document, schema, ..
        } => vec![*document, *schema],
        Inst::RegexCompile { source, .. } => vec![*source],
        Inst::RegexIsMatch { pattern, input, .. } => vec![*pattern, *input],
        Inst::RegexFind { pattern, input, .. } => vec![*pattern, *input],
        Inst::RegexReplaceAll {
            pattern,
            input,
            replacement,
            ..
        } => vec![*pattern, *input, *replacement],
        Inst::HtmlParse { input, .. } => vec![*input],
        Inst::HtmlSelect {
            document, selector, ..
        } => vec![*document, *selector],
        Inst::HtmlText { node, .. } => vec![*node],
        Inst::HtmlAttribute { node, name, .. } => vec![*node, *name],
        Inst::JsonStringify { value, .. } => vec![*value],
        Inst::CompressCall {
            input, max_output, ..
        } => vec![*input, *max_output],
        Inst::JsonField { value, name, .. } => vec![*value, *name],
        Inst::JsonHasField { value, name, .. } => vec![*value, *name],
        Inst::JsonArrayLen { value, .. } => vec![*value],
        Inst::JsonObjectLen { value, .. } => vec![*value],
        Inst::JsonObjectKeys { value, .. } => vec![*value],
        Inst::JsonArrayGet { value, index, .. } => vec![*value, *index],
        Inst::JsonAsString { value, .. }
        | Inst::JsonAsInt { value, .. }
        | Inst::JsonAsBool { value, .. }
        | Inst::JsonAsFloat { value, .. }
        | Inst::JsonIsNull { value, .. } => vec![*value],
        Inst::TestAssertEqInt {
            expected, actual, ..
        } => vec![*expected, *actual],
        Inst::TestAssertBool { condition, .. } => vec![*condition],
    }
}

fn terminator_uses(terminator: &Terminator) -> Vec<ValueId> {
    match terminator {
        Terminator::Goto(_) | Terminator::Trap(_) => Vec::new(),
        Terminator::Checkpoint { .. } => Vec::new(),
        Terminator::Branch { condition, .. } => vec![*condition],
        Terminator::SwitchTag { value, .. } => vec![*value],
        Terminator::Return(value) => value.iter().copied().collect(),
    }
}

fn remap_instruction(mut instruction: Inst, remap: &BTreeMap<ValueId, ValueId>) -> Inst {
    let apply = |value: &mut ValueId| {
        if let Some(replacement) = remap.get(value) {
            *value = *replacement;
        }
    };
    match &mut instruction {
        Inst::StoreLocal { value, .. } => apply(value),
        Inst::Unary { operand, .. } => apply(operand),
        Inst::Binary { left, right, .. } => {
            apply(left);
            apply(right);
        }
        Inst::CheckedNumeric { arguments, .. } => arguments.iter_mut().for_each(apply),
        Inst::Aggregate { fields, .. } => fields.iter_mut().for_each(apply),
        Inst::Extract { base, .. } | Inst::ExtractVariant { base, .. } => apply(base),
        Inst::DistinctWrap { value, .. } | Inst::DistinctUnwrap { value, .. } => apply(value),
        Inst::Call { arguments, .. } | Inst::TaskCreate { arguments, .. } => {
            arguments.iter_mut().for_each(apply);
        }
        Inst::TaskAwait { task, .. } => apply(task),
        Inst::TaskCombinator { first, second, .. } => {
            apply(first);
            if let Some(second) = second {
                apply(second);
            }
        }
        Inst::TimeSleep { delay, .. } => apply(delay),
        Inst::HttpOptions {
            timeout,
            redirects,
            body_limit,
            ..
        } => {
            apply(timeout);
            apply(redirects);
            apply(body_limit);
        }
        Inst::HttpHeader { name, value, .. } => {
            apply(name);
            apply(value);
        }
        Inst::HttpWithHeader {
            options, header, ..
        } => {
            apply(options);
            apply(header);
        }
        Inst::HttpSessionOptions {
            max_idle_connections,
            max_idle_connections_per_host,
            max_idle_age_ms,
            cookie_jar,
            ..
        } => {
            apply(max_idle_connections);
            apply(max_idle_connections_per_host);
            apply(max_idle_age_ms);
            apply(cookie_jar);
        }
        Inst::HttpWithRedirectOrigin {
            options, origin, ..
        } => {
            apply(options);
            apply(origin);
        }
        Inst::HttpBody {
            response,
            max_bytes,
            ..
        } => {
            apply(response);
            apply(max_bytes);
        }
        Inst::HttpClose { response, .. } => apply(response),
        Inst::HttpSessionCreate { options, .. } => apply(options),
        Inst::HttpRequest {
            session,
            method_and_body,
            url,
            options,
            ..
        } => {
            if let Some(session) = session {
                apply(session);
            }
            if let Some((method, body)) = method_and_body {
                apply(method);
                apply(body);
            }
            apply(url);
            apply(options);
        }
        Inst::HttpValue { arguments, .. } => arguments.iter_mut().for_each(apply),
        Inst::ProcessCall { arguments, .. } => arguments.iter_mut().for_each(apply),
        Inst::HttpStreamNext {
            stream,
            max_chunk_bytes,
            ..
        } => {
            apply(stream);
            apply(max_chunk_bytes);
        }
        Inst::HttpStreamStatus { stream, .. } | Inst::HttpStreamClose { stream, .. } => {
            apply(stream)
        }
        Inst::HttpStreamHeaderValues { stream, name, .. } => {
            apply(stream);
            apply(name);
        }
        Inst::HttpSessionClose { session, .. } => apply(session),
        Inst::HttpResponseHeaderValues { response, name, .. } => {
            apply(response);
            apply(name);
        }
        Inst::HttpResponseStatus { response, .. } => apply(response),
        Inst::SqliteCall { arguments, .. } => arguments.iter_mut().for_each(apply),
        Inst::HttpServerValue { arguments, .. } => arguments.iter_mut().for_each(apply),
        Inst::HttpServerStartTask {
            options, routes, ..
        } => {
            apply(options);
            apply(routes);
        }
        Inst::HttpServerStopTask { server, .. } | Inst::HttpServerRunTask { server, .. } => {
            apply(server)
        }
        Inst::PathNormalize { input, .. }
        | Inst::PathParent { input, .. }
        | Inst::PathFileName { input, .. }
        | Inst::PathExtension { input, .. }
        | Inst::PathStem { input, .. }
        | Inst::PathIsAbsolute { input, .. } => apply(input),
        Inst::PathJoin { base, child, .. } => {
            apply(base);
            apply(child);
        }
        Inst::ConsolePrintInt { argument, .. }
        | Inst::ConsolePrintString { argument, .. }
        | Inst::TextCharCount { argument, .. }
        | Inst::TextFromUtf8 { argument, .. }
        | Inst::TextToUtf8 { argument, .. } => apply(argument),
        Inst::TextDecode {
            input, encoding, ..
        } => {
            apply(input);
            apply(encoding);
        }
        Inst::TextSlice {
            string, start, end, ..
        } => {
            apply(string);
            apply(start);
            apply(end);
        }
        Inst::ArrayLen { array, .. } | Inst::ArrayReverse { array, .. } => apply(array),
        Inst::ArrayConcat { left, right, .. } => {
            apply(left);
            apply(right);
        }
        Inst::MapLen { map, .. } => apply(map),
        Inst::MapKeys { map, .. } | Inst::MapValues { map, .. } | Inst::MapEntries { map, .. } => {
            apply(map)
        }
        Inst::ArrayGet { array, index, .. } => {
            apply(array);
            apply(index);
        }
        Inst::ArrayPush { array, value, .. } => {
            apply(array);
            apply(value);
        }
        Inst::ArraySet {
            array,
            index,
            value,
            ..
        } => {
            apply(array);
            apply(index);
            apply(value);
        }
        Inst::ArraySlice {
            array, start, end, ..
        } => {
            apply(array);
            apply(start);
            apply(end);
        }
        Inst::MapEntryAt { map, index, .. } => {
            apply(map);
            apply(index);
        }
        Inst::MapGet { map, key, .. }
        | Inst::MapContainsKey { map, key, .. }
        | Inst::MapRemove { map, key, .. } => {
            apply(map);
            apply(key);
        }
        Inst::MapInsert {
            map, key, value, ..
        }
        | Inst::MapInsertUnique {
            map, key, value, ..
        } => {
            apply(map);
            apply(key);
            apply(value);
        }
        Inst::FsOpen { path, .. } => apply(path),
        Inst::FsRead {
            path, max_bytes, ..
        } => {
            apply(path);
            apply(max_bytes);
        }
        Inst::FsReadChunk {
            file, max_bytes, ..
        } => {
            apply(file);
            apply(max_bytes);
        }
        Inst::ResourceClose { resource, .. } => apply(resource),
        Inst::FsWriteAtomic { path, data, .. } => {
            apply(path);
            apply(data);
        }
        Inst::EnvGet { name, .. } => apply(name),
        Inst::RandomSecureBytes { length, .. } => apply(length),
        Inst::JsonParse { input, .. }
        | Inst::JsonDecode { input, .. }
        | Inst::JsonEncode { input, .. } => apply(input),
        Inst::TomlParse { input, .. } => apply(input),
        Inst::TomlGetString { document, path, .. }
        | Inst::TomlGetInt { document, path, .. }
        | Inst::TomlGetBool { document, path, .. } => {
            apply(document);
            apply(path);
        }
        Inst::TomlApplySchema {
            document, schema, ..
        } => {
            apply(document);
            apply(schema);
        }
        Inst::RegexCompile { source, .. } => {
            apply(source);
        }
        Inst::RegexIsMatch { pattern, input, .. } => {
            apply(pattern);
            apply(input);
        }
        Inst::RegexFind { pattern, input, .. } => {
            apply(pattern);
            apply(input);
        }
        Inst::RegexReplaceAll {
            pattern,
            input,
            replacement,
            ..
        } => {
            apply(pattern);
            apply(input);
            apply(replacement);
        }
        Inst::HtmlParse { input, .. } => apply(input),
        Inst::HtmlSelect {
            document, selector, ..
        } => {
            apply(document);
            apply(selector);
        }
        Inst::HtmlText { node, .. } => apply(node),
        Inst::HtmlAttribute { node, name, .. } => {
            apply(node);
            apply(name);
        }
        Inst::JsonStringify { value, .. } => apply(value),
        Inst::JsonField { value, name, .. } => {
            apply(value);
            apply(name);
        }
        Inst::JsonHasField { value, name, .. } => {
            apply(value);
            apply(name);
        }
        Inst::JsonArrayLen { value, .. } => apply(value),
        Inst::JsonObjectLen { value, .. } => apply(value),
        Inst::JsonObjectKeys { value, .. } => apply(value),
        Inst::JsonArrayGet { value, index, .. } => {
            apply(value);
            apply(index);
        }
        Inst::JsonAsString { value, .. }
        | Inst::JsonAsInt { value, .. }
        | Inst::JsonAsBool { value, .. }
        | Inst::JsonAsFloat { value, .. }
        | Inst::JsonIsNull { value, .. } => apply(value),
        Inst::JsonBuild { arguments, .. } => arguments.iter_mut().for_each(apply),
        Inst::CompressCall {
            input, max_output, ..
        } => {
            apply(input);
            apply(max_output);
        }
        Inst::TestAssertEqInt {
            expected, actual, ..
        } => {
            apply(expected);
            apply(actual);
        }
        Inst::TestAssertBool { condition, .. } => apply(condition),
        Inst::Const { .. }
        | Inst::StringLiteral { .. }
        | Inst::LoadLocal { .. }
        | Inst::ArrayEmpty { .. }
        | Inst::MapEmpty { .. }
        | Inst::EnvArgs { .. }
        | Inst::TimeMonotonicMs { .. }
        | Inst::TimeUnixMs { .. }
        | Inst::HttpDefaults { .. } => {}
    }
    instruction
}

fn remap_terminator(mut terminator: Terminator, remap: &BTreeMap<ValueId, ValueId>) -> Terminator {
    let apply = |value: &mut ValueId| {
        if let Some(replacement) = remap.get(value) {
            *value = *replacement;
        }
    };
    match &mut terminator {
        Terminator::Goto(_) | Terminator::Trap(_) | Terminator::Checkpoint { .. } => {}
        Terminator::Branch { condition, .. } => apply(condition),
        Terminator::SwitchTag { value, .. } => apply(value),
        Terminator::Return(value) => {
            if let Some(value) = value {
                apply(value);
            }
        }
    }
    terminator
}

fn block_successors(block: &Block) -> Vec<BlockId> {
    match &block.terminator {
        Terminator::Goto(target) => vec![*target],
        Terminator::Branch {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        Terminator::SwitchTag { cases, default, .. } => {
            let mut targets: Vec<BlockId> = cases.iter().map(|(_, target)| *target).collect();
            targets.push(*default);
            targets
        }
        Terminator::Return(_) | Terminator::Trap(_) => Vec::new(),
        Terminator::Checkpoint { next, .. } => vec![*next],
    }
}

/// Return the subset of `starts` whose block can reach itself.
fn cycle_members(function: &Function, starts: &[usize]) -> BTreeSet<usize> {
    let count = function.blocks.len();
    let mut members = BTreeSet::new();
    for &start in starts {
        let block = &function.blocks[start];
        let mut seen = vec![false; count];
        let mut queue: VecDeque<BlockId> = block_successors(block).into();
        while let Some(current) = queue.pop_front() {
            let index = current.as_u32() as usize;
            if index == start {
                members.insert(start);
                break;
            }
            if index >= count || seen[index] {
                continue;
            }
            seen[index] = true;
            queue.extend(block_successors(&function.blocks[index]));
        }
    }
    members
}

fn hot_call_blocks(function: &Function, starts: &[usize]) -> BTreeSet<usize> {
    if starts.len() > MAX_HOT_CALL_BLOCKS || function.blocks.len() > MAX_HOT_CFG_BLOCKS {
        return BTreeSet::new();
    }
    cycle_members(function, starts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FunctionId, Signature};
    use crate::{TypeTable, verify};

    fn local(id: u32, ty: Type, kind: LocalKind) -> Local {
        Local {
            id: LocalId::new(id),
            name: None,
            ty,
            kind,
        }
    }

    fn function(
        id: u32,
        name: &str,
        parameters: Vec<Type>,
        return_type: Type,
        params: Vec<LocalId>,
        locals: Vec<Local>,
        blocks: Vec<Block>,
    ) -> Function {
        Function {
            id: FunctionId::new(id),
            source_path: "src/main.sctt".to_owned(),
            module_path: "main".to_owned(),
            name: name.to_owned(),
            is_async: false,
            async_frame: None,
            signature: Signature {
                parameters,
                return_type,
            },
            params,
            locals,
            entry: BlockId::new(0),
            blocks,
        }
    }

    /// `fn add(a: Int, b: Int) -> Int { return a + b }`
    fn add_callee() -> Function {
        function(
            0,
            "add",
            vec![Type::Int, Type::Int],
            Type::Int,
            vec![LocalId::new(0), LocalId::new(1)],
            vec![
                local(0, Type::Int, LocalKind::Parameter),
                local(1, Type::Int, LocalKind::Parameter),
            ],
            vec![Block {
                id: BlockId::new(0),
                instructions: vec![
                    Inst::LoadLocal {
                        result: ValueId::new(0),
                        local: LocalId::new(0),
                    },
                    Inst::LoadLocal {
                        result: ValueId::new(1),
                        local: LocalId::new(1),
                    },
                    Inst::Binary {
                        result: ValueId::new(2),
                        operator: BinaryOp::Add,
                        left: ValueId::new(0),
                        right: ValueId::new(1),
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(2))),
            }],
        )
    }

    /// `fn main() -> Int { return add(40, 2) }`
    fn caller() -> Function {
        function(
            1,
            "main",
            Vec::new(),
            Type::Int,
            Vec::new(),
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![Block {
                id: BlockId::new(0),
                instructions: vec![
                    Inst::Const {
                        result: ValueId::new(0),
                        value: Constant::Integer {
                            value: 40,
                            ty: Type::Int,
                        },
                    },
                    Inst::Const {
                        result: ValueId::new(1),
                        value: Constant::Integer {
                            value: 2,
                            ty: Type::Int,
                        },
                    },
                    Inst::Call {
                        result: ValueId::new(2),
                        function: FunctionId::new(0),
                        arguments: vec![ValueId::new(0), ValueId::new(1)],
                    },
                ],
                terminator: Terminator::Return(Some(ValueId::new(2))),
            }],
        )
    }

    fn program(callee: Function, caller: Function) -> Program {
        Program {
            types: TypeTable::default(),
            type_declarations: Vec::new(),
            functions: vec![callee, caller],
        }
    }

    fn count_calls(program: &Program) -> usize {
        program
            .functions
            .iter()
            .flat_map(|function| function.blocks.iter())
            .flat_map(|block| block.instructions.iter())
            .filter(|instruction| matches!(instruction, Inst::Call { .. }))
            .count()
    }

    #[test]
    fn inlines_small_scalar_callee_and_verifies() {
        let mut program = program(add_callee(), caller());
        verify(&program).expect("baseline verifies");
        let stats = inline_program(&mut program, InlineConfig::default());
        verify(&program).expect("optimized verifies");
        assert_eq!(stats.eligible_callees, 1);
        assert_eq!(stats.call_sites, 1);
        assert_eq!(count_calls(&program), 0);
    }

    #[test]
    fn deterministic_output() {
        let baseline = program(add_callee(), caller());
        let mut first = baseline.clone();
        let mut second = baseline;
        inline_program(&mut first, InlineConfig::default());
        inline_program(&mut second, InlineConfig::default());
        assert_eq!(first, second);
    }

    #[test]
    fn rejects_callee_over_budget() {
        let mut program = program(add_callee(), caller());
        let stats = inline_program(
            &mut program,
            InlineConfig {
                max_callee_instructions: 1,
                ..InlineConfig::default()
            },
        );
        assert_eq!(stats.eligible_callees, 0);
        assert_eq!(stats.call_sites, 0);
        assert_eq!(count_calls(&program), 1);
    }

    #[test]
    fn rejects_callee_that_calls() {
        let mut callee = add_callee();
        callee.blocks[0].instructions.push(Inst::Call {
            result: ValueId::new(3),
            function: FunctionId::new(0),
            arguments: Vec::new(),
        });
        let mut program = program(callee, caller());
        let stats = inline_program(&mut program, InlineConfig::default());
        assert_eq!(stats.eligible_callees, 0);
        assert_eq!(stats.call_sites, 0);
    }

    #[test]
    fn rejects_managed_value_live_across_the_call() {
        let mut caller = caller();
        let block = &mut caller.blocks[0];
        // A managed value defined before the call and used after it would need
        // a new GC root slot, which the pass must never introduce.
        block.instructions.insert(
            0,
            Inst::StringLiteral {
                result: ValueId::new(10),
                value: "tag".to_owned(),
            },
        );
        block.instructions.push(Inst::ConsolePrintString {
            result: ValueId::new(11),
            argument: ValueId::new(10),
        });
        block.terminator = Terminator::Return(Some(ValueId::new(2)));

        let mut program = program(add_callee(), caller);
        verify(&program).expect("baseline verifies");
        let stats = inline_program(&mut program, InlineConfig::default());
        assert_eq!(stats.call_sites, 0);
        assert_eq!(stats.skipped_shape, 1);
        assert_eq!(count_calls(&program), 1);
    }

    #[test]
    fn skips_cycle_heuristic_above_call_block_budget() {
        let blocks = (0..=MAX_HOT_CALL_BLOCKS)
            .map(|index| Block {
                id: BlockId::new(index as u32),
                instructions: Vec::new(),
                terminator: Terminator::Goto(BlockId::new(index as u32)),
            })
            .collect();
        let function = function(
            0,
            "large",
            Vec::new(),
            Type::Unit,
            Vec::new(),
            Vec::new(),
            blocks,
        );
        let starts = (0..=MAX_HOT_CALL_BLOCKS).collect::<Vec<_>>();

        assert!(hot_call_blocks(&function, &starts).is_empty());
    }
}
