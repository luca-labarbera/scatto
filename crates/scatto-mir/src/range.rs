//! Narrow, conservative range proofs for checked integer arithmetic.
//!
//! This pass tracks exact integer locals through synchronous MIR control flow,
//! refines only direct local comparisons, and uses bounded widening/narrowing
//! for loops. It proves `+`, `-` and `*` only when the complete result interval
//! fits the exact `Int`, I8/I16/I32, or U8/U16/U32 domain. Unsupported facts,
//! async state changes and analyses that exceed their iteration bound remain
//! unknown, so checked lowering is the fallback.
//!
//! Release codegen may omit the overflow flag only at a verified proof site.
//! Any invalid or stale proof set is discarded by the backend, preserving the
//! checked lowering as the fallback.

use std::collections::{BTreeMap, VecDeque};

use crate::model::{
    BinaryOp, BlockId, Constant, Function, FunctionId, Inst, LocalId, Program, Terminator, ValueId,
};
use crate::{Type, TypeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Domain {
    lo: i128,
    hi: i128,
}

fn integer_domain(program: &Program, ty: Type) -> Option<Domain> {
    let TypeKind::Integer { bits, signed } = program.types.kind(ty) else {
        return None;
    };
    match (*bits, *signed) {
        (64, true) => Some(Domain {
            lo: i64::MIN as i128,
            hi: i64::MAX as i128,
        }),
        (8 | 16 | 32, true) => {
            let magnitude = 1_i128 << (*bits - 1);
            Some(Domain {
                lo: -magnitude,
                hi: magnitude - 1,
            })
        }
        (8 | 16 | 32, false) => Some(Domain {
            lo: 0,
            hi: (1_i128 << *bits) - 1,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval {
    lo: i64,
    hi: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AbstractValue {
    ty: Type,
    interval: Interval,
}

impl Interval {
    pub const fn lo(self) -> i64 {
        self.lo
    }

    pub const fn hi(self) -> i64 {
        self.hi
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedProof {
    pub operator: BinaryOp,
    pub left: Interval,
    pub right: Interval,
    pub result: Interval,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RangeProofs {
    proofs: BTreeMap<(u32, u32, usize), CheckedProof>,
}

impl RangeProofs {
    pub fn contains(&self, function: FunctionId, block: crate::BlockId, index: usize) -> bool {
        self.proofs
            .contains_key(&(function.as_u32(), block.as_u32(), index))
    }

    pub fn get(
        &self,
        function: FunctionId,
        block: crate::BlockId,
        index: usize,
    ) -> Option<&CheckedProof> {
        self.proofs.get(&(function.as_u32(), block.as_u32(), index))
    }

    pub fn len(&self) -> usize {
        self.proofs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.proofs.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RangeProofError {
    InvalidProofSet,
}

impl std::fmt::Display for RangeProofError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidProofSet => formatter.write_str("range proof set does not match MIR"),
        }
    }
}

impl std::error::Error for RangeProofError {}

type LocalRanges = BTreeMap<LocalId, Option<AbstractValue>>;
type EdgeRanges = BTreeMap<usize, LocalRanges>;

const WIDEN_AFTER_UPDATES: usize = 3;
const MAX_FLOW_STEPS: usize = 100_000;
const MAX_CFG_BLOCKS: usize = 512;

#[derive(Debug)]
struct ControlFlowGraph {
    block_indices: BTreeMap<BlockId, usize>,
    successors: Vec<Vec<usize>>,
    predecessors: Vec<Vec<usize>>,
    loop_headers: Vec<bool>,
    entry: usize,
}

#[derive(Debug)]
struct FlowAnalysis {
    graph: ControlFlowGraph,
    incoming: Vec<Option<LocalRanges>>,
    local_types: BTreeMap<LocalId, Type>,
}

#[derive(Debug, Clone, Copy)]
struct LoadedLocal {
    local: LocalId,
    last_store: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct ComparisonFact {
    local: LocalId,
    ty: Type,
    operator: BinaryOp,
    constant: i64,
    last_store: Option<usize>,
}

#[derive(Debug, Default)]
struct BlockTransfer {
    edges: EdgeRanges,
    proofs: Vec<(usize, CheckedProof)>,
}

/// Build proofs for operations whose operands fit their exact integer domain.
pub fn prove_program(program: &Program) -> RangeProofs {
    derive_proofs(program)
}

/// Recompute the complete expected proof set from MIR and compare it with the
/// candidate. The supplied bounds are never used as inputs to recomputation.
pub fn verify_proofs(program: &Program, proofs: &RangeProofs) -> Result<(), RangeProofError> {
    let expected = recompute_expected(program);
    if *proofs == expected {
        Ok(())
    } else {
        Err(RangeProofError::InvalidProofSet)
    }
}

fn recompute_expected(program: &Program) -> RangeProofs {
    // The witness is deliberately not an input. Recreate block-entry facts,
    // then enumerate and evaluate candidate sites with a separate MIR walk
    // rather than using the producer's BlockTransfer proof collection.
    let mut expected = RangeProofs::default();
    for function in &program.functions {
        let Some(analysis) = analyze_control_flow(program, function) else {
            continue;
        };
        for (block_index, block) in function.blocks.iter().enumerate() {
            let Some(incoming) = analysis.incoming[block_index].as_ref() else {
                continue;
            };
            for (instruction_index, proof) in
                recompute_block_proofs(program, block, incoming, &analysis.local_types)
            {
                expected.proofs.insert(
                    (function.id.as_u32(), block.id.as_u32(), instruction_index),
                    proof,
                );
            }
        }
    }
    expected
}

fn recompute_block_proofs(
    program: &Program,
    block: &crate::Block,
    incoming: &LocalRanges,
    local_types: &BTreeMap<LocalId, Type>,
) -> Vec<(usize, CheckedProof)> {
    let mut state = incoming.clone();
    let mut values = BTreeMap::<ValueId, Option<AbstractValue>>::new();
    let mut expected = Vec::new();

    for (index, instruction) in block.instructions.iter().enumerate() {
        match instruction {
            Inst::Const {
                result,
                value: Constant::Integer { value, ty },
            } => {
                values.insert(*result, abstract_constant(program, *value, *ty));
            }
            Inst::LoadLocal { result, local } => {
                values.insert(*result, state.get(local).copied().flatten());
            }
            Inst::StoreLocal { local, value } => {
                let stored = values.get(value).copied().flatten();
                state.insert(
                    *local,
                    stored.filter(|value| local_types.get(local) == Some(&value.ty)),
                );
            }
            Inst::Binary {
                result,
                operator,
                left,
                right,
            } => {
                let left = values.get(left).copied().flatten();
                let right = values.get(right).copied().flatten();
                let proof = left.zip(right).and_then(|(left, right)| {
                    (left.ty == right.ty).then_some(left.ty).and_then(|ty| {
                        arithmetic_proof(program, ty, *operator, left.interval, right.interval)
                    })
                });
                values.insert(
                    *result,
                    proof
                        .zip(left.map(|value| value.ty))
                        .map(|(proof, ty)| AbstractValue {
                            ty,
                            interval: proof.result,
                        }),
                );
                if let Some(proof) = proof {
                    expected.push((index, proof));
                }
            }
            _ => {
                if let Some(result) = instruction_result(instruction) {
                    values.insert(result, None);
                }
            }
        }
    }
    expected
}

fn derive_proofs(program: &Program) -> RangeProofs {
    let mut proofs = RangeProofs::default();
    for function in &program.functions {
        let Some(analysis) = analyze_control_flow(program, function) else {
            continue;
        };
        for (block_index, block) in function.blocks.iter().enumerate() {
            let Some(incoming) = analysis.incoming[block_index].as_ref() else {
                continue;
            };
            let transfer = transfer_block(
                program,
                function,
                &analysis.graph,
                block_index,
                incoming,
                &analysis.local_types,
                true,
            );
            for (instruction_index, proof) in transfer.proofs {
                proofs.proofs.insert(
                    (function.id.as_u32(), block.id.as_u32(), instruction_index),
                    proof,
                );
            }
        }
    }
    proofs
}

fn analyze_control_flow(program: &Program, function: &Function) -> Option<FlowAnalysis> {
    if function.blocks.len() > MAX_CFG_BLOCKS
        || function.is_async
        || function.blocks.iter().any(|block| {
            block.instructions.iter().any(|instruction| {
                matches!(
                    instruction,
                    Inst::TaskAwait { .. } | Inst::TaskCombinator { .. }
                )
            })
        })
    {
        return None;
    }
    let graph = build_graph(function)?;
    let local_types = function
        .locals
        .iter()
        .map(|local| (local.id, local.ty))
        .collect::<BTreeMap<_, _>>();
    let initial = unknown_local_ranges(function);
    let states = widen_to_fixed_point(program, function, &graph, &local_types, &initial)?;
    let incoming =
        narrow_to_fixed_point(program, function, &graph, &local_types, &initial, states)?;
    Some(FlowAnalysis {
        graph,
        incoming,
        local_types,
    })
}

fn build_graph(function: &Function) -> Option<ControlFlowGraph> {
    let mut block_indices = BTreeMap::new();
    for (index, block) in function.blocks.iter().enumerate() {
        if block_indices.insert(block.id, index).is_some() {
            return None;
        }
    }
    let entry = *block_indices.get(&function.entry)?;
    let mut successors = vec![Vec::new(); function.blocks.len()];
    let mut predecessors = vec![Vec::new(); function.blocks.len()];
    for (index, block) in function.blocks.iter().enumerate() {
        let targets = match &block.terminator {
            Terminator::Goto(target) => vec![*target],
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![*then_block, *else_block],
            Terminator::SwitchTag { cases, default, .. } => cases
                .iter()
                .map(|(_, target)| *target)
                .chain(std::iter::once(*default))
                .collect(),
            Terminator::Checkpoint { next, .. } => vec![*next],
            Terminator::Return(_) | Terminator::Trap(_) => Vec::new(),
        };
        for target in targets {
            let target_index = *block_indices.get(&target)?;
            if !successors[index].contains(&target_index) {
                successors[index].push(target_index);
                predecessors[target_index].push(index);
            }
        }
    }
    let loop_headers = find_loop_headers(entry, &successors, &predecessors)?;
    Some(ControlFlowGraph {
        block_indices,
        successors,
        predecessors,
        loop_headers,
        entry,
    })
}

fn find_loop_headers(
    entry: usize,
    successors: &[Vec<usize>],
    predecessors: &[Vec<usize>],
) -> Option<Vec<bool>> {
    let mut reachable = vec![false; successors.len()];
    let mut stack = vec![entry];
    while let Some(block) = stack.pop() {
        if std::mem::replace(&mut reachable[block], true) {
            continue;
        }
        stack.extend(successors[block].iter().copied());
    }
    let reachable_blocks = reachable
        .iter()
        .enumerate()
        .filter_map(|(block, is_reachable)| is_reachable.then_some(block))
        .collect::<std::collections::BTreeSet<_>>();
    let mut dominators = vec![std::collections::BTreeSet::new(); successors.len()];
    for &block in &reachable_blocks {
        dominators[block] = if block == entry {
            [entry].into_iter().collect()
        } else {
            reachable_blocks.clone()
        };
    }

    for _ in 0..=successors.len() {
        let mut changed = false;
        for &block in &reachable_blocks {
            if block == entry {
                continue;
            }
            let mut incoming = predecessors[block]
                .iter()
                .copied()
                .filter(|predecessor| reachable[*predecessor]);
            let Some(first) = incoming.next() else {
                continue;
            };
            let mut common = dominators[first].clone();
            for predecessor in incoming {
                common.retain(|candidate| dominators[predecessor].contains(candidate));
            }
            common.insert(block);
            if common != dominators[block] {
                dominators[block] = common;
                changed = true;
            }
        }
        if !changed {
            let mut headers = vec![false; successors.len()];
            for (source, targets) in successors.iter().enumerate() {
                if !reachable[source] {
                    continue;
                }
                for &target in targets {
                    if dominators[source].contains(&target) {
                        headers[target] = true;
                    }
                }
            }
            return Some(headers);
        }
    }
    None
}

fn unknown_local_ranges(function: &Function) -> LocalRanges {
    function
        .locals
        .iter()
        .map(|local| (local.id, None))
        .collect()
}

fn flow_step_limit(block_count: usize, local_count: usize) -> usize {
    block_count
        .saturating_mul(local_count.max(1))
        .saturating_mul(64)
        .clamp(256, MAX_FLOW_STEPS)
}

fn widen_to_fixed_point(
    program: &Program,
    function: &Function,
    graph: &ControlFlowGraph,
    local_types: &BTreeMap<LocalId, Type>,
    initial: &LocalRanges,
) -> Option<Vec<Option<LocalRanges>>> {
    let block_count = function.blocks.len();
    let mut incoming = vec![None; block_count];
    incoming[graph.entry] = Some(initial.clone());
    let mut edge_ranges = vec![BTreeMap::new(); block_count];
    let mut update_counts = vec![0; block_count];
    let mut queued = vec![false; block_count];
    let mut queue = VecDeque::from([graph.entry]);
    queued[graph.entry] = true;
    let step_limit = flow_step_limit(block_count, local_types.len());
    let mut steps = 0;

    while let Some(block_index) = queue.pop_front() {
        queued[block_index] = false;
        steps += 1;
        if steps > step_limit {
            return None;
        }
        let Some(state) = incoming[block_index].clone() else {
            continue;
        };
        let next_edges = transfer_block(
            program,
            function,
            graph,
            block_index,
            &state,
            local_types,
            false,
        )
        .edges;
        if next_edges == edge_ranges[block_index] {
            continue;
        }
        edge_ranges[block_index] = next_edges;
        for &successor in &graph.successors[block_index] {
            let candidate = recompute_incoming(successor, graph, &edge_ranges, initial);
            let next = widen_state_update(
                incoming[successor].as_ref(),
                candidate,
                successor,
                graph.loop_headers[successor],
                &mut update_counts,
                program,
                local_types,
            );
            if incoming[successor] != next {
                incoming[successor] = next;
                if !queued[successor] {
                    queue.push_back(successor);
                    queued[successor] = true;
                }
            }
        }
    }
    Some(incoming)
}

fn narrow_to_fixed_point(
    program: &Program,
    function: &Function,
    graph: &ControlFlowGraph,
    local_types: &BTreeMap<LocalId, Type>,
    initial: &LocalRanges,
    mut incoming: Vec<Option<LocalRanges>>,
) -> Option<Vec<Option<LocalRanges>>> {
    let block_count = function.blocks.len();
    let mut edge_ranges = vec![BTreeMap::new(); block_count];
    for (block_index, state) in incoming.iter().enumerate() {
        if let Some(state) = state {
            edge_ranges[block_index] = transfer_block(
                program,
                function,
                graph,
                block_index,
                state,
                local_types,
                false,
            )
            .edges;
        }
    }

    let mut queued = vec![false; block_count];
    let mut queue = VecDeque::new();
    for block_index in 0..block_count {
        let candidate = recompute_incoming(block_index, graph, &edge_ranges, initial);
        let next = narrow_state(incoming[block_index].as_ref(), candidate);
        if incoming[block_index] != next {
            incoming[block_index] = next;
            queue.push_back(block_index);
            queued[block_index] = true;
        }
    }

    let step_limit = flow_step_limit(block_count, local_types.len());
    let mut steps = 0;
    while let Some(block_index) = queue.pop_front() {
        queued[block_index] = false;
        steps += 1;
        if steps > step_limit {
            return None;
        }
        let next_edges = match incoming[block_index].as_ref() {
            Some(state) => {
                transfer_block(
                    program,
                    function,
                    graph,
                    block_index,
                    state,
                    local_types,
                    false,
                )
                .edges
            }
            None => BTreeMap::new(),
        };
        if next_edges == edge_ranges[block_index] {
            continue;
        }
        edge_ranges[block_index] = next_edges;
        for &successor in &graph.successors[block_index] {
            let candidate = recompute_incoming(successor, graph, &edge_ranges, initial);
            let next = narrow_state(incoming[successor].as_ref(), candidate);
            if incoming[successor] != next {
                incoming[successor] = next;
                if !queued[successor] {
                    queue.push_back(successor);
                    queued[successor] = true;
                }
            }
        }
    }
    Some(incoming)
}

fn recompute_incoming(
    block_index: usize,
    graph: &ControlFlowGraph,
    edge_ranges: &[EdgeRanges],
    initial: &LocalRanges,
) -> Option<LocalRanges> {
    let mut merged = (block_index == graph.entry).then(|| initial.clone());
    for &predecessor in &graph.predecessors[block_index] {
        let Some(edge) = edge_ranges[predecessor].get(&block_index) else {
            continue;
        };
        merged = Some(match merged {
            Some(state) => join_local_ranges(&state, edge),
            None => edge.clone(),
        });
    }
    merged
}

fn join_local_ranges(left: &LocalRanges, right: &LocalRanges) -> LocalRanges {
    left.iter()
        .map(|(&local, left_value)| {
            let left_value = *left_value;
            let right_value = right.get(&local).copied().flatten();
            let joined = left_value.zip(right_value).and_then(|(left, right)| {
                (left.ty == right.ty).then_some(AbstractValue {
                    ty: left.ty,
                    interval: Interval {
                        lo: left.interval.lo.min(right.interval.lo),
                        hi: left.interval.hi.max(right.interval.hi),
                    },
                })
            });
            (local, joined)
        })
        .collect()
}

fn widen_state_update(
    old: Option<&LocalRanges>,
    candidate: Option<LocalRanges>,
    block_index: usize,
    should_widen: bool,
    update_counts: &mut [usize],
    program: &Program,
    local_types: &BTreeMap<LocalId, Type>,
) -> Option<LocalRanges> {
    match (old, candidate) {
        (None, candidate) => candidate,
        (Some(old), None) => Some(old.clone()),
        (Some(old), Some(candidate)) => {
            let joined = join_local_ranges(old, &candidate);
            if &joined == old || !should_widen {
                return Some(joined);
            }
            update_counts[block_index] = update_counts[block_index].saturating_add(1);
            if update_counts[block_index] < WIDEN_AFTER_UPDATES {
                return Some(joined);
            }
            Some(widen_local_ranges(old, &joined, program, local_types))
        }
    }
}

fn widen_local_ranges(
    old: &LocalRanges,
    joined: &LocalRanges,
    program: &Program,
    local_types: &BTreeMap<LocalId, Type>,
) -> LocalRanges {
    old.iter()
        .map(|(&local, old_value)| {
            let old_value = *old_value;
            let joined_value = joined.get(&local).copied().flatten();
            let widened = old_value.zip(joined_value).and_then(|(old, joined)| {
                if old.ty != joined.ty {
                    return None;
                }
                let domain = integer_domain(program, *local_types.get(&local)?)?;
                Some(AbstractValue {
                    ty: old.ty,
                    interval: Interval {
                        lo: if joined.interval.lo < old.interval.lo {
                            i64::try_from(domain.lo).ok()?
                        } else {
                            joined.interval.lo
                        },
                        hi: if joined.interval.hi > old.interval.hi {
                            i64::try_from(domain.hi).ok()?
                        } else {
                            joined.interval.hi
                        },
                    },
                })
            });
            (local, widened)
        })
        .collect()
}

fn narrow_state(old: Option<&LocalRanges>, candidate: Option<LocalRanges>) -> Option<LocalRanges> {
    match (old, candidate) {
        (_, None) => None,
        (None, Some(candidate)) => Some(candidate),
        (Some(old), Some(candidate)) => Some(
            old.iter()
                .map(|(&local, old_value)| {
                    let old_value = *old_value;
                    let candidate_value = candidate.get(&local).copied().flatten();
                    let narrowed = match (old_value, candidate_value) {
                        (Some(old), Some(candidate)) if old.ty == candidate.ty => {
                            let lo = old.interval.lo.max(candidate.interval.lo);
                            let hi = old.interval.hi.min(candidate.interval.hi);
                            (lo <= hi).then_some(AbstractValue {
                                ty: old.ty,
                                interval: Interval { lo, hi },
                            })
                        }
                        (Some(old), None) => Some(old),
                        (None, Some(candidate)) => Some(candidate),
                        _ => None,
                    };
                    (local, narrowed)
                })
                .collect(),
        ),
    }
}

fn transfer_block(
    program: &Program,
    function: &Function,
    graph: &ControlFlowGraph,
    block_index: usize,
    incoming: &LocalRanges,
    local_types: &BTreeMap<LocalId, Type>,
    collect_proofs: bool,
) -> BlockTransfer {
    let block = &function.blocks[block_index];
    let mut state = incoming.clone();
    let mut values = BTreeMap::<ValueId, Option<AbstractValue>>::new();
    let mut loaded_locals = BTreeMap::<ValueId, LoadedLocal>::new();
    let mut comparisons = BTreeMap::<ValueId, ComparisonFact>::new();
    let mut last_stores = BTreeMap::<LocalId, Option<usize>>::new();
    let mut proofs = Vec::new();

    for (index, instruction) in block.instructions.iter().enumerate() {
        match instruction {
            Inst::Const {
                result,
                value: Constant::Integer { value, ty },
            } => {
                values.insert(*result, abstract_constant(program, *value, *ty));
            }
            Inst::LoadLocal { result, local } => {
                values.insert(*result, state.get(local).copied().flatten());
                loaded_locals.insert(
                    *result,
                    LoadedLocal {
                        local: *local,
                        last_store: last_stores.get(local).copied().flatten(),
                    },
                );
            }
            Inst::StoreLocal { local, value } => {
                let stored = values.get(value).copied().flatten();
                let value = stored.filter(|value| local_types.get(local) == Some(&value.ty));
                state.insert(*local, value);
                last_stores.insert(*local, Some(index));
            }
            Inst::Binary {
                result,
                operator,
                left,
                right,
            } => {
                let left_value = values.get(left).copied().flatten();
                let right_value = values.get(right).copied().flatten();
                let proof = left_value.zip(right_value).and_then(|(left, right)| {
                    (left.ty == right.ty).then_some(left.ty).and_then(|ty| {
                        arithmetic_proof(program, ty, *operator, left.interval, right.interval)
                    })
                });
                let result_ty = left_value.map(|value| value.ty);
                values.insert(
                    *result,
                    proof.zip(result_ty).map(|(proof, ty)| AbstractValue {
                        ty,
                        interval: proof.result,
                    }),
                );
                if collect_proofs && let Some(proof) = proof {
                    proofs.push((index, proof));
                }
                if let Some(fact) = comparison_fact(
                    *operator,
                    *left,
                    *right,
                    &values,
                    &loaded_locals,
                    &last_stores,
                    local_types,
                ) {
                    comparisons.insert(*result, fact);
                }
            }
            _ => {
                if let Some(result) = instruction_result(instruction) {
                    values.insert(result, None);
                }
            }
        }
    }

    let mut edges = BTreeMap::new();
    let mut route = |target: BlockId, target_state: LocalRanges| {
        if let Some(&target_index) = graph.block_indices.get(&target) {
            edges
                .entry(target_index)
                .and_modify(|existing| {
                    *existing = join_local_ranges(existing, &target_state);
                })
                .or_insert(target_state);
        }
    };
    match &block.terminator {
        Terminator::Goto(target) => route(*target, state),
        Terminator::Branch {
            condition,
            then_block,
            else_block,
        } if then_block == else_block => route(*then_block, state),
        Terminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            let fact = comparisons
                .get(condition)
                .copied()
                .filter(|fact| last_stores.get(&fact.local).copied().flatten() == fact.last_store);
            match fact {
                Some(fact) => {
                    if let Some(then_state) = refine_local(program, local_types, &state, fact, true)
                    {
                        route(*then_block, then_state);
                    }
                    if let Some(else_state) =
                        refine_local(program, local_types, &state, fact, false)
                    {
                        route(*else_block, else_state);
                    }
                }
                None => {
                    route(*then_block, state.clone());
                    route(*else_block, state);
                }
            }
        }
        Terminator::SwitchTag { cases, default, .. } => {
            for (_, target) in cases {
                route(*target, state.clone());
            }
            route(*default, state);
        }
        Terminator::Checkpoint { next, .. } => {
            route(*next, unknown_local_ranges(function));
        }
        Terminator::Return(_) | Terminator::Trap(_) => {}
    }
    BlockTransfer { edges, proofs }
}

fn abstract_constant(program: &Program, value: i128, ty: Type) -> Option<AbstractValue> {
    let domain = integer_domain(program, ty)?;
    if value < domain.lo || value > domain.hi {
        return None;
    }
    Some(AbstractValue {
        ty,
        interval: interval(value, value)?,
    })
}

fn comparison_fact(
    operator: BinaryOp,
    left: ValueId,
    right: ValueId,
    values: &BTreeMap<ValueId, Option<AbstractValue>>,
    loaded_locals: &BTreeMap<ValueId, LoadedLocal>,
    last_stores: &BTreeMap<LocalId, Option<usize>>,
    local_types: &BTreeMap<LocalId, Type>,
) -> Option<ComparisonFact> {
    if !is_comparison(operator) {
        return None;
    }
    if let Some(loaded) = loaded_locals.get(&left).copied()
        && last_stores.get(&loaded.local).copied().flatten() == loaded.last_store
        && let (Some(ty), Some(constant)) = (
            local_types.get(&loaded.local).copied(),
            values.get(&right).copied().flatten(),
        )
        && ty == constant.ty
        && constant.interval.lo == constant.interval.hi
    {
        return Some(ComparisonFact {
            local: loaded.local,
            ty,
            operator,
            constant: constant.interval.lo,
            last_store: loaded.last_store,
        });
    }
    if let Some(loaded) = loaded_locals.get(&right).copied()
        && last_stores.get(&loaded.local).copied().flatten() == loaded.last_store
        && let (Some(ty), Some(constant)) = (
            local_types.get(&loaded.local).copied(),
            values.get(&left).copied().flatten(),
        )
        && ty == constant.ty
        && constant.interval.lo == constant.interval.hi
    {
        return Some(ComparisonFact {
            local: loaded.local,
            ty,
            operator: reverse_comparison(operator)?,
            constant: constant.interval.lo,
            last_store: loaded.last_store,
        });
    }
    None
}

fn is_comparison(operator: BinaryOp) -> bool {
    matches!(
        operator,
        BinaryOp::Less
            | BinaryOp::LessEqual
            | BinaryOp::Greater
            | BinaryOp::GreaterEqual
            | BinaryOp::Equal
            | BinaryOp::NotEqual
    )
}

fn reverse_comparison(operator: BinaryOp) -> Option<BinaryOp> {
    match operator {
        BinaryOp::Less => Some(BinaryOp::Greater),
        BinaryOp::LessEqual => Some(BinaryOp::GreaterEqual),
        BinaryOp::Greater => Some(BinaryOp::Less),
        BinaryOp::GreaterEqual => Some(BinaryOp::LessEqual),
        BinaryOp::Equal => Some(BinaryOp::Equal),
        BinaryOp::NotEqual => Some(BinaryOp::NotEqual),
        _ => None,
    }
}

fn negate_comparison(operator: BinaryOp) -> Option<BinaryOp> {
    match operator {
        BinaryOp::Less => Some(BinaryOp::GreaterEqual),
        BinaryOp::LessEqual => Some(BinaryOp::Greater),
        BinaryOp::Greater => Some(BinaryOp::LessEqual),
        BinaryOp::GreaterEqual => Some(BinaryOp::Less),
        BinaryOp::Equal => Some(BinaryOp::NotEqual),
        BinaryOp::NotEqual => Some(BinaryOp::Equal),
        _ => None,
    }
}

fn refine_local(
    program: &Program,
    local_types: &BTreeMap<LocalId, Type>,
    state: &LocalRanges,
    fact: ComparisonFact,
    truth: bool,
) -> Option<LocalRanges> {
    let ty = local_types.get(&fact.local).copied()?;
    if ty != fact.ty {
        return Some(state.clone());
    }
    let domain = integer_domain(program, ty)?;
    let domain_interval = interval(domain.lo, domain.hi)?;
    let current = state
        .get(&fact.local)
        .copied()
        .flatten()
        .filter(|value| value.ty == ty)
        .map_or(domain_interval, |value| value.interval);
    let operator = if truth {
        fact.operator
    } else {
        negate_comparison(fact.operator)?
    };
    let narrowed = refine_interval(current, operator, fact.constant)?;
    let mut refined = state.clone();
    refined.insert(
        fact.local,
        Some(AbstractValue {
            ty,
            interval: narrowed,
        }),
    );
    Some(refined)
}

fn refine_interval(current: Interval, operator: BinaryOp, constant: i64) -> Option<Interval> {
    let current_lo = i128::from(current.lo);
    let current_hi = i128::from(current.hi);
    let constant = i128::from(constant);
    let (lo, hi) = match operator {
        BinaryOp::Less => (current_lo, current_hi.min(constant - 1)),
        BinaryOp::LessEqual => (current_lo, current_hi.min(constant)),
        BinaryOp::Greater => (current_lo.max(constant + 1), current_hi),
        BinaryOp::GreaterEqual => (current_lo.max(constant), current_hi),
        BinaryOp::Equal => {
            if constant < current_lo || constant > current_hi {
                return None;
            }
            (constant, constant)
        }
        BinaryOp::NotEqual => {
            if constant < current_lo || constant > current_hi {
                return Some(current);
            }
            if current_lo == current_hi {
                return None;
            }
            if constant == current_lo {
                (current_lo + 1, current_hi)
            } else if constant == current_hi {
                (current_lo, current_hi - 1)
            } else {
                return Some(current);
            }
        }
        _ => return Some(current),
    };
    interval(lo, hi)
}

fn arithmetic_proof(
    program: &Program,
    ty: Type,
    operator: BinaryOp,
    left: Interval,
    right: Interval,
) -> Option<CheckedProof> {
    let domain = integer_domain(program, ty)?;
    let (lo, hi) = match operator {
        BinaryOp::Add => (
            i128::from(left.lo).checked_add(i128::from(right.lo))?,
            i128::from(left.hi).checked_add(i128::from(right.hi))?,
        ),
        BinaryOp::Subtract => (
            i128::from(left.lo).checked_sub(i128::from(right.hi))?,
            i128::from(left.hi).checked_sub(i128::from(right.lo))?,
        ),
        BinaryOp::Multiply => {
            let products = [
                i128::from(left.lo).checked_mul(i128::from(right.lo))?,
                i128::from(left.lo).checked_mul(i128::from(right.hi))?,
                i128::from(left.hi).checked_mul(i128::from(right.lo))?,
                i128::from(left.hi).checked_mul(i128::from(right.hi))?,
            ];
            (*products.iter().min()?, *products.iter().max()?)
        }
        _ => return None,
    };
    if lo < domain.lo || hi > domain.hi {
        return None;
    }
    Some(CheckedProof {
        operator,
        left,
        right,
        result: Interval {
            lo: i64::try_from(lo).ok()?,
            hi: i64::try_from(hi).ok()?,
        },
    })
}

fn interval(lo: i128, hi: i128) -> Option<Interval> {
    if lo > hi || lo < i64::MIN as i128 || hi > i64::MAX as i128 {
        return None;
    }
    Some(Interval {
        lo: i64::try_from(lo).ok()?,
        hi: i64::try_from(hi).ok()?,
    })
}

fn instruction_result(instruction: &Inst) -> Option<ValueId> {
    match instruction {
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
        | Inst::TaskAwait { result, .. }
        | Inst::TaskCombinator { result, .. }
        | Inst::TimeSleep { result, .. }
        | Inst::HttpDefaults { result }
        | Inst::HttpOptions { result, .. }
        | Inst::HttpHeader { result, .. }
        | Inst::HttpWithHeader { result, .. }
        | Inst::HttpSessionOptions { result, .. }
        | Inst::HttpWithRedirectOrigin { result, .. }
        | Inst::ArrayGet { result, .. }
        | Inst::ArrayPush { result, .. }
        | Inst::ArraySet { result, .. }
        | Inst::ArraySlice { result, .. }
        | Inst::ArrayReverse { result, .. }
        | Inst::ArrayConcat { result, .. }
        | Inst::ArrayLen { result, .. }
        | Inst::ArrayEmpty { result, .. }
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
        | Inst::PathNormalize { result, .. }
        | Inst::PathJoin { result, .. }
        | Inst::PathParent { result, .. }
        | Inst::PathFileName { result, .. }
        | Inst::PathExtension { result, .. }
        | Inst::PathStem { result, .. }
        | Inst::PathIsAbsolute { result, .. }
        | Inst::EnvGet { result, .. }
        | Inst::EnvArgs { result }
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
        | Inst::TestAssertBool { result, .. }
        | Inst::TaskCreate { result, .. }
        | Inst::HttpRequest { result, .. }
        | Inst::ProcessCall { result, .. }
        | Inst::HttpValue { result, .. }
        | Inst::HttpBody { result, .. }
        | Inst::HttpClose { result, .. }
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
        | Inst::SqliteCall { result, .. } => Some(*result),
        Inst::StoreLocal { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TypeTable;
    use crate::model::{Block, Function, Local, LocalKind, Program, Signature, Terminator};

    fn constant(result: u32, value: i128) -> Inst {
        typed_constant(result, value, Type::Int)
    }

    fn typed_constant(result: u32, value: i128, ty: Type) -> Inst {
        Inst::Const {
            result: ValueId::new(result),
            value: Constant::Integer { value, ty },
        }
    }

    fn binary(result: u32, op: BinaryOp, left: u32, right: u32) -> Inst {
        Inst::Binary {
            result: ValueId::new(result),
            operator: op,
            left: ValueId::new(left),
            right: ValueId::new(right),
        }
    }

    fn block(id: u32, instructions: Vec<Inst>, terminator: Terminator) -> Block {
        Block {
            id: BlockId::new(id),
            instructions,
            terminator,
        }
    }

    fn local(id: u32, ty: Type, kind: LocalKind) -> Local {
        Local {
            id: LocalId::new(id),
            name: Some(format!("local_{id}")),
            ty,
            kind,
        }
    }

    fn cfg_program(locals: Vec<Local>, params: Vec<LocalId>, blocks: Vec<Block>) -> Program {
        Program {
            types: TypeTable::default(),
            type_declarations: vec![],
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.sctt".to_owned(),
                module_path: "test".to_owned(),
                name: "main".to_owned(),
                is_async: false,
                async_frame: None,
                signature: Signature {
                    parameters: vec![],
                    return_type: Type::Unit,
                },
                params,
                locals,
                entry: BlockId::new(0),
                blocks,
            }],
        }
    }

    fn program(instructions: Vec<Inst>) -> Program {
        Program {
            types: TypeTable::default(),
            type_declarations: vec![],
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "test.sctt".to_owned(),
                module_path: "test".to_owned(),
                name: "main".to_owned(),
                is_async: false,
                async_frame: None,
                signature: Signature {
                    parameters: vec![],
                    return_type: Type::Unit,
                },
                params: vec![],
                locals: vec![],
                entry: crate::BlockId::new(0),
                blocks: vec![Block {
                    id: crate::BlockId::new(0),
                    instructions,
                    terminator: Terminator::Return(None),
                }],
            }],
        }
    }

    #[test]
    fn proves_literal_and_chained_add_subtract_multiply() {
        let program = program(vec![
            constant(0, 7),
            constant(1, 5),
            binary(2, BinaryOp::Add, 0, 1),
            constant(3, 3),
            binary(4, BinaryOp::Subtract, 2, 3),
            binary(5, BinaryOp::Multiply, 4, 1),
        ]);
        let proofs = prove_program(&program);
        assert_eq!(proofs.len(), 3);
        verify_proofs(&program, &proofs).expect("valid proofs");
        assert_eq!(
            proofs
                .get(FunctionId::new(0), crate::BlockId::new(0), 2)
                .unwrap()
                .result
                .lo(),
            12
        );
        assert_eq!(
            proofs
                .get(FunctionId::new(0), crate::BlockId::new(0), 5)
                .unwrap()
                .result
                .lo(),
            45
        );
    }

    #[test]
    fn proves_constants_loaded_from_locals_in_the_same_block() {
        let mut program = program(vec![
            constant(0, 40),
            Inst::StoreLocal {
                local: LocalId::new(0),
                value: ValueId::new(0),
            },
            Inst::LoadLocal {
                result: ValueId::new(1),
                local: LocalId::new(0),
            },
            constant(2, 2),
            binary(3, BinaryOp::Add, 1, 2),
        ]);
        program.functions[0].locals.push(Local {
            id: LocalId::new(0),
            name: Some("constant".to_owned()),
            ty: Type::Int,
            kind: LocalKind::Let,
        });
        let proofs = prove_program(&program);
        assert_eq!(proofs.len(), 1);
        assert_eq!(
            proofs
                .get(FunctionId::new(0), crate::BlockId::new(0), 4)
                .unwrap()
                .result
                .lo(),
            42
        );
        verify_proofs(&program, &proofs).expect("valid local proof");
    }

    #[test]
    fn propagates_local_constants_across_basic_blocks() {
        let mut program = program(vec![
            constant(0, 40),
            Inst::StoreLocal {
                local: LocalId::new(0),
                value: ValueId::new(0),
            },
        ]);
        program.functions[0].locals.push(Local {
            id: LocalId::new(0),
            name: Some("value".to_owned()),
            ty: Type::Int,
            kind: LocalKind::Let,
        });
        program.functions[0].blocks[0].terminator = crate::Terminator::Goto(crate::BlockId::new(1));
        program.functions[0].blocks.push(crate::Block {
            id: crate::BlockId::new(1),
            instructions: vec![
                Inst::LoadLocal {
                    result: ValueId::new(1),
                    local: LocalId::new(0),
                },
                constant(2, 2),
                binary(3, BinaryOp::Add, 1, 2),
            ],
            terminator: crate::Terminator::Return(None),
        });
        let proofs = prove_program(&program);
        let proof = proofs
            .get(FunctionId::new(0), BlockId::new(1), 2)
            .expect("constant local reaches the successor block");
        assert_eq!((proof.result.lo(), proof.result.hi()), (42, 42));
        verify_proofs(&program, &proofs).expect("cross-block proof reconstruction");
    }

    #[test]
    fn rejects_overflow_and_unknown_operands() {
        let mut program = program(vec![
            constant(0, i64::MAX as i128),
            constant(1, 1),
            binary(2, BinaryOp::Add, 0, 1),
            binary(3, BinaryOp::Add, 2, 1),
            constant(4, i64::MIN as i128),
            constant(5, 1),
            binary(6, BinaryOp::Subtract, 4, 5),
            constant(7, -1),
            binary(8, BinaryOp::Multiply, 4, 7),
        ]);
        let proofs = prove_program(&program);
        assert!(proofs.is_empty());
        verify_proofs(&program, &proofs).expect("empty proof set");

        program.functions[0].locals.push(Local {
            id: LocalId::new(0),
            name: Some("arg".to_owned()),
            ty: Type::Int,
            kind: LocalKind::Parameter,
        });
        program.functions[0].params.push(LocalId::new(0));
        program.functions[0].blocks[0].instructions = vec![
            Inst::LoadLocal {
                result: ValueId::new(0),
                local: LocalId::new(0),
            },
            constant(1, 4),
            binary(2, BinaryOp::Add, 0, 1),
        ];
        assert!(prove_program(&program).is_empty());
    }

    #[test]
    fn independent_verifier_rejects_tampered_witness() {
        let program = program(vec![
            constant(0, 10),
            constant(1, 20),
            binary(2, BinaryOp::Add, 0, 1),
        ]);
        let mut proofs = prove_program(&program);
        let proof = proofs.proofs.get_mut(&(0, 0, 2)).expect("proof");
        proof.result = Interval { lo: 30, hi: 31 };
        assert_eq!(
            verify_proofs(&program, &proofs),
            Err(RangeProofError::InvalidProofSet)
        );
    }

    #[test]
    fn proves_fixed_width_arithmetic_only_inside_exact_domains() {
        let program = program(vec![
            typed_constant(0, -128, Type::I8),
            typed_constant(1, 127, Type::I8),
            typed_constant(2, 100, Type::I8),
            typed_constant(3, 27, Type::I8),
            binary(4, BinaryOp::Add, 2, 3),
            typed_constant(5, -100, Type::I8),
            typed_constant(6, -28, Type::I8),
            binary(7, BinaryOp::Subtract, 5, 6),
            typed_constant(8, 10, Type::I8),
            typed_constant(9, -12, Type::I8),
            binary(10, BinaryOp::Multiply, 8, 9),
            binary(11, BinaryOp::Add, 1, 3),
            typed_constant(12, 0, Type::U8),
            typed_constant(13, 255, Type::U8),
            typed_constant(14, 200, Type::U8),
            typed_constant(15, 55, Type::U8),
            binary(16, BinaryOp::Add, 14, 15),
            binary(17, BinaryOp::Add, 13, 15),
            typed_constant(18, 30_000, Type::I16),
            typed_constant(19, 2_767, Type::I16),
            binary(20, BinaryOp::Add, 18, 19),
            typed_constant(21, 60_000, Type::U16),
            typed_constant(22, 5_535, Type::U16),
            binary(23, BinaryOp::Add, 21, 22),
            typed_constant(24, i32::MAX as i128, Type::I32),
            typed_constant(25, 1, Type::I32),
            binary(26, BinaryOp::Add, 24, 25),
            typed_constant(27, u32::MAX as i128, Type::U32),
            typed_constant(28, 1, Type::U32),
            binary(29, BinaryOp::Add, 27, 28),
        ]);
        let proofs = prove_program(&program);
        assert_eq!(proofs.len(), 6);
        for index in [4, 7, 10, 16, 20, 23] {
            assert!(
                proofs
                    .get(FunctionId::new(0), crate::BlockId::new(0), index)
                    .is_some()
            );
        }
        for index in [11, 17, 26, 29] {
            assert!(
                proofs
                    .get(FunctionId::new(0), crate::BlockId::new(0), index)
                    .is_none()
            );
        }
        verify_proofs(&program, &proofs).expect("fixed-width proofs");
    }

    #[test]
    fn independent_verifier_rejects_omitted_fixed_width_proof() {
        let program = program(vec![
            typed_constant(0, 100, Type::U8),
            typed_constant(1, 20, Type::U8),
            binary(2, BinaryOp::Add, 0, 1),
        ]);
        let mut proofs = prove_program(&program);
        assert_eq!(proofs.len(), 1);
        proofs.proofs.remove(&(0, 0, 2));
        assert_eq!(
            verify_proofs(&program, &proofs),
            Err(RangeProofError::InvalidProofSet)
        );
    }

    #[test]
    fn proves_fixed_width_minimum_and_maximum_values() {
        let domains = [
            (Type::I8, i8::MIN as i128, i8::MAX as i128),
            (Type::I16, i16::MIN as i128, i16::MAX as i128),
            (Type::I32, i32::MIN as i128, i32::MAX as i128),
            (Type::U8, 0, u8::MAX as i128),
            (Type::U16, 0, u16::MAX as i128),
            (Type::U32, 0, u32::MAX as i128),
        ];
        let mut instructions = Vec::new();
        let mut expected = Vec::new();
        for (index, (ty, minimum, maximum)) in domains.into_iter().enumerate() {
            let base = (index as u32) * 6;
            instructions.extend([
                typed_constant(base, minimum, ty),
                typed_constant(base + 1, 0, ty),
                binary(base + 2, BinaryOp::Add, base, base + 1),
                typed_constant(base + 3, maximum, ty),
                typed_constant(base + 4, 0, ty),
                binary(base + 5, BinaryOp::Add, base + 3, base + 4),
            ]);
            expected.push((base + 2, minimum));
            expected.push((base + 5, maximum));
        }
        let program = program(instructions);
        let proofs = prove_program(&program);
        assert_eq!(proofs.len(), expected.len());
        for (instruction_index, value) in expected {
            assert_eq!(
                proofs
                    .get(
                        FunctionId::new(0),
                        crate::BlockId::new(0),
                        instruction_index as usize
                    )
                    .expect("boundary proof")
                    .result
                    .lo(),
                i64::try_from(value).expect("fixed-width value fits proof representation")
            );
        }
        verify_proofs(&program, &proofs).expect("fixed-width boundary proofs");
    }

    #[test]
    fn proves_positive_and_negative_seed_guarded_loops() {
        let program = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 0),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        constant(2, 10),
                        binary(3, BinaryOp::Less, 1, 2),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(3),
                        then_block: BlockId::new(2),
                        else_block: BlockId::new(4),
                    },
                ),
                block(
                    2,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(4),
                            local: LocalId::new(0),
                        },
                        constant(5, 1),
                        binary(6, BinaryOp::Add, 4, 5),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(6),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(
                    4,
                    vec![
                        constant(7, -10),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(7),
                        },
                    ],
                    Terminator::Goto(BlockId::new(5)),
                ),
                block(
                    5,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(8),
                            local: LocalId::new(0),
                        },
                        constant(9, 0),
                        binary(10, BinaryOp::Less, 8, 9),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(10),
                        then_block: BlockId::new(6),
                        else_block: BlockId::new(7),
                    },
                ),
                block(
                    6,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(11),
                            local: LocalId::new(0),
                        },
                        constant(12, 1),
                        binary(13, BinaryOp::Add, 11, 12),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(13),
                        },
                    ],
                    Terminator::Goto(BlockId::new(5)),
                ),
                block(7, vec![], Terminator::Return(None)),
            ],
        );
        let proofs = prove_program(&program);
        let positive = proofs
            .get(FunctionId::new(0), BlockId::new(2), 2)
            .expect("positive loop body proof");
        assert_eq!((positive.left.lo(), positive.left.hi()), (0, 9));
        assert_eq!((positive.result.lo(), positive.result.hi()), (1, 10));
        let negative = proofs
            .get(FunctionId::new(0), BlockId::new(6), 2)
            .expect("negative loop body proof");
        assert_eq!((negative.left.lo(), negative.left.hi()), (-10, -1));
        assert_eq!((negative.result.lo(), negative.result.hi()), (-9, 0));
        verify_proofs(&program, &proofs).expect("loop proofs reconstruct");

        let loop_site = (0, 2, 2);
        let mut tampered = proofs.clone();
        tampered
            .proofs
            .get_mut(&loop_site)
            .expect("loop body proof")
            .result = Interval { lo: 1, hi: 11 };
        assert_eq!(
            verify_proofs(&program, &tampered),
            Err(RangeProofError::InvalidProofSet)
        );

        let mut omitted = proofs;
        omitted.proofs.remove(&loop_site);
        assert_eq!(
            verify_proofs(&program, &omitted),
            Err(RangeProofError::InvalidProofSet)
        );
    }

    #[test]
    fn refines_reversed_comparisons_and_false_edges() {
        let reversed = cfg_program(
            vec![local(0, Type::Int, LocalKind::Parameter)],
            vec![LocalId::new(0)],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 10),
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        binary(2, BinaryOp::Greater, 0, 1),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(2),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(3),
                            local: LocalId::new(0),
                        },
                        constant(4, 1),
                        binary(5, BinaryOp::Add, 3, 4),
                    ],
                    Terminator::Return(None),
                ),
                block(2, vec![], Terminator::Return(None)),
            ],
        );
        let reversed_proofs = prove_program(&reversed);
        let proof = reversed_proofs
            .get(FunctionId::new(0), BlockId::new(1), 2)
            .expect("reversed comparison proves i < 10");
        assert_eq!((proof.left.lo(), proof.left.hi()), (i64::MIN, 9));
        assert_eq!((proof.result.lo(), proof.result.hi()), (i64::MIN + 1, 10));

        let false_edge = cfg_program(
            vec![local(0, Type::Int, LocalKind::Parameter)],
            vec![LocalId::new(0)],
            vec![
                block(
                    0,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(0),
                            local: LocalId::new(0),
                        },
                        constant(1, 0),
                        binary(2, BinaryOp::GreaterEqual, 0, 1),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(2),
                        then_block: BlockId::new(2),
                        else_block: BlockId::new(1),
                    },
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(4),
                            local: LocalId::new(0),
                        },
                        constant(5, 1),
                        binary(6, BinaryOp::Add, 4, 5),
                    ],
                    Terminator::Return(None),
                ),
                block(2, vec![], Terminator::Return(None)),
            ],
        );
        let false_proofs = prove_program(&false_edge);
        let proof = false_proofs
            .get(FunctionId::new(0), BlockId::new(1), 2)
            .expect("false edge of i >= 0 proves i < 0");
        assert_eq!((proof.left.lo(), proof.left.hi()), (i64::MIN, -1));
        assert_eq!((proof.result.lo(), proof.result.hi()), (i64::MIN + 1, 0));
    }

    #[test]
    fn joins_multiple_predecessors_and_rejects_stale_or_duplicate_guards() {
        let joined = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![Inst::Const {
                        result: ValueId::new(0),
                        value: Constant::Bool(true),
                    }],
                    Terminator::Branch {
                        condition: ValueId::new(0),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                ),
                block(
                    1,
                    vec![
                        constant(1, 1),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(1),
                        },
                    ],
                    Terminator::Goto(BlockId::new(3)),
                ),
                block(
                    2,
                    vec![
                        constant(2, 10),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(2),
                        },
                    ],
                    Terminator::Goto(BlockId::new(3)),
                ),
                block(
                    3,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(3),
                            local: LocalId::new(0),
                        },
                        constant(4, 1),
                        binary(5, BinaryOp::Add, 3, 4),
                    ],
                    Terminator::Return(None),
                ),
            ],
        );
        let joined_proofs = prove_program(&joined);
        let proof = joined_proofs
            .get(FunctionId::new(0), BlockId::new(3), 2)
            .expect("join keeps the union of both predecessor ranges");
        assert_eq!((proof.left.lo(), proof.left.hi()), (1, 10));
        assert_eq!((proof.result.lo(), proof.result.hi()), (2, 11));

        let stale_guard = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 0),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        constant(2, 10),
                        binary(3, BinaryOp::Less, 1, 2),
                        constant(4, i64::MAX as i128),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(4),
                        },
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(3),
                        then_block: BlockId::new(2),
                        else_block: BlockId::new(3),
                    },
                ),
                block(
                    2,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(5),
                            local: LocalId::new(0),
                        },
                        constant(6, 1),
                        binary(7, BinaryOp::Add, 5, 6),
                    ],
                    Terminator::Return(None),
                ),
                block(3, vec![], Terminator::Return(None)),
            ],
        );
        assert!(prove_program(&stale_guard).is_empty());

        let duplicate_target = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 0),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        constant(2, 10),
                        binary(3, BinaryOp::Less, 1, 2),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(3),
                        then_block: BlockId::new(2),
                        else_block: BlockId::new(2),
                    },
                ),
                block(
                    2,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(4),
                            local: LocalId::new(0),
                        },
                        constant(5, 1),
                        binary(6, BinaryOp::Add, 4, 5),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(6),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
            ],
        );
        assert!(prove_program(&duplicate_target).is_empty());
    }

    #[test]
    fn keeps_unknown_unbounded_impossible_and_unsupported_ranges_checked() {
        let unknown_seed = cfg_program(
            vec![local(0, Type::Int, LocalKind::Parameter)],
            vec![LocalId::new(0)],
            vec![
                block(
                    0,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(0),
                            local: LocalId::new(0),
                        },
                        constant(1, 0),
                        binary(2, BinaryOp::Greater, 0, 1),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(2),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(3),
                            local: LocalId::new(0),
                        },
                        constant(4, 1),
                        binary(5, BinaryOp::Add, 3, 4),
                    ],
                    Terminator::Goto(BlockId::new(0)),
                ),
                block(2, vec![], Terminator::Return(None)),
            ],
        );
        assert!(prove_program(&unknown_seed).is_empty());

        let unbounded = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 0),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(
                    1,
                    vec![Inst::Const {
                        result: ValueId::new(1),
                        value: Constant::Bool(true),
                    }],
                    Terminator::Branch {
                        condition: ValueId::new(1),
                        then_block: BlockId::new(2),
                        else_block: BlockId::new(3),
                    },
                ),
                block(
                    2,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(2),
                            local: LocalId::new(0),
                        },
                        constant(3, 1),
                        binary(4, BinaryOp::Add, 2, 3),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(4),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(3, vec![], Terminator::Return(None)),
            ],
        );
        assert!(prove_program(&unbounded).is_empty());

        let impossible_minimum = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, i64::MIN as i128),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        constant(2, i64::MIN as i128),
                        binary(3, BinaryOp::Less, 1, 2),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(3),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(4),
                            local: LocalId::new(0),
                        },
                        constant(5, 1),
                        binary(6, BinaryOp::Subtract, 4, 5),
                    ],
                    Terminator::Return(None),
                ),
                block(2, vec![], Terminator::Return(None)),
            ],
        );
        assert!(prove_program(&impossible_minimum).is_empty());

        let impossible_maximum = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, i64::MAX as i128),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        constant(2, i64::MAX as i128),
                        binary(3, BinaryOp::Greater, 1, 2),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(3),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(4),
                            local: LocalId::new(0),
                        },
                        constant(5, 1),
                        binary(6, BinaryOp::Add, 4, 5),
                    ],
                    Terminator::Return(None),
                ),
                block(2, vec![], Terminator::Return(None)),
            ],
        );
        assert!(prove_program(&impossible_maximum).is_empty());

        let unsupported = program(vec![
            typed_constant(0, u64::MAX as i128, Type::U64),
            typed_constant(1, 1, Type::U64),
            binary(2, BinaryOp::Add, 0, 1),
        ]);
        assert!(prove_program(&unsupported).is_empty());
    }

    #[test]
    fn does_not_propagate_async_or_checkpoint_local_facts() {
        let mut asynchronous = program(vec![
            constant(0, 1),
            constant(1, 2),
            binary(2, BinaryOp::Add, 0, 1),
        ]);
        asynchronous.functions[0].is_async = true;
        assert!(prove_program(&asynchronous).is_empty());

        let checkpoint = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 40),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                    ],
                    Terminator::Checkpoint {
                        next: BlockId::new(1),
                        cleanup: vec![],
                    },
                ),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(1),
                            local: LocalId::new(0),
                        },
                        constant(2, 2),
                        binary(3, BinaryOp::Add, 1, 2),
                    ],
                    Terminator::Return(None),
                ),
            ],
        );
        assert!(prove_program(&checkpoint).is_empty());
    }

    #[test]
    fn leaves_nested_unknown_loops_unproved() {
        let nested = cfg_program(
            vec![
                local(0, Type::Int, LocalKind::Parameter),
                local(1, Type::Int, LocalKind::Parameter),
            ],
            vec![LocalId::new(0), LocalId::new(1)],
            vec![
                block(0, vec![], Terminator::Goto(BlockId::new(1))),
                block(
                    1,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(0),
                            local: LocalId::new(0),
                        },
                        constant(1, 0),
                        binary(2, BinaryOp::Greater, 0, 1),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(2),
                        then_block: BlockId::new(2),
                        else_block: BlockId::new(6),
                    },
                ),
                block(2, vec![], Terminator::Goto(BlockId::new(3))),
                block(
                    3,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(3),
                            local: LocalId::new(1),
                        },
                        constant(4, 0),
                        binary(5, BinaryOp::Greater, 3, 4),
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(5),
                        then_block: BlockId::new(4),
                        else_block: BlockId::new(5),
                    },
                ),
                block(
                    4,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(6),
                            local: LocalId::new(1),
                        },
                        constant(7, 1),
                        binary(8, BinaryOp::Add, 6, 7),
                        Inst::StoreLocal {
                            local: LocalId::new(1),
                            value: ValueId::new(8),
                        },
                    ],
                    Terminator::Goto(BlockId::new(3)),
                ),
                block(
                    5,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(9),
                            local: LocalId::new(0),
                        },
                        constant(10, 1),
                        binary(11, BinaryOp::Add, 9, 10),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(11),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
                block(6, vec![], Terminator::Return(None)),
            ],
        );
        assert!(prove_program(&nested).is_empty());
    }

    #[test]
    fn abandons_nonconvergent_irreducible_control_flow() {
        let irreducible = cfg_program(
            vec![local(0, Type::Int, LocalKind::Let)],
            vec![],
            vec![
                block(
                    0,
                    vec![
                        constant(0, 0),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(0),
                        },
                        Inst::Const {
                            result: ValueId::new(1),
                            value: Constant::Bool(true),
                        },
                    ],
                    Terminator::Branch {
                        condition: ValueId::new(1),
                        then_block: BlockId::new(1),
                        else_block: BlockId::new(2),
                    },
                ),
                block(1, vec![], Terminator::Goto(BlockId::new(2))),
                block(
                    2,
                    vec![
                        Inst::LoadLocal {
                            result: ValueId::new(2),
                            local: LocalId::new(0),
                        },
                        constant(3, 1),
                        binary(4, BinaryOp::Add, 2, 3),
                        Inst::StoreLocal {
                            local: LocalId::new(0),
                            value: ValueId::new(4),
                        },
                    ],
                    Terminator::Goto(BlockId::new(1)),
                ),
            ],
        );
        assert!(prove_program(&irreducible).is_empty());
    }
}
