use scatto_diagnostics::{Diagnostic, DiagnosticReport, Span};

use crate::ModulePath;
use crate::types::{NominalTypeId, Type, TypeParamId, TypeTable};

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
    pub const fn new(module: ModuleId, index: u32) -> Self {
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
pub enum Constructor {
    Nominal {
        declaration: NominalTypeId,
        variant: u32,
    },
    NumericError(NumericErrorVariant),
    OptionSome,
    OptionNone,
    ResultOk,
    ResultErr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NumericErrorVariant {
    Overflow,
    DivisionByZero,
    OutOfRange,
    NotIntegral,
}

impl NumericErrorVariant {
    pub const ALL: [Self; 4] = [
        Self::Overflow,
        Self::DivisionByZero,
        Self::OutOfRange,
        Self::NotIntegral,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Overflow => 0,
            Self::DivisionByZero => 1,
            Self::OutOfRange => 2,
            Self::NotIntegral => 3,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Overflow" => Some(Self::Overflow),
            "DivisionByZero" => Some(Self::DivisionByZero),
            "OutOfRange" => Some(Self::OutOfRange),
            "NotIntegral" => Some(Self::NotIntegral),
            _ => None,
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
    StdNum,
    StdTest,
}

impl BuiltinModule {
    pub const fn name(self) -> &'static str {
        match self {
            Self::StdIo => "std.io",
            Self::StdNum => "std.num",
            Self::StdTest => "std.test",
        }
    }

    pub fn from_import_path(path: &ModulePath) -> Option<Self> {
        match path.to_string().as_str() {
            "std.io" => Some(Self::StdIo),
            "std.num" => Some(Self::StdNum),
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
    NumericCheckedAdd,
    NumericCheckedSub,
    NumericCheckedMul,
    NumericCheckedDiv,
    NumericToI32,
    TestAssertEqInt,
    TestAssertBool,
}

impl BuiltinFunction {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ConsolePrintInt => "print_int",
            Self::NumericCheckedAdd => "checked_add",
            Self::NumericCheckedSub => "checked_sub",
            Self::NumericCheckedMul => "checked_mul",
            Self::NumericCheckedDiv => "checked_div",
            Self::NumericToI32 => "to_i32",
            Self::TestAssertEqInt => "assert_eq_int",
            Self::TestAssertBool => "assert_bool",
        }
    }

    pub const fn module(self) -> BuiltinModule {
        match self {
            Self::ConsolePrintInt => BuiltinModule::StdIo,
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv
            | Self::NumericToI32 => BuiltinModule::StdNum,
            Self::TestAssertEqInt | Self::TestAssertBool => BuiltinModule::StdTest,
        }
    }

    pub const fn parameter_types(self) -> &'static [Type] {
        match self {
            Self::ConsolePrintInt => &[Type::Int],
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv => &[Type::Int, Type::Int],
            Self::NumericToI32 => &[Type::Int],
            Self::TestAssertEqInt => &[Type::Int, Type::Int],
            Self::TestAssertBool => &[Type::Bool],
        }
    }

    pub const fn return_type(self) -> Type {
        match self {
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv => Type::IntNumericResult,
            Self::NumericToI32 => Type::I32NumericResult,
            Self::ConsolePrintInt | Self::TestAssertEqInt | Self::TestAssertBool => Type::Unit,
        }
    }

    pub const fn effects(self) -> &'static [Effect] {
        match self {
            Self::ConsolePrintInt => &[Effect::Console],
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv
            | Self::NumericToI32
            | Self::TestAssertEqInt
            | Self::TestAssertBool => &[],
        }
    }

    pub fn from_member(module: BuiltinModule, name: &str) -> Option<Self> {
        match (module, name) {
            (BuiltinModule::StdIo, "print_int") => Some(Self::ConsolePrintInt),
            (BuiltinModule::StdNum, "checked_add") => Some(Self::NumericCheckedAdd),
            (BuiltinModule::StdNum, "checked_sub") => Some(Self::NumericCheckedSub),
            (BuiltinModule::StdNum, "checked_mul") => Some(Self::NumericCheckedMul),
            (BuiltinModule::StdNum, "checked_div") => Some(Self::NumericCheckedDiv),
            (BuiltinModule::StdNum, "to_i32") => Some(Self::NumericToI32),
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
    Constructor(Constructor),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallTarget {
    Function(FunctionId),
    Builtin(BuiltinFunction),
    Constructor(Constructor),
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
    pub type_parameters: Vec<TypeParameter>,
    pub parameters: Vec<Parameter>,
    pub return_type: Option<Type>,
    pub effects: Vec<Effect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParameter {
    pub id: TypeParamId,
    pub name: String,
    pub ty: Option<Type>,
    pub span: Span,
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
    Float(String),
    Path(ValueRef),
    Group(Box<HirExpr>),
    Tuple(Vec<HirExpr>),
    Struct {
        declaration: Option<NominalTypeId>,
        fields: Vec<HirFieldInit>,
    },
    Field {
        base: Box<HirExpr>,
        field: String,
    },
    TupleField {
        base: Box<HirExpr>,
        index: u32,
    },
    Call {
        target: Option<CallTarget>,
        type_arguments: Vec<Type>,
        arguments: Vec<HirExpr>,
    },
    Try(Box<HirExpr>),
    Match {
        scrutinee: Box<HirExpr>,
        arms: Vec<HirMatchArm>,
    },
    Unary(UnaryOp, Box<HirExpr>),
    Binary(BinaryOp, Box<HirExpr>, Box<HirExpr>),
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirFieldInit {
    pub name: String,
    pub value: HirExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirMatchArm {
    pub pattern: HirPattern,
    pub value: HirExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirPattern {
    pub kind: HirPatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirPatternKind {
    Wildcard,
    Binding {
        local: Option<LocalId>,
        name: Option<String>,
    },
    Bool(bool),
    Int(String),
    Tuple(Vec<HirPattern>),
    Constructor {
        target: Option<Constructor>,
        payload: Vec<HirPattern>,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeDeclKind {
    Struct,
    Enum,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirTypeDecl {
    pub id: NominalTypeId,
    pub name: String,
    pub visibility: Visibility,
    pub type_parameters: Vec<TypeParameter>,
    pub kind: TypeDeclKind,
    pub fields: Vec<HirField>,
    pub variants: Vec<HirVariant>,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirField {
    pub name: String,
    pub visibility: Visibility,
    pub ty: Type,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirVariant {
    pub name: String,
    pub payload: Vec<Type>,
    pub span: Span,
    pub name_span: Span,
}

impl HirTypeDecl {
    pub fn field(&self, name: &str) -> Option<(u32, &HirField)> {
        self.fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.name == name)
            .map(|(index, field)| (index as u32, field))
    }

    pub fn variant(&self, name: &str) -> Option<(u32, &HirVariant)> {
        self.variants
            .iter()
            .enumerate()
            .find(|(_, variant)| variant.name == name)
            .map(|(index, variant)| (index as u32, variant))
    }
}

#[derive(Debug, Clone)]
pub struct HirModule {
    pub id: ModuleId,
    pub source_path: String,
    pub path: ModulePath,
    pub imports: Vec<HirImport>,
    pub types: Vec<HirTypeDecl>,
    pub functions: Vec<HirFunction>,
}

impl HirModule {
    pub fn function(&self, name: &str) -> Option<&HirFunction> {
        self.functions.iter().find(|function| function.name == name)
    }

    pub fn import(&self, alias: &str) -> Option<&HirImport> {
        self.imports.iter().find(|import| import.alias == alias)
    }

    pub fn type_decl(&self, name: &str) -> Option<&HirTypeDecl> {
        self.types
            .iter()
            .find(|declaration| declaration.name == name)
    }

    pub fn type_decl_by_id(&self, id: NominalTypeId) -> Option<&HirTypeDecl> {
        self.types.get(id.index() as usize)
    }
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub modules: Vec<HirModule>,
    pub types: TypeTable,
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

    pub fn type_decl(&self, id: NominalTypeId) -> Option<&HirTypeDecl> {
        self.module(id.module())?.type_decl_by_id(id)
    }

    pub fn type_name(&self, ty: Type) -> String {
        self.types.name(ty)
    }

    pub fn diagnostic_report(
        &self,
        revision: impl Into<String>,
    ) -> Result<DiagnosticReport, scatto_diagnostics::DiagnosticError> {
        DiagnosticReport::new(revision, self.diagnostics.clone())
    }
}
