use scatto_diagnostics::{Diagnostic, DiagnosticReport, Span};
use scatto_syntax::{ParseSnapshot, parse};
use std::sync::Arc;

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

/// A source snapshot whose lossless syntax tree has already been produced.
///
/// HIR consumes the supplied tree directly. The source text is not retained
/// because lowering and diagnostics operate on the syntax tree and source path.
#[derive(Debug, Clone)]
pub struct ParsedModuleSource {
    path: String,
    parse: Arc<ParseSnapshot>,
}

impl ParsedModuleSource {
    pub fn from_parse(path: impl Into<String>, parse: Arc<ParseSnapshot>) -> Self {
        Self {
            path: path.into(),
            parse,
        }
    }

    pub fn from_source(source: ModuleSource) -> Self {
        let parse = Arc::new(ParseSnapshot::new(parse(source.text())));
        Self {
            path: source.path,
            parse,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn parse(&self) -> &ParseSnapshot {
        &self.parse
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HoleId {
    module: ModuleId,
    index: u32,
}

impl HoleId {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DbErrorVariant {
    Denied,
    NotFound,
    InvalidPath,
    Limit,
    Sqlite,
    TypeMismatch,
    InvalidUtf8,
    InvalidHandle,
    Closed,
}

impl DbErrorVariant {
    pub const ALL: [Self; 9] = [
        Self::Denied,
        Self::NotFound,
        Self::InvalidPath,
        Self::Limit,
        Self::Sqlite,
        Self::TypeMismatch,
        Self::InvalidUtf8,
        Self::InvalidHandle,
        Self::Closed,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Denied => 0,
            Self::NotFound => 1,
            Self::InvalidPath => 2,
            Self::Limit => 3,
            Self::Sqlite => 4,
            Self::TypeMismatch => 5,
            Self::InvalidUtf8 => 6,
            Self::InvalidHandle => 7,
            Self::Closed => 8,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Denied" => Some(Self::Denied),
            "NotFound" => Some(Self::NotFound),
            "InvalidPath" => Some(Self::InvalidPath),
            "Limit" => Some(Self::Limit),
            "Sqlite" => Some(Self::Sqlite),
            "TypeMismatch" => Some(Self::TypeMismatch),
            "InvalidUtf8" => Some(Self::InvalidUtf8),
            "InvalidHandle" => Some(Self::InvalidHandle),
            "Closed" => Some(Self::Closed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Constructor {
    Nominal {
        declaration: NominalTypeId,
        variant: u32,
    },
    NumericError(NumericErrorVariant),
    TextError(TextErrorVariant),
    CharsetError(CharsetErrorVariant),
    IndexError(IndexErrorVariant),
    CollectionError,
    FsError(FsErrorVariant),
    EnvError(EnvErrorVariant),
    RandomError(RandomErrorVariant),
    JsonError(JsonErrorVariant),
    TomlError(TomlErrorVariant),
    TomlSchemaError(TomlSchemaErrorVariant),
    HtmlError(HtmlErrorVariant),
    RegexError(RegexErrorVariant),
    CompressError(CompressErrorVariant),
    ProcessError(ProcessErrorVariant),
    HttpError(HttpErrorVariant),
    PathError(PathErrorVariant),
    TaskError(TaskErrorVariant),
    OptionSome,
    OptionNone,
    ResultOk,
    ResultErr,
    HttpMethod(ServerMethodVariant),
    ServerMethod(ServerMethodVariant),
    ServerError(ServerErrorVariant),
    ServerAction(ServerActionVariant),
    DbError(DbErrorVariant),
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
pub enum TextErrorVariant {
    InvalidUtf8,
    InvalidBoundary,
    OutOfRange,
}

impl TextErrorVariant {
    pub const ALL: [Self; 3] = [Self::InvalidUtf8, Self::InvalidBoundary, Self::OutOfRange];

    pub const fn index(self) -> u32 {
        match self {
            Self::InvalidUtf8 => 0,
            Self::InvalidBoundary => 1,
            Self::OutOfRange => 2,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "InvalidUtf8" => Some(Self::InvalidUtf8),
            "InvalidBoundary" => Some(Self::InvalidBoundary),
            "OutOfRange" => Some(Self::OutOfRange),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CharsetErrorVariant {
    UnknownEncoding,
    InvalidSequence,
    Limit,
}

impl CharsetErrorVariant {
    pub const ALL: [Self; 3] = [Self::UnknownEncoding, Self::InvalidSequence, Self::Limit];

    pub const fn index(self) -> u32 {
        match self {
            Self::UnknownEncoding => 0,
            Self::InvalidSequence => 1,
            Self::Limit => 2,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "UnknownEncoding" => Some(Self::UnknownEncoding),
            "InvalidSequence" => Some(Self::InvalidSequence),
            "Limit" => Some(Self::Limit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IndexErrorVariant {
    OutOfBounds,
}

impl IndexErrorVariant {
    pub const ALL: [Self; 1] = [Self::OutOfBounds];

    pub const fn index(self) -> u32 {
        match self {
            Self::OutOfBounds => 0,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "OutOfBounds" => Some(Self::OutOfBounds),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FsErrorVariant {
    NotFound,
    Denied,
    Limit,
    InvalidPath,
    Io,
}

impl FsErrorVariant {
    pub const ALL: [Self; 5] = [
        Self::NotFound,
        Self::Denied,
        Self::Limit,
        Self::InvalidPath,
        Self::Io,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::NotFound => 0,
            Self::Denied => 1,
            Self::Limit => 2,
            Self::InvalidPath => 3,
            Self::Io => 4,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "NotFound" => Some(Self::NotFound),
            "Denied" => Some(Self::Denied),
            "Limit" => Some(Self::Limit),
            "InvalidPath" => Some(Self::InvalidPath),
            "IO" => Some(Self::Io),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EnvErrorVariant {
    Denied,
}

impl EnvErrorVariant {
    pub const ALL: [Self; 1] = [Self::Denied];

    pub const fn index(self) -> u32 {
        match self {
            Self::Denied => 0,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RandomErrorVariant {
    Limit,
    Unavailable,
}

impl RandomErrorVariant {
    pub const ALL: [Self; 2] = [Self::Limit, Self::Unavailable];

    pub const fn index(self) -> u32 {
        match self {
            Self::Limit => 0,
            Self::Unavailable => 1,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Limit" => Some(Self::Limit),
            "Unavailable" => Some(Self::Unavailable),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathErrorVariant {
    Invalid,
    TooLong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskErrorVariant {
    Cancelled,
    Timeout,
    InvalidTimeout,
    Limit,
}

impl TaskErrorVariant {
    pub const ALL: [Self; 4] = [
        Self::Cancelled,
        Self::Timeout,
        Self::InvalidTimeout,
        Self::Limit,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Cancelled => 0,
            Self::Timeout => 1,
            Self::InvalidTimeout => 2,
            Self::Limit => 3,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Cancelled" => Some(Self::Cancelled),
            "Timeout" => Some(Self::Timeout),
            "InvalidTimeout" => Some(Self::InvalidTimeout),
            "Limit" => Some(Self::Limit),
            _ => None,
        }
    }
}

impl PathErrorVariant {
    pub const ALL: [Self; 2] = [Self::Invalid, Self::TooLong];

    pub const fn index(self) -> u32 {
        match self {
            Self::Invalid => 0,
            Self::TooLong => 1,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Invalid" => Some(Self::Invalid),
            "TooLong" => Some(Self::TooLong),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JsonErrorVariant {
    Syntax,
    MissingField,
    WrongType,
    Range,
    Limit,
    DuplicateKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TomlErrorVariant {
    Syntax,
    Limit,
    InvalidPath,
    Missing,
    WrongType,
}

impl TomlErrorVariant {
    pub const ALL: [Self; 5] = [
        Self::Syntax,
        Self::Limit,
        Self::InvalidPath,
        Self::Missing,
        Self::WrongType,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Syntax => 0,
            Self::Limit => 1,
            Self::InvalidPath => 2,
            Self::Missing => 3,
            Self::WrongType => 4,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Syntax" => Some(Self::Syntax),
            "Limit" => Some(Self::Limit),
            "InvalidPath" => Some(Self::InvalidPath),
            "Missing" => Some(Self::Missing),
            "WrongType" => Some(Self::WrongType),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TomlSchemaErrorVariant {
    Syntax,
    InvalidSchema,
    Missing,
    WrongType,
    UnknownField,
    Limit,
}

impl TomlSchemaErrorVariant {
    pub const ALL: [Self; 6] = [
        Self::Syntax,
        Self::InvalidSchema,
        Self::Missing,
        Self::WrongType,
        Self::UnknownField,
        Self::Limit,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Syntax => 0,
            Self::InvalidSchema => 1,
            Self::Missing => 2,
            Self::WrongType => 3,
            Self::UnknownField => 4,
            Self::Limit => 5,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Syntax" => Some(Self::Syntax),
            "InvalidSchema" => Some(Self::InvalidSchema),
            "Missing" => Some(Self::Missing),
            "WrongType" => Some(Self::WrongType),
            "UnknownField" => Some(Self::UnknownField),
            "Limit" => Some(Self::Limit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RegexErrorVariant {
    InvalidPattern,
    PatternLimit,
    ComplexityLimit,
    InputLimit,
    OutputLimit,
    WorkLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompressErrorVariant {
    InvalidData,
    Limit,
}

impl CompressErrorVariant {
    pub const ALL: [Self; 2] = [Self::InvalidData, Self::Limit];

    pub const fn index(self) -> u32 {
        match self {
            Self::InvalidData => 0,
            Self::Limit => 1,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "InvalidData" => Some(Self::InvalidData),
            "Limit" => Some(Self::Limit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum ProcessErrorVariant {
    Denied = 0,
    InvalidRequest = 1,
    Limit = 2,
    Timeout = 3,
    Cancelled = 4,
    Protocol = 5,
    Spawn = 6,
    Exit = 7,
    Remote = 8,
}

impl ProcessErrorVariant {
    pub const ALL: [Self; 9] = [
        Self::Denied,
        Self::InvalidRequest,
        Self::Limit,
        Self::Timeout,
        Self::Cancelled,
        Self::Protocol,
        Self::Spawn,
        Self::Exit,
        Self::Remote,
    ];

    pub const fn index(self) -> u32 {
        self as u32
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Denied" => Some(Self::Denied),
            "InvalidRequest" => Some(Self::InvalidRequest),
            "Limit" => Some(Self::Limit),
            "Timeout" => Some(Self::Timeout),
            "Cancelled" => Some(Self::Cancelled),
            "Protocol" => Some(Self::Protocol),
            "Spawn" => Some(Self::Spawn),
            "Exit" => Some(Self::Exit),
            "Remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

impl RegexErrorVariant {
    pub const ALL: [Self; 6] = [
        Self::InvalidPattern,
        Self::PatternLimit,
        Self::ComplexityLimit,
        Self::InputLimit,
        Self::OutputLimit,
        Self::WorkLimit,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::InvalidPattern => 0,
            Self::PatternLimit => 1,
            Self::ComplexityLimit => 2,
            Self::InputLimit => 3,
            Self::OutputLimit => 4,
            Self::WorkLimit => 5,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "InvalidPattern" => Some(Self::InvalidPattern),
            "PatternLimit" => Some(Self::PatternLimit),
            "ComplexityLimit" => Some(Self::ComplexityLimit),
            "InputLimit" => Some(Self::InputLimit),
            "OutputLimit" => Some(Self::OutputLimit),
            "WorkLimit" => Some(Self::WorkLimit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HtmlErrorVariant {
    InputLimit,
    NodeLimit,
    DepthLimit,
    SelectorLimit,
    InvalidSelector,
    MatchLimit,
    TextLimit,
    SnapshotLimit,
}

impl HtmlErrorVariant {
    pub const ALL: [Self; 8] = [
        Self::InputLimit,
        Self::NodeLimit,
        Self::DepthLimit,
        Self::SelectorLimit,
        Self::InvalidSelector,
        Self::MatchLimit,
        Self::TextLimit,
        Self::SnapshotLimit,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::InputLimit => 0,
            Self::NodeLimit => 1,
            Self::DepthLimit => 2,
            Self::SelectorLimit => 3,
            Self::InvalidSelector => 4,
            Self::MatchLimit => 5,
            Self::TextLimit => 6,
            Self::SnapshotLimit => 7,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "InputLimit" => Some(Self::InputLimit),
            "NodeLimit" => Some(Self::NodeLimit),
            "DepthLimit" => Some(Self::DepthLimit),
            "SelectorLimit" => Some(Self::SelectorLimit),
            "InvalidSelector" => Some(Self::InvalidSelector),
            "MatchLimit" => Some(Self::MatchLimit),
            "TextLimit" => Some(Self::TextLimit),
            "SnapshotLimit" => Some(Self::SnapshotLimit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HttpErrorVariant {
    InvalidUrl,
    Denied,
    Dns,
    Connect,
    Tls,
    Timeout,
    Protocol,
    BodyLimit,
    InvalidUtf8,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ServerMethodVariant {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl ServerMethodVariant {
    pub const ALL: [Self; 7] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Head,
        Self::Options,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Get => 0,
            Self::Post => 1,
            Self::Put => 2,
            Self::Patch => 3,
            Self::Delete => 4,
            Self::Head => 5,
            Self::Options => 6,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Get" => Some(Self::Get),
            "Post" => Some(Self::Post),
            "Put" => Some(Self::Put),
            "Patch" => Some(Self::Patch),
            "Delete" => Some(Self::Delete),
            "Head" => Some(Self::Head),
            "Options" => Some(Self::Options),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ServerActionVariant {
    Reply,
    Stop,
}

impl ServerActionVariant {
    pub const fn index(self) -> u32 {
        match self {
            Self::Reply => 0,
            Self::Stop => 1,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Reply" => Some(Self::Reply),
            "Stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ServerErrorVariant {
    InvalidOptions,
    InvalidRoute,
    DuplicateRoute,
    InvalidResponse,
    Denied,
    Bind,
    Limit,
    Timeout,
    Cancelled,
    Io,
    Protocol,
}

impl ServerErrorVariant {
    pub const ALL: [Self; 11] = [
        Self::InvalidOptions,
        Self::InvalidRoute,
        Self::DuplicateRoute,
        Self::InvalidResponse,
        Self::Denied,
        Self::Bind,
        Self::Limit,
        Self::Timeout,
        Self::Cancelled,
        Self::Io,
        Self::Protocol,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::InvalidOptions => 0,
            Self::InvalidRoute => 1,
            Self::DuplicateRoute => 2,
            Self::InvalidResponse => 3,
            Self::Denied => 4,
            Self::Bind => 5,
            Self::Limit => 6,
            Self::Timeout => 7,
            Self::Cancelled => 8,
            Self::Io => 9,
            Self::Protocol => 10,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::InvalidOptions => "InvalidOptions",
            Self::InvalidRoute => "InvalidRoute",
            Self::DuplicateRoute => "DuplicateRoute",
            Self::InvalidResponse => "InvalidResponse",
            Self::Denied => "Denied",
            Self::Bind => "Bind",
            Self::Limit => "Limit",
            Self::Timeout => "Timeout",
            Self::Cancelled => "Cancelled",
            Self::Io => "Io",
            Self::Protocol => "Protocol",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "InvalidOptions" => Some(Self::InvalidOptions),
            "InvalidRoute" => Some(Self::InvalidRoute),
            "DuplicateRoute" => Some(Self::DuplicateRoute),
            "InvalidResponse" => Some(Self::InvalidResponse),
            "Denied" => Some(Self::Denied),
            "Bind" => Some(Self::Bind),
            "Limit" => Some(Self::Limit),
            "Timeout" => Some(Self::Timeout),
            "Cancelled" => Some(Self::Cancelled),
            "Io" => Some(Self::Io),
            "Protocol" => Some(Self::Protocol),
            _ => None,
        }
    }
}

impl HttpErrorVariant {
    pub const ALL: [Self; 10] = [
        Self::InvalidUrl,
        Self::Denied,
        Self::Dns,
        Self::Connect,
        Self::Tls,
        Self::Timeout,
        Self::Protocol,
        Self::BodyLimit,
        Self::InvalidUtf8,
        Self::Cancelled,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::InvalidUrl => 0,
            Self::Denied => 1,
            Self::Dns => 2,
            Self::Connect => 3,
            Self::Tls => 4,
            Self::Timeout => 5,
            Self::Protocol => 6,
            Self::BodyLimit => 7,
            Self::InvalidUtf8 => 8,
            Self::Cancelled => 9,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::InvalidUrl => "InvalidUrl",
            Self::Denied => "Denied",
            Self::Dns => "DNS",
            Self::Connect => "Connect",
            Self::Tls => "TLS",
            Self::Timeout => "Timeout",
            Self::Protocol => "Protocol",
            Self::BodyLimit => "BodyLimit",
            Self::InvalidUtf8 => "InvalidUtf8",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "InvalidUrl" => Some(Self::InvalidUrl),
            "Denied" => Some(Self::Denied),
            "DNS" => Some(Self::Dns),
            "Connect" => Some(Self::Connect),
            "TLS" => Some(Self::Tls),
            "Timeout" => Some(Self::Timeout),
            "Protocol" => Some(Self::Protocol),
            "BodyLimit" => Some(Self::BodyLimit),
            "InvalidUtf8" => Some(Self::InvalidUtf8),
            "Cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

impl JsonErrorVariant {
    pub const ALL: [Self; 6] = [
        Self::Syntax,
        Self::MissingField,
        Self::WrongType,
        Self::Range,
        Self::Limit,
        Self::DuplicateKey,
    ];

    pub const fn index(self) -> u32 {
        match self {
            Self::Syntax => 0,
            Self::MissingField => 1,
            Self::WrongType => 2,
            Self::Range => 3,
            Self::Limit => 4,
            Self::DuplicateKey => 5,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Syntax" => Some(Self::Syntax),
            "MissingField" => Some(Self::MissingField),
            "WrongType" => Some(Self::WrongType),
            "Range" => Some(Self::Range),
            "Limit" => Some(Self::Limit),
            "DuplicateKey" => Some(Self::DuplicateKey),
            _ => None,
        }
    }
}

pub use scatto_effects::Effect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuiltinModule {
    StdIo,
    StdNum,
    StdText,
    StdArray,
    StdMap,
    StdFs,
    StdEnv,
    StdPath,
    StdTime,
    StdRandom,
    StdJson,
    StdToml,
    StdHtml,
    StdRegex,
    StdTask,
    StdTest,
    StdHttp,
    StdHttpServer,
    StdSql,
    StdSqlite,
    StdCompress,
    StdProcess,
}

impl BuiltinModule {
    pub const fn name(self) -> &'static str {
        match self {
            Self::StdIo => "std.io",
            Self::StdNum => "std.num",
            Self::StdText => "std.text",
            Self::StdArray => "std.array",
            Self::StdMap => "std.map",
            Self::StdFs => "std.fs",
            Self::StdEnv => "std.env",
            Self::StdPath => "std.path",
            Self::StdTime => "std.time",
            Self::StdRandom => "std.random",
            Self::StdJson => "std.json",
            Self::StdToml => "std.toml",
            Self::StdHtml => "std.html",
            Self::StdRegex => "std.regex",
            Self::StdTask => "std.task",
            Self::StdTest => "std.test",
            Self::StdHttp => "std.http",
            Self::StdHttpServer => "std.http_server",
            Self::StdSql => "std.sql",
            Self::StdSqlite => "std.sqlite",
            Self::StdCompress => "std.compress",
            Self::StdProcess => "std.process",
        }
    }

    pub fn from_import_path(path: &ModulePath) -> Option<Self> {
        match path.to_string().as_str() {
            "std.io" => Some(Self::StdIo),
            "std.num" => Some(Self::StdNum),
            "std.text" => Some(Self::StdText),
            "std.array" => Some(Self::StdArray),
            "std.map" => Some(Self::StdMap),
            "std.fs" => Some(Self::StdFs),
            "std.env" => Some(Self::StdEnv),
            "std.path" => Some(Self::StdPath),
            "std.time" => Some(Self::StdTime),
            "std.random" => Some(Self::StdRandom),
            "std.json" => Some(Self::StdJson),
            "std.toml" => Some(Self::StdToml),
            "std.html" => Some(Self::StdHtml),
            "std.regex" => Some(Self::StdRegex),
            "std.task" => Some(Self::StdTask),
            "std.test" => Some(Self::StdTest),
            "std.http" => Some(Self::StdHttp),
            "std.http_server" => Some(Self::StdHttpServer),
            "std.sql" => Some(Self::StdSql),
            "std.sqlite" => Some(Self::StdSqlite),
            "std.compress" => Some(Self::StdCompress),
            "std.process" => Some(Self::StdProcess),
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
    ConsolePrintString,
    NumericCheckedAdd,
    NumericCheckedSub,
    NumericCheckedMul,
    NumericCheckedDiv,
    NumericToI32,
    TimeMonotonicMs,
    TimeUnixMs,
    TimeSleep,
    ProcessCall,
    RandomSecureBytes,
    JsonParse,
    JsonDecode,
    JsonEncode,
    JsonEncodeService,
    JsonDecodeServiceRequest,
    JsonDecodeServiceResponse,
    JsonStringify,
    JsonField,
    JsonHasField,
    JsonArrayLen,
    JsonObjectLen,
    JsonObjectKeys,
    JsonArrayGet,
    JsonAsString,
    JsonAsInt,
    JsonAsBool,
    JsonAsFloat,
    JsonIsNull,
    JsonNull,
    JsonBoolValue,
    JsonIntValue,
    JsonFloatValue,
    JsonStringValue,
    JsonArray,
    JsonObject,
    JsonArrayAppend,
    JsonObjectSet,
    TomlParse,
    TomlGetString,
    TomlGetInt,
    TomlGetBool,
    TomlApplySchema,
    HtmlParse,
    HtmlSelect,
    HtmlText,
    HtmlAttribute,
    RegexCompile,
    RegexIsMatch,
    RegexFind,
    RegexReplaceAll,
    TextCharCount,
    TextFromUtf8,
    TextDecode,
    TextDecodeHttp,
    TextDecodeHtml,
    TextToUtf8,
    TextSlice,
    ArrayEmpty,
    ArrayLen,
    ArrayIsEmpty,
    ArrayContains,
    ArrayGet,
    ArrayPush,
    ArraySet,
    ArraySlice,
    ArrayReverse,
    ArrayConcat,
    MapEmpty,
    MapLen,
    MapKeys,
    MapValues,
    MapEntries,
    MapIsEmpty,
    MapGet,
    MapContainsKey,
    MapInsert,
    MapRemove,
    FsOpen,
    FsRead,
    FsReadChunk,
    FsCloseRead,
    FsWriteAtomic,
    EnvGet,
    EnvArgs,
    PathNormalize,
    PathJoin,
    PathParent,
    PathFileName,
    PathExtension,
    PathStem,
    PathIsAbsolute,
    TaskJoin2,
    TaskTryJoin2,
    TaskTimeout,
    TestAssertEqInt,
    TestAssertBool,
    HttpGet,
    HttpPost,
    HttpRequest,
    HttpSessionPost,
    HttpSessionRequest,
    HttpSessionRequestStream,
    HttpResponseStatus,
    HttpResponseUrl,
    HttpStreamUrl,
    HttpResolveUrl,
    HttpFormEncode,
    HttpWithQuery,
    HttpCookieSnapshot,
    HttpRestoreCookies,
    HttpDefaults,
    HttpOptions,
    HttpHeader,
    HttpWithHeader,
    HttpSessionOptions,
    HttpWithRedirectOrigin,
    HttpBodyBytes,
    HttpBodyText,
    HttpClose,
    HttpResponseHeaderValues,
    HttpSessionCreate,
    HttpSessionGet,
    HttpSessionStream,
    HttpSessionClose,
    HttpStreamNext,
    HttpStreamStatus,
    HttpStreamHeaderValues,
    HttpStreamClose,
    HttpServerDefaults,
    HttpServerOptions,
    HttpServerRoute,
    HttpServerHeader,
    HttpServerResponse,
    HttpServerMethod,
    HttpServerPath,
    HttpServerQuery,
    HttpServerHeaders,
    HttpServerBody,
    HttpServerHeaderName,
    HttpServerHeaderValue,
    HttpServerHeaderValues,
    HttpServerStart,
    HttpServerRun,
    HttpServerStop,
    SqliteOpenReadOnly,
    SqliteOpenReadWrite,
    SqliteQuery,
    SqliteQueryInt,
    SqliteQueryInt2,
    SqliteExecute,
    SqliteClose,
    SqlitePrepare,
    SqliteBegin,
    SqliteCommit,
    SqliteRollback,
    SqliteStatementQuery,
    SqliteStatementQueryInt2,
    SqliteStatementExecute,
    SqliteCloseStatement,
    SqlValueNull,
    SqlValueInt,
    SqlValueFloat,
    SqlValueText,
    SqlValueBlob,
    SqlValueBool,
    SqlValueAsInt,
    SqlValueAsFloat,
    SqlValueAsText,
    SqlValueAsBlob,
    SqlValueAsBool,
    SqlValueAsOptionalInt,
    SqlValueAsOptionalFloat,
    SqlValueAsOptionalText,
    SqlValueAsOptionalBlob,
    SqlValueAsOptionalBool,
    SqlValueIsNull,
    CompressGzip,
    DecompressGzip,
    CompressZlib,
    DecompressZlib,
    SqlKindNull,
    SqlKindInt,
    SqlKindFloat,
    SqlKindText,
    SqlKindBlob,
    SqlKindBool,
    SqlKindNullable,
    SqlValidateRow,
}

const EFFECTS_SQLITE_READ: &[Effect] = &[Effect::Database, Effect::FileRead, Effect::FileWrite];
const EFFECTS_SQLITE_WRITE: &[Effect] = &[Effect::Database, Effect::FileRead, Effect::FileWrite];
const EFFECTS_SQLITE_CLOSE: &[Effect] = &[Effect::Database, Effect::FileRead, Effect::FileWrite];

impl BuiltinFunction {
    pub const ALL: &'static [Self] = &[
        Self::ConsolePrintInt,
        Self::ConsolePrintString,
        Self::NumericCheckedAdd,
        Self::NumericCheckedSub,
        Self::NumericCheckedMul,
        Self::NumericCheckedDiv,
        Self::NumericToI32,
        Self::TimeMonotonicMs,
        Self::TimeUnixMs,
        Self::TimeSleep,
        Self::ProcessCall,
        Self::RandomSecureBytes,
        Self::JsonParse,
        Self::JsonDecode,
        Self::JsonEncode,
        Self::JsonEncodeService,
        Self::JsonDecodeServiceRequest,
        Self::JsonDecodeServiceResponse,
        Self::JsonStringify,
        Self::JsonField,
        Self::JsonHasField,
        Self::JsonArrayLen,
        Self::JsonObjectLen,
        Self::JsonObjectKeys,
        Self::JsonArrayGet,
        Self::JsonAsString,
        Self::JsonAsInt,
        Self::JsonAsBool,
        Self::JsonAsFloat,
        Self::JsonIsNull,
        Self::JsonNull,
        Self::JsonBoolValue,
        Self::JsonIntValue,
        Self::JsonFloatValue,
        Self::JsonStringValue,
        Self::JsonArray,
        Self::JsonObject,
        Self::JsonArrayAppend,
        Self::JsonObjectSet,
        Self::TomlParse,
        Self::TomlGetString,
        Self::TomlGetInt,
        Self::TomlGetBool,
        Self::TomlApplySchema,
        Self::HtmlParse,
        Self::HtmlSelect,
        Self::HtmlText,
        Self::HtmlAttribute,
        Self::RegexCompile,
        Self::RegexIsMatch,
        Self::RegexFind,
        Self::RegexReplaceAll,
        Self::TextCharCount,
        Self::TextFromUtf8,
        Self::TextDecode,
        Self::TextDecodeHttp,
        Self::TextDecodeHtml,
        Self::TextToUtf8,
        Self::TextSlice,
        Self::ArrayEmpty,
        Self::ArrayLen,
        Self::ArrayIsEmpty,
        Self::ArrayContains,
        Self::ArrayGet,
        Self::ArrayPush,
        Self::ArraySet,
        Self::ArraySlice,
        Self::ArrayReverse,
        Self::ArrayConcat,
        Self::MapEmpty,
        Self::MapLen,
        Self::MapKeys,
        Self::MapValues,
        Self::MapEntries,
        Self::MapIsEmpty,
        Self::MapGet,
        Self::MapContainsKey,
        Self::MapInsert,
        Self::MapRemove,
        Self::FsOpen,
        Self::FsRead,
        Self::FsReadChunk,
        Self::FsCloseRead,
        Self::FsWriteAtomic,
        Self::EnvGet,
        Self::EnvArgs,
        Self::PathNormalize,
        Self::PathJoin,
        Self::PathParent,
        Self::PathFileName,
        Self::PathExtension,
        Self::PathStem,
        Self::PathIsAbsolute,
        Self::TaskJoin2,
        Self::TaskTryJoin2,
        Self::TaskTimeout,
        Self::TestAssertEqInt,
        Self::TestAssertBool,
        Self::HttpGet,
        Self::HttpPost,
        Self::HttpRequest,
        Self::HttpSessionPost,
        Self::HttpSessionRequest,
        Self::HttpSessionRequestStream,
        Self::HttpResponseStatus,
        Self::HttpResponseUrl,
        Self::HttpStreamUrl,
        Self::HttpResolveUrl,
        Self::HttpFormEncode,
        Self::HttpWithQuery,
        Self::HttpCookieSnapshot,
        Self::HttpRestoreCookies,
        Self::HttpDefaults,
        Self::HttpOptions,
        Self::HttpHeader,
        Self::HttpWithHeader,
        Self::HttpSessionOptions,
        Self::HttpWithRedirectOrigin,
        Self::HttpBodyBytes,
        Self::HttpBodyText,
        Self::HttpClose,
        Self::HttpResponseHeaderValues,
        Self::HttpSessionCreate,
        Self::HttpSessionGet,
        Self::HttpSessionStream,
        Self::HttpSessionClose,
        Self::HttpStreamNext,
        Self::HttpStreamStatus,
        Self::HttpStreamHeaderValues,
        Self::HttpStreamClose,
        Self::HttpServerDefaults,
        Self::HttpServerOptions,
        Self::HttpServerRoute,
        Self::HttpServerHeader,
        Self::HttpServerResponse,
        Self::HttpServerMethod,
        Self::HttpServerPath,
        Self::HttpServerQuery,
        Self::HttpServerHeaders,
        Self::HttpServerBody,
        Self::HttpServerHeaderName,
        Self::HttpServerHeaderValue,
        Self::HttpServerHeaderValues,
        Self::HttpServerStart,
        Self::HttpServerRun,
        Self::HttpServerStop,
        Self::SqliteOpenReadOnly,
        Self::SqliteOpenReadWrite,
        Self::SqliteQuery,
        Self::SqliteQueryInt,
        Self::SqliteQueryInt2,
        Self::SqliteExecute,
        Self::SqliteClose,
        Self::SqlitePrepare,
        Self::SqliteBegin,
        Self::SqliteCommit,
        Self::SqliteRollback,
        Self::SqliteStatementQuery,
        Self::SqliteStatementQueryInt2,
        Self::SqliteStatementExecute,
        Self::SqliteCloseStatement,
        Self::SqlValueNull,
        Self::SqlValueInt,
        Self::SqlValueFloat,
        Self::SqlValueText,
        Self::SqlValueBlob,
        Self::SqlValueBool,
        Self::SqlValueAsInt,
        Self::SqlValueAsFloat,
        Self::SqlValueAsText,
        Self::SqlValueAsBlob,
        Self::SqlValueAsBool,
        Self::SqlValueAsOptionalInt,
        Self::SqlValueAsOptionalFloat,
        Self::SqlValueAsOptionalText,
        Self::SqlValueAsOptionalBlob,
        Self::SqlValueAsOptionalBool,
        Self::SqlValueIsNull,
        Self::CompressGzip,
        Self::DecompressGzip,
        Self::CompressZlib,
        Self::DecompressZlib,
        Self::SqlKindNull,
        Self::SqlKindInt,
        Self::SqlKindFloat,
        Self::SqlKindText,
        Self::SqlKindBlob,
        Self::SqlKindBool,
        Self::SqlKindNullable,
        Self::SqlValidateRow,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::ConsolePrintInt => "print_int",
            Self::ConsolePrintString => "print",
            Self::NumericCheckedAdd => "checked_add",
            Self::NumericCheckedSub => "checked_sub",
            Self::NumericCheckedMul => "checked_mul",
            Self::NumericCheckedDiv => "checked_div",
            Self::NumericToI32 => "to_i32",
            Self::TimeMonotonicMs => "monotonic_ms",
            Self::TimeUnixMs => "unix_ms",
            Self::TimeSleep => "sleep",
            Self::ProcessCall => "call",
            Self::RandomSecureBytes => "secure_bytes",
            Self::JsonParse => "parse",
            Self::JsonDecode => "decode",
            Self::JsonEncode => "encode",
            Self::JsonEncodeService => "encode_service",
            Self::JsonDecodeServiceRequest => "decode_service_request",
            Self::JsonDecodeServiceResponse => "decode_service_response",
            Self::JsonStringify => "stringify",
            Self::JsonField => "field",
            Self::JsonHasField => "has_field",
            Self::JsonArrayLen => "array_len",
            Self::JsonObjectLen => "object_len",
            Self::JsonObjectKeys => "object_keys",
            Self::JsonArrayGet => "array_get",
            Self::JsonAsString => "as_string",
            Self::JsonAsInt => "as_int",
            Self::JsonAsBool => "as_bool",
            Self::JsonAsFloat => "as_float",
            Self::JsonIsNull => "is_null",
            Self::JsonNull => "null_value",
            Self::JsonBoolValue => "bool_value",
            Self::JsonIntValue => "int_value",
            Self::JsonFloatValue => "float_value",
            Self::JsonStringValue => "string_value",
            Self::JsonArray => "array",
            Self::JsonObject => "object",
            Self::JsonArrayAppend => "array_append",
            Self::JsonObjectSet => "object_set",
            Self::TomlParse => "parse",
            Self::TomlGetString => "get_string",
            Self::TomlGetInt => "get_int",
            Self::TomlGetBool => "get_bool",
            Self::TomlApplySchema => "apply_schema",
            Self::HtmlParse => "parse",
            Self::HtmlSelect => "select",
            Self::HtmlText => "text",
            Self::HtmlAttribute => "attribute",
            Self::RegexCompile => "compile",
            Self::RegexIsMatch => "is_match",
            Self::RegexFind => "find",
            Self::RegexReplaceAll => "replace_all",
            Self::TextCharCount => "char_count",
            Self::TextFromUtf8 => "from_utf8",
            Self::TextDecode => "decode",
            Self::TextDecodeHttp => "decode_http",
            Self::TextDecodeHtml => "decode_html",
            Self::TextToUtf8 => "to_utf8",
            Self::TextSlice => "slice_bytes",
            Self::ArrayEmpty | Self::MapEmpty => "empty",
            Self::ArrayLen => "len",
            Self::MapLen => "len",
            Self::MapKeys => "keys",
            Self::MapValues => "values",
            Self::MapEntries => "entries",
            Self::ArrayIsEmpty => "is_empty",
            Self::ArrayContains => "contains",
            Self::MapIsEmpty => "is_empty",
            Self::ArrayGet | Self::MapGet => "get",
            Self::MapContainsKey => "contains_key",
            Self::ArrayPush => "push",
            Self::ArraySet => "set",
            Self::ArraySlice => "slice",
            Self::ArrayReverse => "reverse",
            Self::ArrayConcat => "concat",
            Self::MapInsert => "insert",
            Self::MapRemove => "remove",
            Self::FsOpen => "open",
            Self::FsRead => "read",
            Self::FsReadChunk => "read_chunk",
            Self::FsCloseRead => "close_read",
            Self::FsWriteAtomic => "write_atomic",
            Self::EnvGet => "get",
            Self::EnvArgs => "args",
            Self::PathNormalize => "normalize",
            Self::PathJoin => "join",
            Self::PathParent => "parent",
            Self::PathFileName => "file_name",
            Self::PathExtension => "extension",
            Self::PathStem => "stem",
            Self::PathIsAbsolute => "is_absolute",
            Self::TaskJoin2 => "join2",
            Self::TaskTryJoin2 => "try_join2",
            Self::TaskTimeout => "timeout",
            Self::TestAssertEqInt => "assert_eq_int",
            Self::TestAssertBool => "assert_bool",
            Self::HttpGet => "get",
            Self::HttpPost => "post",
            Self::HttpRequest => "request",
            Self::HttpSessionPost => "session_post",
            Self::HttpSessionRequest => "session_request",
            Self::HttpSessionRequestStream => "session_request_stream",
            Self::HttpResponseStatus => "response_status",
            Self::HttpResponseUrl => "response_url",
            Self::HttpStreamUrl => "stream_url",
            Self::HttpResolveUrl => "resolve_url",
            Self::HttpFormEncode => "form_encode",
            Self::HttpWithQuery => "with_query",
            Self::HttpCookieSnapshot => "cookie_snapshot",
            Self::HttpRestoreCookies => "restore_cookies",
            Self::HttpDefaults => "defaults",
            Self::HttpOptions => "options",
            Self::HttpHeader => "header",
            Self::HttpWithHeader => "with_header",
            Self::HttpSessionOptions => "session_options",
            Self::HttpWithRedirectOrigin => "with_redirect_origin",
            Self::HttpBodyBytes => "body_bytes",
            Self::HttpBodyText => "body_text",
            Self::HttpClose => "close",
            Self::HttpResponseHeaderValues => "response_header_values",
            Self::HttpSessionCreate => "session",
            Self::HttpSessionGet => "session_get",
            Self::HttpSessionStream => "session_stream",
            Self::HttpSessionClose => "session_close",
            Self::HttpStreamNext => "stream_next",
            Self::HttpStreamStatus => "stream_status",
            Self::HttpStreamHeaderValues => "stream_header_values",
            Self::HttpStreamClose => "stream_close",
            Self::HttpServerDefaults => "defaults",
            Self::HttpServerOptions => "options",
            Self::HttpServerRoute => "route",
            Self::HttpServerHeader => "header",
            Self::HttpServerResponse => "response",
            Self::HttpServerMethod => "method",
            Self::HttpServerPath => "path",
            Self::HttpServerQuery => "query",
            Self::HttpServerHeaders => "headers",
            Self::HttpServerBody => "body",
            Self::HttpServerHeaderName => "header_name",
            Self::HttpServerHeaderValue => "header_value",
            Self::HttpServerHeaderValues => "header_values",
            Self::HttpServerStart => "start",
            Self::HttpServerRun => "run",
            Self::HttpServerStop => "stop",
            Self::SqliteOpenReadOnly => "open_readonly",
            Self::SqliteOpenReadWrite => "open_readwrite",
            Self::SqliteQuery => "query",
            Self::SqliteQueryInt => "query_int",
            Self::SqliteQueryInt2 => "query_int2",
            Self::SqliteExecute => "execute",
            Self::SqliteClose => "close",
            Self::SqlitePrepare => "prepare",
            Self::SqliteBegin => "begin",
            Self::SqliteCommit => "commit",
            Self::SqliteRollback => "rollback",
            Self::SqliteStatementQuery => "statement_query",
            Self::SqliteStatementQueryInt2 => "statement_query_int2",
            Self::SqliteStatementExecute => "statement_execute",
            Self::SqliteCloseStatement => "close_statement",
            Self::SqlValueNull => "null_value",
            Self::SqlValueInt => "int_value",
            Self::SqlValueFloat => "float_value",
            Self::SqlValueText => "text_value",
            Self::SqlValueBlob => "blob_value",
            Self::SqlValueBool => "bool_value",
            Self::SqlValueAsInt => "as_int",
            Self::SqlValueAsFloat => "as_float",
            Self::SqlValueAsText => "as_text",
            Self::SqlValueAsBlob => "as_blob",
            Self::SqlValueAsBool => "as_bool",
            Self::SqlValueAsOptionalInt => "as_optional_int",
            Self::SqlValueAsOptionalFloat => "as_optional_float",
            Self::SqlValueAsOptionalText => "as_optional_text",
            Self::SqlValueAsOptionalBlob => "as_optional_blob",
            Self::SqlValueAsOptionalBool => "as_optional_bool",
            Self::SqlValueIsNull => "is_null",
            Self::CompressGzip => "gzip_compress",
            Self::DecompressGzip => "gzip_decompress",
            Self::CompressZlib => "zlib_compress",
            Self::DecompressZlib => "zlib_decompress",
            Self::SqlKindNull => "null_kind",
            Self::SqlKindInt => "int_kind",
            Self::SqlKindFloat => "float_kind",
            Self::SqlKindText => "text_kind",
            Self::SqlKindBlob => "blob_kind",
            Self::SqlKindBool => "bool_kind",
            Self::SqlKindNullable => "nullable_kind",
            Self::SqlValidateRow => "validate_row",
        }
    }

    pub const fn module(self) -> BuiltinModule {
        match self {
            Self::ConsolePrintInt => BuiltinModule::StdIo,
            Self::ConsolePrintString => BuiltinModule::StdIo,
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv
            | Self::NumericToI32 => BuiltinModule::StdNum,
            Self::TimeMonotonicMs | Self::TimeUnixMs | Self::TimeSleep => BuiltinModule::StdTime,
            Self::ProcessCall => BuiltinModule::StdProcess,
            Self::RandomSecureBytes => BuiltinModule::StdRandom,
            Self::JsonParse
            | Self::JsonDecode
            | Self::JsonEncode
            | Self::JsonEncodeService
            | Self::JsonDecodeServiceRequest
            | Self::JsonDecodeServiceResponse
            | Self::JsonStringify
            | Self::JsonField
            | Self::JsonHasField
            | Self::JsonArrayLen
            | Self::JsonObjectLen
            | Self::JsonObjectKeys
            | Self::JsonArrayGet
            | Self::JsonAsString
            | Self::JsonAsInt
            | Self::JsonAsBool
            | Self::JsonAsFloat
            | Self::JsonIsNull
            | Self::JsonNull
            | Self::JsonBoolValue
            | Self::JsonIntValue
            | Self::JsonFloatValue
            | Self::JsonStringValue
            | Self::JsonArray
            | Self::JsonObject
            | Self::JsonArrayAppend
            | Self::JsonObjectSet => BuiltinModule::StdJson,
            Self::TomlParse
            | Self::TomlGetString
            | Self::TomlGetInt
            | Self::TomlGetBool
            | Self::TomlApplySchema => BuiltinModule::StdToml,
            Self::HtmlParse | Self::HtmlSelect | Self::HtmlText | Self::HtmlAttribute => {
                BuiltinModule::StdHtml
            }
            Self::RegexCompile | Self::RegexIsMatch | Self::RegexFind | Self::RegexReplaceAll => {
                BuiltinModule::StdRegex
            }
            Self::TextCharCount
            | Self::TextFromUtf8
            | Self::TextDecode
            | Self::TextDecodeHttp
            | Self::TextDecodeHtml
            | Self::TextToUtf8
            | Self::TextSlice => BuiltinModule::StdText,
            Self::ArrayEmpty
            | Self::ArrayLen
            | Self::ArrayIsEmpty
            | Self::ArrayContains
            | Self::ArrayGet
            | Self::ArrayPush
            | Self::ArraySet
            | Self::ArraySlice
            | Self::ArrayReverse
            | Self::ArrayConcat => BuiltinModule::StdArray,
            Self::MapEmpty
            | Self::MapLen
            | Self::MapKeys
            | Self::MapValues
            | Self::MapEntries
            | Self::MapIsEmpty
            | Self::MapGet
            | Self::MapContainsKey
            | Self::MapInsert
            | Self::MapRemove => BuiltinModule::StdMap,
            Self::FsOpen
            | Self::FsRead
            | Self::FsReadChunk
            | Self::FsCloseRead
            | Self::FsWriteAtomic => BuiltinModule::StdFs,
            Self::EnvGet | Self::EnvArgs => BuiltinModule::StdEnv,
            Self::PathNormalize
            | Self::PathJoin
            | Self::PathParent
            | Self::PathFileName
            | Self::PathExtension
            | Self::PathStem
            | Self::PathIsAbsolute => BuiltinModule::StdPath,
            Self::TaskJoin2 | Self::TaskTryJoin2 | Self::TaskTimeout => BuiltinModule::StdTask,
            Self::TestAssertEqInt | Self::TestAssertBool => BuiltinModule::StdTest,
            Self::HttpGet
            | Self::HttpPost
            | Self::HttpRequest
            | Self::HttpSessionPost
            | Self::HttpSessionRequest
            | Self::HttpSessionRequestStream
            | Self::HttpResponseStatus
            | Self::HttpResponseUrl
            | Self::HttpStreamUrl
            | Self::HttpResolveUrl
            | Self::HttpFormEncode
            | Self::HttpWithQuery
            | Self::HttpCookieSnapshot
            | Self::HttpRestoreCookies
            | Self::HttpDefaults
            | Self::HttpOptions
            | Self::HttpHeader
            | Self::HttpWithHeader
            | Self::HttpSessionOptions
            | Self::HttpWithRedirectOrigin
            | Self::HttpBodyBytes
            | Self::HttpBodyText
            | Self::HttpClose
            | Self::HttpResponseHeaderValues
            | Self::HttpSessionCreate
            | Self::HttpSessionGet
            | Self::HttpSessionStream
            | Self::HttpSessionClose
            | Self::HttpStreamNext
            | Self::HttpStreamStatus
            | Self::HttpStreamHeaderValues
            | Self::HttpStreamClose => BuiltinModule::StdHttp,
            Self::HttpServerDefaults
            | Self::HttpServerOptions
            | Self::HttpServerRoute
            | Self::HttpServerHeader
            | Self::HttpServerResponse
            | Self::HttpServerMethod
            | Self::HttpServerPath
            | Self::HttpServerQuery
            | Self::HttpServerHeaders
            | Self::HttpServerBody
            | Self::HttpServerHeaderName
            | Self::HttpServerHeaderValue
            | Self::HttpServerHeaderValues
            | Self::HttpServerStart
            | Self::HttpServerRun
            | Self::HttpServerStop => BuiltinModule::StdHttpServer,
            Self::SqliteOpenReadOnly
            | Self::SqliteOpenReadWrite
            | Self::SqliteQuery
            | Self::SqliteQueryInt
            | Self::SqliteQueryInt2
            | Self::SqliteExecute
            | Self::SqliteClose
            | Self::SqlitePrepare
            | Self::SqliteBegin
            | Self::SqliteCommit
            | Self::SqliteRollback
            | Self::SqliteStatementQuery
            | Self::SqliteStatementQueryInt2
            | Self::SqliteStatementExecute
            | Self::SqliteCloseStatement => BuiltinModule::StdSqlite,
            Self::SqlValueNull
            | Self::SqlValueInt
            | Self::SqlValueFloat
            | Self::SqlValueText
            | Self::SqlValueBlob
            | Self::SqlValueBool
            | Self::SqlValueAsInt
            | Self::SqlValueAsFloat
            | Self::SqlValueAsText
            | Self::SqlValueAsBlob
            | Self::SqlValueAsBool
            | Self::SqlValueAsOptionalInt
            | Self::SqlValueAsOptionalFloat
            | Self::SqlValueAsOptionalText
            | Self::SqlValueAsOptionalBlob
            | Self::SqlValueAsOptionalBool
            | Self::SqlValueIsNull
            | Self::SqlKindNull
            | Self::SqlKindInt
            | Self::SqlKindFloat
            | Self::SqlKindText
            | Self::SqlKindBlob
            | Self::SqlKindBool
            | Self::SqlKindNullable
            | Self::SqlValidateRow => BuiltinModule::StdSql,
            Self::CompressGzip
            | Self::DecompressGzip
            | Self::CompressZlib
            | Self::DecompressZlib => BuiltinModule::StdCompress,
        }
    }

    pub const fn is_sql_value_codec(self) -> bool {
        matches!(
            self,
            Self::SqlValueNull
                | Self::SqlValueInt
                | Self::SqlValueFloat
                | Self::SqlValueText
                | Self::SqlValueBlob
                | Self::SqlValueBool
                | Self::SqlValueAsInt
                | Self::SqlValueAsFloat
                | Self::SqlValueAsText
                | Self::SqlValueAsBlob
                | Self::SqlValueAsBool
                | Self::SqlValueAsOptionalInt
                | Self::SqlValueAsOptionalFloat
                | Self::SqlValueAsOptionalText
                | Self::SqlValueAsOptionalBlob
                | Self::SqlValueAsOptionalBool
                | Self::SqlValueIsNull
        )
    }

    pub const fn parameter_types(self) -> &'static [Type] {
        match self {
            Self::ConsolePrintInt => &[Type::Int],
            Self::ConsolePrintString => &[Type::String],
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv => &[Type::Int, Type::Int],
            Self::NumericToI32 => &[Type::Int],
            Self::TimeMonotonicMs | Self::TimeUnixMs => &[],
            Self::TimeSleep => &[Type::Int],
            Self::ProcessCall => &[
                Type::String,
                Type::String,
                Type::String,
                Type::String,
                Type::Int,
            ],
            Self::RandomSecureBytes => &[Type::Int],
            Self::JsonParse
            | Self::JsonDecode
            | Self::JsonDecodeServiceRequest
            | Self::JsonDecodeServiceResponse => &[Type::String],
            // `encode`'s real parameter type is inferred from its value or
            // supplied as a type argument by the checker.
            Self::JsonEncode | Self::JsonEncodeService => &[Type::Error],
            Self::JsonNull | Self::JsonArray | Self::JsonObject => &[],
            Self::JsonBoolValue => &[Type::Bool],
            Self::JsonIntValue => &[Type::Int],
            Self::JsonFloatValue => &[Type::Float],
            Self::JsonStringValue => &[Type::String],
            Self::JsonArrayAppend => &[Type::JsonValue, Type::JsonValue],
            Self::JsonObjectSet => &[Type::JsonValue, Type::String, Type::JsonValue],
            Self::TomlParse => &[Type::String],
            Self::TomlGetString | Self::TomlGetInt | Self::TomlGetBool => {
                &[Type::TomlDocument, Type::String]
            }
            Self::TomlApplySchema => &[Type::TomlDocument, Type::String],
            Self::HtmlParse => &[Type::String],
            Self::HtmlSelect => &[Type::HtmlDocument, Type::String],
            Self::HtmlText => &[Type::HtmlNode],
            Self::HtmlAttribute => &[Type::HtmlNode, Type::String],
            Self::RegexCompile => &[Type::String],
            Self::RegexIsMatch | Self::RegexFind => &[Type::RegexPattern, Type::String],
            Self::RegexReplaceAll => &[Type::RegexPattern, Type::String, Type::String],
            Self::JsonStringify
            | Self::JsonAsString
            | Self::JsonAsInt
            | Self::JsonAsBool
            | Self::JsonAsFloat
            | Self::JsonIsNull
            | Self::JsonArrayLen
            | Self::JsonObjectLen
            | Self::JsonObjectKeys => &[Type::JsonValue],
            Self::JsonField => &[Type::JsonValue, Type::String],
            Self::JsonHasField => &[Type::JsonValue, Type::String],
            Self::JsonArrayGet => &[Type::JsonValue, Type::Int],
            Self::TextCharCount => &[Type::String],
            Self::TextFromUtf8 => &[Type::Bytes],
            Self::TextDecode => &[Type::Bytes, Type::String],
            Self::TextDecodeHttp | Self::TextDecodeHtml => &[Type::Bytes, Type::StringArray],
            Self::TextToUtf8 => &[Type::String],
            Self::TextSlice => &[Type::String, Type::Int, Type::Int],
            Self::ArrayEmpty
            | Self::ArrayLen
            | Self::ArrayIsEmpty
            | Self::ArrayContains
            | Self::ArrayGet
            | Self::ArrayPush
            | Self::ArraySet
            | Self::ArraySlice
            | Self::ArrayReverse
            | Self::ArrayConcat
            | Self::MapEmpty
            | Self::MapLen
            | Self::MapKeys
            | Self::MapValues
            | Self::MapEntries
            | Self::MapIsEmpty
            | Self::MapGet
            | Self::MapContainsKey
            | Self::MapInsert
            | Self::MapRemove => &[],
            Self::FsOpen => &[Type::String],
            Self::FsRead => &[Type::String, Type::Int],
            Self::FsReadChunk => &[Type::ReadFile, Type::Int],
            Self::FsCloseRead => &[Type::ReadFile],
            Self::FsWriteAtomic => &[Type::String, Type::Bytes],
            Self::EnvGet => &[Type::String],
            Self::EnvArgs => &[],
            Self::PathNormalize
            | Self::PathParent
            | Self::PathFileName
            | Self::PathExtension
            | Self::PathStem
            | Self::PathIsAbsolute => &[Type::String],
            Self::PathJoin => &[Type::String, Type::String],
            Self::TaskJoin2 | Self::TaskTryJoin2 | Self::TaskTimeout => &[],
            Self::TestAssertEqInt => &[Type::Int, Type::Int],
            Self::TestAssertBool => &[Type::Bool],
            Self::HttpGet => &[Type::String, Type::RequestOptions],
            Self::HttpPost => &[Type::String, Type::Bytes, Type::RequestOptions],
            Self::HttpRequest => &[
                Type::HttpMethod,
                Type::String,
                Type::Bytes,
                Type::RequestOptions,
            ],
            Self::HttpSessionPost => &[
                Type::HttpSession,
                Type::String,
                Type::Bytes,
                Type::RequestOptions,
            ],
            Self::HttpSessionRequest | Self::HttpSessionRequestStream => &[
                Type::HttpSession,
                Type::HttpMethod,
                Type::String,
                Type::Bytes,
                Type::RequestOptions,
            ],
            Self::HttpResponseStatus | Self::HttpResponseUrl => &[Type::Response],
            Self::HttpStreamUrl => &[Type::ResponseStream],
            Self::HttpResolveUrl => &[Type::String, Type::String],
            Self::HttpFormEncode => &[Type::StringPairs],
            Self::HttpWithQuery => &[Type::String, Type::StringPairs],
            Self::HttpCookieSnapshot => &[Type::HttpSession],
            Self::HttpRestoreCookies => &[Type::HttpSession, Type::Bytes],
            Self::HttpDefaults => &[],
            Self::HttpOptions => &[Type::Int, Type::Int, Type::Int],
            Self::HttpHeader => &[Type::String, Type::String],
            Self::HttpWithHeader => &[Type::RequestOptions, Type::Header],
            Self::HttpSessionOptions => &[Type::Int, Type::Int, Type::Int, Type::Bool],
            Self::HttpWithRedirectOrigin => &[Type::SessionOptions, Type::String],
            Self::HttpBodyBytes | Self::HttpBodyText => &[Type::Response, Type::Int],
            Self::HttpClose => &[Type::Response],
            Self::HttpResponseHeaderValues => &[Type::Response, Type::String],
            Self::HttpSessionCreate => &[Type::SessionOptions],
            Self::HttpSessionGet => &[Type::HttpSession, Type::String, Type::RequestOptions],
            Self::HttpSessionStream => &[Type::HttpSession, Type::String, Type::RequestOptions],
            Self::HttpSessionClose => &[Type::HttpSession],
            Self::HttpStreamNext => &[Type::ResponseStream, Type::Int],
            Self::HttpStreamStatus => &[Type::ResponseStream],
            Self::HttpStreamHeaderValues => &[Type::ResponseStream, Type::String],
            Self::HttpStreamClose => &[Type::ResponseStream],
            Self::HttpServerDefaults => &[Type::Int],
            Self::HttpServerOptions => &[
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
            ],
            Self::HttpServerRoute => &[Type::ServerMethod, Type::String, Type::Int],
            Self::HttpServerHeader => &[Type::String, Type::String],
            Self::HttpServerResponse => &[Type::Int, Type::ServerHeaderArray, Type::Bytes],
            Self::HttpServerMethod => &[Type::ServerRequest],
            Self::HttpServerPath | Self::HttpServerQuery => &[Type::ServerRequest],
            Self::HttpServerHeaders => &[Type::ServerRequest],
            Self::HttpServerBody => &[Type::ServerRequest],
            Self::HttpServerHeaderName | Self::HttpServerHeaderValue => &[Type::ServerHeader],
            Self::HttpServerHeaderValues => &[Type::ServerRequest, Type::String],
            Self::HttpServerStart => &[Type::ServerOptions, Type::ServerRouteArray],
            Self::HttpServerRun => &[Type::Server, Type::Error],
            Self::HttpServerStop => &[Type::Server],
            Self::SqliteOpenReadOnly | Self::SqliteOpenReadWrite => &[Type::String],
            Self::SqliteQuery | Self::SqliteQueryInt | Self::SqliteExecute => {
                &[Type::SqliteConnection, Type::String, Type::SqlValueArray]
            }
            Self::SqliteQueryInt2 => &[Type::SqliteConnection, Type::String, Type::Int, Type::Int],
            Self::SqliteClose => &[Type::SqliteConnection],
            Self::SqlitePrepare => &[Type::SqliteConnection, Type::String],
            Self::SqliteBegin => &[Type::SqliteConnection],
            Self::SqliteCommit | Self::SqliteRollback => &[Type::SqliteTransaction],
            Self::SqliteStatementQuery | Self::SqliteStatementExecute => {
                &[Type::SqliteStatement, Type::SqlValueArray]
            }
            Self::SqliteStatementQueryInt2 => &[Type::SqliteStatement, Type::Int, Type::Int],
            Self::SqliteCloseStatement => &[Type::SqliteStatement],
            Self::SqlValueNull => &[],
            Self::SqlValueInt => &[Type::Int],
            Self::SqlValueFloat => &[Type::Float],
            Self::SqlValueText => &[Type::String],
            Self::SqlValueBlob => &[Type::Bytes],
            Self::SqlValueBool => &[Type::Bool],
            Self::SqlValueAsInt
            | Self::SqlValueAsFloat
            | Self::SqlValueAsText
            | Self::SqlValueAsBlob
            | Self::SqlValueAsBool
            | Self::SqlValueAsOptionalInt
            | Self::SqlValueAsOptionalFloat
            | Self::SqlValueAsOptionalText
            | Self::SqlValueAsOptionalBlob
            | Self::SqlValueAsOptionalBool
            | Self::SqlValueIsNull => &[Type::SqlValue],
            Self::SqlKindNull
            | Self::SqlKindInt
            | Self::SqlKindFloat
            | Self::SqlKindText
            | Self::SqlKindBlob
            | Self::SqlKindBool => &[],
            Self::SqlKindNullable => &[Type::SqlKind],
            Self::SqlValidateRow => &[Type::SqlValueArray, Type::SqlKindArray],
            Self::CompressGzip
            | Self::DecompressGzip
            | Self::CompressZlib
            | Self::DecompressZlib => &[Type::Bytes, Type::Int],
        }
    }

    pub const fn return_type(self) -> Type {
        match self {
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv => Type::IntNumericResult,
            Self::NumericToI32 => Type::I32NumericResult,
            Self::TimeMonotonicMs | Self::TimeUnixMs => Type::Int,
            Self::ProcessCall => Type::ProcessCallTask,
            Self::RandomSecureBytes => Type::BytesRandomResult,
            Self::JsonParse | Self::JsonField | Self::JsonArrayGet => Type::JsonValueResult,
            Self::JsonNull
            | Self::JsonBoolValue
            | Self::JsonIntValue
            | Self::JsonFloatValue
            | Self::JsonStringValue
            | Self::JsonArray
            | Self::JsonObject
            | Self::JsonArrayAppend
            | Self::JsonObjectSet => Type::JsonValueResult,
            Self::TomlParse => Type::TomlDocumentResult,
            Self::TomlGetString => Type::TomlStringResult,
            Self::TomlGetInt => Type::TomlIntResult,
            Self::TomlGetBool => Type::TomlBoolResult,
            Self::TomlApplySchema => Type::TomlSchemaResult,
            Self::HtmlParse => Type::HtmlDocumentResult,
            Self::HtmlSelect => Type::HtmlNodeArrayResult,
            Self::HtmlText => Type::HtmlStringResult,
            Self::HtmlAttribute => Type::OptionString,
            Self::RegexCompile => Type::RegexPatternResult,
            Self::RegexIsMatch => Type::RegexBoolResult,
            Self::RegexFind => Type::RegexFindResult,
            Self::RegexReplaceAll => Type::RegexStringResult,
            Self::JsonHasField => Type::BoolJsonResult,
            Self::JsonObjectKeys => Type::StringArrayJsonResult,
            Self::JsonEncode
            | Self::JsonEncodeService
            | Self::JsonStringify
            | Self::JsonAsString => Type::StringJsonResult,
            Self::JsonAsInt | Self::JsonArrayLen | Self::JsonObjectLen => Type::IntJsonResult,
            Self::JsonAsBool => Type::BoolJsonResult,
            Self::JsonAsFloat => Type::FloatJsonResult,
            Self::JsonIsNull => Type::Bool,
            Self::TextFromUtf8 | Self::TextSlice => Type::StringTextResult,
            Self::TextDecode | Self::TextDecodeHttp | Self::TextDecodeHtml => {
                Type::StringCharsetResult
            }
            Self::TextCharCount => Type::Int,
            Self::TextToUtf8 => Type::Bytes,
            Self::ArrayEmpty
            | Self::ArrayLen
            | Self::ArrayIsEmpty
            | Self::ArrayContains
            | Self::ArrayGet
            | Self::ArrayPush
            | Self::ArraySet
            | Self::ArraySlice
            | Self::ArrayReverse
            | Self::ArrayConcat
            | Self::MapEmpty
            | Self::MapLen
            | Self::MapKeys
            | Self::MapValues
            | Self::MapEntries
            | Self::MapIsEmpty
            | Self::MapGet
            | Self::MapContainsKey
            | Self::MapInsert
            | Self::MapRemove => Type::Error,
            Self::JsonDecode | Self::JsonDecodeServiceRequest | Self::JsonDecodeServiceResponse => {
                Type::Error
            }
            Self::FsOpen => Type::ReadFileResult,
            Self::FsRead => Type::BytesFsResult,
            Self::FsReadChunk => Type::BytesFsResult,
            Self::FsCloseRead => Type::Unit,
            Self::FsWriteAtomic => Type::UnitFsResult,
            Self::EnvGet => Type::EnvGetResult,
            Self::EnvArgs => Type::StringArray,
            Self::PathNormalize | Self::PathJoin => Type::PathStringResult,
            Self::PathParent | Self::PathFileName | Self::PathExtension | Self::PathStem => {
                Type::PathOptionStringResult
            }
            Self::PathIsAbsolute => Type::PathBoolResult,
            Self::TaskJoin2 | Self::TaskTryJoin2 | Self::TaskTimeout | Self::TimeSleep => {
                Type::Error
            }
            Self::ConsolePrintInt
            | Self::ConsolePrintString
            | Self::TestAssertEqInt
            | Self::TestAssertBool => Type::Unit,
            Self::HttpGet
            | Self::HttpPost
            | Self::HttpRequest
            | Self::HttpSessionPost
            | Self::HttpSessionRequest
            | Self::HttpSessionRequestStream
            | Self::HttpBodyBytes
            | Self::HttpBodyText => Type::Error,
            Self::HttpResponseStatus => Type::Int,
            Self::HttpResponseUrl | Self::HttpStreamUrl => Type::String,
            Self::HttpResolveUrl | Self::HttpWithQuery => Type::StringHttpResult,
            Self::HttpFormEncode | Self::HttpCookieSnapshot => Type::BytesHttpResult,
            Self::HttpRestoreCookies => Type::UnitHttpResult,
            Self::HttpResponseHeaderValues => Type::StringArray,
            Self::HttpSessionCreate => Type::HttpSessionResult,
            Self::HttpSessionGet | Self::HttpSessionStream | Self::HttpStreamNext => Type::Error,
            Self::HttpDefaults | Self::HttpOptions | Self::HttpWithHeader => Type::RequestOptions,
            Self::HttpHeader => Type::Header,
            Self::HttpSessionOptions | Self::HttpWithRedirectOrigin => Type::SessionOptionsResult,
            Self::HttpClose => Type::Unit,
            Self::HttpSessionClose => Type::Unit,
            Self::HttpStreamStatus => Type::Int,
            Self::HttpStreamHeaderValues => Type::StringArray,
            Self::HttpStreamClose => Type::Unit,
            Self::HttpServerDefaults | Self::HttpServerOptions => Type::ServerOptionsResult,
            Self::HttpServerRoute => Type::ServerRouteResult,
            Self::HttpServerHeader => Type::ServerHeaderResult,
            Self::HttpServerResponse => Type::ServerResponseResult,
            Self::HttpServerMethod => Type::ServerMethod,
            Self::HttpServerPath | Self::HttpServerQuery => Type::String,
            Self::HttpServerHeaders => Type::ServerHeaderArray,
            Self::HttpServerBody => Type::Bytes,
            Self::HttpServerHeaderName | Self::HttpServerHeaderValue => Type::String,
            Self::HttpServerHeaderValues => Type::StringArray,
            Self::HttpServerStart | Self::HttpServerRun | Self::HttpServerStop => Type::Error,
            Self::SqliteOpenReadOnly | Self::SqliteOpenReadWrite => Type::SqliteConnectionDbResult,
            Self::SqliteQuery => Type::SqliteRowsDbResult,
            Self::SqliteQueryInt => Type::SqliteIntDbResult,
            Self::SqliteQueryInt2 => Type::SqliteIntDbResult,
            Self::SqliteExecute => Type::SqliteIntDbResult,
            Self::SqliteClose => Type::SqliteUnitDbResult,
            Self::SqlitePrepare => Type::SqliteStatementDbResult,
            Self::SqliteBegin => Type::SqliteTransactionDbResult,
            Self::SqliteCommit | Self::SqliteRollback => Type::SqliteUnitDbResult,
            Self::SqliteStatementQuery => Type::SqliteRowsDbResult,
            Self::SqliteStatementQueryInt2 => Type::SqliteIntDbResult,
            Self::SqliteStatementExecute => Type::SqliteIntDbResult,
            Self::SqliteCloseStatement => Type::SqliteUnitDbResult,
            Self::SqlValueNull
            | Self::SqlValueInt
            | Self::SqlValueFloat
            | Self::SqlValueText
            | Self::SqlValueBlob
            | Self::SqlValueBool => Type::SqlValue,
            Self::SqlValueAsInt => Type::SqliteIntDbResult,
            Self::SqlValueAsFloat => Type::SqliteFloatDbResult,
            Self::SqlValueAsText => Type::SqliteStringDbResult,
            Self::SqlValueAsBlob => Type::SqliteBytesDbResult,
            Self::SqlValueAsBool => Type::SqliteBoolDbResult,
            Self::SqlValueAsOptionalInt => Type::SqliteOptionalIntDbResult,
            Self::SqlValueAsOptionalFloat => Type::SqliteOptionalFloatDbResult,
            Self::SqlValueAsOptionalText => Type::SqliteOptionalStringDbResult,
            Self::SqlValueAsOptionalBlob => Type::SqliteOptionalBytesDbResult,
            Self::SqlValueAsOptionalBool => Type::SqliteOptionalBoolDbResult,
            Self::SqlValueIsNull => Type::Bool,
            Self::SqlKindNull
            | Self::SqlKindInt
            | Self::SqlKindFloat
            | Self::SqlKindText
            | Self::SqlKindBlob
            | Self::SqlKindBool
            | Self::SqlKindNullable => Type::SqlKind,
            Self::SqlValidateRow => Type::SqliteUnitDbResult,
            Self::CompressGzip
            | Self::DecompressGzip
            | Self::CompressZlib
            | Self::DecompressZlib => Type::BytesCompressResult,
        }
    }

    pub const fn effects(self) -> &'static [Effect] {
        match self {
            Self::ConsolePrintInt => &[Effect::Console],
            Self::ConsolePrintString => &[Effect::Console],
            Self::NumericCheckedAdd
            | Self::NumericCheckedSub
            | Self::NumericCheckedMul
            | Self::NumericCheckedDiv
            | Self::NumericToI32
            | Self::TextCharCount
            | Self::TextFromUtf8
            | Self::TextDecode
            | Self::TextDecodeHttp
            | Self::TextDecodeHtml
            | Self::TextToUtf8
            | Self::TextSlice
            | Self::ArrayEmpty
            | Self::ArrayLen
            | Self::ArrayIsEmpty
            | Self::ArrayContains
            | Self::ArrayGet
            | Self::ArrayPush
            | Self::ArraySet
            | Self::ArraySlice
            | Self::ArrayReverse
            | Self::ArrayConcat
            | Self::MapEmpty
            | Self::MapLen
            | Self::MapKeys
            | Self::MapValues
            | Self::MapEntries
            | Self::MapIsEmpty
            | Self::MapGet
            | Self::MapContainsKey
            | Self::MapInsert
            | Self::MapRemove
            | Self::PathNormalize
            | Self::PathJoin
            | Self::PathParent
            | Self::PathFileName
            | Self::PathExtension
            | Self::PathStem
            | Self::PathIsAbsolute
            | Self::HttpOptions
            | Self::HttpHeader
            | Self::HttpWithHeader
            | Self::HttpSessionOptions
            | Self::HttpWithRedirectOrigin
            | Self::HttpResponseHeaderValues
            | Self::HttpResponseStatus
            | Self::HttpResponseUrl
            | Self::HttpStreamUrl
            | Self::HttpResolveUrl
            | Self::HttpFormEncode
            | Self::HttpWithQuery
            | Self::HttpStreamStatus
            | Self::HttpStreamHeaderValues
            | Self::TestAssertEqInt
            | Self::TestAssertBool => &[],
            Self::TimeMonotonicMs | Self::TimeUnixMs => &[Effect::Clock],
            Self::TimeSleep => &[Effect::Clock, Effect::Task],
            Self::ProcessCall => &[Effect::Process, Effect::Task],
            Self::RandomSecureBytes => &[Effect::Random],
            Self::JsonParse
            | Self::JsonDecode
            | Self::JsonEncode
            | Self::JsonEncodeService
            | Self::JsonDecodeServiceRequest
            | Self::JsonDecodeServiceResponse
            | Self::JsonStringify
            | Self::JsonField
            | Self::JsonHasField
            | Self::JsonArrayLen
            | Self::JsonObjectLen
            | Self::JsonObjectKeys
            | Self::JsonArrayGet
            | Self::JsonAsString
            | Self::JsonAsInt
            | Self::JsonAsBool
            | Self::JsonAsFloat
            | Self::JsonIsNull
            | Self::JsonNull
            | Self::JsonBoolValue
            | Self::JsonIntValue
            | Self::JsonFloatValue
            | Self::JsonStringValue
            | Self::JsonArray
            | Self::JsonObject
            | Self::JsonArrayAppend
            | Self::JsonObjectSet
            | Self::TomlParse
            | Self::TomlGetString
            | Self::TomlGetInt
            | Self::TomlGetBool
            | Self::TomlApplySchema
            | Self::HtmlParse
            | Self::HtmlSelect
            | Self::HtmlText
            | Self::HtmlAttribute
            | Self::RegexCompile
            | Self::RegexIsMatch
            | Self::RegexFind
            | Self::RegexReplaceAll => &[],
            Self::FsOpen | Self::FsRead | Self::FsReadChunk | Self::FsCloseRead => {
                &[Effect::FileRead]
            }
            Self::FsWriteAtomic => &[Effect::FileWrite],
            Self::EnvGet | Self::EnvArgs => &[Effect::Env],
            Self::TaskJoin2 | Self::TaskTryJoin2 | Self::TaskTimeout => &[Effect::Task],
            Self::HttpGet
            | Self::HttpPost
            | Self::HttpRequest
            | Self::HttpSessionPost
            | Self::HttpSessionRequest
            | Self::HttpSessionRequestStream
            | Self::HttpBodyBytes
            | Self::HttpBodyText => &[Effect::Network, Effect::Task],
            Self::HttpSessionGet | Self::HttpSessionStream | Self::HttpStreamNext => {
                &[Effect::Network, Effect::Task]
            }
            Self::HttpDefaults => &[],
            Self::HttpClose
            | Self::HttpCookieSnapshot
            | Self::HttpRestoreCookies
            | Self::HttpSessionCreate
            | Self::HttpSessionClose
            | Self::HttpStreamClose => &[Effect::Network],
            Self::HttpServerDefaults
            | Self::HttpServerOptions
            | Self::HttpServerRoute
            | Self::HttpServerHeader
            | Self::HttpServerResponse
            | Self::HttpServerMethod
            | Self::HttpServerPath
            | Self::HttpServerQuery
            | Self::HttpServerHeaders
            | Self::HttpServerBody
            | Self::HttpServerHeaderName
            | Self::HttpServerHeaderValue
            | Self::HttpServerHeaderValues => &[],
            Self::HttpServerStart | Self::HttpServerRun | Self::HttpServerStop => {
                &[Effect::Network, Effect::Task]
            }
            Self::SqliteOpenReadOnly
            | Self::SqliteQuery
            | Self::SqliteQueryInt
            | Self::SqliteQueryInt2
            | Self::SqlitePrepare
            | Self::SqliteStatementQuery
            | Self::SqliteStatementQueryInt2 => EFFECTS_SQLITE_READ,
            Self::SqliteOpenReadWrite
            | Self::SqliteExecute
            | Self::SqliteStatementExecute
            | Self::SqliteBegin
            | Self::SqliteCommit
            | Self::SqliteRollback => EFFECTS_SQLITE_WRITE,
            Self::SqliteClose | Self::SqliteCloseStatement => EFFECTS_SQLITE_CLOSE,
            Self::SqlValueNull
            | Self::SqlValueInt
            | Self::SqlValueFloat
            | Self::SqlValueText
            | Self::SqlValueBlob
            | Self::SqlValueBool
            | Self::SqlValueAsInt
            | Self::SqlValueAsFloat
            | Self::SqlValueAsText
            | Self::SqlValueAsBlob
            | Self::SqlValueAsBool
            | Self::SqlValueAsOptionalInt
            | Self::SqlValueAsOptionalFloat
            | Self::SqlValueAsOptionalText
            | Self::SqlValueAsOptionalBlob
            | Self::SqlValueAsOptionalBool
            | Self::SqlValueIsNull
            | Self::SqlKindNull
            | Self::SqlKindInt
            | Self::SqlKindFloat
            | Self::SqlKindText
            | Self::SqlKindBlob
            | Self::SqlKindBool
            | Self::SqlKindNullable
            | Self::SqlValidateRow
            | Self::CompressGzip
            | Self::DecompressGzip
            | Self::CompressZlib
            | Self::DecompressZlib => &[],
        }
    }

    /// Ownership mode for one parameter at the trusted builtin boundary.
    ///
    /// User-defined functions consume resource parameters; only these checked
    /// std signatures may borrow a resource for the duration of a call.
    pub const fn parameter_modes(self) -> &'static [ParameterMode] {
        match self {
            Self::FsReadChunk => &[ParameterMode::Borrow, ParameterMode::Value],
            Self::FsCloseRead => &[ParameterMode::Consume],
            Self::HttpBodyBytes | Self::HttpBodyText => {
                &[ParameterMode::Consume, ParameterMode::Value]
            }
            Self::HttpClose => &[ParameterMode::Consume],
            Self::HttpSessionCreate => &[ParameterMode::Value],
            Self::HttpSessionGet => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::HttpSessionStream => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::HttpSessionPost => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::HttpSessionRequest | Self::HttpSessionRequestStream => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::HttpResponseStatus
            | Self::HttpResponseUrl
            | Self::HttpStreamUrl
            | Self::HttpCookieSnapshot => &[ParameterMode::Borrow],
            Self::HttpRestoreCookies => &[ParameterMode::Borrow, ParameterMode::Value],
            Self::HttpSessionClose => &[ParameterMode::Consume],
            Self::HttpResponseHeaderValues => &[ParameterMode::Borrow, ParameterMode::Value],
            Self::HttpStreamNext => &[ParameterMode::Borrow, ParameterMode::Value],
            Self::HttpStreamStatus => &[ParameterMode::Borrow],
            Self::HttpStreamHeaderValues => &[ParameterMode::Borrow, ParameterMode::Value],
            Self::HttpStreamClose => &[ParameterMode::Consume],
            Self::HttpServerRun | Self::HttpServerStop => &[ParameterMode::Consume],
            Self::SqliteQuery | Self::SqliteQueryInt | Self::SqliteExecute => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::SqliteQueryInt2 => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::SqliteClose => &[ParameterMode::Consume],
            Self::SqlitePrepare => &[ParameterMode::Borrow, ParameterMode::Value],
            Self::SqliteBegin => &[ParameterMode::Borrow],
            Self::SqliteCommit | Self::SqliteRollback => &[ParameterMode::Consume],
            Self::SqliteStatementQuery | Self::SqliteStatementExecute => {
                &[ParameterMode::Borrow, ParameterMode::Value]
            }
            Self::SqliteStatementQueryInt2 => &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value,
            ],
            Self::SqliteCloseStatement => &[ParameterMode::Consume],
            _ => &[],
        }
    }

    pub fn from_member(module: BuiltinModule, name: &str) -> Option<Self> {
        match (module, name) {
            (BuiltinModule::StdIo, "print_int") => Some(Self::ConsolePrintInt),
            (BuiltinModule::StdIo, "print") => Some(Self::ConsolePrintString),
            (BuiltinModule::StdNum, "checked_add") => Some(Self::NumericCheckedAdd),
            (BuiltinModule::StdNum, "checked_sub") => Some(Self::NumericCheckedSub),
            (BuiltinModule::StdNum, "checked_mul") => Some(Self::NumericCheckedMul),
            (BuiltinModule::StdNum, "checked_div") => Some(Self::NumericCheckedDiv),
            (BuiltinModule::StdNum, "to_i32") => Some(Self::NumericToI32),
            (BuiltinModule::StdTime, "monotonic_ms") => Some(Self::TimeMonotonicMs),
            (BuiltinModule::StdTime, "unix_ms") => Some(Self::TimeUnixMs),
            (BuiltinModule::StdTime, "sleep") => Some(Self::TimeSleep),
            (BuiltinModule::StdProcess, "call") => Some(Self::ProcessCall),
            (BuiltinModule::StdRandom, "secure_bytes") => Some(Self::RandomSecureBytes),
            (BuiltinModule::StdJson, "parse") => Some(Self::JsonParse),
            (BuiltinModule::StdJson, "decode") => Some(Self::JsonDecode),
            (BuiltinModule::StdJson, "encode") => Some(Self::JsonEncode),
            (BuiltinModule::StdJson, "encode_service") => Some(Self::JsonEncodeService),
            (BuiltinModule::StdJson, "decode_service_request") => {
                Some(Self::JsonDecodeServiceRequest)
            }
            (BuiltinModule::StdJson, "decode_service_response") => {
                Some(Self::JsonDecodeServiceResponse)
            }
            (BuiltinModule::StdJson, "stringify") => Some(Self::JsonStringify),
            (BuiltinModule::StdJson, "field") => Some(Self::JsonField),
            (BuiltinModule::StdJson, "has_field") => Some(Self::JsonHasField),
            (BuiltinModule::StdJson, "array_len") => Some(Self::JsonArrayLen),
            (BuiltinModule::StdJson, "object_len") => Some(Self::JsonObjectLen),
            (BuiltinModule::StdJson, "object_keys") => Some(Self::JsonObjectKeys),
            (BuiltinModule::StdJson, "array_get") => Some(Self::JsonArrayGet),
            (BuiltinModule::StdJson, "as_string") => Some(Self::JsonAsString),
            (BuiltinModule::StdJson, "as_int") => Some(Self::JsonAsInt),
            (BuiltinModule::StdJson, "as_bool") => Some(Self::JsonAsBool),
            (BuiltinModule::StdJson, "as_float") => Some(Self::JsonAsFloat),
            (BuiltinModule::StdJson, "is_null") => Some(Self::JsonIsNull),
            (BuiltinModule::StdJson, "null_value") => Some(Self::JsonNull),
            (BuiltinModule::StdJson, "bool_value") => Some(Self::JsonBoolValue),
            (BuiltinModule::StdJson, "int_value") => Some(Self::JsonIntValue),
            (BuiltinModule::StdJson, "float_value") => Some(Self::JsonFloatValue),
            (BuiltinModule::StdJson, "string_value") => Some(Self::JsonStringValue),
            (BuiltinModule::StdJson, "array") => Some(Self::JsonArray),
            (BuiltinModule::StdJson, "object") => Some(Self::JsonObject),
            (BuiltinModule::StdJson, "array_append") => Some(Self::JsonArrayAppend),
            (BuiltinModule::StdJson, "object_set") => Some(Self::JsonObjectSet),
            (BuiltinModule::StdToml, "parse") => Some(Self::TomlParse),
            (BuiltinModule::StdToml, "get_string") => Some(Self::TomlGetString),
            (BuiltinModule::StdToml, "get_int") => Some(Self::TomlGetInt),
            (BuiltinModule::StdToml, "get_bool") => Some(Self::TomlGetBool),
            (BuiltinModule::StdToml, "apply_schema") => Some(Self::TomlApplySchema),
            (BuiltinModule::StdHtml, "parse") => Some(Self::HtmlParse),
            (BuiltinModule::StdHtml, "select") => Some(Self::HtmlSelect),
            (BuiltinModule::StdHtml, "text") => Some(Self::HtmlText),
            (BuiltinModule::StdHtml, "attribute") => Some(Self::HtmlAttribute),
            (BuiltinModule::StdRegex, "compile") => Some(Self::RegexCompile),
            (BuiltinModule::StdRegex, "is_match") => Some(Self::RegexIsMatch),
            (BuiltinModule::StdRegex, "find") => Some(Self::RegexFind),
            (BuiltinModule::StdRegex, "replace_all") => Some(Self::RegexReplaceAll),
            (BuiltinModule::StdText, "char_count") => Some(Self::TextCharCount),
            (BuiltinModule::StdText, "from_utf8") => Some(Self::TextFromUtf8),
            (BuiltinModule::StdText, "decode") => Some(Self::TextDecode),
            (BuiltinModule::StdText, "decode_http") => Some(Self::TextDecodeHttp),
            (BuiltinModule::StdText, "decode_html") => Some(Self::TextDecodeHtml),
            (BuiltinModule::StdText, "to_utf8") => Some(Self::TextToUtf8),
            (BuiltinModule::StdText, "slice_bytes") => Some(Self::TextSlice),
            (BuiltinModule::StdArray, "empty") => Some(Self::ArrayEmpty),
            (BuiltinModule::StdArray, "len") => Some(Self::ArrayLen),
            (BuiltinModule::StdArray, "is_empty") => Some(Self::ArrayIsEmpty),
            (BuiltinModule::StdArray, "contains") => Some(Self::ArrayContains),
            (BuiltinModule::StdArray, "get") => Some(Self::ArrayGet),
            (BuiltinModule::StdArray, "push") => Some(Self::ArrayPush),
            (BuiltinModule::StdArray, "set") => Some(Self::ArraySet),
            (BuiltinModule::StdArray, "slice") => Some(Self::ArraySlice),
            (BuiltinModule::StdArray, "reverse") => Some(Self::ArrayReverse),
            (BuiltinModule::StdArray, "concat") => Some(Self::ArrayConcat),
            (BuiltinModule::StdMap, "empty") => Some(Self::MapEmpty),
            (BuiltinModule::StdMap, "len") => Some(Self::MapLen),
            (BuiltinModule::StdMap, "keys") => Some(Self::MapKeys),
            (BuiltinModule::StdMap, "values") => Some(Self::MapValues),
            (BuiltinModule::StdMap, "entries") => Some(Self::MapEntries),
            (BuiltinModule::StdMap, "is_empty") => Some(Self::MapIsEmpty),
            (BuiltinModule::StdMap, "get") => Some(Self::MapGet),
            (BuiltinModule::StdMap, "contains_key") => Some(Self::MapContainsKey),
            (BuiltinModule::StdMap, "insert") => Some(Self::MapInsert),
            (BuiltinModule::StdMap, "remove") => Some(Self::MapRemove),
            (BuiltinModule::StdFs, "open") => Some(Self::FsOpen),
            (BuiltinModule::StdFs, "read") => Some(Self::FsRead),
            (BuiltinModule::StdFs, "read_chunk") => Some(Self::FsReadChunk),
            (BuiltinModule::StdFs, "close_read") => Some(Self::FsCloseRead),
            (BuiltinModule::StdFs, "write_atomic") => Some(Self::FsWriteAtomic),
            (BuiltinModule::StdEnv, "get") => Some(Self::EnvGet),
            (BuiltinModule::StdEnv, "args") => Some(Self::EnvArgs),
            (BuiltinModule::StdPath, "normalize") => Some(Self::PathNormalize),
            (BuiltinModule::StdPath, "join") => Some(Self::PathJoin),
            (BuiltinModule::StdPath, "parent") => Some(Self::PathParent),
            (BuiltinModule::StdPath, "file_name") => Some(Self::PathFileName),
            (BuiltinModule::StdPath, "extension") => Some(Self::PathExtension),
            (BuiltinModule::StdPath, "stem") => Some(Self::PathStem),
            (BuiltinModule::StdPath, "is_absolute") => Some(Self::PathIsAbsolute),
            (BuiltinModule::StdTask, "join2") => Some(Self::TaskJoin2),
            (BuiltinModule::StdTask, "try_join2") => Some(Self::TaskTryJoin2),
            (BuiltinModule::StdTask, "timeout") => Some(Self::TaskTimeout),
            (BuiltinModule::StdTest, "assert_eq_int") => Some(Self::TestAssertEqInt),
            (BuiltinModule::StdTest, "assert_bool") => Some(Self::TestAssertBool),
            (BuiltinModule::StdHttp, "get") => Some(Self::HttpGet),
            (BuiltinModule::StdHttp, "post") => Some(Self::HttpPost),
            (BuiltinModule::StdHttp, "request") => Some(Self::HttpRequest),
            (BuiltinModule::StdHttp, "session_post") => Some(Self::HttpSessionPost),
            (BuiltinModule::StdHttp, "session_request") => Some(Self::HttpSessionRequest),
            (BuiltinModule::StdHttp, "session_request_stream") => {
                Some(Self::HttpSessionRequestStream)
            }
            (BuiltinModule::StdHttp, "response_status") => Some(Self::HttpResponseStatus),
            (BuiltinModule::StdHttp, "response_url") => Some(Self::HttpResponseUrl),
            (BuiltinModule::StdHttp, "stream_url") => Some(Self::HttpStreamUrl),
            (BuiltinModule::StdHttp, "resolve_url") => Some(Self::HttpResolveUrl),
            (BuiltinModule::StdHttp, "form_encode") => Some(Self::HttpFormEncode),
            (BuiltinModule::StdHttp, "with_query") => Some(Self::HttpWithQuery),
            (BuiltinModule::StdHttp, "cookie_snapshot") => Some(Self::HttpCookieSnapshot),
            (BuiltinModule::StdHttp, "restore_cookies") => Some(Self::HttpRestoreCookies),
            (BuiltinModule::StdHttp, "defaults") => Some(Self::HttpDefaults),
            (BuiltinModule::StdHttp, "options") => Some(Self::HttpOptions),
            (BuiltinModule::StdHttp, "header") => Some(Self::HttpHeader),
            (BuiltinModule::StdHttp, "with_header") => Some(Self::HttpWithHeader),
            (BuiltinModule::StdHttp, "session_options") => Some(Self::HttpSessionOptions),
            (BuiltinModule::StdHttp, "with_redirect_origin") => Some(Self::HttpWithRedirectOrigin),
            (BuiltinModule::StdHttp, "body_bytes") => Some(Self::HttpBodyBytes),
            (BuiltinModule::StdHttp, "body_text") => Some(Self::HttpBodyText),
            (BuiltinModule::StdHttp, "close") => Some(Self::HttpClose),
            (BuiltinModule::StdHttp, "session") => Some(Self::HttpSessionCreate),
            (BuiltinModule::StdHttp, "session_get") => Some(Self::HttpSessionGet),
            (BuiltinModule::StdHttp, "session_stream") => Some(Self::HttpSessionStream),
            (BuiltinModule::StdHttp, "session_close") => Some(Self::HttpSessionClose),
            (BuiltinModule::StdHttp, "stream_next") => Some(Self::HttpStreamNext),
            (BuiltinModule::StdHttp, "stream_status") => Some(Self::HttpStreamStatus),
            (BuiltinModule::StdHttp, "stream_header_values") => Some(Self::HttpStreamHeaderValues),
            (BuiltinModule::StdHttp, "stream_close") => Some(Self::HttpStreamClose),
            (BuiltinModule::StdHttp, "response_header_values") => {
                Some(Self::HttpResponseHeaderValues)
            }
            (BuiltinModule::StdHttpServer, "defaults") => Some(Self::HttpServerDefaults),
            (BuiltinModule::StdHttpServer, "options") => Some(Self::HttpServerOptions),
            (BuiltinModule::StdHttpServer, "route") => Some(Self::HttpServerRoute),
            (BuiltinModule::StdHttpServer, "header") => Some(Self::HttpServerHeader),
            (BuiltinModule::StdHttpServer, "response") => Some(Self::HttpServerResponse),
            (BuiltinModule::StdHttpServer, "method") => Some(Self::HttpServerMethod),
            (BuiltinModule::StdHttpServer, "path") => Some(Self::HttpServerPath),
            (BuiltinModule::StdHttpServer, "query") => Some(Self::HttpServerQuery),
            (BuiltinModule::StdHttpServer, "headers") => Some(Self::HttpServerHeaders),
            (BuiltinModule::StdHttpServer, "body") => Some(Self::HttpServerBody),
            (BuiltinModule::StdHttpServer, "header_name") => Some(Self::HttpServerHeaderName),
            (BuiltinModule::StdHttpServer, "header_value") => Some(Self::HttpServerHeaderValue),
            (BuiltinModule::StdHttpServer, "header_values") => Some(Self::HttpServerHeaderValues),
            (BuiltinModule::StdHttpServer, "start") => Some(Self::HttpServerStart),
            (BuiltinModule::StdHttpServer, "run") => Some(Self::HttpServerRun),
            (BuiltinModule::StdHttpServer, "stop") => Some(Self::HttpServerStop),
            (BuiltinModule::StdSqlite, "open_readonly") => Some(Self::SqliteOpenReadOnly),
            (BuiltinModule::StdSqlite, "open_readwrite") => Some(Self::SqliteOpenReadWrite),
            (BuiltinModule::StdSqlite, "query") => Some(Self::SqliteQuery),
            (BuiltinModule::StdSqlite, "query_int") => Some(Self::SqliteQueryInt),
            (BuiltinModule::StdSqlite, "query_int2") => Some(Self::SqliteQueryInt2),
            (BuiltinModule::StdSqlite, "execute") => Some(Self::SqliteExecute),
            (BuiltinModule::StdSqlite, "close") => Some(Self::SqliteClose),
            (BuiltinModule::StdSqlite, "prepare") => Some(Self::SqlitePrepare),
            (BuiltinModule::StdSqlite, "begin") => Some(Self::SqliteBegin),
            (BuiltinModule::StdSqlite, "commit") => Some(Self::SqliteCommit),
            (BuiltinModule::StdSqlite, "rollback") => Some(Self::SqliteRollback),
            (BuiltinModule::StdSqlite, "statement_query") => Some(Self::SqliteStatementQuery),
            (BuiltinModule::StdSqlite, "statement_query_int2") => {
                Some(Self::SqliteStatementQueryInt2)
            }
            (BuiltinModule::StdSqlite, "statement_execute") => Some(Self::SqliteStatementExecute),
            (BuiltinModule::StdSqlite, "close_statement") => Some(Self::SqliteCloseStatement),
            (BuiltinModule::StdSqlite, "null_value") => Some(Self::SqlValueNull),
            (BuiltinModule::StdSqlite, "int_value") => Some(Self::SqlValueInt),
            (BuiltinModule::StdSqlite, "float_value") => Some(Self::SqlValueFloat),
            (BuiltinModule::StdSqlite, "text_value") => Some(Self::SqlValueText),
            (BuiltinModule::StdSqlite, "blob_value") => Some(Self::SqlValueBlob),
            (BuiltinModule::StdSqlite, "bool_value") => Some(Self::SqlValueBool),
            (BuiltinModule::StdSqlite, "as_int") => Some(Self::SqlValueAsInt),
            (BuiltinModule::StdSqlite, "as_float") => Some(Self::SqlValueAsFloat),
            (BuiltinModule::StdSqlite, "as_text") => Some(Self::SqlValueAsText),
            (BuiltinModule::StdSqlite, "as_blob") => Some(Self::SqlValueAsBlob),
            (BuiltinModule::StdSqlite, "as_bool") => Some(Self::SqlValueAsBool),
            (BuiltinModule::StdSqlite, "is_null") => Some(Self::SqlValueIsNull),
            (BuiltinModule::StdSql, "null_value") => Some(Self::SqlValueNull),
            (BuiltinModule::StdSql, "int_value") => Some(Self::SqlValueInt),
            (BuiltinModule::StdSql, "float_value") => Some(Self::SqlValueFloat),
            (BuiltinModule::StdSql, "text_value") => Some(Self::SqlValueText),
            (BuiltinModule::StdSql, "blob_value") => Some(Self::SqlValueBlob),
            (BuiltinModule::StdSql, "bool_value") => Some(Self::SqlValueBool),
            (BuiltinModule::StdSql, "as_int") => Some(Self::SqlValueAsInt),
            (BuiltinModule::StdSql, "as_float") => Some(Self::SqlValueAsFloat),
            (BuiltinModule::StdSql, "as_text") => Some(Self::SqlValueAsText),
            (BuiltinModule::StdSql, "as_blob") => Some(Self::SqlValueAsBlob),
            (BuiltinModule::StdSql, "as_bool") => Some(Self::SqlValueAsBool),
            (BuiltinModule::StdSql, "as_optional_int") => Some(Self::SqlValueAsOptionalInt),
            (BuiltinModule::StdSql, "as_optional_float") => Some(Self::SqlValueAsOptionalFloat),
            (BuiltinModule::StdSql, "as_optional_text") => Some(Self::SqlValueAsOptionalText),
            (BuiltinModule::StdSql, "as_optional_blob") => Some(Self::SqlValueAsOptionalBlob),
            (BuiltinModule::StdSql, "as_optional_bool") => Some(Self::SqlValueAsOptionalBool),
            (BuiltinModule::StdSql, "is_null") => Some(Self::SqlValueIsNull),
            (BuiltinModule::StdSql, "null_kind") => Some(Self::SqlKindNull),
            (BuiltinModule::StdSql, "int_kind") => Some(Self::SqlKindInt),
            (BuiltinModule::StdSql, "float_kind") => Some(Self::SqlKindFloat),
            (BuiltinModule::StdSql, "text_kind") => Some(Self::SqlKindText),
            (BuiltinModule::StdSql, "blob_kind") => Some(Self::SqlKindBlob),
            (BuiltinModule::StdSql, "bool_kind") => Some(Self::SqlKindBool),
            (BuiltinModule::StdSql, "nullable_kind") => Some(Self::SqlKindNullable),
            (BuiltinModule::StdSql, "validate_row") => Some(Self::SqlValidateRow),
            (BuiltinModule::StdCompress, "gzip_compress") => Some(Self::CompressGzip),
            (BuiltinModule::StdCompress, "gzip_decompress") => Some(Self::DecompressGzip),
            (BuiltinModule::StdCompress, "zlib_compress") => Some(Self::CompressZlib),
            (BuiltinModule::StdCompress, "zlib_decompress") => Some(Self::DecompressZlib),
            _ => None,
        }
    }

    /// Task-returning `std.http` intrinsics.
    pub const fn is_http_task(self) -> bool {
        matches!(
            self,
            Self::HttpGet
                | Self::HttpPost
                | Self::HttpRequest
                | Self::HttpSessionPost
                | Self::HttpSessionRequest
                | Self::HttpSessionRequestStream
                | Self::HttpBodyBytes
                | Self::HttpBodyText
                | Self::HttpSessionGet
                | Self::HttpSessionStream
                | Self::HttpStreamNext
        )
    }

    /// The awaited payload type of a Task-returning `std.http` intrinsic.
    ///
    /// `None` for the synchronous `defaults` and `close` members.
    pub const fn http_awaited_result(self) -> Option<Type> {
        match self {
            Self::HttpGet
            | Self::HttpPost
            | Self::HttpRequest
            | Self::HttpSessionGet
            | Self::HttpSessionPost
            | Self::HttpSessionRequest => Some(Type::ResponseHttpResult),
            Self::HttpSessionStream | Self::HttpSessionRequestStream => {
                Some(Type::ResponseStreamHttpResult)
            }
            Self::HttpStreamNext => Some(Type::StreamChunkHttpResult),
            Self::HttpBodyBytes => Some(Type::BytesHttpResult),
            Self::HttpBodyText => Some(Type::StringHttpResult),
            _ => None,
        }
    }

    pub const fn is_http_value(self) -> bool {
        matches!(
            self,
            Self::HttpResponseUrl
                | Self::HttpStreamUrl
                | Self::HttpResolveUrl
                | Self::HttpFormEncode
                | Self::HttpWithQuery
                | Self::HttpCookieSnapshot
                | Self::HttpRestoreCookies
        )
    }

    /// The three Task-returning `std.http_server` intrinsics.
    pub const fn is_http_server_task(self) -> bool {
        matches!(
            self,
            Self::HttpServerStart | Self::HttpServerRun | Self::HttpServerStop
        )
    }

    /// The awaited payload type of a Task-returning server intrinsic.
    pub const fn http_server_awaited_result(self) -> Option<Type> {
        match self {
            Self::HttpServerStart => Some(Type::ServerHandleResult),
            Self::HttpServerRun | Self::HttpServerStop => Some(Type::ServerUnitResult),
            _ => None,
        }
    }

    pub const fn is_generic_container(self) -> bool {
        matches!(
            self,
            Self::ArrayEmpty
                | Self::ArrayLen
                | Self::ArrayIsEmpty
                | Self::ArrayContains
                | Self::ArrayGet
                | Self::ArrayPush
                | Self::ArraySet
                | Self::ArraySlice
                | Self::ArrayReverse
                | Self::ArrayConcat
                | Self::MapEmpty
                | Self::MapLen
                | Self::MapKeys
                | Self::MapValues
                | Self::MapEntries
                | Self::MapIsEmpty
                | Self::MapGet
                | Self::MapContainsKey
                | Self::MapInsert
                | Self::MapRemove
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterMode {
    Value,
    Borrow,
    Consume,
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
    DistinctConstructor(NominalTypeId),
    RefinedTryFrom(NominalTypeId),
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
    Using,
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
    pub is_async: bool,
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
    String(String),
    Hole {
        id: HoleId,
        name: String,
    },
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
    Await(Box<HirExpr>),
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
    Using {
        local: Option<LocalId>,
        name: Option<String>,
        value: HirExpr,
        span: Span,
    },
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
    ForEach {
        local: Option<LocalId>,
        name: String,
        iterable: HirExpr,
        integer_range: bool,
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
    pub span: Span,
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
    Distinct,
    Alias,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirTypeDecl {
    pub id: NominalTypeId,
    pub name: String,
    pub visibility: Visibility,
    pub type_parameters: Vec<TypeParameter>,
    pub kind: TypeDeclKind,
    pub underlying_type: Option<Type>,
    pub refinement: Option<RefinementPredicate>,
    pub fields: Vec<HirField>,
    pub variants: Vec<HirVariant>,
    pub span: Span,
    pub name_span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefinementPredicate {
    pub constraints: Vec<RefinementConstraint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefinementSubject {
    Value,
    Length,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefinementConstraint {
    pub subject: RefinementSubject,
    pub op: RefinementOp,
    pub constant: i128,
    pub upper: Option<i128>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefinementOp {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
    NotEqual,
    InRange,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnalysisStats {
    /// Syntax parses performed by HIR itself rather than supplied by the caller.
    pub syntax_parses: usize,
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub modules: Vec<HirModule>,
    pub types: TypeTable,
    pub diagnostics: Vec<Diagnostic>,
    pub stats: AnalysisStats,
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

#[cfg(test)]
mod db_error_variant_tests {
    use super::DbErrorVariant;

    #[test]
    fn closed_is_appended_without_renumbering_existing_variants() {
        let existing = [
            DbErrorVariant::Denied,
            DbErrorVariant::NotFound,
            DbErrorVariant::InvalidPath,
            DbErrorVariant::Limit,
            DbErrorVariant::Sqlite,
            DbErrorVariant::TypeMismatch,
            DbErrorVariant::InvalidUtf8,
            DbErrorVariant::InvalidHandle,
        ];
        for (index, variant) in existing.into_iter().enumerate() {
            assert_eq!(variant.index(), index as u32);
        }
        assert_eq!(DbErrorVariant::Closed.index(), 8);
        assert_eq!(DbErrorVariant::ALL.len(), 9);
        assert_eq!(
            DbErrorVariant::from_name("Closed"),
            Some(DbErrorVariant::Closed)
        );
    }
}

#[cfg(test)]
mod sqlite_statement_query_int2_tests {
    use super::{BuiltinFunction, BuiltinModule, Effect, ParameterMode};
    use crate::Type;

    #[test]
    fn statement_query_int2_borrows_statement_and_has_read_only_effects() {
        let builtin =
            BuiltinFunction::from_member(BuiltinModule::StdSqlite, "statement_query_int2").unwrap();
        assert_eq!(builtin, BuiltinFunction::SqliteStatementQueryInt2);
        assert_eq!(
            builtin.parameter_types(),
            &[Type::SqliteStatement, Type::Int, Type::Int]
        );
        assert_eq!(
            builtin.parameter_modes(),
            &[
                ParameterMode::Borrow,
                ParameterMode::Value,
                ParameterMode::Value
            ]
        );
        assert_eq!(builtin.return_type(), Type::SqliteIntDbResult);
        assert_eq!(
            builtin.effects(),
            &[Effect::Database, Effect::FileRead, Effect::FileWrite]
        );
        assert_eq!(builtin.module(), BuiltinModule::StdSqlite);
        assert_eq!(builtin.name(), "statement_query_int2");
    }
}

#[cfg(test)]
mod sqlite_transaction_builtin_tests {
    use super::{BuiltinFunction, BuiltinModule, Effect, ParameterMode};
    use crate::Type;

    #[test]
    fn begin_borrows_connection_and_returns_an_affine_transaction() {
        let begin = BuiltinFunction::from_member(BuiltinModule::StdSqlite, "begin").unwrap();
        assert_eq!(begin.parameter_types(), &[Type::SqliteConnection]);
        assert_eq!(begin.parameter_modes(), &[ParameterMode::Borrow]);
        assert_eq!(begin.return_type(), Type::SqliteTransactionDbResult);
        assert_eq!(
            begin.effects(),
            &[Effect::Database, Effect::FileRead, Effect::FileWrite]
        );
        assert_eq!(begin.module(), BuiltinModule::StdSqlite);
        assert_eq!(begin.name(), "begin");
    }

    #[test]
    fn commit_and_rollback_consume_transaction_resources() {
        for (name, expected) in [
            ("commit", BuiltinFunction::SqliteCommit),
            ("rollback", BuiltinFunction::SqliteRollback),
        ] {
            let builtin = BuiltinFunction::from_member(BuiltinModule::StdSqlite, name).unwrap();
            assert_eq!(builtin, expected);
            assert_eq!(builtin.parameter_types(), &[Type::SqliteTransaction]);
            assert_eq!(builtin.parameter_modes(), &[ParameterMode::Consume]);
            assert_eq!(builtin.return_type(), Type::SqliteUnitDbResult);
            assert_eq!(
                builtin.effects(),
                &[Effect::Database, Effect::FileRead, Effect::FileWrite]
            );
        }
    }
}

#[cfg(test)]
mod sql_nullable_builtin_tests {
    use super::{BuiltinFunction, BuiltinModule};
    use crate::Type;

    #[test]
    fn nullable_kind_is_a_pure_unary_sql_builtin() {
        let builtin = BuiltinFunction::from_member(BuiltinModule::StdSql, "nullable_kind").unwrap();
        assert_eq!(builtin, BuiltinFunction::SqlKindNullable);
        assert_eq!(builtin.parameter_types(), &[Type::SqlKind]);
        assert!(builtin.parameter_modes().is_empty());
        assert_eq!(builtin.return_type(), Type::SqlKind);
        assert!(builtin.effects().is_empty());
        assert_eq!(builtin.module(), BuiltinModule::StdSql);
        assert_eq!(builtin.name(), "nullable_kind");
    }

    #[test]
    fn nullable_sql_decoders_return_typed_options_without_effects() {
        for (name, expected, option) in [
            (
                "as_optional_int",
                BuiltinFunction::SqlValueAsOptionalInt,
                Type::SqliteOptionalIntDbResult,
            ),
            (
                "as_optional_float",
                BuiltinFunction::SqlValueAsOptionalFloat,
                Type::SqliteOptionalFloatDbResult,
            ),
            (
                "as_optional_text",
                BuiltinFunction::SqlValueAsOptionalText,
                Type::SqliteOptionalStringDbResult,
            ),
            (
                "as_optional_blob",
                BuiltinFunction::SqlValueAsOptionalBlob,
                Type::SqliteOptionalBytesDbResult,
            ),
            (
                "as_optional_bool",
                BuiltinFunction::SqlValueAsOptionalBool,
                Type::SqliteOptionalBoolDbResult,
            ),
        ] {
            let builtin = BuiltinFunction::from_member(BuiltinModule::StdSql, name).unwrap();
            assert_eq!(builtin, expected);
            assert_eq!(builtin.parameter_types(), &[Type::SqlValue]);
            assert!(builtin.parameter_modes().is_empty());
            assert_eq!(builtin.return_type(), option);
            assert!(builtin.effects().is_empty());
            assert_eq!(builtin.module(), BuiltinModule::StdSql);
            assert_eq!(builtin.name(), name);
        }
    }
}

#[cfg(test)]
mod map_len_builtin_tests {
    use super::{BuiltinFunction, BuiltinModule};
    use crate::Type;

    #[test]
    fn map_len_is_a_pure_generic_unary_builtin() {
        let builtin = BuiltinFunction::from_member(BuiltinModule::StdMap, "len").unwrap();
        assert_eq!(builtin, BuiltinFunction::MapLen);
        assert!(builtin.parameter_types().is_empty());
        assert!(builtin.parameter_modes().is_empty());
        assert_eq!(builtin.return_type(), Type::Error);
        assert!(builtin.effects().is_empty());
        assert_eq!(builtin.module(), BuiltinModule::StdMap);
        assert_eq!(builtin.name(), "len");
        assert!(builtin.is_generic_container());
    }

    #[test]
    fn map_keys_is_a_pure_generic_unary_builtin() {
        let builtin = BuiltinFunction::from_member(BuiltinModule::StdMap, "keys").unwrap();
        assert_eq!(builtin, BuiltinFunction::MapKeys);
        assert!(builtin.parameter_types().is_empty());
        assert!(builtin.parameter_modes().is_empty());
        assert_eq!(builtin.return_type(), Type::Error);
        assert!(builtin.effects().is_empty());
        assert_eq!(builtin.module(), BuiltinModule::StdMap);
        assert_eq!(builtin.name(), "keys");
        assert!(builtin.is_generic_container());
    }

    #[test]
    fn map_is_empty_is_a_pure_generic_unary_builtin() {
        let builtin = BuiltinFunction::from_member(BuiltinModule::StdMap, "is_empty").unwrap();
        assert_eq!(builtin, BuiltinFunction::MapIsEmpty);
        assert!(builtin.parameter_types().is_empty());
        assert!(builtin.parameter_modes().is_empty());
        assert_eq!(builtin.return_type(), Type::Error);
        assert!(builtin.effects().is_empty());
        assert_eq!(builtin.module(), BuiltinModule::StdMap);
        assert_eq!(builtin.name(), "is_empty");
        assert!(builtin.is_generic_container());
    }

    #[test]
    fn map_remove_is_a_pure_generic_container_builtin() {
        let builtin = BuiltinFunction::from_member(BuiltinModule::StdMap, "remove").unwrap();
        assert_eq!(builtin, BuiltinFunction::MapRemove);
        assert!(builtin.parameter_types().is_empty());
        assert!(builtin.parameter_modes().is_empty());
        assert_eq!(builtin.return_type(), Type::Error);
        assert!(builtin.effects().is_empty());
        assert_eq!(builtin.module(), BuiltinModule::StdMap);
        assert_eq!(builtin.name(), "remove");
        assert!(builtin.is_generic_container());
    }
}

#[cfg(test)]
mod json_has_field_builtin_tests {
    use super::{BuiltinFunction, BuiltinModule};
    use crate::Type;

    #[test]
    fn has_field_is_a_pure_typed_json_builtin() {
        let builtin = BuiltinFunction::from_member(BuiltinModule::StdJson, "has_field").unwrap();
        assert_eq!(builtin, BuiltinFunction::JsonHasField);
        assert_eq!(builtin.parameter_types(), &[Type::JsonValue, Type::String]);
        assert!(builtin.parameter_modes().is_empty());
        assert_eq!(builtin.return_type(), Type::BoolJsonResult);
        assert!(builtin.effects().is_empty());
        assert_eq!(builtin.module(), BuiltinModule::StdJson);
        assert_eq!(builtin.name(), "has_field");
    }
}
