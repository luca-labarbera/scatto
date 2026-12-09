use scatto_diagnostics::Diagnostic;
use scatto_hir::{
    BinaryOp, BuiltinFunction, CallTarget, Constructor, Effect, FunctionId, HirTypeDecl, HoleId,
    LocalId, LocalKind, ModuleId, ModulePath, NominalTypeId, Span, Type, TypeTable, UnaryOp,
    Visibility,
};

#[derive(Debug, Clone)]
/// Result of primitive type, control-flow and usage checking.
pub struct CheckResult {
    /// Present only when both HIR and checking are error-free.
    pub program: Option<CheckedProgram>,
    /// Frontend/checking diagnostics sorted by source location and code.
    pub diagnostics: Vec<Diagnostic>,
    /// Typed holes encountered while continuing independent checks.
    pub holes: Vec<TypedHole>,
}

#[derive(Debug, Clone)]
/// A source hole and the exact type expected by its immediate context.
pub struct TypedHole {
    pub id: HoleId,
    pub public_id: String,
    pub name: String,
    pub expected_type: Option<String>,
    pub span: Span,
    pub function: Option<HoleFunction>,
    pub bindings: Vec<HoleBinding>,
    pub moved_bindings: Vec<HoleBinding>,
    pub effects_allowed: Vec<String>,
    pub resource_obligations: Vec<HoleObligation>,
    pub task_obligations: Vec<HoleObligation>,
    pub candidates: Vec<HoleCandidate>,
}

#[derive(Debug, Clone)]
pub struct HoleFunction {
    pub id: String,
    pub name: String,
    pub signature: String,
    pub is_async: bool,
}

#[derive(Debug, Clone)]
pub struct HoleBinding {
    pub id: u32,
    pub name: String,
    pub ty: String,
    pub span: Span,
    pub mutable: bool,
    pub kind: String,
    pub state: String,
}

#[derive(Debug, Clone)]
pub struct HoleObligation {
    pub name: String,
    pub ty: String,
    pub state: String,
}

#[derive(Debug, Clone)]
pub struct HoleCandidate {
    pub id: String,
    pub signature: String,
    pub effects: Vec<String>,
    pub origin: String,
    pub consumption: String,
}

#[derive(Debug, Clone)]
/// Complete checked scalar program.
pub struct CheckedProgram {
    /// Checked modules in deterministic source-path order.
    pub modules: Vec<CheckedModule>,
    /// Interned types used by every checked signature and expression.
    pub types: TypeTable,
    /// Nominal declarations in deterministic module order.
    pub type_declarations: Vec<HirTypeDecl>,
}

impl CheckedProgram {
    pub fn module_by_source_path(&self, path: &str) -> Option<&CheckedModule> {
        self.modules
            .iter()
            .find(|module| module.source_path == path)
    }

    pub fn module_by_path(&self, path: &ModulePath) -> Option<&CheckedModule> {
        self.modules.iter().find(|module| &module.path == path)
    }

    pub fn module(&self, id: ModuleId) -> Option<&CheckedModule> {
        self.modules.get(id.as_u32() as usize)
    }

    pub fn function(&self, id: FunctionId) -> Option<&CheckedFunction> {
        self.module(id.module())?
            .functions
            .iter()
            .find(|function| function.id == id)
    }
}

#[derive(Debug, Clone)]
/// Checked module retaining its analysis-local identity.
pub struct CheckedModule {
    pub id: ModuleId,
    pub source_path: String,
    pub path: ModulePath,
    pub functions: Vec<CheckedFunction>,
}

impl CheckedModule {
    pub fn function(&self, name: &str) -> Option<&CheckedFunction> {
        self.functions.iter().find(|function| function.name == name)
    }
}

#[derive(Debug, Clone)]
/// Checked scalar function with finalized signature/local types.
pub struct CheckedFunction {
    pub id: FunctionId,
    pub name: String,
    pub visibility: Visibility,
    pub signature: CheckedSignature,
    /// Effects reached by executable calls, excluding unreachable code.
    pub actual_effects: Vec<Effect>,
    pub locals: Vec<CheckedLocal>,
    pub body: CheckedBlock,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Debug, Clone)]
/// Fully typed function signature for the M1 subset.
pub struct CheckedSignature {
    pub is_async: bool,
    pub parameters: Vec<CheckedParameter>,
    pub return_type: Type,
    pub effects: Vec<Effect>,
}

#[derive(Debug, Clone)]
/// Checked immutable parameter.
pub struct CheckedParameter {
    pub local: LocalId,
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
/// Checked local or parameter with usage and mutability metadata.
pub struct CheckedLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    pub kind: LocalKind,
    pub span: Span,
    pub used: bool,
}

#[derive(Debug, Clone)]
/// Fully typed expression and its exact source span.
pub struct CheckedExpr {
    pub kind: CheckedExprKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
/// Checked expression forms available in M1.
pub enum CheckedExprKind {
    Unit,
    Bool(bool),
    Int(i128),
    Float(f64),
    String(String),
    Local(LocalId),
    Group(Box<CheckedExpr>),
    Tuple(Vec<CheckedExpr>),
    Struct {
        declaration: NominalTypeId,
        fields: Vec<CheckedFieldInit>,
    },
    Field {
        base: Box<CheckedExpr>,
        index: u32,
    },
    DistinctValue {
        base: Box<CheckedExpr>,
    },
    TupleField {
        base: Box<CheckedExpr>,
        index: u32,
    },
    Constructor {
        target: Constructor,
        arguments: Vec<CheckedExpr>,
    },
    ServerRun {
        server: Box<CheckedExpr>,
        handler: FunctionId,
    },
    Call {
        target: CallTarget,
        arguments: Vec<CheckedExpr>,
    },
    TaskIntrinsic {
        intrinsic: BuiltinFunction,
        arguments: Vec<CheckedExpr>,
    },
    TimeSleep {
        delay: Box<CheckedExpr>,
    },
    Await(Box<CheckedExpr>),
    Try(Box<CheckedExpr>),
    Match {
        scrutinee: Box<CheckedExpr>,
        arms: Vec<CheckedMatchArm>,
    },
    Unary(UnaryOp, Box<CheckedExpr>),
    Binary(BinaryOp, Box<CheckedExpr>, Box<CheckedExpr>),
}

#[derive(Debug, Clone)]
pub struct CheckedFieldInit {
    pub name: String,
    pub index: u32,
    pub value: CheckedExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedMatchArm {
    pub pattern: CheckedPattern,
    pub value: CheckedExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CheckedPattern {
    pub kind: CheckedPatternKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum CheckedPatternKind {
    Wildcard,
    Binding(LocalId),
    Bool(bool),
    Int(i128),
    Tuple(Vec<CheckedPattern>),
    Constructor {
        target: Constructor,
        payload: Vec<CheckedPattern>,
    },
}

#[derive(Debug, Clone)]
/// Checked lexical block.
pub struct CheckedBlock {
    pub statements: Vec<CheckedStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
/// Checked `else` branch.
pub enum ElseBranch {
    Block(CheckedBlock),
    If(Box<CheckedStmt>),
}

#[derive(Debug, Clone)]
/// Checked statement forms available in M1.
pub enum CheckedStmt {
    Using {
        local: Option<LocalId>,
        name: Option<String>,
        ty: Type,
        value: CheckedExpr,
        span: Span,
    },
    Let {
        local: Option<LocalId>,
        name: Option<String>,
        mutable: bool,
        ty: Type,
        value: CheckedExpr,
        span: Span,
    },
    Assign {
        target: LocalId,
        target_span: Span,
        value: CheckedExpr,
        span: Span,
    },
    Return {
        value: Option<CheckedExpr>,
        span: Span,
    },
    If {
        condition: CheckedExpr,
        then_block: CheckedBlock,
        else_branch: Option<ElseBranch>,
        span: Span,
    },
    While {
        condition: CheckedExpr,
        body: CheckedBlock,
        can_fall_through: bool,
        span: Span,
    },
    ForEach {
        local: LocalId,
        iterable: CheckedExpr,
        integer_range: bool,
        element: Type,
        can_advance: bool,
        body: CheckedBlock,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Expr {
        expr: CheckedExpr,
        span: Span,
    },
}
