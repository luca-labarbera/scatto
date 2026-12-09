//! Proven uniquely-owned Array update lowering (Release only).
//!
//! `Array` keeps its immutable value semantics. This pass does not change them:
//! when a local array starts at `array.empty` or the fresh result of
//! `array.push` and is updated, the proof can mark `array.set` for an in-place
//! runtime call. A single `array.push` site in a loop may also be marked when
//! its fresh empty-seeded scalar array result is committed back to the same
//! local. The seed has no aliases, so marked updates avoid full copies.
//!
//! The proof is narrow and fail-closed. For an array local `L` it requires:
//! - `L` is a copyable, non-affine array local, not a parameter and not `using`;
//! - exactly one store gives `L` its initial buffer, from `array.empty` or the
//!   sole-use result of immutable `array.push`;
//! - every other store gives `L` a value derived from `L` itself, reaching it
//!   only through `array.set` on a load of `L` and pure copies/extracts, so the
//!   buffer `L` owns is the same one on every path;
//! - no value that carries that buffer escapes through another local, return,
//!   call, aggregate or unsupported operation;
//! - the function is synchronous, has no checkpoint or resource path, and no
//!   array parameter participates in the proof.
//!
//! The push plan is narrower than the set plan: it requires a fresh
//! `array.empty` seed, exactly one static push site in a cyclic block, no
//! carried aliases, and a direct result store to the candidate local before
//! any further read of the input local.
//!
//! The whole analysis runs on the already-optimized MIR and only produces a
//! side table; it never mutates instructions, so a false accept is impossible
//! without a matching codegen change.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::map_update::{instruction_result, instruction_uses};
use crate::{
    BlockId, FunctionId, Inst, LocalId, LocalKind, Program, Terminator, TypeKind, ValueId,
};

const MAX_FUNCTION_INSTRUCTIONS: usize = 20_000;
type UpdateSite = (u32, usize);
type PlannedUpdateSites = (Vec<UpdateSite>, Vec<UpdateSite>);

fn block_successors(function: &crate::Function) -> BTreeMap<u32, Vec<u32>> {
    function
        .blocks
        .iter()
        .map(|block| {
            let mut successors = Vec::new();
            match &block.terminator {
                Terminator::Goto(target) => successors.push(target.as_u32()),
                Terminator::Branch {
                    then_block,
                    else_block,
                    ..
                } => {
                    successors.push(then_block.as_u32());
                    successors.push(else_block.as_u32());
                }
                Terminator::SwitchTag { cases, default, .. } => {
                    successors.extend(cases.iter().map(|(_, target)| target.as_u32()));
                    successors.push(default.as_u32());
                }
                Terminator::Checkpoint { next, .. } => successors.push(next.as_u32()),
                Terminator::Return(_) | Terminator::Trap(_) => {}
            }
            successors.sort_unstable();
            successors.dedup();
            (block.id.as_u32(), successors)
        })
        .collect()
}

fn block_reaches(successors: &BTreeMap<u32, Vec<u32>>, start: u32, target: u32) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = successors.get(&start).cloned().unwrap_or_default();
    while let Some(block) = stack.pop() {
        if block == target {
            return true;
        }
        if seen.insert(block) {
            stack.extend(successors.get(&block).cloned().unwrap_or_default());
        }
    }
    false
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArrayUpdatePlan {
    in_place_sets: BTreeSet<(u32, u32, usize)>,
    in_place_pushes: BTreeSet<(u32, u32, usize)>,
}

impl ArrayUpdatePlan {
    /// Whether the `ArraySet` at this site may write in place.
    pub fn in_place_set(&self, function: FunctionId, block: BlockId, index: usize) -> bool {
        self.in_place_sets
            .contains(&(function.as_u32(), block.as_u32(), index))
    }

    /// Whether the `ArrayPush` at this site may append in place.
    pub fn in_place_push(&self, function: FunctionId, block: BlockId, index: usize) -> bool {
        self.in_place_pushes
            .contains(&(function.as_u32(), block.as_u32(), index))
    }

    pub fn is_empty(&self) -> bool {
        self.in_place_sets.is_empty() && self.in_place_pushes.is_empty()
    }
}

/// Compute the in-place plan for the whole program. Pure and fail-closed: any
/// local the analysis cannot fully prove is simply left on the immutable path.
pub fn plan_unique_array_updates(program: &Program) -> ArrayUpdatePlan {
    let mut plan = ArrayUpdatePlan::default();
    let types = &program.types;
    for function in &program.functions {
        if function.is_async
            || function.async_frame.is_some()
            || function
                .signature
                .parameters
                .iter()
                .any(|ty| matches!(types.kind(*ty), TypeKind::Array(_)))
            || types.contains_resource(function.signature.return_type)
            || function
                .signature
                .parameters
                .iter()
                .any(|ty| types.contains_resource(*ty))
            || function
                .locals
                .iter()
                .any(|local| local.kind == LocalKind::Using || types.contains_resource(local.ty))
            || function.blocks.iter().any(|block| {
                matches!(&block.terminator, Terminator::Checkpoint { .. })
                    || block.instructions.iter().any(|instruction| {
                        matches!(
                            instruction,
                            Inst::TaskCreate { .. }
                                | Inst::TaskAwait { .. }
                                | Inst::TaskCombinator { .. }
                        )
                    })
            })
        {
            continue;
        }
        if function
            .blocks
            .iter()
            .map(|block| block.instructions.len())
            .sum::<usize>()
            > MAX_FUNCTION_INSTRUCTIONS
        {
            continue;
        }
        let Some(analysis) = FunctionAnalysis::build(function) else {
            continue;
        };
        for local in &function.locals {
            let id = local.id;
            if analysis.parameter_locals.contains(&id) || local.kind == LocalKind::Using {
                continue;
            }
            let TypeKind::Array(element) = types.kind(local.ty) else {
                continue;
            };
            let element_kind = types.kind(*element);
            let scalar_element =
                element_kind.is_scalar() && !matches!(element_kind, TypeKind::Unit);
            if !scalar_element && !unique_push_element_is_copyable(program, *element) {
                continue;
            }
            let wrapper_type = types
                .result_type(local.ty, crate::Type::IndexError)
                .unwrap_or(crate::Type::Error);
            if let Some((set_sites, push_sites)) = analysis.analyze_local(id, wrapper_type) {
                if scalar_element {
                    for (block, index) in set_sites {
                        plan.in_place_sets
                            .insert((function.id.as_u32(), block, index));
                    }
                }
                for (block, index) in push_sites {
                    plan.in_place_pushes
                        .insert((function.id.as_u32(), block, index));
                }
            }
        }
    }
    plan
}

/// Return whether an array element can be copied byte-for-byte by the unique
/// push runtime path. Fail closed through nested types: resources, tasks,
/// unresolved parameters, errors and zero-sized `Unit` are never eligible.
fn unique_push_element_is_copyable(program: &Program, element: crate::Type) -> bool {
    fn check(
        types: &mut crate::TypeTable,
        declarations: &BTreeMap<crate::NominalTypeId, &scatto_hir::HirTypeDecl>,
        ty: crate::Type,
        visiting: &mut BTreeSet<(crate::NominalTypeId, Vec<crate::Type>)>,
        depth: usize,
    ) -> bool {
        if depth >= 128 {
            return false;
        }
        let kind = types.kind(ty).clone();
        match &kind {
            TypeKind::Error
            | TypeKind::Unit
            | TypeKind::Parameter(_)
            | TypeKind::Task(_)
            | TypeKind::Resource(_) => false,
            TypeKind::Array(element) | TypeKind::Option(element) => {
                check(types, declarations, *element, visiting, depth + 1)
            }
            TypeKind::Map(key, value) | TypeKind::Result(key, value) => {
                check(types, declarations, *key, visiting, depth + 1)
                    && check(types, declarations, *value, visiting, depth + 1)
            }
            TypeKind::Tuple(elements) => elements
                .iter()
                .all(|element| check(types, declarations, *element, visiting, depth + 1)),
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                let active_instance = (*declaration, arguments.clone());
                if !arguments
                    .iter()
                    .all(|argument| check(types, declarations, *argument, visiting, depth + 1))
                    || !visiting.insert(active_instance.clone())
                {
                    return false;
                }
                let Some(source) = declarations.get(declaration) else {
                    visiting.remove(&active_instance);
                    return false;
                };
                if source.type_parameters.len() != arguments.len() {
                    visiting.remove(&active_instance);
                    return false;
                }
                let mut substitutions = BTreeMap::new();
                for (parameter, argument) in source.type_parameters.iter().zip(arguments) {
                    let Some(parameter_type) = parameter.ty else {
                        visiting.remove(&active_instance);
                        return false;
                    };
                    let TypeKind::Parameter(parameter_id) = types.kind(parameter_type) else {
                        visiting.remove(&active_instance);
                        return false;
                    };
                    if substitutions.insert(*parameter_id, *argument).is_some() {
                        visiting.remove(&active_instance);
                        return false;
                    }
                }

                let members: Vec<_> = match source.kind {
                    scatto_hir::TypeDeclKind::Struct => {
                        source.fields.iter().map(|field| field.ty).collect()
                    }
                    scatto_hir::TypeDeclKind::Enum => source
                        .variants
                        .iter()
                        .flat_map(|variant| variant.payload.iter().copied())
                        .collect(),
                    scatto_hir::TypeDeclKind::Distinct | scatto_hir::TypeDeclKind::Alias => {
                        let Some(underlying) = source.underlying_type else {
                            visiting.remove(&active_instance);
                            return false;
                        };
                        vec![underlying]
                    }
                };
                let safe = members.into_iter().all(|member| {
                    let substituted = types.substitute(member, &substitutions);
                    check(types, declarations, substituted, visiting, depth + 1)
                });
                visiting.remove(&active_instance);
                safe
            }
            TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::RegexPattern
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::IndexError
            | TypeKind::CollectionError
            | TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonValue
            | TypeKind::JsonError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlError
            | TypeKind::RegexError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::PathError
            | TypeKind::TaskError
            | TypeKind::Opaque(_) => true,
        }
    }

    let mut declarations = BTreeMap::new();
    for declaration in &program.type_declarations {
        if declarations.insert(declaration.id, declaration).is_some() {
            return false;
        }
    }
    let mut types = program.types.clone();
    check(&mut types, &declarations, element, &mut BTreeSet::new(), 0)
}

struct FunctionAnalysis {
    defs: BTreeMap<ValueId, Inst>,
    uses: BTreeMap<ValueId, Vec<Inst>>,
    stores_of: BTreeMap<LocalId, Vec<ValueId>>,
    loads_of: BTreeMap<LocalId, Vec<ValueId>>,
    array_set_sites: BTreeMap<ValueId, (u32, usize)>,
    array_push_sites: BTreeMap<ValueId, (u32, usize)>,
    cyclic_blocks: BTreeSet<u32>,
    blocks: BTreeMap<u32, crate::Block>,
    parameter_locals: BTreeSet<LocalId>,
    local_kinds: BTreeMap<LocalId, LocalKind>,
    local_types: BTreeMap<LocalId, crate::Type>,
    return_values: BTreeSet<ValueId>,
}

impl FunctionAnalysis {
    fn build(function: &crate::Function) -> Option<Self> {
        let mut defs = BTreeMap::new();
        let mut uses: BTreeMap<ValueId, Vec<Inst>> = BTreeMap::new();
        let mut stores_of: BTreeMap<LocalId, Vec<ValueId>> = BTreeMap::new();
        let mut loads_of: BTreeMap<LocalId, Vec<ValueId>> = BTreeMap::new();
        let mut array_set_sites = BTreeMap::new();
        let mut array_push_sites = BTreeMap::new();
        let mut return_values = BTreeSet::new();
        for block in &function.blocks {
            for (index, instruction) in block.instructions.iter().enumerate() {
                if let Some(result) = instruction_result(instruction) {
                    defs.insert(result, instruction.clone());
                    if let Inst::ArraySet { result, .. } = instruction {
                        array_set_sites.insert(*result, (block.id.as_u32(), index));
                    }
                    if let Inst::ArrayPush { result, .. } = instruction {
                        array_push_sites.insert(*result, (block.id.as_u32(), index));
                    }
                }
                for used in instruction_uses(instruction) {
                    uses.entry(used).or_default().push(instruction.clone());
                }
                match instruction {
                    Inst::StoreLocal { local, value } => {
                        stores_of.entry(*local).or_default().push(*value);
                    }
                    Inst::LoadLocal { result, local } => {
                        loads_of.entry(*local).or_default().push(*result);
                    }
                    _ => {}
                }
            }
            if let Terminator::Return(Some(value)) = &block.terminator {
                return_values.insert(*value);
            }
        }
        let successors = block_successors(function);
        let cyclic_blocks = function
            .blocks
            .iter()
            .filter(|block| block_reaches(&successors, block.id.as_u32(), block.id.as_u32()))
            .map(|block| block.id.as_u32())
            .collect();
        Some(Self {
            defs,
            uses,
            stores_of,
            loads_of,
            array_set_sites,
            array_push_sites,
            cyclic_blocks,
            blocks: function
                .blocks
                .iter()
                .cloned()
                .map(|block| (block.id.as_u32(), block))
                .collect(),
            parameter_locals: function.params.iter().copied().collect(),
            local_kinds: function
                .locals
                .iter()
                .map(|local| (local.id, local.kind))
                .collect(),
            local_types: function
                .locals
                .iter()
                .map(|local| (local.id, local.ty))
                .collect(),
            return_values,
        })
    }

    /// Prove `local` owns a private buffer and return `array.set` sites that may
    /// write in place.
    fn analyze_local(
        &self,
        local: LocalId,
        wrapper_type: crate::Type,
    ) -> Option<PlannedUpdateSites> {
        let stores = self.stores_of.get(&local)?;
        let loads = self.loads_of.get(&local)?;
        if stores.len() < 2 || loads.is_empty() {
            return None;
        }

        let candidate_type = *self.local_types.get(&local)?;
        let (tainted, tainted_locals, wrapper_locals) =
            self.taint(local, candidate_type, wrapper_type, loads);
        if tainted_locals.iter().any(|candidate| {
            *candidate != local
                && (self.parameter_locals.contains(candidate)
                    || self.local_kinds.get(candidate) == Some(&LocalKind::Using))
        }) || tainted
            .iter()
            .any(|value| self.return_values.contains(value))
        {
            return None;
        }
        for alias in tainted_locals
            .iter()
            .filter(|candidate| **candidate != local)
        {
            for load in self
                .loads_of
                .get(alias)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                match self.uses.get(load).map(Vec::as_slice) {
                    None => {}
                    Some(
                        [
                            Inst::StoreLocal {
                                local: target,
                                value,
                            },
                        ],
                    ) if value == load
                        && !self.parameter_locals.contains(target)
                        && self.local_kinds.get(target) != Some(&LocalKind::Using) => {}
                    _ => return None,
                }
            }
        }

        // Every value that carries the buffer must be used only in a way that
        // cannot create a surviving alias or observe a mutation.
        for value in &tainted {
            for use_instruction in self.uses.get(value).map(Vec::as_slice).unwrap_or_default() {
                if !self.safe_buffer_use(value, local, use_instruction) {
                    return None;
                }
            }
        }

        // Every temporary that carries the buffer must always carry the same
        // buffer, so none of its stores may mix in a foreign array.
        let mut seed_value = None;
        for value in stores {
            if tainted.contains(value) {
                continue;
            }
            if seed_value.is_some() {
                return None;
            }
            seed_value = Some(*value);
        }
        let seed_value = seed_value?;

        // `array.empty` and `array.push` both return a fresh object. Require the
        // seed result to have this local as its sole use. Inputs and arbitrary
        // local loads need a separate alias proof and stay on the immutable
        // path.
        let sole_store = matches!(
            self.uses.get(&seed_value).map(Vec::as_slice),
            Some([Inst::StoreLocal { local: target, value }]) if target == &local && value == &seed_value
        );
        let fresh_seed = match self.defs.get(&seed_value) {
            Some(Inst::ArrayEmpty { .. }) => sole_store,
            Some(Inst::ArrayPush { result, .. }) if result == &seed_value => sole_store,
            _ => false,
        };
        if !fresh_seed {
            return None;
        }

        // Only a set whose particular Ok payload is committed back to this
        // local may mutate its source buffer. Other set calls keep the
        // immutable runtime path, even if they read the same fresh array.
        let mut set_sites = Vec::new();
        let mut push_sites = Vec::new();
        for value in &tainted {
            if let Some(site) = self.array_set_sites.get(value)
                && self.array_set_commits_to_local(
                    *value,
                    local,
                    candidate_type,
                    wrapper_type,
                    *site,
                )
            {
                set_sites.push(*site);
            }
        }
        if set_sites.is_empty() {
            // Amortized append is deliberately limited to one static push
            // site in a cyclic block, seeded by a fresh empty array. Prove
            // that this particular result is stored back into the candidate
            // before any further read of the old local.
            let value = tainted
                .iter()
                .find(|value| self.array_push_sites.contains_key(value))?;
            let site = *self.array_push_sites.get(value)?;
            if tainted
                .iter()
                .filter(|value| self.array_push_sites.contains_key(value))
                .count()
                != 1
                || tainted_locals.iter().any(|candidate| *candidate != local)
                || !matches!(self.defs.get(&seed_value), Some(Inst::ArrayEmpty { .. }))
                || !self.cyclic_blocks.contains(&site.0)
                || !self.array_push_commits_to_local(*value, local, site)
            {
                return None;
            }
            push_sites.push(site);
        }

        // Sanity: every local we tainted had all of its stores derived from the
        // buffer, so a load of it can never observe a foreign array.
        for tainted_local in &tainted_locals {
            for value in self
                .stores_of
                .get(tainted_local)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                // The single seed store of `local` is expected to be untainted:
                // it is the shared source the copy is materialised from.
                if !tainted.contains(value) && !(*tainted_local == local && value == &seed_value) {
                    return None;
                }
            }
        }
        for wrapper_local in &wrapper_locals {
            for value in self
                .stores_of
                .get(wrapper_local)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if !tainted.contains(value) {
                    return None;
                }
            }
        }

        set_sites.sort_unstable();
        set_sites.dedup();
        Some((set_sites, push_sites))
    }

    /// Prove this specific push result is immediately committed to `local`.
    /// A push mutates its input on the fast path, so using the result elsewhere
    /// or reading the old local before the store would change observable state.
    fn array_push_commits_to_local(
        &self,
        result: ValueId,
        local: LocalId,
        (block_id, instruction_index): (u32, usize),
    ) -> bool {
        let Some(Inst::ArrayPush { array, .. }) = self.defs.get(&result) else {
            return false;
        };
        if !matches!(self.defs.get(array), Some(Inst::LoadLocal { local: source, .. }) if *source == local)
        {
            return false;
        }
        if !matches!(
            self.uses.get(array).map(Vec::as_slice),
            Some([Inst::ArrayPush { array: input, .. }]) if input == array
        ) {
            return false;
        }
        if !matches!(
            self.uses.get(&result).map(Vec::as_slice),
            Some([Inst::StoreLocal { local: target, value }]) if *target == local && *value == result
        ) {
            return false;
        }
        let Some(block) = self.blocks.get(&block_id) else {
            return false;
        };
        let mut found_commit = false;
        for instruction in block.instructions.iter().skip(instruction_index + 1) {
            match instruction {
                Inst::LoadLocal { local: source, .. } if *source == local => return false,
                Inst::StoreLocal {
                    local: target,
                    value,
                } if *target == local && *value == result => {
                    found_commit = true;
                    break;
                }
                _ => {}
            }
        }
        found_commit
    }

    /// Prove this specific ArraySet's success payload is stored back into the
    /// original candidate local before that local is read again. Keep the
    /// accepted control-flow shape narrow: the result is stored once in its
    /// Result local, the same block switches on that local, and the Ok arm is
    /// a straight-line chain of local copies ending in a store to `local`.
    fn array_set_commits_to_local(
        &self,
        result: ValueId,
        local: LocalId,
        candidate_type: crate::Type,
        wrapper_type: crate::Type,
        (call_block_id, call_index): (u32, usize),
    ) -> bool {
        let Some(Inst::ArraySet { array, .. }) = self.defs.get(&result) else {
            return false;
        };
        if !matches!(
            self.defs.get(array),
            Some(Inst::LoadLocal { local: source, .. }) if *source == local
        ) {
            return false;
        }

        let Some(
            [
                Inst::StoreLocal {
                    local: result_local,
                    value: stored_result,
                },
            ],
        ) = self.uses.get(&result).map(Vec::as_slice)
        else {
            return false;
        };
        if stored_result != &result
            || self.local_types.get(result_local) != Some(&wrapper_type)
            || self.stores_of.get(result_local).map(Vec::as_slice)
                != Some(std::slice::from_ref(&result))
        {
            return false;
        }

        let Some(call_block) = self.blocks.get(&call_block_id) else {
            return false;
        };
        if call_block
            .instructions
            .iter()
            .skip(call_index + 1)
            .any(|instruction| {
                matches!(instruction, Inst::LoadLocal { local: loaded, .. } if loaded == &local)
            })
        {
            return false;
        }
        let Terminator::SwitchTag { value, cases, .. } = &call_block.terminator else {
            return false;
        };
        if !matches!(
            self.defs.get(value),
            Some(Inst::LoadLocal { local: switched, .. }) if switched == result_local
        ) {
            return false;
        }
        let mut success_blocks = cases
            .iter()
            .filter_map(|(tag, block)| (*tag == 1).then_some(*block));
        let Some(success_block) = success_blocks.next() else {
            return false;
        };
        if success_blocks.next().is_some() {
            return false;
        }
        let success_block_id = success_block.as_u32();
        let Some(block) = self.blocks.get(&success_block_id) else {
            return false;
        };
        let mut ok_extracts =
            block
                .instructions
                .iter()
                .enumerate()
                .filter_map(|(index, instruction)| match instruction {
                    Inst::ExtractVariant {
                        result: payload,
                        base,
                        tag: 1,
                        ..
                    } if matches!(
                        self.defs.get(base),
                        Some(Inst::LoadLocal { local: loaded, .. }) if loaded == result_local
                    ) =>
                    {
                        Some((index, *payload))
                    }
                    _ => None,
                });
        let Some((extract_index, payload)) = ok_extracts.next() else {
            return false;
        };
        if ok_extracts.next().is_some() {
            return false;
        }

        self.payload_reaches_local_store(
            success_block_id,
            extract_index + 1,
            payload,
            local,
            candidate_type,
        )
    }

    /// Follow only single-assignment array temporaries and unconditional gotos
    /// from this Ok payload. Any read of the old candidate before its store
    /// would observe the early in-place write, so it rejects the site.
    fn payload_reaches_local_store(
        &self,
        mut block_id: u32,
        mut instruction_index: usize,
        payload: ValueId,
        local: LocalId,
        candidate_type: crate::Type,
    ) -> bool {
        let mut tracked_values = BTreeSet::from([payload]);
        let mut tracked_locals = BTreeSet::new();
        let mut visited = BTreeSet::new();

        loop {
            if !visited.insert(block_id) {
                return false;
            }
            let Some(block) = self.blocks.get(&block_id) else {
                return false;
            };
            for instruction in block.instructions.iter().skip(instruction_index) {
                match instruction {
                    Inst::LoadLocal { local: source, .. } if *source == local => {
                        return false;
                    }
                    Inst::LoadLocal {
                        result,
                        local: source,
                    } if tracked_locals.contains(source) => {
                        tracked_values.insert(*result);
                    }
                    Inst::StoreLocal {
                        local: target,
                        value,
                    } if *target == local => {
                        return tracked_values.contains(value);
                    }
                    Inst::StoreLocal {
                        local: target,
                        value,
                    } if tracked_values.contains(value) => {
                        if self.local_types.get(target) != Some(&candidate_type) {
                            return false;
                        }
                        let Some(stores) = self.stores_of.get(target) else {
                            return false;
                        };
                        if stores.iter().any(|stored| {
                            !tracked_values.contains(stored)
                                && !matches!(
                                    self.defs.get(stored),
                                    Some(Inst::LoadLocal { local: source, .. }) if *source == local
                                )
                        }) {
                            return false;
                        }
                        tracked_locals.insert(*target);
                    }
                    _ => {}
                }
            }
            let Terminator::Goto(target) = &block.terminator else {
                return false;
            };
            block_id = target.as_u32();
            instruction_index = 0;
        }
    }

    fn taint(
        &self,
        local: LocalId,
        candidate_type: crate::Type,
        wrapper_type: crate::Type,
        loads: &[ValueId],
    ) -> (BTreeSet<ValueId>, BTreeSet<LocalId>, BTreeSet<LocalId>) {
        let mut tainted: BTreeSet<ValueId> = loads.iter().copied().collect();
        let mut tainted_locals: BTreeSet<LocalId> = BTreeSet::from([local]);
        let mut wrapper_locals = BTreeSet::new();
        let mut value_work: VecDeque<ValueId> = tainted.iter().copied().collect();
        let mut local_work: VecDeque<LocalId> = VecDeque::from([local]);
        loop {
            if let Some(tainted_local) = local_work.pop_front() {
                if let Some(loads) = self.loads_of.get(&tainted_local) {
                    for load in loads {
                        if tainted.insert(*load) {
                            value_work.push_back(*load);
                        }
                    }
                }
                continue;
            }
            let Some(value) = value_work.pop_front() else {
                break;
            };
            for use_instruction in self.uses.get(&value).map(Vec::as_slice).unwrap_or_default() {
                match use_instruction {
                    Inst::ArraySet { result, array, .. } if array == &value => {
                        if tainted.insert(*result) {
                            value_work.push_back(*result);
                        }
                    }
                    Inst::ArrayPush { result, array, .. } if array == &value => {
                        if tainted.insert(*result) {
                            value_work.push_back(*result);
                        }
                    }
                    Inst::ExtractVariant { result, base, .. }
                        if base == &value
                            && self.uses.get(result).is_some_and(|uses| uses.iter().any(|usage| {
                                matches!(usage, Inst::StoreLocal { local, .. } if self.local_types.get(local) == Some(&candidate_type))
                            })) => {
                        if tainted.insert(*result) {
                            value_work.push_back(*result);
                        }
                    }
                    Inst::StoreLocal {
                        local: target,
                        value: stored,
                    } if stored == &value => {
                        let array_alias = self.local_types.get(target) == Some(&candidate_type)
                            && tainted_locals.insert(*target);
                        let result_wrapper = self.local_types.get(target) == Some(&wrapper_type)
                            && wrapper_locals.insert(*target);
                        if array_alias || result_wrapper {
                            local_work.push_back(*target);
                        }
                    }
                    _ => {}
                }
            }
        }
        (tainted, tainted_locals, wrapper_locals)
    }

    fn safe_buffer_use(&self, value: &ValueId, local: LocalId, instruction: &Inst) -> bool {
        match instruction {
            Inst::StoreLocal { value: stored, .. } => stored == value,
            Inst::ExtractVariant { base, .. } => base == value,
            Inst::ArrayGet { array, .. }
            | Inst::ArrayLen { array, .. }
            | Inst::ArraySet { array, .. } => {
                array == value
                    && matches!(self.defs.get(value), Some(Inst::LoadLocal { local: source, .. }) if source == &local)
            }
            Inst::ArrayPush { array, .. } => {
                array == value
                    && matches!(self.defs.get(value), Some(Inst::LoadLocal { local: source, .. }) if source == &local)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Type;
    use crate::verify;

    fn program(source: &str) -> Program {
        let analysis =
            scatto_hir::analyze([scatto_hir::ModuleSource::new("src/main.sctt", source)]);
        let checked = scatto_types::check(&analysis);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        crate::lower(&checked.program.expect("checked program")).expect("MIR")
    }

    #[test]
    fn marks_fresh_local_update_chain() {
        let program = program(
            "\
import std.array as array

fn set_first() -> Int {
    let mut result = array.push(array.empty<Int>(), 0)
    result = match array.set(result, 0, 7) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }

    result = match array.set(result, 1, 9) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    return match array.get(result, 0) {
        Some(value) => value,
        None => 0,
    }
}

fn main() -> Unit {
    let _ignored = set_first()
}
",
        );
        let plan = plan_unique_array_updates(&program);
        assert!(
            !plan.is_empty(),
            "expected the fresh local chain to be planned"
        );
        assert_eq!(plan.in_place_sets.len(), 2);
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn rejects_an_observable_alias() {
        let program = program(
            "\
import std.array as array

fn set_with_alias() -> Int {
    let mut result = array.push(array.empty<Int>(), 1)
    let before = result
    result = match array.set(result, 0, 7) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    result = match array.set(result, 0, 8) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    let mut total = 0
    total = total + match array.get(before, 0) {
        Some(value) => value,
        None => 0,
    }
    total = total + match array.get(result, 0) {
        Some(value) => value,
        None => 0,
    }
    return total
}

fn main() -> Unit {
    let _ignored = set_with_alias()
}
",
        );
        let plan = plan_unique_array_updates(&program);
        assert!(
            plan.is_empty(),
            "an escaping alias must keep the immutable path"
        );
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn leaves_ignored_set_result_on_immutable_path() {
        let program = program(
            "\
import std.array as array

fn set_then_ignore() -> Int {
    let mut result = array.push(array.empty<Int>(), 1)
    result = match array.set(result, 0, 2) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    let _ignored = array.set(result, 0, 3)
    return match array.get(result, 0) {
        Some(value) => value,
        None => 0,
    }
}

fn main() -> Unit {
    let _ignored = set_then_ignore()
}
",
        );
        let plan = plan_unique_array_updates(&program);
        assert_eq!(plan.in_place_sets.len(), 1);
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn leaves_set_result_for_another_local_on_immutable_path() {
        let program = program(
            "\
import std.array as array

fn set_other() -> Int {
    let mut result = array.push(array.empty<Int>(), 1)
    result = match array.set(result, 0, 2) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    let _other = match array.set(result, 0, 3) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    return match array.get(result, 0) {
        Some(value) => value,
        None => 0,
    }
}

fn main() -> Unit {
    let _ignored = set_other()
}
",
        );
        let plan = plan_unique_array_updates(&program);
        assert_eq!(plan.in_place_sets.len(), 1);
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn marks_one_fresh_update() {
        let program = program(
            "\
import std.array as array

fn one_update() -> Int {
    let mut result = array.push(array.empty<Int>(), 0)
    result = match array.set(result, 0, 7) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => result,
    }
    return match array.get(result, 0) {
        Some(value) => value,
        None => 0,
    }
}

fn main() -> Unit {
    let _ignored = one_update()
}
",
        );
        let plan = plan_unique_array_updates(&program);
        assert!(
            !plan.is_empty(),
            "one fresh in-place set avoids an allocation and array copy"
        );
        assert_eq!(plan.in_place_sets.len(), 1);
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn rejects_array_parameters_returns_async_and_checkpoints() {
        let source = "\
import std.array as array

fn update(_input: Array<Int>) -> Array<Int> {
    let mut values = array.empty<Int>()
    values = match array.set(values, 0, 1) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    values = match array.set(values, 1, 2) {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    return values
}

fn main() -> Unit { let _ignored = update(array.empty<Int>()) }
";
        let param_program = program(source);
        assert!(plan_unique_array_updates(&param_program).is_empty());

        let return_source = "\
import std.array as array
fn returns() -> Array<Int> {
    let mut values = array.push(array.empty<Int>(), 0)
    values = match array.set(values, 0, 1) { Ok(updated) => updated, Err(IndexError.OutOfBounds) => values }
    values = match array.set(values, 0, 2) { Ok(updated) => updated, Err(IndexError.OutOfBounds) => values }
    return values
}
fn main() -> Unit { let _ignored = returns() }
";
        let return_program = program(return_source);
        assert!(plan_unique_array_updates(&return_program).is_empty());

        let source = source
            .replace(
                "fn update(_input: Array<Int>) -> Array<Int> {",
                "fn update() -> Int {",
            )
            .replace("return values", "return array.len(values)")
            .replace("update(array.empty<Int>())", "update()");
        let mut async_program = program(&source);
        let update = async_program
            .functions
            .iter_mut()
            .find(|f| f.name == "update")
            .unwrap();
        update.is_async = true;
        assert!(plan_unique_array_updates(&async_program).is_empty());

        let mut checkpoint_program = program(&source);
        let update = checkpoint_program
            .functions
            .iter_mut()
            .find(|f| f.name == "update")
            .unwrap();
        update.blocks[0].terminator = Terminator::Checkpoint {
            next: update.entry,
            cleanup: Vec::new(),
        };
        assert!(plan_unique_array_updates(&checkpoint_program).is_empty());
    }

    #[test]
    fn rejects_using_and_resource_functions() {
        let source = "\
import std.array as array
fn update() -> Int {
    let mut values = array.empty<Int>()
    values = match array.set(values, 0, 1) { Ok(updated) => updated, Err(IndexError.OutOfBounds) => values }
    values = match array.set(values, 1, 2) { Ok(updated) => updated, Err(IndexError.OutOfBounds) => values }
    return array.len(values)
}
fn main() -> Unit { let _ignored = update() }
";
        let mut using_program = program(source);
        let update = using_program
            .functions
            .iter_mut()
            .find(|f| f.name == "update")
            .unwrap();
        let array_local_id = update
            .locals
            .iter()
            .find(|local| matches!(using_program.types.kind(local.ty), TypeKind::Array(_)))
            .unwrap()
            .id;
        let array_local = update
            .locals
            .iter_mut()
            .find(|local| local.id == array_local_id)
            .unwrap();
        array_local.kind = LocalKind::Using;
        assert!(plan_unique_array_updates(&using_program).is_empty());

        let mut resource_program = program(source);
        let update = resource_program
            .functions
            .iter_mut()
            .find(|f| f.name == "update")
            .unwrap();
        let array_local_id = update
            .locals
            .iter()
            .find(|local| matches!(resource_program.types.kind(local.ty), TypeKind::Array(_)))
            .unwrap()
            .id;
        let scalar_local = update
            .locals
            .iter()
            .find(|local| local.id != array_local_id)
            .unwrap()
            .id;
        update
            .locals
            .iter_mut()
            .find(|local| local.id == scalar_local)
            .unwrap()
            .ty = Type::ReadFile;
        assert!(plan_unique_array_updates(&resource_program).is_empty());
    }
    #[test]
    fn marks_one_committed_empty_seeded_push_in_a_loop() {
        let program = program(
            "\
import std.array as array

fn append_many() -> Int {
    let mut values = array.empty<Int>()
    let mut index = 0
    while index < 8 {
        values = array.push(values, index)
        index = index + 1
    }
    return array.len(values)
}

fn main() -> Unit { let _ignored = append_many() }
",
        );
        let plan = plan_unique_array_updates(&program);
        assert_eq!(plan.in_place_pushes.len(), 1);
        assert!(plan.in_place_sets.is_empty());
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn marks_fresh_string_array_push_but_keeps_set_ineligible() {
        let push_program = program(
            "\
import std.array as array

fn append_many() -> Int {
    let mut values = array.empty<String>()
    let mut index = 0
    while index < 8 {
        values = array.push(values, \"value\")
        index = index + 1
    }
    return array.len(values)
}

fn main() -> Unit { let _ignored = append_many() }
",
        );
        let plan = plan_unique_array_updates(&push_program);
        assert_eq!(plan.in_place_pushes.len(), 1);
        assert!(plan.in_place_sets.is_empty());
        verify(&push_program).expect("verified MIR");

        let set_program = program(
            "\
import std.array as array

fn replace_first() -> Int {
    let mut values = array.push(array.empty<String>(), \"before\")
    values = match array.set(values, 0, \"after\") {
        Ok(updated) => updated,
        Err(IndexError.OutOfBounds) => values,
    }
    return array.len(values)
}

fn main() -> Unit { let _ignored = replace_first() }
",
        );
        let plan = plan_unique_array_updates(&set_program);
        assert!(plan.is_empty(), "managed Array.set remains immutable");
        verify(&set_program).expect("verified MIR");
    }

    #[test]
    fn rejects_nested_unresolved_push_element_types() {
        let mut program = program(
            "\
struct Box<T> { value: T, }
struct Other<U> { value: U, }
fn main() -> Unit {}
",
        );
        let parameter_type = program.type_declarations[0].type_parameters[0]
            .ty
            .expect("Box type parameter");
        let mut types = program.types.clone();
        let optional_parameter = types.option(parameter_type);
        let nested_parameter = types.array(optional_parameter);
        program.types = types;
        assert!(
            !unique_push_element_is_copyable(&program, nested_parameter),
            "Array<Option<T>> must stay on the checked path until T is resolved"
        );

        let unrelated_parameter = program.type_declarations[1].type_parameters[0]
            .ty
            .expect("Other type parameter");
        let declaration_id = program.type_declarations[0].id;
        let box_string = program.types.nominal(declaration_id, vec![Type::String]);
        assert!(
            unique_push_element_is_copyable(&program, box_string),
            "Box<String> should be copyable through its resolved field"
        );
        let box_box_string = program.types.nominal(declaration_id, vec![box_string]);
        assert!(
            unique_push_element_is_copyable(&program, box_box_string),
            "nested Box<Box<String>> is finite and copyable"
        );
        let task = program.types.task(Type::Int);
        let box_task = program.types.nominal(declaration_id, vec![task]);
        assert!(
            !unique_push_element_is_copyable(&program, box_task),
            "generic task fields must fail closed after parameter substitution"
        );
        let box_resource = program
            .types
            .nominal(declaration_id, vec![Type::SqliteConnection]);
        assert!(
            !unique_push_element_is_copyable(&program, box_resource),
            "generic resource fields must fail closed after parameter substitution"
        );

        program.type_declarations[0].fields[0].ty = unrelated_parameter;
        let nominal = program.types.nominal(declaration_id, vec![Type::Int]);
        assert!(
            !unique_push_element_is_copyable(&program, nominal),
            "nominal fields with an unrelated unresolved parameter must fail closed"
        );

        program.type_declarations[0].fields[0].ty = Type::SqliteConnection;
        let nominal = program.types.nominal(declaration_id, vec![Type::Int]);
        assert!(
            !unique_push_element_is_copyable(&program, nominal),
            "nominal resource fields must fail closed"
        );

        let task = program.types.task(Type::Int);
        program.type_declarations[0].fields[0].ty = task;
        let nominal = program.types.nominal(declaration_id, vec![Type::Int]);
        assert!(
            !unique_push_element_is_copyable(&program, nominal),
            "nominal task fields must fail closed"
        );

        let mut types = program.types.clone();
        let error_option = types.option(Type::Error);
        let nested_error = types.array(error_option);
        program.types = types;
        assert!(
            !unique_push_element_is_copyable(&program, nested_error),
            "nested Error types must stay on the checked path"
        );
    }

    #[test]
    fn rejects_push_site_when_a_later_push_result_is_ignored() {
        let program = program(
            "\
import std.array as array

fn append_many() -> Int {
    let mut values = array.empty<Int>()
    let mut index = 0
    while index < 8 {
        values = array.push(values, index)
        let _ignored = array.push(values, index)
        index = index + 1
    }
    return array.len(values)
}

fn main() -> Unit { let _ignored = append_many() }
",
        );
        let plan = plan_unique_array_updates(&program);
        assert!(plan.in_place_pushes.is_empty());
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn rejects_push_result_diverted_through_another_local() {
        let program = program(
            "\
import std.array as array

fn append_many() -> Int {
    let mut values = array.empty<Int>()
    let mut index = 0
    while index < 8 {
        let next = array.push(values, index)
        values = next
        index = index + 1
    }
    return array.len(values)
}

fn main() -> Unit { let _ignored = append_many() }
",
        );
        let plan = plan_unique_array_updates(&program);
        assert!(plan.in_place_pushes.is_empty());
        verify(&program).expect("verified MIR");
    }

    #[test]
    fn rejects_a_live_alias_of_the_empty_seeded_array() {
        let program = program(
            "\
import std.array as array

fn append_many() -> Int {
    let mut values = array.empty<Int>()
    let before = values
    let mut index = 0
    while index < 8 {
        values = array.push(values, index)
        index = index + 1
    }
    return array.len(before) + array.len(values)
}

fn main() -> Unit { let _ignored = append_many() }
",
        );
        let plan = plan_unique_array_updates(&program);
        assert!(plan.in_place_pushes.is_empty());
        verify(&program).expect("verified MIR");
    }
}
