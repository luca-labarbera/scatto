use scatto_hir::{HirTypeDecl, NominalTypeId, Type, TypeTable};

pub const ASYNC_FRAME_VERSION: u16 = 1;
pub const ASYNC_FRAME_HEADER_SIZE: usize = 16;
pub const ASYNC_FRAME_MAX_ALIGN: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FunctionId(u32);

impl FunctionId {
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(u32);

impl BlockId {
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ValueId(u32);

impl ValueId {
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(u32);

impl LocalId {
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalKind {
    Parameter,
    Let,
    Using,
    Temporary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub id: LocalId,
    pub name: Option<String>,
    pub ty: Type,
    pub kind: LocalKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub parameters: Vec<Type>,
    pub return_type: Type,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub types: TypeTable,
    pub type_declarations: Vec<HirTypeDecl>,
    pub functions: Vec<Function>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub id: FunctionId,
    pub source_path: String,
    pub module_path: String,
    pub name: String,
    pub is_async: bool,
    pub async_frame: Option<AsyncFrame>,
    pub signature: Signature,
    pub params: Vec<LocalId>,
    pub locals: Vec<Local>,
    pub entry: BlockId,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncFrame {
    pub version: u16,
    pub payload: Type,
    pub size: usize,
    pub align: usize,
    pub source_end: usize,
    pub result_offset: usize,
    pub resume_state_count: u32,
    pub fields: Vec<AsyncFrameField>,
    pub resume_points: Vec<AsyncResumePoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsyncFrameField {
    pub offset: usize,
    pub ty: Type,
    pub kind: AsyncFrameFieldKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncFrameFieldKind {
    Result,
    Parameter { local: LocalId },
    Header { index: u8 },
    Local { local: LocalId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsyncResumePoint {
    pub state: u32,
    pub block: BlockId,
    pub instruction: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: BlockId,
    pub instructions: Vec<Inst>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Constant {
    Unit,
    Bool(bool),
    Integer { value: i128, ty: Type },
    Float { bits: u64, ty: Type },
    HttpError(u32),
    DbError(u32),
    RefinementError(u32),
    HttpMethod(u32),
    ServerMethod(u32),
    ServerError(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Negate,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericOp {
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    CheckedDiv,
    ToI32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonBuildOperation {
    Null,
    Bool,
    Int,
    Float,
    String,
    Array,
    Object,
    ArrayAppend,
    ObjectSet,
}

/// Wire profile used by typed JSON encoding.
///
/// `Scatto` preserves the general language codec surface. `ServiceContract`
/// restricts values to the portable schema supported by BE-08 contracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JsonEncodeProfile {
    Scatto,
    ServiceContract,
}

/// Wire profile used by typed JSON decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JsonDecodeProfile {
    Scatto,
    ServiceRequest,
    ServiceResponse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextDecodeMode {
    Charset,
    HttpContentType,
    Html,
}

impl JsonBuildOperation {
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Null => scatto_abi::json::JSON_BUILD_NULL,
            Self::Bool => scatto_abi::json::JSON_BUILD_BOOL,
            Self::Int => scatto_abi::json::JSON_BUILD_INT,
            Self::Float => scatto_abi::json::JSON_BUILD_FLOAT,
            Self::String => scatto_abi::json::JSON_BUILD_STRING,
            Self::Array => scatto_abi::json::JSON_BUILD_ARRAY,
            Self::Object => scatto_abi::json::JSON_BUILD_OBJECT,
            Self::ArrayAppend => scatto_abi::json::JSON_BUILD_ARRAY_APPEND,
            Self::ObjectSet => scatto_abi::json::JSON_BUILD_OBJECT_SET,
        }
    }

    pub const fn argument_types(self) -> &'static [Type] {
        match self {
            Self::Null | Self::Array | Self::Object => &[],
            Self::Bool => &[Type::Bool],
            Self::Int => &[Type::Int],
            Self::Float => &[Type::Float],
            Self::String => &[Type::String],
            Self::ArrayAppend => &[Type::JsonValue, Type::JsonValue],
            Self::ObjectSet => &[Type::JsonValue, Type::String, Type::JsonValue],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskCombinator {
    Join2,
    TryJoin2,
    Timeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpBodyMode {
    Bytes,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpServerValueOp {
    Defaults,
    Options,
    Route,
    Header,
    Response,
    Method,
    Path,
    Query,
    Headers,
    Body,
    HeaderName,
    HeaderValue,
    HeaderValues,
    ActionReply,
    ActionStop,
}

impl HttpServerValueOp {
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Defaults => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_DEFAULTS,
            Self::Options => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_OPTIONS,
            Self::Route => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_ROUTE,
            Self::Header => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_HEADER,
            Self::Response => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_RESPONSE,
            Self::Method => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_METHOD,
            Self::Path => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_PATH,
            Self::Query => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_QUERY,
            Self::Headers => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_HEADERS,
            Self::Body => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_BODY,
            Self::HeaderName => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_NAME,
            Self::HeaderValue => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_VALUE,
            Self::HeaderValues => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_HEADER_VALUES,
            Self::ActionReply => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_ACTION_REPLY,
            Self::ActionStop => scatto_abi::http_server::HTTP_SERVER_VALUE_OP_ACTION_STOP,
        }
    }

    pub const fn arity(self) -> usize {
        match self {
            Self::Defaults => 1,
            Self::Options => 9,
            Self::Route => 3,
            Self::Header => 2,
            Self::Response => 3,
            Self::Method
            | Self::Path
            | Self::Query
            | Self::Headers
            | Self::Body
            | Self::HeaderName
            | Self::HeaderValue => 1,
            Self::HeaderValues => 2,
            Self::ActionReply | Self::ActionStop => 1,
        }
    }

    pub const fn result_type(self) -> Type {
        match self {
            Self::Defaults | Self::Options => Type::ServerOptionsResult,
            Self::Route => Type::ServerRouteResult,
            Self::Header => Type::ServerHeaderResult,
            Self::Response => Type::ServerResponseResult,
            Self::Method => Type::ServerMethod,
            Self::Path | Self::Query | Self::HeaderName | Self::HeaderValue => Type::String,
            Self::Headers => Type::ServerHeaderArray,
            Self::Body => Type::Bytes,
            Self::HeaderValues => Type::StringArray,
            Self::ActionReply | Self::ActionStop => Type::ServerAction,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inst {
    Const {
        result: ValueId,
        value: Constant,
    },
    StringLiteral {
        result: ValueId,
        value: String,
    },
    LoadLocal {
        result: ValueId,
        local: LocalId,
    },
    StoreLocal {
        local: LocalId,
        value: ValueId,
    },
    Unary {
        result: ValueId,
        operator: UnaryOp,
        operand: ValueId,
    },
    Binary {
        result: ValueId,
        operator: BinaryOp,
        left: ValueId,
        right: ValueId,
    },
    CheckedNumeric {
        result: ValueId,
        operator: NumericOp,
        arguments: Vec<ValueId>,
    },
    Aggregate {
        result: ValueId,
        ty: Type,
        variant: Option<u32>,
        fields: Vec<ValueId>,
    },
    Extract {
        result: ValueId,
        base: ValueId,
        index: u32,
    },
    ExtractVariant {
        result: ValueId,
        base: ValueId,
        tag: u32,
        index: u32,
    },
    DistinctWrap {
        result: ValueId,
        declaration: NominalTypeId,
        value: ValueId,
    },
    DistinctUnwrap {
        result: ValueId,
        declaration: NominalTypeId,
        value: ValueId,
    },
    Call {
        result: ValueId,
        function: FunctionId,
        arguments: Vec<ValueId>,
    },
    TaskCreate {
        result: ValueId,
        function: FunctionId,
        arguments: Vec<ValueId>,
        payload: Type,
    },
    TaskAwait {
        result: ValueId,
        task: ValueId,
        destination: LocalId,
    },
    TaskCombinator {
        result: ValueId,
        combinator: TaskCombinator,
        destination: LocalId,
        first: ValueId,
        second: Option<ValueId>,
        first_output: LocalId,
        second_output: Option<LocalId>,
        error_output: Option<LocalId>,
    },
    TimeSleep {
        result: ValueId,
        delay: ValueId,
        payload: Type,
    },
    HttpDefaults {
        result: ValueId,
    },
    HttpOptions {
        result: ValueId,
        timeout: ValueId,
        redirects: ValueId,
        body_limit: ValueId,
    },
    HttpHeader {
        result: ValueId,
        name: ValueId,
        value: ValueId,
    },
    HttpWithHeader {
        result: ValueId,
        options: ValueId,
        header: ValueId,
    },
    HttpSessionOptions {
        result: ValueId,
        max_idle_connections: ValueId,
        max_idle_connections_per_host: ValueId,
        max_idle_age_ms: ValueId,
        cookie_jar: ValueId,
    },
    HttpWithRedirectOrigin {
        result: ValueId,
        options: ValueId,
        origin: ValueId,
    },
    HttpRequest {
        result: ValueId,
        session: Option<ValueId>,
        method_and_body: Option<(ValueId, ValueId)>,
        url: ValueId,
        options: ValueId,
        stream: bool,
        payload: Type,
    },
    ProcessCall {
        result: ValueId,
        arguments: [ValueId; 5],
    },
    HttpValue {
        result: ValueId,
        builtin: scatto_hir::BuiltinFunction,
        arguments: Vec<ValueId>,
    },
    HttpBody {
        result: ValueId,
        mode: HttpBodyMode,
        response: ValueId,
        max_bytes: ValueId,
        payload: Type,
    },
    HttpClose {
        result: ValueId,
        response: ValueId,
    },
    SqliteCall {
        result: ValueId,
        builtin: scatto_hir::BuiltinFunction,
        arguments: Vec<ValueId>,
        result_type: Type,
    },
    HttpResponseHeaderValues {
        result: ValueId,
        response: ValueId,
        name: ValueId,
    },
    HttpResponseStatus {
        result: ValueId,
        response: ValueId,
    },
    HttpSessionCreate {
        result: ValueId,
        options: ValueId,
    },
    HttpStreamNext {
        result: ValueId,
        stream: ValueId,
        max_chunk_bytes: ValueId,
        payload: Type,
    },
    HttpStreamStatus {
        result: ValueId,
        stream: ValueId,
    },
    HttpStreamHeaderValues {
        result: ValueId,
        stream: ValueId,
        name: ValueId,
    },
    HttpStreamClose {
        result: ValueId,
        stream: ValueId,
    },
    HttpSessionClose {
        result: ValueId,
        session: ValueId,
    },
    HttpServerValue {
        result: ValueId,
        op: HttpServerValueOp,
        arguments: Vec<ValueId>,
    },
    HttpServerStartTask {
        result: ValueId,
        options: ValueId,
        routes: ValueId,
        payload: Type,
    },
    HttpServerStopTask {
        result: ValueId,
        server: ValueId,
        payload: Type,
    },
    HttpServerRunTask {
        result: ValueId,
        server: ValueId,
        handler: FunctionId,
        payload: Type,
        next_payload: Type,
        reply_payload: Type,
    },
    ConsolePrintInt {
        result: ValueId,
        argument: ValueId,
    },
    ConsolePrintString {
        result: ValueId,
        argument: ValueId,
    },
    TextCharCount {
        result: ValueId,
        argument: ValueId,
    },
    TextFromUtf8 {
        result: ValueId,
        argument: ValueId,
    },
    TextDecode {
        result: ValueId,
        input: ValueId,
        encoding: ValueId,
        mode: TextDecodeMode,
    },
    TextToUtf8 {
        result: ValueId,
        argument: ValueId,
    },
    TextSlice {
        result: ValueId,
        string: ValueId,
        start: ValueId,
        end: ValueId,
    },
    ArrayEmpty {
        result: ValueId,
        element: Type,
    },
    ArrayLen {
        result: ValueId,
        array: ValueId,
    },
    ArrayGet {
        result: ValueId,
        array: ValueId,
        index: ValueId,
    },
    ArrayPush {
        result: ValueId,
        array: ValueId,
        value: ValueId,
    },
    ArraySet {
        result: ValueId,
        array: ValueId,
        index: ValueId,
        value: ValueId,
    },
    ArraySlice {
        result: ValueId,
        array: ValueId,
        start: ValueId,
        end: ValueId,
    },
    ArrayReverse {
        result: ValueId,
        array: ValueId,
    },
    ArrayConcat {
        result: ValueId,
        left: ValueId,
        right: ValueId,
    },
    MapEmpty {
        result: ValueId,
        key: Type,
        value: Type,
    },
    MapLen {
        result: ValueId,
        map: ValueId,
    },
    MapKeys {
        result: ValueId,
        map: ValueId,
    },
    MapValues {
        result: ValueId,
        map: ValueId,
        array_type: Type,
    },
    MapEntries {
        result: ValueId,
        map: ValueId,
        array_type: Type,
    },
    MapEntryAt {
        result: ValueId,
        map: ValueId,
        index: ValueId,
        pair_type: Type,
    },
    MapGet {
        result: ValueId,
        map: ValueId,
        key: ValueId,
    },
    MapContainsKey {
        result: ValueId,
        map: ValueId,
        key: ValueId,
    },
    MapRemove {
        result: ValueId,
        map: ValueId,
        key: ValueId,
    },
    MapInsert {
        result: ValueId,
        map: ValueId,
        key: ValueId,
        value: ValueId,
    },
    MapInsertUnique {
        result: ValueId,
        map: ValueId,
        key: ValueId,
        value: ValueId,
    },
    FsOpen {
        result: ValueId,
        path: ValueId,
    },
    FsRead {
        result: ValueId,
        path: ValueId,
        max_bytes: ValueId,
    },
    FsReadChunk {
        result: ValueId,
        file: ValueId,
        max_bytes: ValueId,
    },
    ResourceClose {
        result: ValueId,
        resource: ValueId,
    },
    FsWriteAtomic {
        result: ValueId,
        path: ValueId,
        data: ValueId,
    },
    EnvGet {
        result: ValueId,
        name: ValueId,
    },
    EnvArgs {
        result: ValueId,
    },
    PathNormalize {
        result: ValueId,
        input: ValueId,
    },
    PathJoin {
        result: ValueId,
        base: ValueId,
        child: ValueId,
    },
    PathParent {
        result: ValueId,
        input: ValueId,
    },
    PathFileName {
        result: ValueId,
        input: ValueId,
    },
    PathExtension {
        result: ValueId,
        input: ValueId,
    },
    PathStem {
        result: ValueId,
        input: ValueId,
    },
    PathIsAbsolute {
        result: ValueId,
        input: ValueId,
    },
    TimeMonotonicMs {
        result: ValueId,
    },
    TimeUnixMs {
        result: ValueId,
    },
    RandomSecureBytes {
        result: ValueId,
        length: ValueId,
    },
    JsonParse {
        result: ValueId,
        input: ValueId,
    },
    JsonDecode {
        result: ValueId,
        input: ValueId,
        target: Type,
        result_type: Type,
        profile: JsonDecodeProfile,
    },
    JsonEncode {
        result: ValueId,
        input: ValueId,
        target: Type,
        profile: JsonEncodeProfile,
    },
    JsonStringify {
        result: ValueId,
        value: ValueId,
    },
    CompressCall {
        result: ValueId,
        operation: u32,
        input: ValueId,
        max_output: ValueId,
    },
    JsonField {
        result: ValueId,
        value: ValueId,
        name: ValueId,
    },
    JsonHasField {
        result: ValueId,
        value: ValueId,
        name: ValueId,
    },
    JsonArrayLen {
        result: ValueId,
        value: ValueId,
    },
    JsonObjectLen {
        result: ValueId,
        value: ValueId,
    },
    JsonObjectKeys {
        result: ValueId,
        value: ValueId,
    },
    JsonArrayGet {
        result: ValueId,
        value: ValueId,
        index: ValueId,
    },
    JsonAsString {
        result: ValueId,
        value: ValueId,
    },
    JsonAsInt {
        result: ValueId,
        value: ValueId,
    },
    JsonAsBool {
        result: ValueId,
        value: ValueId,
    },
    JsonAsFloat {
        result: ValueId,
        value: ValueId,
    },
    JsonIsNull {
        result: ValueId,
        value: ValueId,
    },
    JsonBuild {
        result: ValueId,
        operation: JsonBuildOperation,
        arguments: Vec<ValueId>,
    },
    TomlParse {
        result: ValueId,
        input: ValueId,
    },
    TomlGetString {
        result: ValueId,
        document: ValueId,
        path: ValueId,
    },
    TomlGetInt {
        result: ValueId,
        document: ValueId,
        path: ValueId,
    },
    TomlGetBool {
        result: ValueId,
        document: ValueId,
        path: ValueId,
    },
    TomlApplySchema {
        result: ValueId,
        document: ValueId,
        schema: ValueId,
    },
    RegexCompile {
        result: ValueId,
        source: ValueId,
    },
    RegexIsMatch {
        result: ValueId,
        pattern: ValueId,
        input: ValueId,
    },
    RegexFind {
        result: ValueId,
        pattern: ValueId,
        input: ValueId,
    },
    RegexReplaceAll {
        result: ValueId,
        pattern: ValueId,
        input: ValueId,
        replacement: ValueId,
    },
    HtmlParse {
        result: ValueId,
        input: ValueId,
    },
    HtmlSelect {
        result: ValueId,
        document: ValueId,
        selector: ValueId,
    },
    HtmlText {
        result: ValueId,
        node: ValueId,
    },
    HtmlAttribute {
        result: ValueId,
        node: ValueId,
        name: ValueId,
    },
    TestAssertEqInt {
        result: ValueId,
        expected: ValueId,
        actual: ValueId,
    },
    TestAssertBool {
        result: ValueId,
        condition: ValueId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrapCode {
    InternalUnreachable,
    IntegerOverflow,
    DivideByZero,
    IntegerMinDivNegOne,
}

impl TrapCode {
    pub const fn abi_code(self) -> u32 {
        match self {
            Self::InternalUnreachable => 0,
            Self::IntegerOverflow => 1,
            Self::DivideByZero => 2,
            Self::IntegerMinDivNegOne => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Terminator {
    Goto(BlockId),
    Branch {
        condition: ValueId,
        then_block: BlockId,
        else_block: BlockId,
    },
    SwitchTag {
        value: ValueId,
        cases: Vec<(u32, BlockId)>,
        default: BlockId,
    },
    Checkpoint {
        next: BlockId,
        cleanup: Vec<LocalId>,
    },
    Return(Option<ValueId>),
    Trap(TrapCode),
}
