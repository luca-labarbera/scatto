//! Verified typed control-flow MIR for the M1 Scatto subset.

mod layout;
mod lower;
mod model;
mod verify;

pub use layout::{Layout, LayoutError, Layouts};
pub use lower::{LowerError, lower};
pub use model::{
    BinaryOp, Block, BlockId, Constant, Function, FunctionId, Inst, Local, LocalId, LocalKind,
    Program, Signature, Terminator, TrapCode, UnaryOp, ValueId,
};
pub use scatto_hir::{Span, Type, TypeKind, TypeTable};
pub use verify::{VerifyError, verify};
