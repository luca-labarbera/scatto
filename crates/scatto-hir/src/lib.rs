//! HIR, module graph and name resolution for the M1 Scatto subset.

mod analysis;
mod lower;
mod model;
mod path;
mod resolver;
mod types;

pub use analysis::{analyze, analyze_with_options};
pub use model::{
    Analysis, AnalysisOptions, BinaryOp, BuiltinFunction, BuiltinModule, CallTarget, Constructor,
    Effect, ElseBranch, EnvErrorVariant, FsErrorVariant, FunctionId, FunctionSignature, HirBlock,
    HirExpr, HirExprKind, HirField, HirFieldInit, HirFunction, HirImport, HirMatchArm, HirModule,
    HirPattern, HirPatternKind, HirStmt, HirTypeDecl, HirVariant, IndexErrorVariant,
    JsonErrorVariant, LocalBinding, LocalId, LocalKind, ModuleId, ModuleSource, ModuleTarget,
    NumericErrorVariant, Parameter, ParameterMode, RandomErrorVariant, TextErrorVariant,
    TypeDeclKind, TypeParameter, UnaryOp, ValueRef, Visibility,
};
pub use path::{ModulePath, ModulePathError};
pub use scatto_diagnostics::{Diagnostic, DiagnosticCode, DiagnosticReport, Span};
pub use types::{
    NominalTypeId, ResourceKind, Type, TypeKind, TypeParamId, TypeParamOwner, TypeTable,
};
