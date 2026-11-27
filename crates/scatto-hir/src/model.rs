use scatto_diagnostics::{Diagnostic, DiagnosticReport, Span};
use scatto_syntax::SyntaxNode;

use crate::ModulePath;

#[derive(Debug, Clone, Copy, Default)]
pub struct AnalysisOptions {
    pub test_mode: bool,
}

#[derive(Debug, Clone)]
pub struct ModuleSource {
    path: String,
    text: String,
}

impl ModuleSource {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: text.into(),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleId(u32);

impl ModuleId {
    pub(crate) const fn from_raw(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FunctionId {
    module: ModuleId,
    index: u32,
}

impl FunctionId {
    pub(crate) const fn new(module: ModuleId, index: u32) -> Self {
        Self { module, index }
    }

    pub const fn module(self) -> ModuleId {
        self.module
    }

    pub const fn index(self) -> u32 {
        self.index
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(u32);

impl LocalId {
    pub(crate) const fn from_raw(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Unit,
    Bool,
    Int,
}

impl Type {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unit => "Unit",
            Self::Bool => "Bool",
            Self::Int => "Int",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effect {
    Console,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuiltinModule {
    StdIo,
    StdTest,
}

impl BuiltinModule {
    pub const fn name(self) -> &'static str {
        match self {
            Self::StdIo => "std.io",
            Self::StdTest => "std.test",
        }
    }

    pub fn from_import_path(path: &ModulePath) -> Option<Self> {
        match path.to_string().as_str() {
            "std.io" => Some(Self::StdIo),
            "std.test" => Some(Self::StdTest),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModuleTarget {
    Source(ModuleId),
    Builtin(BuiltinModule),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuiltinFunction {
    ConsolePrintInt,
    TestAssertEqInt,
    TestAssertBool,
}

impl BuiltinFunction {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ConsolePrintInt => "print_int",
            Self::TestAssertEqInt => "assert_eq_int",
            Self::TestAssertBool => "assert_bool",
        }
    }

    pub const fn module(self) -> BuiltinModule {
        match self {
            Self::ConsolePrintInt => BuiltinModule::StdIo,
            Self::TestAssertEqInt | Self::TestAssertBool => BuiltinModule::StdTest,
        }
    }

    pub const fn parameter_types(self) -> &'static [Type] {
        match self {
            Self::ConsolePrintInt => &[Type::Int],
            Self::TestAssertEqInt => &[Type::Int, Type::Int],
            Self::TestAssertBool => &[Type::Bool],
        }
    }

    pub const fn return_type(self) -> Type {
        Type::Unit
    }

    pub const fn effects(self) -> &'static [Effect] {
        match self {
            Self::ConsolePrintInt => &[Effect::Console],
            Self::TestAssertEqInt | Self::TestAssertBool => &[],
        }
    }

    pub fn from_member(module: BuiltinModule, name: &str) -> Option<Self> {
        match (module, name) {
            (BuiltinModule::StdIo, "print_int") => Some(Self::ConsolePrintInt),
            (BuiltinModule::StdTest, "assert_eq_int") => Some(Self::TestAssertEqInt),
            (BuiltinModule::StdTest, "assert_bool") => Some(Self::TestAssertBool),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValueRef {
    Local(LocalId),
    Function(FunctionId),
    Builtin(BuiltinFunction),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallTarget {
    Function(FunctionId),
    Builtin(BuiltinFunction),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnaryOp {
    Negate,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
    NotEqual,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalKind {
    Parameter,
    Let,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBinding {
    pub id: LocalId,
    pub name: String,
    pub mutable: bool,
    pub ty: Option<Type>,
    pub kind: LocalKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub local: LocalId,
    pub name: String,
    pub ty: Option<Type>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSignature {
    pub parameters: Vec<Parameter>,
    pub return_type: Option<Type>,
    pub effects: Vec<Effect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirExpr {
    pub kind: HirExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirExprKind {
    Unit,
    Bool(bool),
    Int(String),
    Path(ValueRef),
    Group(Box<HirExpr>),
    Call {
        target: Option<CallTarget>,
        arguments: Vec<HirExpr>,
    },
    Unary(UnaryOp, Box<HirExpr>),
    Binary(BinaryOp, Box<HirExpr>, Box<HirExpr>),
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirBlock {
    pub statements: Vec<HirStmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElseBranch {
    Block(HirBlock),
    If(Box<HirStmt>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirStmt {
    Let {
        local: Option<LocalId>,
        name: Option<String>,
        mutable: bool,
        annotation: Option<Type>,
        value: HirExpr,
        span: Span,
    },
    Assign {
        target: ValueRef,
        target_span: Span,
        value: HirExpr,
        span: Span,
    },
    Return {
        value: Option<HirExpr>,
        span: Span,
    },
    If {
        condition: HirExpr,
        then_block: HirBlock,
        else_branch: Option<ElseBranch>,
        span: Span,
    },
    While {
        condition: HirExpr,
        body: HirBlock,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Expr {
        expr: HirExpr,
        span: Span,
    },
    Invalid {
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirImport {
    pub path: ModulePath,
    pub alias: String,
    pub alias_span: Span,
    pub path_span: Span,
    pub target: Option<ModuleTarget>,
    pub used: bool,
}

#[derive(Debug, Clone)]
pub struct HirFunction {
    pub id: FunctionId,
    pub name: String,
    pub visibility: Visibility,
    pub signature: FunctionSignature,
    pub locals: Vec<LocalBinding>,
    pub body: HirBlock,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Debug, Clone)]
pub struct HirModule {
    pub id: ModuleId,
    pub source_path: String,
    pub path: ModulePath,
    pub syntax: SyntaxNode,
    pub imports: Vec<HirImport>,
    pub functions: Vec<HirFunction>,
}

impl HirModule {
    pub fn function(&self, name: &str) -> Option<&HirFunction> {
        self.functions.iter().find(|function| function.name == name)
    }

    pub fn import(&self, alias: &str) -> Option<&HirImport> {
        self.imports.iter().find(|import| import.alias == alias)
    }
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub modules: Vec<HirModule>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Analysis {
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    pub fn module_by_source_path(&self, path: &str) -> Option<&HirModule> {
        self.modules
            .iter()
            .find(|module| module.source_path == path)
    }

    pub fn module_by_path(&self, path: &ModulePath) -> Option<&HirModule> {
        self.modules.iter().find(|module| &module.path == path)
    }

    pub fn module(&self, id: ModuleId) -> Option<&HirModule> {
        self.modules.get(id.as_u32() as usize)
    }

    pub fn function(&self, id: FunctionId) -> Option<&HirFunction> {
        self.module(id.module())?.functions.get(id.index() as usize)
    }

    pub fn diagnostic_report(
        &self,
        revision: impl Into<String>,
    ) -> Result<DiagnosticReport, scatto_diagnostics::DiagnosticError> {
        DiagnosticReport::new(revision, self.diagnostics.clone())
    }
}
