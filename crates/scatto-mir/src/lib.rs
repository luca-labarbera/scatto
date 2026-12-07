//! Verified typed control-flow MIR for the M1 Scatto subset.

mod array_update;
mod frame;
mod inline;
mod layout;
mod lower;
mod map_update;
mod model;
mod range;
mod verify;

pub use array_update::{ArrayUpdatePlan, plan_unique_array_updates};
pub use frame::FrameError;
pub use inline::{InlineConfig, InlineStats, inline_program};
pub use layout::{Layout, LayoutError, Layouts};
pub use lower::{LowerError, lower, lower_owned};
pub use map_update::{MapUpdateStats, mark_unique_map_updates};
pub use model::{
    ASYNC_FRAME_HEADER_SIZE, ASYNC_FRAME_MAX_ALIGN, ASYNC_FRAME_VERSION, AsyncFrame,
    AsyncFrameField, AsyncFrameFieldKind, AsyncResumePoint, BinaryOp, Block, BlockId, Constant,
    Function, FunctionId, HttpBodyMode, Inst, JsonBuildOperation, JsonDecodeProfile,
    JsonEncodeProfile, Local, LocalId, LocalKind, NumericOp, Program, Signature, TaskCombinator,
    Terminator, TextDecodeMode, TrapCode, UnaryOp, ValueId,
};
pub use range::{
    CheckedProof, Interval, RangeProofError, RangeProofs, prove_program, verify_proofs,
};
pub use scatto_hir::{
    BuiltinFunction, DbErrorVariant, NominalTypeId, NumericErrorVariant, OpaqueKind, RefinementOp,
    RefinementSubject, Span, Type, TypeDeclKind, TypeKind, TypeTable, Visibility,
};
pub use verify::{VerifyError, verify};
