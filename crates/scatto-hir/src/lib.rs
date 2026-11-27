//! HIR, module graph and name resolution for the M1 Scatto subset.

mod analysis;
mod lower;
mod model;
mod path;
mod resolver;

pub use analysis::{analyze, analyze_with_options};
pub use model::{
    Analysis, AnalysisOptions, BinaryOp, BuiltinFunction, BuiltinModule, CallTarget, Effect,
    ElseBranch, FunctionId, FunctionSignature, HirBlock, HirExpr, HirExprKind, HirFunction,
    HirImport, HirModule, HirStmt, LocalBinding, LocalId, LocalKind, ModuleId, ModuleSource,
    ModuleTarget, Parameter, Type, UnaryOp, ValueRef, Visibility,
};
pub use path::{ModulePath, ModulePathError};
pub use scatto_diagnostics::{Diagnostic, DiagnosticCode, DiagnosticReport, Span};
