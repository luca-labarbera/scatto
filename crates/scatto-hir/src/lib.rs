//! HIR, module graph and name resolution for the M1 Scatto subset.

mod analysis;
mod lower;
mod model;
mod path;
mod resolver;
mod types;

pub use analysis::{analyze, analyze_parsed, analyze_parsed_with_options, analyze_with_options};
pub use model::{
    Analysis, AnalysisOptions, AnalysisStats, BinaryOp, BuiltinFunction, BuiltinModule, CallTarget,
    CharsetErrorVariant, CompressErrorVariant, Constructor, DbErrorVariant, Effect, ElseBranch,
    EnvErrorVariant, FsErrorVariant, FunctionId, FunctionSignature, HirBlock, HirExpr, HirExprKind,
    HirField, HirFieldInit, HirFunction, HirImport, HirMatchArm, HirModule, HirPattern,
    HirPatternKind, HirStmt, HirTypeDecl, HirVariant, HoleId, HtmlErrorVariant, HttpErrorVariant,
    IndexErrorVariant, JsonErrorVariant, LocalBinding, LocalId, LocalKind, ModuleId, ModuleSource,
    ModuleTarget, NumericErrorVariant, Parameter, ParameterMode, ParsedModuleSource,
    PathErrorVariant, ProcessErrorVariant, RandomErrorVariant, RefinementConstraint, RefinementOp,
    RefinementPredicate, RefinementSubject, RegexErrorVariant, ServerActionVariant,
    ServerErrorVariant, ServerMethodVariant, TaskErrorVariant, TextErrorVariant, TomlErrorVariant,
    TomlSchemaErrorVariant, TypeDeclKind, TypeParameter, UnaryOp, ValueRef, Visibility,
};
pub use path::{ModulePath, ModulePathError};
pub use scatto_diagnostics::{Diagnostic, DiagnosticCode, DiagnosticReport, Span};
pub use types::{
    NominalTypeId, OpaqueKind, ResourceKind, Type, TypeKind, TypeParamId, TypeParamOwner, TypeTable,
};
