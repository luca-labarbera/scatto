use std::collections::BTreeMap;

use crate::{FunctionId, ModuleId};

/// Interned type identity for one analysis session.
///
/// Primitive IDs are stable across sessions. Nominal IDs remain tied to their
/// source declaration; layout equality is never used as type equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Type(u32);

#[allow(non_upper_case_globals)]
impl Type {
    pub const Error: Self = Self(0);
    pub const Unit: Self = Self(1);
    pub const Bool: Self = Self(2);
    pub const I8: Self = Self(3);
    pub const I16: Self = Self(4);
    pub const I32: Self = Self(5);
    pub const I64: Self = Self(6);
    pub const U8: Self = Self(7);
    pub const U16: Self = Self(8);
    pub const U32: Self = Self(9);
    pub const U64: Self = Self(10);
    pub const F32: Self = Self(11);
    pub const F64: Self = Self(12);
    pub const NumericError: Self = Self(13);
    pub const IntNumericResult: Self = Self(14);
    pub const I32NumericResult: Self = Self(15);
    pub const String: Self = Self(16);
    pub const Bytes: Self = Self(17);
    pub const TextError: Self = Self(18);
    pub const StringTextResult: Self = Self(19);
    pub const IndexError: Self = Self(20);
    pub const ReadFile: Self = Self(21);
    pub const FsError: Self = Self(22);
    pub const ReadFileResult: Self = Self(23);
    pub const BytesFsResult: Self = Self(24);
    pub const UnitFsResult: Self = Self(25);
    pub const OptionString: Self = Self(26);
    pub const EnvError: Self = Self(27);
    pub const EnvGetResult: Self = Self(28);
    pub const RandomError: Self = Self(29);
    pub const BytesRandomResult: Self = Self(30);
    pub const JsonValue: Self = Self(31);
    pub const JsonError: Self = Self(32);
    pub const JsonValueResult: Self = Self(33);
    pub const StringJsonResult: Self = Self(34);
    pub const IntJsonResult: Self = Self(35);
    pub const StringArray: Self = Self(36);
    pub const PathError: Self = Self(37);
    pub const PathStringResult: Self = Self(38);
    pub const PathOptionStringResult: Self = Self(39);
    pub const PathBoolResult: Self = Self(40);
    pub const TaskError: Self = Self(41);
    pub const RequestOptions: Self = Self(42);
    pub const Header: Self = Self(43);
    pub const Response: Self = Self(44);
    pub const HttpError: Self = Self(45);
    pub const ResponseHttpResult: Self = Self(46);
    pub const BytesHttpResult: Self = Self(47);
    pub const StringHttpResult: Self = Self(48);
    pub const HeaderArray: Self = Self(49);
    pub const ServerOptions: Self = Self(50);
    pub const ServerRoute: Self = Self(51);
    pub const ServerHeader: Self = Self(52);
    pub const ServerResponse: Self = Self(53);
    pub const ServerRequest: Self = Self(54);
    pub const ServerMethod: Self = Self(55);
    pub const ServerError: Self = Self(56);
    pub const ServerAction: Self = Self(57);
    pub const Server: Self = Self(58);
    pub const ServerOptionsResult: Self = Self(59);
    pub const ServerRouteResult: Self = Self(60);
    pub const ServerHeaderResult: Self = Self(61);
    pub const ServerResponseResult: Self = Self(62);
    pub const ServerUnitResult: Self = Self(63);
    pub const ServerRequestResult: Self = Self(64);
    pub const ServerHandleResult: Self = Self(65);
    pub const ServerActionResult: Self = Self(66);
    pub const ServerRouteArray: Self = Self(67);
    pub const ServerHeaderArray: Self = Self(68);
    pub const RefinementError: Self = Self(69);
    pub const SessionOptions: Self = Self(70);
    pub const SessionOptionsResult: Self = Self(71);
    pub const SqliteConnection: Self = Self(72);
    pub const DbError: Self = Self(73);
    pub const SqlValue: Self = Self(74);
    pub const SqliteConnectionDbResult: Self = Self(75);
    pub const SqliteIntDbResult: Self = Self(76);
    pub const SqliteFloatDbResult: Self = Self(77);
    pub const SqliteStringDbResult: Self = Self(78);
    pub const SqliteBytesDbResult: Self = Self(79);
    pub const SqlValueArray: Self = Self(80);
    pub const SqlValueArrayArray: Self = Self(81);
    pub const SqliteRowsDbResult: Self = Self(82);
    pub const SqliteUnitDbResult: Self = Self(83);
    pub const SqliteBoolDbResult: Self = Self(84);
    pub const HttpSession: Self = Self(85);
    pub const HttpSessionResult: Self = Self(86);
    pub const ResponseStream: Self = Self(87);
    pub const ResponseStreamHttpResult: Self = Self(88);
    pub const OptionBytes: Self = Self(89);
    pub const StreamChunkHttpResult: Self = Self(90);
    pub const SqlKind: Self = Self(91);
    pub const SqlKindArray: Self = Self(92);
    pub const SqliteStatement: Self = Self(93);
    pub const SqliteStatementDbResult: Self = Self(94);
    pub const SqliteTransaction: Self = Self(95);
    pub const SqliteTransactionDbResult: Self = Self(96);
    pub const OptionInt: Self = Self(97);
    pub const OptionFloat: Self = Self(98);
    pub const OptionBool: Self = Self(99);
    pub const SqliteOptionalIntDbResult: Self = Self(100);
    pub const SqliteOptionalFloatDbResult: Self = Self(101);
    pub const SqliteOptionalStringDbResult: Self = Self(102);
    pub const SqliteOptionalBytesDbResult: Self = Self(103);
    pub const SqliteOptionalBoolDbResult: Self = Self(104);
    pub const BoolJsonResult: Self = Self(105);
    pub const FloatJsonResult: Self = Self(106);
    pub const StringArrayJsonResult: Self = Self(107);
    pub const CharsetError: Self = Self(108);
    pub const StringCharsetResult: Self = Self(109);
    pub const HtmlDocument: Self = Self(110);
    pub const HtmlNode: Self = Self(111);
    pub const HtmlError: Self = Self(112);
    pub const HtmlNodeArray: Self = Self(113);
    pub const HtmlDocumentResult: Self = Self(114);
    pub const HtmlNodeArrayResult: Self = Self(115);
    pub const HtmlStringResult: Self = Self(116);
    pub const RegexPattern: Self = Self(117);
    pub const RegexError: Self = Self(118);
    pub const RegexPatternResult: Self = Self(119);
    pub const RegexBoolResult: Self = Self(120);
    pub const RegexFindResult: Self = Self(121);
    pub const RegexStringResult: Self = Self(122);
    pub const TomlDocument: Self = Self(123);
    pub const TomlError: Self = Self(124);
    pub const TomlDocumentResult: Self = Self(125);
    pub const TomlStringResult: Self = Self(126);
    pub const TomlIntResult: Self = Self(127);
    pub const TomlBoolResult: Self = Self(128);
    pub const TomlSchemaError: Self = Self(129);
    pub const TomlSchemaResult: Self = Self(130);
    pub const HttpMethod: Self = Self(131);
    pub const StringPair: Self = Self(132);
    pub const StringPairs: Self = Self(133);
    pub const UnitHttpResult: Self = Self(134);
    pub const CompressError: Self = Self(135);
    pub const BytesCompressResult: Self = Self(136);
    pub const CollectionError: Self = Self(137);
    pub const ProcessError: Self = Self(138);
    pub const ProcessErrorDetail: Self = Self(139);
    pub const ProcessCallResult: Self = Self(140);
    pub const ProcessCallTask: Self = Self(141);
    /// Native task storage with a runtime context id after the source result.
    pub const ProcessTaskPayload: Self = Self(142);

    pub const Int: Self = Self::I64;
    pub const Float: Self = Self::F64;

    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Scalar underlying types enabled for the first distinct-type expansion.
    ///
    /// These are exactly the built-in Hash-compatible scalar types. Managed
    /// underlying types and floats remain staged because they need separate
    /// ownership and hash-key decisions.
    pub const fn is_distinct_scalar_underlying(self) -> bool {
        matches!(
            self,
            Self::Bool
                | Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
                | Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
        )
    }

    /// Managed Hash-compatible handles enabled for distinct types.
    pub const fn is_distinct_managed_underlying(self) -> bool {
        matches!(self, Self::String | Self::Bytes)
    }

    /// Any underlying type enabled for the current distinct-type surface.
    pub const fn is_distinct_underlying(self) -> bool {
        self.is_distinct_scalar_underlying() || self.is_distinct_managed_underlying()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NominalTypeId {
    module: ModuleId,
    index: u32,
}

impl NominalTypeId {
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
pub enum TypeParamOwner {
    Function(FunctionId),
    Declaration(NominalTypeId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeParamId {
    owner: TypeParamOwner,
    index: u16,
}

impl TypeParamId {
    pub const fn new(owner: TypeParamOwner, index: u16) -> Self {
        Self { owner, index }
    }

    pub const fn owner(self) -> TypeParamOwner {
        self.owner
    }

    pub const fn index(self) -> u16 {
        self.index
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeKind {
    Error,
    Unit,
    Bool,
    Integer {
        bits: u16,
        signed: bool,
    },
    Float {
        bits: u16,
    },
    NumericError,
    String,
    Bytes,
    TextError,
    CharsetError,
    IndexError,
    CollectionError,
    Resource(ResourceKind),
    FsError,
    EnvError,
    RandomError,
    JsonValue,
    JsonError,
    TomlError,
    TomlSchemaError,
    HtmlDocument,
    HtmlNode,
    HtmlError,
    RegexPattern,
    RegexError,
    CompressError,
    ProcessError,
    PathError,
    TaskError,
    Opaque(OpaqueKind),
    Task(Type),
    Array(Type),
    Map(Type, Type),
    Tuple(Vec<Type>),
    Option(Type),
    Result(Type, Type),
    Parameter(TypeParamId),
    Nominal {
        declaration: NominalTypeId,
        arguments: Vec<Type>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResourceKind {
    ReadFile,
    Response,
    Server,
    SqliteConnection,
    SqliteStatement,
    SqliteTransaction,
    HttpSession,
    ResponseStream,
}

/// Opaque http values without a general source constructor.
///
/// `RequestOptions` is produced only by `std.http.defaults()` and `Header`
/// appears only inside a `RequestOptions`; neither is user-constructible in the
/// current surface. `HttpError` is the closed ten-variant http error set whose
/// variants are observable in expressions and exhaustive patterns. All three
/// use managed handle layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OpaqueKind {
    RequestOptions,
    Header,
    HttpError,
    HttpMethod,
    SessionOptions,
    RefinementError,
    ServerOptions,
    ServerRoute,
    ServerHeader,
    ServerResponse,
    ServerRequest,
    ServerMethod,
    ServerError,
    ServerAction,
    DbError,
    SqlValue,
    SqlKind,
    TomlDocument,
}

impl TypeKind {
    pub const fn is_scalar(&self) -> bool {
        matches!(
            self,
            Self::Unit | Self::Bool | Self::Integer { .. } | Self::Float { .. }
        )
    }

    pub const fn is_integer(&self) -> bool {
        matches!(self, Self::Integer { .. })
    }

    pub const fn is_float(&self) -> bool {
        matches!(self, Self::Float { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeTable {
    kinds: Vec<TypeKind>,
    interned: BTreeMap<TypeKind, Type>,
    nominal_names: BTreeMap<NominalTypeId, String>,
    parameter_names: BTreeMap<TypeParamId, String>,
}

impl Default for TypeTable {
    fn default() -> Self {
        let mut table = Self {
            kinds: Vec::new(),
            interned: BTreeMap::new(),
            nominal_names: BTreeMap::new(),
            parameter_names: BTreeMap::new(),
        };
        for (id, kind) in [
            (Type::Error, TypeKind::Error),
            (Type::Unit, TypeKind::Unit),
            (Type::Bool, TypeKind::Bool),
            (
                Type::I8,
                TypeKind::Integer {
                    bits: 8,
                    signed: true,
                },
            ),
            (
                Type::I16,
                TypeKind::Integer {
                    bits: 16,
                    signed: true,
                },
            ),
            (
                Type::I32,
                TypeKind::Integer {
                    bits: 32,
                    signed: true,
                },
            ),
            (
                Type::I64,
                TypeKind::Integer {
                    bits: 64,
                    signed: true,
                },
            ),
            (
                Type::U8,
                TypeKind::Integer {
                    bits: 8,
                    signed: false,
                },
            ),
            (
                Type::U16,
                TypeKind::Integer {
                    bits: 16,
                    signed: false,
                },
            ),
            (
                Type::U32,
                TypeKind::Integer {
                    bits: 32,
                    signed: false,
                },
            ),
            (
                Type::U64,
                TypeKind::Integer {
                    bits: 64,
                    signed: false,
                },
            ),
            (Type::F32, TypeKind::Float { bits: 32 }),
            (Type::F64, TypeKind::Float { bits: 64 }),
            (Type::NumericError, TypeKind::NumericError),
            (
                Type::IntNumericResult,
                TypeKind::Result(Type::Int, Type::NumericError),
            ),
            (
                Type::I32NumericResult,
                TypeKind::Result(Type::I32, Type::NumericError),
            ),
            (Type::String, TypeKind::String),
            (Type::Bytes, TypeKind::Bytes),
            (Type::TextError, TypeKind::TextError),
            (
                Type::StringTextResult,
                TypeKind::Result(Type::String, Type::TextError),
            ),
            (Type::IndexError, TypeKind::IndexError),
            (Type::ReadFile, TypeKind::Resource(ResourceKind::ReadFile)),
            (Type::FsError, TypeKind::FsError),
            (
                Type::ReadFileResult,
                TypeKind::Result(Type::ReadFile, Type::FsError),
            ),
            (
                Type::BytesFsResult,
                TypeKind::Result(Type::Bytes, Type::FsError),
            ),
            (
                Type::UnitFsResult,
                TypeKind::Result(Type::Unit, Type::FsError),
            ),
            (Type::OptionString, TypeKind::Option(Type::String)),
            (Type::EnvError, TypeKind::EnvError),
            (
                Type::EnvGetResult,
                TypeKind::Result(Type::OptionString, Type::EnvError),
            ),
            (Type::RandomError, TypeKind::RandomError),
            (
                Type::BytesRandomResult,
                TypeKind::Result(Type::Bytes, Type::RandomError),
            ),
            (Type::JsonValue, TypeKind::JsonValue),
            (Type::JsonError, TypeKind::JsonError),
            (
                Type::JsonValueResult,
                TypeKind::Result(Type::JsonValue, Type::JsonError),
            ),
            (
                Type::StringJsonResult,
                TypeKind::Result(Type::String, Type::JsonError),
            ),
            (
                Type::IntJsonResult,
                TypeKind::Result(Type::Int, Type::JsonError),
            ),
            (Type::StringArray, TypeKind::Array(Type::String)),
            (Type::PathError, TypeKind::PathError),
            (
                Type::PathStringResult,
                TypeKind::Result(Type::String, Type::PathError),
            ),
            (
                Type::PathOptionStringResult,
                TypeKind::Result(Type::OptionString, Type::PathError),
            ),
            (
                Type::PathBoolResult,
                TypeKind::Result(Type::Bool, Type::PathError),
            ),
            (Type::TaskError, TypeKind::TaskError),
            (
                Type::RequestOptions,
                TypeKind::Opaque(OpaqueKind::RequestOptions),
            ),
            (Type::Header, TypeKind::Opaque(OpaqueKind::Header)),
            (Type::Response, TypeKind::Resource(ResourceKind::Response)),
            (Type::HttpError, TypeKind::Opaque(OpaqueKind::HttpError)),
            (
                Type::ResponseHttpResult,
                TypeKind::Result(Type::Response, Type::HttpError),
            ),
            (
                Type::BytesHttpResult,
                TypeKind::Result(Type::Bytes, Type::HttpError),
            ),
            (
                Type::StringHttpResult,
                TypeKind::Result(Type::String, Type::HttpError),
            ),
            (Type::HeaderArray, TypeKind::Array(Type::Header)),
            (
                Type::ServerOptions,
                TypeKind::Opaque(OpaqueKind::ServerOptions),
            ),
            (Type::ServerRoute, TypeKind::Opaque(OpaqueKind::ServerRoute)),
            (
                Type::ServerHeader,
                TypeKind::Opaque(OpaqueKind::ServerHeader),
            ),
            (
                Type::ServerResponse,
                TypeKind::Opaque(OpaqueKind::ServerResponse),
            ),
            (
                Type::ServerRequest,
                TypeKind::Opaque(OpaqueKind::ServerRequest),
            ),
            (
                Type::ServerMethod,
                TypeKind::Opaque(OpaqueKind::ServerMethod),
            ),
            (Type::ServerError, TypeKind::Opaque(OpaqueKind::ServerError)),
            (
                Type::ServerAction,
                TypeKind::Opaque(OpaqueKind::ServerAction),
            ),
            (Type::Server, TypeKind::Resource(ResourceKind::Server)),
            (
                Type::ServerOptionsResult,
                TypeKind::Result(Type::ServerOptions, Type::ServerError),
            ),
            (
                Type::ServerRouteResult,
                TypeKind::Result(Type::ServerRoute, Type::ServerError),
            ),
            (
                Type::ServerHeaderResult,
                TypeKind::Result(Type::ServerHeader, Type::ServerError),
            ),
            (
                Type::ServerResponseResult,
                TypeKind::Result(Type::ServerResponse, Type::ServerError),
            ),
            (
                Type::ServerUnitResult,
                TypeKind::Result(Type::Unit, Type::ServerError),
            ),
            (
                Type::ServerRequestResult,
                TypeKind::Result(Type::ServerRequest, Type::ServerError),
            ),
            (
                Type::ServerHandleResult,
                TypeKind::Result(Type::Server, Type::ServerError),
            ),
            (
                Type::ServerActionResult,
                TypeKind::Result(Type::ServerAction, Type::ServerError),
            ),
            (Type::ServerRouteArray, TypeKind::Array(Type::ServerRoute)),
            (Type::ServerHeaderArray, TypeKind::Array(Type::ServerHeader)),
            (
                Type::RefinementError,
                TypeKind::Opaque(OpaqueKind::RefinementError),
            ),
            (
                Type::SessionOptions,
                TypeKind::Opaque(OpaqueKind::SessionOptions),
            ),
            (
                Type::SessionOptionsResult,
                TypeKind::Result(Type::SessionOptions, Type::HttpError),
            ),
            (
                Type::SqliteConnection,
                TypeKind::Resource(ResourceKind::SqliteConnection),
            ),
            (Type::DbError, TypeKind::Opaque(OpaqueKind::DbError)),
            (Type::SqlValue, TypeKind::Opaque(OpaqueKind::SqlValue)),
            (
                Type::SqliteConnectionDbResult,
                TypeKind::Result(Type::SqliteConnection, Type::DbError),
            ),
            (
                Type::SqliteIntDbResult,
                TypeKind::Result(Type::Int, Type::DbError),
            ),
            (
                Type::SqliteFloatDbResult,
                TypeKind::Result(Type::Float, Type::DbError),
            ),
            (
                Type::SqliteStringDbResult,
                TypeKind::Result(Type::String, Type::DbError),
            ),
            (
                Type::SqliteBytesDbResult,
                TypeKind::Result(Type::Bytes, Type::DbError),
            ),
            (Type::SqlValueArray, TypeKind::Array(Type::SqlValue)),
            (
                Type::SqlValueArrayArray,
                TypeKind::Array(Type::SqlValueArray),
            ),
            (
                Type::SqliteRowsDbResult,
                TypeKind::Result(Type::SqlValueArrayArray, Type::DbError),
            ),
            (
                Type::SqliteUnitDbResult,
                TypeKind::Result(Type::Unit, Type::DbError),
            ),
            (
                Type::SqliteBoolDbResult,
                TypeKind::Result(Type::Bool, Type::DbError),
            ),
            (
                Type::HttpSession,
                TypeKind::Resource(ResourceKind::HttpSession),
            ),
            (
                Type::HttpSessionResult,
                TypeKind::Result(Type::HttpSession, Type::HttpError),
            ),
            (
                Type::ResponseStream,
                TypeKind::Resource(ResourceKind::ResponseStream),
            ),
            (
                Type::ResponseStreamHttpResult,
                TypeKind::Result(Type::ResponseStream, Type::HttpError),
            ),
            (Type::OptionBytes, TypeKind::Option(Type::Bytes)),
            (
                Type::StreamChunkHttpResult,
                TypeKind::Result(Type::OptionBytes, Type::HttpError),
            ),
            (Type::SqlKind, TypeKind::Opaque(OpaqueKind::SqlKind)),
            (Type::SqlKindArray, TypeKind::Array(Type::SqlKind)),
            (
                Type::SqliteStatement,
                TypeKind::Resource(ResourceKind::SqliteStatement),
            ),
            (
                Type::SqliteStatementDbResult,
                TypeKind::Result(Type::SqliteStatement, Type::DbError),
            ),
            (
                Type::SqliteTransaction,
                TypeKind::Resource(ResourceKind::SqliteTransaction),
            ),
            (
                Type::SqliteTransactionDbResult,
                TypeKind::Result(Type::SqliteTransaction, Type::DbError),
            ),
            (Type::OptionInt, TypeKind::Option(Type::Int)),
            (Type::OptionFloat, TypeKind::Option(Type::Float)),
            (Type::OptionBool, TypeKind::Option(Type::Bool)),
            (
                Type::SqliteOptionalIntDbResult,
                TypeKind::Result(Type::OptionInt, Type::DbError),
            ),
            (
                Type::SqliteOptionalFloatDbResult,
                TypeKind::Result(Type::OptionFloat, Type::DbError),
            ),
            (
                Type::SqliteOptionalStringDbResult,
                TypeKind::Result(Type::OptionString, Type::DbError),
            ),
            (
                Type::SqliteOptionalBytesDbResult,
                TypeKind::Result(Type::OptionBytes, Type::DbError),
            ),
            (
                Type::SqliteOptionalBoolDbResult,
                TypeKind::Result(Type::OptionBool, Type::DbError),
            ),
            (
                Type::BoolJsonResult,
                TypeKind::Result(Type::Bool, Type::JsonError),
            ),
            (
                Type::FloatJsonResult,
                TypeKind::Result(Type::Float, Type::JsonError),
            ),
            (
                Type::StringArrayJsonResult,
                TypeKind::Result(Type::StringArray, Type::JsonError),
            ),
            (Type::CharsetError, TypeKind::CharsetError),
            (
                Type::StringCharsetResult,
                TypeKind::Result(Type::String, Type::CharsetError),
            ),
            (Type::HtmlDocument, TypeKind::HtmlDocument),
            (Type::HtmlNode, TypeKind::HtmlNode),
            (Type::HtmlError, TypeKind::HtmlError),
            (Type::HtmlNodeArray, TypeKind::Array(Type::HtmlNode)),
            (
                Type::HtmlDocumentResult,
                TypeKind::Result(Type::HtmlDocument, Type::HtmlError),
            ),
            (
                Type::HtmlNodeArrayResult,
                TypeKind::Result(Type::HtmlNodeArray, Type::HtmlError),
            ),
            (
                Type::HtmlStringResult,
                TypeKind::Result(Type::String, Type::HtmlError),
            ),
            (Type::RegexPattern, TypeKind::RegexPattern),
            (Type::RegexError, TypeKind::RegexError),
            (
                Type::RegexPatternResult,
                TypeKind::Result(Type::RegexPattern, Type::RegexError),
            ),
            (
                Type::RegexBoolResult,
                TypeKind::Result(Type::Bool, Type::RegexError),
            ),
            (
                Type::RegexFindResult,
                TypeKind::Result(Type::OptionString, Type::RegexError),
            ),
            (
                Type::RegexStringResult,
                TypeKind::Result(Type::String, Type::RegexError),
            ),
            (
                Type::TomlDocument,
                TypeKind::Opaque(OpaqueKind::TomlDocument),
            ),
            (Type::TomlError, TypeKind::TomlError),
            (
                Type::TomlDocumentResult,
                TypeKind::Result(Type::TomlDocument, Type::TomlError),
            ),
            (
                Type::TomlStringResult,
                TypeKind::Result(Type::String, Type::TomlError),
            ),
            (
                Type::TomlIntResult,
                TypeKind::Result(Type::Int, Type::TomlError),
            ),
            (
                Type::TomlBoolResult,
                TypeKind::Result(Type::Bool, Type::TomlError),
            ),
            (Type::TomlSchemaError, TypeKind::TomlSchemaError),
            (
                Type::TomlSchemaResult,
                TypeKind::Result(Type::TomlDocument, Type::TomlSchemaError),
            ),
            (Type::HttpMethod, TypeKind::Opaque(OpaqueKind::HttpMethod)),
            (
                Type::StringPair,
                TypeKind::Tuple(vec![Type::String, Type::String]),
            ),
            (Type::StringPairs, TypeKind::Array(Type::StringPair)),
            (
                Type::UnitHttpResult,
                TypeKind::Result(Type::Unit, Type::HttpError),
            ),
            (Type::CompressError, TypeKind::CompressError),
            (
                Type::BytesCompressResult,
                TypeKind::Result(Type::Bytes, Type::CompressError),
            ),
            (Type::CollectionError, TypeKind::CollectionError),
            (Type::ProcessError, TypeKind::ProcessError),
            (
                Type::ProcessErrorDetail,
                TypeKind::Tuple(vec![Type::ProcessError, Type::Int, Type::String]),
            ),
            (
                Type::ProcessCallResult,
                TypeKind::Result(Type::String, Type::ProcessErrorDetail),
            ),
            (
                Type::ProcessCallTask,
                TypeKind::Task(Type::ProcessCallResult),
            ),
            (
                Type::ProcessTaskPayload,
                TypeKind::Tuple(vec![Type::ProcessCallResult, Type::U64]),
            ),
        ] {
            table.insert_fixed(id, kind);
        }
        table
    }
}

impl TypeTable {
    pub fn kind(&self, ty: Type) -> &TypeKind {
        &self.kinds[ty.0 as usize]
    }

    pub fn tuple(&mut self, elements: Vec<Type>) -> Type {
        self.intern(TypeKind::Tuple(elements))
    }

    pub fn option(&mut self, payload: Type) -> Type {
        self.intern(TypeKind::Option(payload))
    }

    pub fn result(&mut self, ok: Type, error: Type) -> Type {
        self.intern(TypeKind::Result(ok, error))
    }

    pub fn array(&mut self, element: Type) -> Type {
        self.intern(TypeKind::Array(element))
    }

    pub fn task(&mut self, payload: Type) -> Type {
        self.intern(TypeKind::Task(payload))
    }

    pub fn map(&mut self, key: Type, value: Type) -> Type {
        self.intern(TypeKind::Map(key, value))
    }

    pub fn array_type(&self, element: Type) -> Option<Type> {
        self.interned.get(&TypeKind::Array(element)).copied()
    }

    pub fn map_type(&self, key: Type, value: Type) -> Option<Type> {
        self.interned.get(&TypeKind::Map(key, value)).copied()
    }

    pub fn option_type(&self, payload: Type) -> Option<Type> {
        self.interned.get(&TypeKind::Option(payload)).copied()
    }

    pub fn result_type(&self, ok: Type, error: Type) -> Option<Type> {
        self.interned.get(&TypeKind::Result(ok, error)).copied()
    }

    /// Returns true when a value of this type owns an affine native resource.
    ///
    /// M3.4 permits a direct resource and `Result<direct-resource, error>`.
    /// Other aggregate placement is rejected by the frontend.
    pub fn contains_resource(&self, ty: Type) -> bool {
        match self.kind(ty) {
            TypeKind::Resource(_) => true,
            TypeKind::Result(ok, error) => {
                self.contains_resource(*ok) || self.contains_resource(*error)
            }
            TypeKind::Array(element) => self.contains_resource(*element),
            TypeKind::Task(_) => false,
            TypeKind::Map(key, value) => {
                self.contains_resource(*key) || self.contains_resource(*value)
            }
            TypeKind::Tuple(elements) => elements
                .iter()
                .any(|element| self.contains_resource(*element)),
            TypeKind::Option(payload) => self.contains_resource(*payload),
            TypeKind::Nominal { arguments, .. } => arguments
                .iter()
                .any(|argument| self.contains_resource(*argument)),
            TypeKind::Error
            | TypeKind::Unit
            | TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::CollectionError
            | TypeKind::IndexError
            | TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonValue
            | TypeKind::JsonError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::HtmlError
            | TypeKind::RegexPattern
            | TypeKind::RegexError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::PathError
            | TypeKind::TaskError
            | TypeKind::Opaque(_)
            | TypeKind::Parameter(_) => false,
        }
    }

    pub fn is_direct_resource(&self, ty: Type) -> bool {
        matches!(self.kind(ty), TypeKind::Resource(_))
    }

    /// Whether this resource has a reviewed runtime close path.
    ///
    /// Only resource kinds with dedicated, verifier-checked close lowering are
    /// accepted by `using`; generic ResourceClose remains ReadFile-only.
    pub fn is_closable_resource(&self, ty: Type) -> bool {
        matches!(
            self.kind(ty),
            TypeKind::Resource(
                ResourceKind::ReadFile
                    | ResourceKind::SqliteConnection
                    | ResourceKind::SqliteStatement
                    | ResourceKind::SqliteTransaction
                    | ResourceKind::HttpSession
                    | ResourceKind::ResponseStream
            )
        )
    }

    pub fn is_generic_resource_close(&self, ty: Type) -> bool {
        matches!(
            self.kind(ty),
            TypeKind::Resource(
                ResourceKind::ReadFile
                    | ResourceKind::SqliteConnection
                    | ResourceKind::SqliteStatement
                    | ResourceKind::SqliteTransaction,
            )
        )
    }

    pub fn task_payload(&self, ty: Type) -> Option<Type> {
        match self.kind(ty) {
            TypeKind::Task(payload) => Some(*payload),
            _ => None,
        }
    }

    pub fn task_type(&self, payload: Type) -> Option<Type> {
        self.interned.get(&TypeKind::Task(payload)).copied()
    }

    pub fn contains_task(&self, ty: Type) -> bool {
        match self.kind(ty) {
            TypeKind::Task(_) => true,
            TypeKind::Tuple(elements) => {
                elements.iter().any(|element| self.contains_task(*element))
            }
            TypeKind::Option(payload) => self.contains_task(*payload),
            TypeKind::Result(ok, error) => self.contains_task(*ok) || self.contains_task(*error),
            TypeKind::Array(element) => self.contains_task(*element),
            TypeKind::Map(key, value) => self.contains_task(*key) || self.contains_task(*value),
            TypeKind::Nominal { arguments, .. } => arguments
                .iter()
                .any(|argument| self.contains_task(*argument)),
            TypeKind::Error
            | TypeKind::Unit
            | TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::CollectionError
            | TypeKind::IndexError
            | TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonValue
            | TypeKind::JsonError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::HtmlError
            | TypeKind::RegexPattern
            | TypeKind::RegexError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::PathError
            | TypeKind::TaskError
            | TypeKind::Opaque(_)
            | TypeKind::Parameter(_)
            | TypeKind::Resource(_) => false,
        }
    }

    /// The only permitted resource composite is `Result<Resource, non-resource>`.
    pub fn is_resource_result(&self, ty: Type) -> bool {
        match self.kind(ty) {
            TypeKind::Result(ok, error) => {
                self.is_direct_resource(*ok) && !self.contains_resource(*error)
            }
            _ => false,
        }
    }

    pub fn parameter(&mut self, id: TypeParamId, name: String) -> Type {
        self.parameter_names.insert(id, name);
        self.intern(TypeKind::Parameter(id))
    }

    pub fn parameter_name(&self, id: TypeParamId) -> Option<&str> {
        self.parameter_names.get(&id).map(String::as_str)
    }

    pub fn contains_parameter(&self, ty: Type, id: TypeParamId) -> bool {
        match self.kind(ty) {
            TypeKind::Parameter(candidate) => *candidate == id,
            TypeKind::Tuple(elements) => elements
                .iter()
                .any(|element| self.contains_parameter(*element, id)),
            TypeKind::Option(payload) => self.contains_parameter(*payload, id),
            TypeKind::Result(ok, error) => {
                self.contains_parameter(*ok, id) || self.contains_parameter(*error, id)
            }
            TypeKind::Array(element) => self.contains_parameter(*element, id),
            TypeKind::Task(payload) => self.contains_parameter(*payload, id),
            TypeKind::Map(key, value) => {
                self.contains_parameter(*key, id) || self.contains_parameter(*value, id)
            }
            TypeKind::Nominal { arguments, .. } => arguments
                .iter()
                .any(|argument| self.contains_parameter(*argument, id)),
            TypeKind::Error
            | TypeKind::Unit
            | TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::CollectionError
            | TypeKind::IndexError
            | TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonValue
            | TypeKind::JsonError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::HtmlError
            | TypeKind::RegexPattern
            | TypeKind::RegexError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::PathError
            | TypeKind::TaskError
            | TypeKind::Opaque(_)
            | TypeKind::Resource(_) => false,
        }
    }

    pub fn substitute(&mut self, ty: Type, substitutions: &BTreeMap<TypeParamId, Type>) -> Type {
        match self.kind(ty).clone() {
            TypeKind::Parameter(id) => substitutions.get(&id).copied().unwrap_or(ty),
            TypeKind::Tuple(elements) => {
                let elements = elements
                    .into_iter()
                    .map(|element| self.substitute(element, substitutions))
                    .collect();
                self.tuple(elements)
            }
            TypeKind::Option(payload) => {
                let payload = self.substitute(payload, substitutions);
                self.option(payload)
            }
            TypeKind::Result(ok, error) => {
                let ok = self.substitute(ok, substitutions);
                let error = self.substitute(error, substitutions);
                self.result(ok, error)
            }
            TypeKind::Array(element) => {
                let element = self.substitute(element, substitutions);
                self.array(element)
            }
            TypeKind::Task(payload) => {
                let payload = self.substitute(payload, substitutions);
                self.task(payload)
            }
            TypeKind::Map(key, value) => {
                let key = self.substitute(key, substitutions);
                let value = self.substitute(value, substitutions);
                self.map(key, value)
            }
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                let arguments = arguments
                    .into_iter()
                    .map(|argument| self.substitute(argument, substitutions))
                    .collect();
                self.nominal(declaration, arguments)
            }
            TypeKind::Error
            | TypeKind::Unit
            | TypeKind::Bool
            | TypeKind::Integer { .. }
            | TypeKind::Float { .. }
            | TypeKind::NumericError
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::TextError
            | TypeKind::CharsetError
            | TypeKind::CollectionError
            | TypeKind::IndexError => ty,
            TypeKind::FsError
            | TypeKind::EnvError
            | TypeKind::RandomError
            | TypeKind::JsonValue
            | TypeKind::JsonError
            | TypeKind::TomlError
            | TypeKind::TomlSchemaError
            | TypeKind::HtmlDocument
            | TypeKind::HtmlNode
            | TypeKind::HtmlError
            | TypeKind::RegexPattern
            | TypeKind::RegexError
            | TypeKind::CompressError
            | TypeKind::ProcessError
            | TypeKind::PathError
            | TypeKind::TaskError
            | TypeKind::Opaque(_)
            | TypeKind::Resource(_) => ty,
        }
    }

    pub fn register_nominal(&mut self, declaration: NominalTypeId, name: String) -> Type {
        self.nominal_names.insert(declaration, name);
        self.nominal(declaration, Vec::new())
    }

    pub fn nominal(&mut self, declaration: NominalTypeId, arguments: Vec<Type>) -> Type {
        self.intern(TypeKind::Nominal {
            declaration,
            arguments,
        })
    }

    pub fn nominal_type(&self, declaration: NominalTypeId) -> Option<Type> {
        self.interned.iter().find_map(|(kind, ty)| {
            matches!(
                kind,
                TypeKind::Nominal {
                    declaration: candidate,
                    arguments,
                } if *candidate == declaration && arguments.is_empty()
            )
            .then_some(*ty)
        })
    }

    pub fn declaration(&self, ty: Type) -> Option<NominalTypeId> {
        match self.kind(ty) {
            TypeKind::Nominal { declaration, .. } => Some(*declaration),
            _ => None,
        }
    }

    pub fn nominal_arguments(&self, ty: Type) -> Option<&[Type]> {
        match self.kind(ty) {
            TypeKind::Nominal { arguments, .. } => Some(arguments),
            _ => None,
        }
    }

    pub fn name(&self, ty: Type) -> String {
        match self.kind(ty) {
            TypeKind::Error => "<error>".to_owned(),
            TypeKind::Unit => "Unit".to_owned(),
            TypeKind::Bool => "Bool".to_owned(),
            TypeKind::Integer { bits, signed } => {
                format!("{}{bits}", if *signed { 'I' } else { 'U' })
            }
            TypeKind::Float { bits } => format!("F{bits}"),
            TypeKind::NumericError => "NumericError".to_owned(),
            TypeKind::String => "String".to_owned(),
            TypeKind::Bytes => "Bytes".to_owned(),
            TypeKind::TextError => "TextError".to_owned(),
            TypeKind::CharsetError => "CharsetError".to_owned(),
            TypeKind::IndexError => "IndexError".to_owned(),
            TypeKind::CollectionError => "CollectionError".to_owned(),
            TypeKind::Resource(ResourceKind::ReadFile) => "ReadFile".to_owned(),
            TypeKind::Resource(ResourceKind::Response) => "Response".to_owned(),
            TypeKind::Resource(ResourceKind::Server) => "Server".to_owned(),
            TypeKind::Resource(ResourceKind::SqliteConnection) => "Connection".to_owned(),
            TypeKind::Resource(ResourceKind::SqliteStatement) => "Statement".to_owned(),
            TypeKind::Resource(ResourceKind::SqliteTransaction) => "Transaction".to_owned(),
            TypeKind::Resource(ResourceKind::HttpSession) => "HttpSession".to_owned(),
            TypeKind::Resource(ResourceKind::ResponseStream) => "ResponseStream".to_owned(),
            TypeKind::FsError => "FsError".to_owned(),
            TypeKind::EnvError => "EnvError".to_owned(),
            TypeKind::RandomError => "RandomError".to_owned(),
            TypeKind::JsonValue => "Value".to_owned(),
            TypeKind::JsonError => "JsonError".to_owned(),
            TypeKind::TomlError => "TomlError".to_owned(),
            TypeKind::TomlSchemaError => "TomlSchemaError".to_owned(),
            TypeKind::HtmlDocument => "HtmlDocument".to_owned(),
            TypeKind::HtmlNode => "HtmlNode".to_owned(),
            TypeKind::HtmlError => "HtmlError".to_owned(),
            TypeKind::RegexPattern => "RegexPattern".to_owned(),
            TypeKind::RegexError => "RegexError".to_owned(),
            TypeKind::CompressError => "CompressError".to_owned(),
            TypeKind::ProcessError => "ProcessError".to_owned(),
            TypeKind::PathError => "PathError".to_owned(),
            TypeKind::TaskError => "TaskError".to_owned(),
            TypeKind::Opaque(OpaqueKind::HttpError) => "HttpError".to_owned(),
            TypeKind::Opaque(OpaqueKind::HttpMethod) => "HttpMethod".to_owned(),
            TypeKind::Opaque(OpaqueKind::RefinementError) => "RefinementError".to_owned(),
            TypeKind::Opaque(OpaqueKind::RequestOptions) => "RequestOptions".to_owned(),
            TypeKind::Opaque(OpaqueKind::Header) => "Header".to_owned(),
            TypeKind::Opaque(OpaqueKind::SessionOptions) => "SessionOptions".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerOptions) => "ServerOptions".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerRoute) => "ServerRoute".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerHeader) => "ServerHeader".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerResponse) => "ServerResponse".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerRequest) => "ServerRequest".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerMethod) => "ServerMethod".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerError) => "ServerError".to_owned(),
            TypeKind::Opaque(OpaqueKind::ServerAction) => "ServerAction".to_owned(),
            TypeKind::Opaque(OpaqueKind::DbError) => "DbError".to_owned(),
            TypeKind::Opaque(OpaqueKind::SqlValue) => "SqlValue".to_owned(),
            TypeKind::Opaque(OpaqueKind::SqlKind) => "SqlKind".to_owned(),
            TypeKind::Opaque(OpaqueKind::TomlDocument) => "TomlDocument".to_owned(),
            TypeKind::Array(element) => format!("Array<{}>", self.name(*element)),
            TypeKind::Task(payload) => format!("Task<{}>", self.name(*payload)),
            TypeKind::Map(key, value) => {
                format!("Map<{}, {}>", self.name(*key), self.name(*value))
            }
            TypeKind::Tuple(elements) => {
                let elements = elements
                    .iter()
                    .map(|element| self.name(*element))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({elements})")
            }
            TypeKind::Option(payload) => format!("Option<{}>", self.name(*payload)),
            TypeKind::Result(ok, error) => {
                format!("Result<{}, {}>", self.name(*ok), self.name(*error))
            }
            TypeKind::Parameter(id) => self
                .parameter_name(*id)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("<T{}>", id.index())),
            TypeKind::Nominal {
                declaration,
                arguments,
            } => {
                let name = self
                    .nominal_names
                    .get(declaration)
                    .cloned()
                    .unwrap_or_else(|| format!("<type#{}>", declaration.index()));
                if arguments.is_empty() {
                    name
                } else {
                    let arguments = arguments
                        .iter()
                        .map(|argument| self.name(*argument))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{name}<{arguments}>")
                }
            }
        }
    }

    fn insert_fixed(&mut self, id: Type, kind: TypeKind) {
        let index = id.0 as usize;
        assert_eq!(index, self.kinds.len(), "primitive type IDs are contiguous");
        self.interned.insert(kind.clone(), id);
        self.kinds.push(kind);
    }

    fn intern(&mut self, kind: TypeKind) -> Type {
        if let Some(id) = self.interned.get(&kind) {
            return *id;
        }
        let id = Type(self.kinds.len() as u32);
        self.kinds.push(kind.clone());
        self.interned.insert(kind, id);
        id
    }

    pub fn is_hash_capable(&self, ty: Type) -> bool {
        matches!(
            self.kind(ty),
            TypeKind::Bool | TypeKind::Integer { .. } | TypeKind::String | TypeKind::Bytes
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_and_composites_are_canonical() {
        let mut table = TypeTable::default();
        assert_eq!(Type::Int, Type::I64);
        assert_eq!(Type::Float, Type::F64);
        assert_eq!(
            table.tuple(vec![Type::I32, Type::Bool]),
            table.tuple(vec![Type::I32, Type::Bool])
        );
        assert_eq!(table.option(Type::I32), table.option(Type::I32));
        assert_eq!(table.name(Type::Int), "I64");
    }

    #[test]
    fn sqlite_nullable_decoder_result_types_are_fixed_options() {
        let table = TypeTable::default();
        assert_eq!(table.kind(Type::OptionInt), &TypeKind::Option(Type::Int));
        assert_eq!(
            table.kind(Type::OptionFloat),
            &TypeKind::Option(Type::Float)
        );
        assert_eq!(table.kind(Type::OptionBool), &TypeKind::Option(Type::Bool));
        assert_eq!(
            table.kind(Type::SqliteOptionalIntDbResult),
            &TypeKind::Result(Type::OptionInt, Type::DbError)
        );
        assert_eq!(
            table.kind(Type::SqliteOptionalFloatDbResult),
            &TypeKind::Result(Type::OptionFloat, Type::DbError)
        );
        assert_eq!(
            table.kind(Type::SqliteOptionalStringDbResult),
            &TypeKind::Result(Type::OptionString, Type::DbError)
        );
        assert_eq!(
            table.kind(Type::SqliteOptionalBytesDbResult),
            &TypeKind::Result(Type::OptionBytes, Type::DbError)
        );
        assert_eq!(
            table.kind(Type::SqliteOptionalBoolDbResult),
            &TypeKind::Result(Type::OptionBool, Type::DbError)
        );
    }

    #[test]
    fn std_http_types_are_opaque_or_affine_and_named() {
        let mut table = TypeTable::default();
        assert!(matches!(
            table.kind(Type::RequestOptions),
            TypeKind::Opaque(OpaqueKind::RequestOptions)
        ));
        assert!(matches!(
            table.kind(Type::Header),
            TypeKind::Opaque(OpaqueKind::Header)
        ));
        assert!(matches!(
            table.kind(Type::HttpError),
            TypeKind::Opaque(OpaqueKind::HttpError)
        ));
        assert!(table.is_direct_resource(Type::Response));
        assert!(table.is_closable_resource(Type::ReadFile));
        assert!(!table.is_closable_resource(Type::Response));
        assert!(table.is_closable_resource(Type::HttpSession));
        assert!(table.is_direct_resource(Type::HttpSession));
        assert!(table.is_closable_resource(Type::ResponseStream));
        assert!(table.is_direct_resource(Type::ResponseStream));
        assert!(table.is_generic_resource_close(Type::ReadFile));
        assert!(table.is_generic_resource_close(Type::SqliteConnection));
        assert!(table.is_generic_resource_close(Type::SqliteStatement));
        assert_eq!(table.name(Type::SqliteStatement), "Statement");
        assert!(table.is_direct_resource(Type::SqliteTransaction));
        assert!(table.is_closable_resource(Type::SqliteTransaction));
        assert!(table.is_generic_resource_close(Type::SqliteTransaction));
        assert_eq!(table.name(Type::SqliteTransaction), "Transaction");
        assert!(!table.is_generic_resource_close(Type::HttpSession));
        assert!(!table.is_generic_resource_close(Type::ResponseStream));
        assert!(table.contains_resource(Type::HttpSessionResult));
        assert!(table.contains_resource(Type::ResponseHttpResult));
        assert!(table.contains_resource(Type::ResponseStreamHttpResult));
        assert!(!table.contains_resource(Type::StreamChunkHttpResult));
        assert_eq!(
            table.kind(Type::OptionBytes),
            &TypeKind::Option(Type::Bytes)
        );
        assert!(!table.contains_resource(Type::RequestOptions));
        assert_eq!(table.name(Type::RequestOptions), "RequestOptions");
        assert_eq!(table.name(Type::Header), "Header");
        assert_eq!(table.name(Type::Response), "Response");
        assert_eq!(table.name(Type::HttpSession), "HttpSession");
        assert_eq!(table.name(Type::ResponseStream), "ResponseStream");
        assert_eq!(table.name(Type::HttpError), "HttpError");
        assert_eq!(
            table.name(Type::ResponseHttpResult),
            "Result<Response, HttpError>"
        );
        assert_eq!(
            table.name(Type::BytesHttpResult),
            "Result<Bytes, HttpError>"
        );
        assert_eq!(table.name(Type::OptionBytes), "Option<Bytes>");
        assert_eq!(
            table.name(Type::ResponseStreamHttpResult),
            "Result<ResponseStream, HttpError>"
        );
        assert_eq!(
            table.name(Type::StreamChunkHttpResult),
            "Result<Option<Bytes>, HttpError>"
        );
        let task = table.task(Type::ResponseHttpResult);
        assert!(table.contains_task(task));
    }
}
