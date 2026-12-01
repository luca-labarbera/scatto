//! Narrow, conservative range proofs for checked signed `Int` arithmetic.
//!
//! This pass tracks constants written and read within a single MIR block. It
//! proves only `+`, `-` and `*` when both operands have known intervals and the
//! complete result interval fits signed 64-bit `Int`. Parameters, call results,
//! values crossing a basic-block edge, and every unsupported operation are
//! `Top`. There is no branch reasoning or loop induction.
//!
//! Release codegen may omit the overflow flag only at a verified proof site.
//! Any invalid or stale proof set is discarded by the backend, preserving the
//! checked lowering as the fallback.

use std::collections::BTreeMap;

use crate::Type;
use crate::model::{BinaryOp, Constant, Function, FunctionId, Inst, LocalId, Program, ValueId};

const INT_MIN: i128 = i64::MIN as i128;
const INT_MAX: i128 = i64::MAX as i128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval {
    lo: i64,
    hi: i64,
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

/// Build proofs for operations whose operands are constant within one block.
pub fn prove_program(program: &Program) -> RangeProofs {
    let mut proofs = RangeProofs::default();
    for function in &program.functions {
        prove_function(function, &mut proofs);
    }
    proofs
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

fn prove_function(function: &Function, proofs: &mut RangeProofs) {
    for block in &function.blocks {
        let mut values = BTreeMap::<ValueId, Option<Interval>>::new();
        let mut locals = BTreeMap::<LocalId, Option<Interval>>::new();

        for (index, instruction) in block.instructions.iter().enumerate() {
            match instruction {
                Inst::Const {
                    result,
                    value:
                        Constant::Integer {
                            value,
                            ty: Type::Int,
                        },
                } => {
                    values.insert(*result, interval(*value, *value));
                }
                Inst::LoadLocal { result, local } => {
                    values.insert(*result, locals.get(local).copied().flatten());
                }
                Inst::StoreLocal { local, value } => {
                    locals.insert(*local, values.get(value).copied().flatten());
                }
                Inst::Binary {
                    result,
                    operator,
                    left,
                    right,
                } => {
                    let left_interval = values.get(left).copied().flatten();
                    let right_interval = values.get(right).copied().flatten();
                    let proof = left_interval.zip(right_interval).and_then(
                        |(left_interval, right_interval)| {
                            arithmetic_proof(*operator, left_interval, right_interval)
                        },
                    );
                    values.insert(*result, proof.map(|proof| proof.result));
                    if let Some(proof) = proof {
                        proofs
                            .proofs
                            .insert((function.id.as_u32(), block.id.as_u32(), index), proof);
                    }
                }
                _ => {
                    if let Some(result) = instruction_result(instruction) {
                        values.insert(result, None);
                    }
                }
            }
        }
    }
}

fn recompute_expected(program: &Program) -> RangeProofs {
    // Keep verification as a separate traversal over the original MIR. It
    // rebuilds values/locals and derives every entry rather than validating a
    // candidate witness in place.
    let mut expected = RangeProofs::default();
    for function in &program.functions {
        for block in &function.blocks {
            let mut intervals = BTreeMap::<ValueId, Option<Interval>>::new();
            let mut local_intervals = BTreeMap::<LocalId, Option<Interval>>::new();
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                let derived = match instruction {
                    Inst::Const {
                        result,
                        value: Constant::Integer { value, ty },
                    } if *ty == Type::Int => {
                        intervals.insert(*result, interval(*value, *value));
                        None
                    }
                    Inst::LoadLocal { result, local } => {
                        intervals.insert(*result, local_intervals.get(local).copied().flatten());
                        None
                    }
                    Inst::StoreLocal { local, value } => {
                        local_intervals.insert(*local, intervals.get(value).copied().flatten());
                        None
                    }
                    Inst::Binary {
                        result,
                        operator,
                        left,
                        right,
                    } => {
                        let witness = intervals
                            .get(left)
                            .copied()
                            .flatten()
                            .zip(intervals.get(right).copied().flatten())
                            .and_then(|(left, right)| arithmetic_proof(*operator, left, right));
                        intervals.insert(*result, witness.map(|proof| proof.result));
                        witness.map(|proof| {
                            (
                                (function.id.as_u32(), block.id.as_u32(), instruction_index),
                                proof,
                            )
                        })
                    }
                    _ => {
                        if let Some(result) = instruction_result(instruction) {
                            intervals.insert(result, None);
                        }
                        None
                    }
                };
                if let Some((key, proof)) = derived {
                    expected.proofs.insert(key, proof);
                }
            }
        }
    }
    expected
}

fn arithmetic_proof(operator: BinaryOp, left: Interval, right: Interval) -> Option<CheckedProof> {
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
    if lo < INT_MIN || hi > INT_MAX {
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
    if lo > hi || lo < INT_MIN || hi > INT_MAX {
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
        | Inst::HttpDefaults { result }
        | Inst::HttpOptions { result, .. }
        | Inst::HttpHeader { result, .. }
        | Inst::HttpWithHeader { result, .. }
        | Inst::HttpSessionOptions { result, .. }
        | Inst::HttpWithRedirectOrigin { result, .. }
        | Inst::ArrayGet { result, .. }
        | Inst::ArrayPush { result, .. }
        | Inst::ArraySet { result, .. }
        | Inst::ArrayLen { result, .. }
        | Inst::ArrayEmpty { result, .. }
        | Inst::MapEmpty { result, .. }
        | Inst::MapGet { result, .. }
        | Inst::MapContainsKey { result, .. }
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
        | Inst::JsonStringify { result, .. }
        | Inst::JsonField { result, .. }
        | Inst::JsonAsString { result, .. }
        | Inst::JsonAsInt { result, .. }
        | Inst::TestAssertEqInt { result, .. }
        | Inst::TestAssertBool { result, .. }
        | Inst::TaskCreate { result, .. }
        | Inst::HttpGet { result, .. }
        | Inst::HttpBody { result, .. }
        | Inst::HttpClose { result, .. }
        | Inst::HttpResponseHeaderValues { result, .. }
        | Inst::HttpSessionCreate { result, .. }
        | Inst::HttpSessionGet { result, .. }
        | Inst::HttpSessionStream { result, .. }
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
        Inst::Const {
            result: ValueId::new(result),
            value: Constant::Integer {
                value,
                ty: Type::Int,
            },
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
    fn does_not_carry_local_constants_across_basic_blocks() {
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
        assert!(prove_program(&program).is_empty());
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
}
