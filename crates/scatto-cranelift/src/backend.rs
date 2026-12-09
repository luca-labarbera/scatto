use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use cranelift_codegen::Context;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::{Ieee32, Ieee64};
use cranelift_codegen::ir::{
    AbiParam, Block, FuncRef, Function as ClifFunction, GlobalValue, InstBuilder, MemFlagsData,
    Signature as ClifSignature, StackSlot, StackSlotData, StackSlotKind, TrapCode as ClifTrapCode,
    UserFuncName, types,
};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings;
use cranelift_codegen::settings::Configurable;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};
use scatto_mir::{
    BinaryOp, BlockId, BuiltinFunction, Constant, Function, FunctionId, Inst, JsonDecodeProfile,
    JsonEncodeProfile, Layout, Layouts, LocalId, LocalKind, NominalTypeId, NumericErrorVariant,
    NumericOp, OpaqueKind, Program, Terminator, TextDecodeMode, TrapCode, Type, TypeKind, UnaryOp,
    ValueId,
};

mod json_codec;

use super::{CodegenError, is_supported_target};

const OBJECT_NAME: &str = "scatto_program";
const INTERNAL_SYMBOL_PREFIX: &str = "scatto_fn_";
const RUNTIME_SYMBOL_PREFIX: &str = "scatto_rt_";
const MAX_SYMBOL_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeExportError {
    EmptySymbol,
    SymbolTooLong,
    InvalidSymbol,
    ReservedPrefix(&'static str),
}

impl fmt::Display for NativeExportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySymbol => formatter.write_str("export symbol must not be empty"),
            Self::SymbolTooLong => write!(
                formatter,
                "export symbol exceeds the {MAX_SYMBOL_BYTES}-byte limit"
            ),
            Self::InvalidSymbol => {
                formatter.write_str("export symbol must match [A-Za-z_][A-Za-z0-9_]* and use ASCII")
            }
            Self::ReservedPrefix(prefix) => {
                write!(formatter, "export symbol uses reserved prefix `{prefix}`")
            }
        }
    }
}

impl Error for NativeExportError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodegenProfile {
    Debug,
    Release,
}

fn unique_map_updates_enabled() -> bool {
    match std::env::var("SCATTO_OPT_MAP_UNIQUE") {
        Ok(value) => !matches!(value.as_str(), "0" | "off" | "false"),
        Err(_) => true,
    }
}

fn unique_array_updates_enabled() -> bool {
    match std::env::var("SCATTO_OPT_ARRAY_UNIQUE") {
        Ok(value) => !matches!(value.as_str(), "0" | "off" | "false"),
        Err(_) => true,
    }
}

fn range_proofs_enabled() -> bool {
    match std::env::var("SCATTO_OPT_RANGE") {
        Ok(value) => !matches!(value.as_str(), "0" | "off" | "false"),
        Err(_) => true,
    }
}

fn trusted_access_enabled() -> bool {
    match std::env::var("SCATTO_OPT_TRUSTED_ACCESS") {
        Ok(value) => !matches!(value.as_str(), "0" | "off" | "false"),
        Err(_) => true,
    }
}

fn trusted_map_access_enabled() -> bool {
    match std::env::var("SCATTO_OPT_TRUSTED_MAP_ACCESS") {
        Ok(value) => matches!(value.as_str(), "1" | "on" | "true"),
        Err(_) => false,
    }
}

fn scalar_local_ssa_enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0" | "off" | "false"))
}

fn scalar_local_ssa_enabled() -> bool {
    scalar_local_ssa_enabled_from(std::env::var("SCATTO_OPT_LOCAL_SSA").ok().as_deref())
}

fn condition_branches_enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0" | "off" | "false"))
}

fn condition_branches_enabled() -> bool {
    condition_branches_enabled_from(std::env::var("SCATTO_OPT_CONDITION").ok().as_deref())
}

/// Stable cache identity for the effective Release optimization switches.
/// These internal experiments alter generated artifacts without changing the
/// compiler binary, so the executable cache includes their resolved values.
pub fn optimization_identity(profile: CodegenProfile) -> String {
    optimization_identity_with_trusted_access(
        profile,
        trusted_access_enabled(),
        trusted_map_access_enabled(),
        condition_branches_enabled(),
    )
}

fn optimization_identity_with_trusted_access(
    profile: CodegenProfile,
    trusted_access: bool,
    trusted_map_access: bool,
    condition_branches: bool,
) -> String {
    optimization_identity_with_switches(
        profile,
        trusted_access,
        trusted_map_access,
        scalar_local_ssa_enabled(),
        condition_branches,
    )
}

fn optimization_identity_with_switches(
    profile: CodegenProfile,
    trusted_access: bool,
    trusted_map_access: bool,
    scalar_local_ssa: bool,
    condition_branches: bool,
) -> String {
    match profile {
        CodegenProfile::Debug => format!(
            "debug;scalar_local_ssa={scalar_local_ssa};condition_branches={condition_branches}"
        ),
        CodegenProfile::Release => format!(
            "release;array_unique={};map_unique={};scalar_inline={};range_proofs={};trusted_access={};trusted_map_access={};scalar_local_ssa={};condition_branches={}",
            unique_array_updates_enabled(),
            unique_map_updates_enabled(),
            scalar_inlining_enabled(),
            range_proofs_enabled(),
            trusted_access,
            trusted_map_access,
            scalar_local_ssa,
            condition_branches,
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeExportMode {
    Value,
    ProcessMain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeExport {
    function: FunctionId,
    symbol: String,
    mode: NativeExportMode,
}

impl NativeExport {
    pub fn new(function: FunctionId, symbol: impl Into<String>) -> Result<Self, NativeExportError> {
        let symbol = symbol.into();
        validate_symbol(&symbol)?;
        Ok(Self {
            function,
            symbol,
            mode: NativeExportMode::Value,
        })
    }

    pub fn process_main(function: FunctionId) -> Self {
        Self {
            function,
            symbol: scatto_abi::ENTRYPOINT_SYMBOL.to_owned(),
            mode: NativeExportMode::ProcessMain,
        }
    }

    pub const fn function(&self) -> FunctionId {
        self.function
    }

    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    pub const fn mode(&self) -> NativeExportMode {
        self.mode
    }
}

fn validate_symbol(symbol: &str) -> Result<(), NativeExportError> {
    if symbol.is_empty() {
        return Err(NativeExportError::EmptySymbol);
    }
    if symbol.len() > MAX_SYMBOL_BYTES {
        return Err(NativeExportError::SymbolTooLong);
    }
    let mut bytes = symbol.bytes();
    let Some(first) = bytes.next() else {
        return Err(NativeExportError::EmptySymbol);
    };
    if !(first == b'_' || first.is_ascii_alphabetic())
        || !bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
    {
        return Err(NativeExportError::InvalidSymbol);
    }
    if symbol.starts_with(INTERNAL_SYMBOL_PREFIX) {
        return Err(NativeExportError::ReservedPrefix(INTERNAL_SYMBOL_PREFIX));
    }
    if symbol.starts_with(RUNTIME_SYMBOL_PREFIX) {
        return Err(NativeExportError::ReservedPrefix(RUNTIME_SYMBOL_PREFIX));
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct DeclaredFunction {
    id: FuncId,
    signature: ClifSignature,
}

struct AsyncPolls {
    ids: BTreeMap<FunctionId, FuncId>,
}

struct RuntimeIds {
    console: FuncId,
    console_string: FuncId,
    test_assert_eq: FuncId,
    test_assert_bool: FuncId,
    trap: FuncId,
    copy_bytes: FuncId,
    roots_push: FuncId,
    roots_pop: FuncId,
    string_new: FuncId,
    text_equal: FuncId,
    text_char_count: FuncId,
    text_from_utf8: FuncId,
    text_decode: FuncId,
    text_decode_http: FuncId,
    text_decode_html: FuncId,
    text_to_utf8: FuncId,
    text_slice: FuncId,
    array_empty: FuncId,
    array_len: FuncId,
    array_len_trusted: Option<FuncId>,
    array_get: FuncId,
    array_get_trusted: Option<FuncId>,
    array_push: FuncId,
    array_push_unique: FuncId,
    array_set: FuncId,
    array_slice: FuncId,
    array_reverse: FuncId,
    array_concat: FuncId,
    array_set_unique: FuncId,
    map_empty: FuncId,
    map_len: FuncId,
    map_keys: FuncId,
    map_values: FuncId,
    map_entries: FuncId,
    map_entry_at: FuncId,
    map_get: FuncId,
    map_get_trusted: Option<FuncId>,
    map_insert: FuncId,
    map_insert_unique: FuncId,
    map_remove: FuncId,
    fs_open: FuncId,
    fs_read: FuncId,
    fs_read_chunk: FuncId,
    fs_close_read: FuncId,
    fs_write_atomic: FuncId,
    env_get: FuncId,
    env_args: FuncId,
    path_normalize: FuncId,
    path_join: FuncId,
    path_parent: FuncId,
    path_file_name: FuncId,
    path_extension: FuncId,
    path_stem: FuncId,
    path_is_absolute: FuncId,
    random_secure_bytes: FuncId,
    json_parse: FuncId,
    json_stringify: FuncId,
    json_field: FuncId,
    json_has_field: FuncId,
    json_array_len: FuncId,
    json_object_len: FuncId,
    json_object_keys: FuncId,
    json_array_get: FuncId,
    json_as_string: FuncId,
    json_as_int: FuncId,
    json_as_bool: FuncId,
    json_as_float: FuncId,
    json_is_null: FuncId,
    json_build: FuncId,
    json_decode: FuncId,
    json_encode: FuncId,
    json_decode_service: FuncId,
    json_encode_service: FuncId,
    toml_parse: FuncId,
    toml_get: FuncId,
    toml_apply_schema: FuncId,
    regex_compile: FuncId,
    regex_is_match: FuncId,
    regex_find: FuncId,
    regex_replace_all: FuncId,
    html_parse: FuncId,
    html_select: FuncId,
    html_text: FuncId,
    html_attribute: FuncId,
    time_sleep: FuncId,
    time_monotonic_ms: FuncId,
    time_unix_ms: FuncId,
    task_new: FuncId,
    task_await: FuncId,
    task_await_into: FuncId,
    task_join: FuncId,
    task_checkpoint: FuncId,
    http_defaults: FuncId,
    http_options: FuncId,
    http_header: FuncId,
    http_with_header: FuncId,
    http_session_options: FuncId,
    http_with_redirect_origin: FuncId,
    http_session: FuncId,
    http_session_close: FuncId,
    http_stream_next_task: FuncId,
    http_stream_status: FuncId,
    http_stream_header_values: FuncId,
    http_stream_close: FuncId,
    http_response_header_values: FuncId,
    http_response_status: FuncId,
    http_request_task: FuncId,
    process_call: FuncId,
    http_value: FuncId,
    http_body_task: FuncId,
    http_close: FuncId,
    http_server_value: FuncId,
    http_server_start_task: FuncId,
    http_server_stop_task: FuncId,
    http_server_run_task: FuncId,
    http_adapter_submit: FuncId,
    http_adapter_session_open: FuncId,
    http_adapter_session_close: FuncId,
    http_adapter_cookie_state: FuncId,
    http_adapter_stream_next: FuncId,
    http_adapter_stream_close: FuncId,
    http_server_adapter_submit: FuncId,
    sqlite_call: FuncId,
    sql_value_call: FuncId,
    compress_call: FuncId,
}

struct RuntimeRefs {
    console: FuncRef,
    console_string: FuncRef,
    test_assert_eq: FuncRef,
    test_assert_bool: FuncRef,
    trap: FuncRef,
    copy_bytes: FuncRef,
    roots_push: FuncRef,
    roots_pop: FuncRef,
    string_new: FuncRef,
    text_equal: FuncRef,
    text_char_count: FuncRef,
    text_from_utf8: FuncRef,
    text_decode: FuncRef,
    text_decode_http: FuncRef,
    text_decode_html: FuncRef,
    text_to_utf8: FuncRef,
    text_slice: FuncRef,
    array_empty: FuncRef,
    array_len: FuncRef,
    array_len_trusted: Option<FuncRef>,
    array_get: FuncRef,
    array_get_trusted: Option<FuncRef>,
    array_push: FuncRef,
    array_push_unique: FuncRef,
    array_set: FuncRef,
    array_slice: FuncRef,
    array_reverse: FuncRef,
    array_concat: FuncRef,
    array_set_unique: FuncRef,
    map_empty: FuncRef,
    map_len: FuncRef,
    map_keys: FuncRef,
    map_values: FuncRef,
    map_entries: FuncRef,
    map_entry_at: FuncRef,
    map_get: FuncRef,
    map_get_trusted: Option<FuncRef>,
    map_insert: FuncRef,
    map_insert_unique: FuncRef,
    map_remove: FuncRef,
    fs_open: FuncRef,
    fs_read: FuncRef,
    fs_read_chunk: FuncRef,
    fs_close_read: FuncRef,
    fs_write_atomic: FuncRef,
    env_get: FuncRef,
    env_args: FuncRef,
    path_normalize: FuncRef,
    path_join: FuncRef,
    path_parent: FuncRef,
    path_file_name: FuncRef,
    path_extension: FuncRef,
    path_stem: FuncRef,
    path_is_absolute: FuncRef,
    random_secure_bytes: FuncRef,
    json_parse: FuncRef,
    json_stringify: FuncRef,
    json_field: FuncRef,
    json_has_field: FuncRef,
    json_array_len: FuncRef,
    json_object_len: FuncRef,
    json_object_keys: FuncRef,
    json_array_get: FuncRef,
    json_as_string: FuncRef,
    json_as_int: FuncRef,
    json_as_bool: FuncRef,
    json_as_float: FuncRef,
    json_is_null: FuncRef,
    json_build: FuncRef,
    json_decode: FuncRef,
    json_encode: FuncRef,
    json_decode_service: FuncRef,
    json_encode_service: FuncRef,
    toml_parse: FuncRef,
    toml_get: FuncRef,
    toml_apply_schema: FuncRef,
    regex_compile: FuncRef,
    regex_is_match: FuncRef,
    regex_find: FuncRef,
    regex_replace_all: FuncRef,
    html_parse: FuncRef,
    html_select: FuncRef,
    html_text: FuncRef,
    html_attribute: FuncRef,
    time_sleep: FuncRef,
    time_monotonic_ms: FuncRef,
    time_unix_ms: FuncRef,
    task_new: FuncRef,
    task_await: FuncRef,
    task_await_into: FuncRef,
    task_join: FuncRef,
    task_checkpoint: FuncRef,
    http_defaults: FuncRef,
    http_options: FuncRef,
    http_header: FuncRef,
    http_with_header: FuncRef,
    http_session_options: FuncRef,
    http_with_redirect_origin: FuncRef,
    http_session: FuncRef,
    http_session_close: FuncRef,
    http_stream_next_task: FuncRef,
    http_stream_status: FuncRef,
    http_stream_header_values: FuncRef,
    http_stream_close: FuncRef,
    http_response_header_values: FuncRef,
    http_response_status: FuncRef,
    http_request_task: FuncRef,
    process_call: FuncRef,
    http_value: FuncRef,
    http_body_task: FuncRef,
    http_close: FuncRef,
    http_server_value: FuncRef,
    http_server_start_task: FuncRef,
    http_server_stop_task: FuncRef,
    http_server_run_task: FuncRef,
    http_adapter_submit: FuncRef,
    http_adapter_session_open: FuncRef,
    http_adapter_session_close: FuncRef,
    http_adapter_cookie_state: FuncRef,
    http_adapter_stream_next: FuncRef,
    http_adapter_stream_close: FuncRef,
    http_server_adapter_submit: FuncRef,
    sqlite_call: FuncRef,
    sql_value_call: FuncRef,
    compress_call: FuncRef,
}

#[derive(Debug, Clone, Copy)]
enum MachineValue {
    Scalar(cranelift_codegen::ir::Value),
    Aggregate(cranelift_codegen::ir::Value),
    Unit,
}

/// Verifies a MIR program and emits one deterministic native object.
///
/// The export, when present, is a parameterless C-ABI wrapper around one MIR
/// function. All Scatto functions remain local symbols in the object.
pub fn emit_program_object(
    program: &Program,
    export: Option<&NativeExport>,
) -> Result<Vec<u8>, CodegenError> {
    emit_program_object_with_profile(program, export, CodegenProfile::Debug)
}

/// Internal experiment switch for the O4 scalar inliner (docs/extensions/43).
/// Unset or any value other than `0`/`off`/`false` keeps the pass enabled.
fn scalar_inlining_enabled() -> bool {
    match std::env::var("SCATTO_OPT_INLINE") {
        Ok(value) => !matches!(value.as_str(), "0" | "off" | "false"),
        Err(_) => true,
    }
}

pub fn emit_program_object_with_profile(
    program: &Program,
    export: Option<&NativeExport>,
    profile: CodegenProfile,
) -> Result<Vec<u8>, CodegenError> {
    emit_program_object_with_profile_and_trusted_access(
        program,
        export,
        profile,
        trusted_access_enabled(),
        trusted_map_access_enabled(),
    )
}

fn emit_program_object_with_profile_and_trusted_access(
    program: &Program,
    export: Option<&NativeExport>,
    profile: CodegenProfile,
    trusted_access_switch: bool,
    trusted_map_access_switch: bool,
) -> Result<Vec<u8>, CodegenError> {
    scatto_mir::verify(program).map_err(CodegenError::InvalidMir)?;
    // Both passes operate on a private MIR copy. The Debug pipeline remains the
    // checked reference for differential tests.
    let optimized = if profile == CodegenProfile::Release
        && (unique_array_updates_enabled()
            || unique_map_updates_enabled()
            || scalar_inlining_enabled())
    {
        let mut optimized = program.clone();
        if unique_map_updates_enabled() {
            scatto_mir::mark_unique_map_updates(&mut optimized);
        }
        if scalar_inlining_enabled() {
            scatto_mir::inline_program(&mut optimized, scatto_mir::InlineConfig::default());
        }
        Some(optimized)
    } else {
        None
    };
    if let Some(optimized) = optimized.as_ref() {
        scatto_mir::verify(optimized).map_err(CodegenError::InvalidMir)?;
    }
    let program = optimized.as_ref().unwrap_or(program);
    let range_proofs = if profile == CodegenProfile::Release && range_proofs_enabled() {
        let candidate = scatto_mir::prove_program(program);
        if scatto_mir::verify_proofs(program, &candidate).is_ok() {
            candidate
        } else {
            scatto_mir::RangeProofs::default()
        }
    } else {
        scatto_mir::RangeProofs::default()
    };
    let array_updates = if profile == CodegenProfile::Release && unique_array_updates_enabled() {
        scatto_mir::plan_unique_array_updates(program)
    } else {
        scatto_mir::ArrayUpdatePlan::default()
    };
    validate_export(program, export)?;
    let layouts = Layouts::new(program)
        .map_err(|error| CodegenError::Internal(format!("invalid type layout: {error}")))?;

    let isa_builder =
        cranelift_native::builder().map_err(|error| CodegenError::Module(error.to_owned()))?;
    let mut flag_builder = settings::builder();
    flag_builder
        .enable("is_pic")
        .map_err(|error| CodegenError::Module(error.to_string()))?;
    if profile == CodegenProfile::Release {
        flag_builder
            .set("opt_level", "speed")
            .map_err(|error| CodegenError::Module(error.to_string()))?;
    }
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|error| CodegenError::Module(error.to_string()))?;
    let triple = isa.triple().to_string();
    if !is_supported_target(&triple) {
        return Err(CodegenError::UnsupportedTarget(triple));
    }
    let call_conv = isa.default_call_conv();
    let object_builder = ObjectBuilder::new(isa, OBJECT_NAME, default_libcall_names())
        .map_err(|error| CodegenError::Module(error.to_string()))?;
    let mut module = ObjectModule::new(object_builder);

    let mut declared = Vec::with_capacity(program.functions.len());
    for function in &program.functions {
        let signature = if function.is_async {
            poll_clif_signature(call_conv)
        } else {
            clif_signature(
                program,
                &function.signature.parameters,
                function.signature.return_type,
                call_conv,
            )
        };
        let symbol = internal_symbol(function.id);
        let id = module
            .declare_function(&symbol, Linkage::Local, &signature)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        declared.push(DeclaredFunction { id, signature });
    }

    let trusted_access = profile == CodegenProfile::Release && trusted_access_switch;
    let trusted_map_access =
        trusted_access && profile == CodegenProfile::Release && trusted_map_access_switch;
    let runtime_ids = declare_runtime_imports(
        &mut module,
        call_conv,
        trusted_access,
        trusted_map_access,
        program,
        &layouts,
    )?;
    let async_polls = collect_async_polls(program, &declared);
    let string_data = declare_string_data(&mut module, program)?;
    let root_descriptors = declare_root_descriptors(&mut module, program, &layouts)?;
    let (json_decode_targets, json_encode_targets) = json_codec_targets(program);
    let managed_descriptors = declare_managed_descriptors(
        &mut module,
        program,
        &layouts,
        json_decode_targets
            .iter()
            .chain(json_encode_targets.iter())
            .copied(),
    )?;
    let json_descriptors = JsonDescriptors {
        ids: json_codec::declare_json_descriptors(
            &mut module,
            program,
            &layouts,
            &root_descriptors,
            &managed_descriptors,
            json_decode_targets,
            json_encode_targets,
        )?,
    };
    let export_target = if let Some(export) = export {
        let target = program
            .functions
            .get(export.function.as_u32() as usize)
            .filter(|function| function.id == export.function)
            .ok_or_else(|| {
                CodegenError::InvalidExport(format!(
                    "function {} does not exist",
                    export.function.as_u32()
                ))
            })?;
        let signature = match export.mode {
            NativeExportMode::Value => {
                clif_signature(program, &[], target.signature.return_type, call_conv)
            }
            NativeExportMode::ProcessMain => process_entry_signature(call_conv),
        };
        let wrapper = module
            .declare_function(export.symbol(), Linkage::Export, &signature)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        Some((wrapper, signature, target.id, export.mode))
    } else {
        None
    };

    let function_inputs = MirFunctionInputs {
        runtime_ids: &runtime_ids,
        string_data: &string_data,
        root_descriptors: &root_descriptors,
        managed_descriptors: &managed_descriptors,
        json_descriptors: &json_descriptors,
        declared: &declared,
        async_polls: &async_polls,
        array_updates: &array_updates,
        trusted_access,
        trusted_map_access,
        scalar_local_ssa: scalar_local_ssa_enabled(),
        program,
        layouts: &layouts,
        range_proofs: &range_proofs,
    };
    for (function, declaration) in program.functions.iter().zip(declared.iter()) {
        define_mir_function(&mut module, &function_inputs, function, declaration)?;
    }
    for function in async_polls.ids.keys() {
        define_async_poll(&mut module, &function_inputs, *function)?;
    }

    if let Some((wrapper_id, wrapper_signature, target_id, mode)) = export_target {
        let inputs = ExportWrapperInputs {
            declared: &declared,
            mode,
            program,
            async_polls: &async_polls,
            runtime_ids: &runtime_ids,
            root_descriptors: &root_descriptors,
        };
        define_export_wrapper(
            &mut module,
            wrapper_id,
            wrapper_signature,
            target_id,
            &inputs,
        )?;
    }

    module
        .finish()
        .emit()
        .map_err(|error| CodegenError::Emit(error.to_string()))
}

fn poll_clif_signature(call_conv: CallConv) -> ClifSignature {
    let mut signature = ClifSignature::new(call_conv);
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I32));
    signature
}

fn collect_async_polls(program: &Program, declared: &[DeclaredFunction]) -> AsyncPolls {
    let ids = program
        .functions
        .iter()
        .filter(|function| function.is_async)
        .map(|function| {
            let declaration = &declared[function.id.as_u32() as usize];
            (function.id, declaration.id)
        })
        .collect();
    AsyncPolls { ids }
}

fn define_async_poll(
    module: &mut ObjectModule,
    inputs: &MirFunctionInputs<'_>,
    function_id: FunctionId,
) -> Result<(), CodegenError> {
    let MirFunctionInputs {
        runtime_ids,
        string_data,
        root_descriptors,
        managed_descriptors,
        json_descriptors,
        declared,
        async_polls,
        array_updates,
        trusted_access: _,
        trusted_map_access: _,
        scalar_local_ssa: _,
        program,
        layouts,
        range_proofs,
    } = inputs;
    let poll_id =
        async_polls.ids.get(&function_id).copied().ok_or_else(|| {
            CodegenError::Internal("async poll declaration is missing".to_owned())
        })?;
    let function = program
        .functions
        .get(function_id.as_u32() as usize)
        .filter(|function| function.id == function_id)
        .ok_or_else(|| CodegenError::Internal("async target disappeared".to_owned()))?;
    let frame = function
        .async_frame
        .as_ref()
        .ok_or_else(|| CodegenError::Internal("async function has no frame".to_owned()))?;
    let declaration = &declared[function_id.as_u32() as usize];

    let mut context = Context::new();
    context.func = ClifFunction::with_name_signature(
        UserFuncName::user(0, poll_id.as_u32()),
        declaration.signature.clone(),
    );
    let mut builder_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let prologue = builder.create_block();
        builder.append_block_params_for_function_params(prologue);
        let blocks: Vec<_> = function
            .blocks
            .iter()
            .map(|_| builder.create_block())
            .collect();
        builder.switch_to_block(prologue);
        let frame_value = builder.block_params(prologue)[0];

        let roots = prepare_function_roots(
            &mut builder,
            module,
            program,
            layouts,
            function,
            root_descriptors,
            false,
        )?;
        initialize_root_frame(&mut builder, &roots)?;

        let function_refs = declared
            .iter()
            .map(|target| module.declare_func_in_func(target.id, builder.func))
            .collect::<Vec<_>>();
        let poll_refs = async_polls
            .ids
            .iter()
            .map(|(function, poll)| (*function, module.declare_func_in_func(*poll, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let runtime_refs = RuntimeRefs {
            console: module.declare_func_in_func(runtime_ids.console, builder.func),
            console_string: module.declare_func_in_func(runtime_ids.console_string, builder.func),
            test_assert_eq: module.declare_func_in_func(runtime_ids.test_assert_eq, builder.func),
            test_assert_bool: module
                .declare_func_in_func(runtime_ids.test_assert_bool, builder.func),
            trap: module.declare_func_in_func(runtime_ids.trap, builder.func),
            copy_bytes: module.declare_func_in_func(runtime_ids.copy_bytes, builder.func),
            roots_push: module.declare_func_in_func(runtime_ids.roots_push, builder.func),
            roots_pop: module.declare_func_in_func(runtime_ids.roots_pop, builder.func),
            string_new: module.declare_func_in_func(runtime_ids.string_new, builder.func),
            text_equal: module.declare_func_in_func(runtime_ids.text_equal, builder.func),
            text_char_count: module.declare_func_in_func(runtime_ids.text_char_count, builder.func),
            text_from_utf8: module.declare_func_in_func(runtime_ids.text_from_utf8, builder.func),
            text_decode: module.declare_func_in_func(runtime_ids.text_decode, builder.func),
            text_decode_http: module
                .declare_func_in_func(runtime_ids.text_decode_http, builder.func),
            text_decode_html: module
                .declare_func_in_func(runtime_ids.text_decode_html, builder.func),
            text_to_utf8: module.declare_func_in_func(runtime_ids.text_to_utf8, builder.func),
            text_slice: module.declare_func_in_func(runtime_ids.text_slice, builder.func),
            array_empty: module.declare_func_in_func(runtime_ids.array_empty, builder.func),
            array_len: module.declare_func_in_func(runtime_ids.array_len, builder.func),
            array_len_trusted: runtime_ids
                .array_len_trusted
                .map(|id| module.declare_func_in_func(id, builder.func)),
            array_get: module.declare_func_in_func(runtime_ids.array_get, builder.func),
            array_get_trusted: runtime_ids
                .array_get_trusted
                .map(|id| module.declare_func_in_func(id, builder.func)),
            array_push: module.declare_func_in_func(runtime_ids.array_push, builder.func),
            array_push_unique: module
                .declare_func_in_func(runtime_ids.array_push_unique, builder.func),
            array_set: module.declare_func_in_func(runtime_ids.array_set, builder.func),
            array_slice: module.declare_func_in_func(runtime_ids.array_slice, builder.func),
            array_concat: module.declare_func_in_func(runtime_ids.array_concat, builder.func),
            array_reverse: module.declare_func_in_func(runtime_ids.array_reverse, builder.func),
            array_set_unique: module
                .declare_func_in_func(runtime_ids.array_set_unique, builder.func),
            map_empty: module.declare_func_in_func(runtime_ids.map_empty, builder.func),
            map_len: module.declare_func_in_func(runtime_ids.map_len, builder.func),
            map_keys: module.declare_func_in_func(runtime_ids.map_keys, builder.func),
            map_values: module.declare_func_in_func(runtime_ids.map_values, builder.func),
            map_entries: module.declare_func_in_func(runtime_ids.map_entries, builder.func),
            map_entry_at: module.declare_func_in_func(runtime_ids.map_entry_at, builder.func),
            map_get: module.declare_func_in_func(runtime_ids.map_get, builder.func),
            map_get_trusted: runtime_ids
                .map_get_trusted
                .map(|id| module.declare_func_in_func(id, builder.func)),
            map_insert: module.declare_func_in_func(runtime_ids.map_insert, builder.func),
            map_insert_unique: module
                .declare_func_in_func(runtime_ids.map_insert_unique, builder.func),
            map_remove: module.declare_func_in_func(runtime_ids.map_remove, builder.func),
            fs_open: module.declare_func_in_func(runtime_ids.fs_open, builder.func),
            fs_read: module.declare_func_in_func(runtime_ids.fs_read, builder.func),
            fs_read_chunk: module.declare_func_in_func(runtime_ids.fs_read_chunk, builder.func),
            fs_close_read: module.declare_func_in_func(runtime_ids.fs_close_read, builder.func),
            fs_write_atomic: module.declare_func_in_func(runtime_ids.fs_write_atomic, builder.func),
            env_get: module.declare_func_in_func(runtime_ids.env_get, builder.func),
            env_args: module.declare_func_in_func(runtime_ids.env_args, builder.func),
            path_normalize: module.declare_func_in_func(runtime_ids.path_normalize, builder.func),
            path_join: module.declare_func_in_func(runtime_ids.path_join, builder.func),
            path_parent: module.declare_func_in_func(runtime_ids.path_parent, builder.func),
            path_file_name: module.declare_func_in_func(runtime_ids.path_file_name, builder.func),
            path_extension: module.declare_func_in_func(runtime_ids.path_extension, builder.func),
            path_stem: module.declare_func_in_func(runtime_ids.path_stem, builder.func),
            path_is_absolute: module
                .declare_func_in_func(runtime_ids.path_is_absolute, builder.func),
            random_secure_bytes: module
                .declare_func_in_func(runtime_ids.random_secure_bytes, builder.func),
            json_parse: module.declare_func_in_func(runtime_ids.json_parse, builder.func),
            json_stringify: module.declare_func_in_func(runtime_ids.json_stringify, builder.func),
            json_field: module.declare_func_in_func(runtime_ids.json_field, builder.func),
            json_has_field: module.declare_func_in_func(runtime_ids.json_has_field, builder.func),
            json_array_len: module.declare_func_in_func(runtime_ids.json_array_len, builder.func),
            json_object_len: module.declare_func_in_func(runtime_ids.json_object_len, builder.func),
            json_object_keys: module
                .declare_func_in_func(runtime_ids.json_object_keys, builder.func),
            json_array_get: module.declare_func_in_func(runtime_ids.json_array_get, builder.func),
            json_as_string: module.declare_func_in_func(runtime_ids.json_as_string, builder.func),
            json_as_int: module.declare_func_in_func(runtime_ids.json_as_int, builder.func),
            json_as_bool: module.declare_func_in_func(runtime_ids.json_as_bool, builder.func),
            json_as_float: module.declare_func_in_func(runtime_ids.json_as_float, builder.func),
            json_is_null: module.declare_func_in_func(runtime_ids.json_is_null, builder.func),
            json_build: module.declare_func_in_func(runtime_ids.json_build, builder.func),
            json_decode: module.declare_func_in_func(runtime_ids.json_decode, builder.func),
            json_encode: module.declare_func_in_func(runtime_ids.json_encode, builder.func),
            json_decode_service: module
                .declare_func_in_func(runtime_ids.json_decode_service, builder.func),
            json_encode_service: module
                .declare_func_in_func(runtime_ids.json_encode_service, builder.func),
            toml_parse: module.declare_func_in_func(runtime_ids.toml_parse, builder.func),
            toml_get: module.declare_func_in_func(runtime_ids.toml_get, builder.func),
            toml_apply_schema: module
                .declare_func_in_func(runtime_ids.toml_apply_schema, builder.func),
            regex_compile: module.declare_func_in_func(runtime_ids.regex_compile, builder.func),
            regex_is_match: module.declare_func_in_func(runtime_ids.regex_is_match, builder.func),
            regex_find: module.declare_func_in_func(runtime_ids.regex_find, builder.func),
            regex_replace_all: module
                .declare_func_in_func(runtime_ids.regex_replace_all, builder.func),
            html_parse: module.declare_func_in_func(runtime_ids.html_parse, builder.func),
            html_select: module.declare_func_in_func(runtime_ids.html_select, builder.func),
            html_text: module.declare_func_in_func(runtime_ids.html_text, builder.func),
            html_attribute: module.declare_func_in_func(runtime_ids.html_attribute, builder.func),
            time_sleep: module.declare_func_in_func(runtime_ids.time_sleep, builder.func),
            time_monotonic_ms: module
                .declare_func_in_func(runtime_ids.time_monotonic_ms, builder.func),
            time_unix_ms: module.declare_func_in_func(runtime_ids.time_unix_ms, builder.func),
            task_new: module.declare_func_in_func(runtime_ids.task_new, builder.func),
            task_await: module.declare_func_in_func(runtime_ids.task_await, builder.func),
            task_await_into: module.declare_func_in_func(runtime_ids.task_await_into, builder.func),
            task_join: module.declare_func_in_func(runtime_ids.task_join, builder.func),
            task_checkpoint: module.declare_func_in_func(runtime_ids.task_checkpoint, builder.func),
            http_defaults: module.declare_func_in_func(runtime_ids.http_defaults, builder.func),
            http_options: module.declare_func_in_func(runtime_ids.http_options, builder.func),
            http_header: module.declare_func_in_func(runtime_ids.http_header, builder.func),
            http_with_header: module
                .declare_func_in_func(runtime_ids.http_with_header, builder.func),
            http_session_options: module
                .declare_func_in_func(runtime_ids.http_session_options, builder.func),
            http_with_redirect_origin: module
                .declare_func_in_func(runtime_ids.http_with_redirect_origin, builder.func),
            http_session: module.declare_func_in_func(runtime_ids.http_session, builder.func),
            http_session_close: module
                .declare_func_in_func(runtime_ids.http_session_close, builder.func),
            http_stream_next_task: module
                .declare_func_in_func(runtime_ids.http_stream_next_task, builder.func),
            http_stream_status: module
                .declare_func_in_func(runtime_ids.http_stream_status, builder.func),
            http_stream_header_values: module
                .declare_func_in_func(runtime_ids.http_stream_header_values, builder.func),
            http_stream_close: module
                .declare_func_in_func(runtime_ids.http_stream_close, builder.func),
            http_response_header_values: module
                .declare_func_in_func(runtime_ids.http_response_header_values, builder.func),
            http_response_status: module
                .declare_func_in_func(runtime_ids.http_response_status, builder.func),
            http_request_task: module
                .declare_func_in_func(runtime_ids.http_request_task, builder.func),
            process_call: module.declare_func_in_func(runtime_ids.process_call, builder.func),
            http_value: module.declare_func_in_func(runtime_ids.http_value, builder.func),
            http_body_task: module.declare_func_in_func(runtime_ids.http_body_task, builder.func),
            http_close: module.declare_func_in_func(runtime_ids.http_close, builder.func),
            http_server_value: module
                .declare_func_in_func(runtime_ids.http_server_value, builder.func),
            http_server_start_task: module
                .declare_func_in_func(runtime_ids.http_server_start_task, builder.func),
            http_server_stop_task: module
                .declare_func_in_func(runtime_ids.http_server_stop_task, builder.func),
            http_server_run_task: module
                .declare_func_in_func(runtime_ids.http_server_run_task, builder.func),
            http_adapter_submit: module
                .declare_func_in_func(runtime_ids.http_adapter_submit, builder.func),
            http_adapter_session_open: module
                .declare_func_in_func(runtime_ids.http_adapter_session_open, builder.func),
            http_adapter_session_close: module
                .declare_func_in_func(runtime_ids.http_adapter_session_close, builder.func),
            http_adapter_cookie_state: module
                .declare_func_in_func(runtime_ids.http_adapter_cookie_state, builder.func),
            http_adapter_stream_next: module
                .declare_func_in_func(runtime_ids.http_adapter_stream_next, builder.func),
            http_adapter_stream_close: module
                .declare_func_in_func(runtime_ids.http_adapter_stream_close, builder.func),
            http_server_adapter_submit: module
                .declare_func_in_func(runtime_ids.http_server_adapter_submit, builder.func),
            sqlite_call: module.declare_func_in_func(runtime_ids.sqlite_call, builder.func),
            sql_value_call: module.declare_func_in_func(runtime_ids.sql_value_call, builder.func),
            compress_call: module.declare_func_in_func(runtime_ids.compress_call, builder.func),
        };
        let string_globals = string_data
            .ids
            .iter()
            .filter(|((owner, _), _)| *owner == function.id)
            .map(|((_, value), data)| (*value, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let managed_globals = managed_descriptors
            .ids
            .iter()
            .map(|(ty, data)| (*ty, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let json_descriptor_globals = json_descriptors
            .ids
            .iter()
            .map(|(ty, data)| (*ty, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let frame_globals = root_descriptors
            .frames
            .iter()
            .map(|(function, data)| (*function, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let frame_zero_globals = root_descriptors
            .zero_frames
            .iter()
            .map(|(function, data)| (*function, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();

        push_root_frame(&mut builder, &runtime_refs, &roots)?;
        let header_offset = async_header_offset(frame, 0)?;
        let header_offset = i32::try_from(header_offset).map_err(|_| {
            CodegenError::Internal("async frame header offset exceeds i32".to_owned())
        })?;
        let state = builder.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            frame_value,
            header_offset,
        );
        let zero = builder.ins().iconst(types::I32, 0);
        let start = map_block(function.entry, &blocks)?;
        let mut mismatch = builder.create_block();
        let is_start = builder.ins().icmp(IntCC::Equal, state, zero);
        builder.ins().brif(is_start, start, &[], mismatch, &[]);
        builder.switch_to_block(mismatch);
        for point in &frame.resume_points {
            let target = map_block(point.block, &blocks)?;
            let state_value = builder.ins().iconst(types::I32, i64::from(point.state));
            let matches = builder.ins().icmp(IntCC::Equal, state, state_value);
            let next = builder.create_block();
            builder.ins().brif(matches, target, &[], next, &[]);
            builder.switch_to_block(next);
            mismatch = next;
        }
        let _ = mismatch;
        if roots.frame.is_some() {
            builder.ins().call(runtime_refs.roots_pop, &[]);
        }
        let failure = builder
            .ins()
            .iconst(types::I32, i64::from(scatto_abi::TASK_STATUS_FAILURE));
        builder.ins().return_(&[failure]);

        let local_offsets = async_local_offsets(frame)?;
        let resume_states = frame
            .resume_points
            .iter()
            .map(|point| (point.block, point.state))
            .collect::<BTreeMap<_, _>>();
        let mut emitter = FunctionEmitter {
            builder: &mut builder,
            program,
            layouts,
            range_proofs,
            array_updates,
            function,
            blocks: &blocks,
            slots: &[],
            local_vars: &[],
            function_refs: &function_refs,
            poll_refs: &poll_refs,
            runtime_refs: &runtime_refs,
            string_globals: &string_globals,
            managed_globals: &managed_globals,
            json_descriptor_globals: &json_descriptor_globals,
            frame_globals: &frame_globals,
            frame_zero_globals: &frame_zero_globals,
            roots: &roots,
            return_slot: None,
            trusted_access: false,
            trusted_map_access: false,
            async_context: Some(AsyncContext {
                frame,
                frame_value,
                local_offsets,
                header_offset,
                resume_states,
            }),
            current_block: None,
            values: BTreeMap::new(),
            value_types: BTreeMap::new(),
        };
        for block in &function.blocks {
            emitter.emit_block(block)?;
        }
        builder.seal_all_blocks();
    }
    module
        .define_function(poll_id, &mut context)
        .map_err(|error| CodegenError::Module(format!("{error:?}")))
}

fn validate_export(program: &Program, export: Option<&NativeExport>) -> Result<(), CodegenError> {
    let Some(export) = export else {
        return Ok(());
    };
    validate_symbol(export.symbol())
        .map_err(|error| CodegenError::InvalidExport(error.to_string()))?;
    let target = program
        .functions
        .get(export.function.as_u32() as usize)
        .filter(|function| function.id == export.function)
        .ok_or_else(|| {
            CodegenError::InvalidExport(format!(
                "function {} does not exist",
                export.function.as_u32()
            ))
        })?;
    if !target.params.is_empty() || !target.signature.parameters.is_empty() {
        return Err(CodegenError::InvalidExport(format!(
            "function {} has parameters; native export requires a parameterless function",
            export.function.as_u32()
        )));
    }
    if export.mode == NativeExportMode::ProcessMain && target.signature.return_type != Type::Unit {
        return Err(CodegenError::InvalidExport(format!(
            "process entry function {} must return Unit",
            export.function.as_u32()
        )));
    }
    if export.mode == NativeExportMode::Value
        && is_aggregate_type(program, target.signature.return_type)
    {
        return Err(CodegenError::InvalidExport(format!(
            "function {} returns an aggregate; native aggregate exports are unavailable",
            export.function.as_u32()
        )));
    }
    if export.mode == NativeExportMode::Value && target.is_async {
        return Err(CodegenError::InvalidExport(format!(
            "function {} is async; only the process-entry task root can be exported",
            export.function.as_u32()
        )));
    }
    Ok(())
}

struct StringData {
    ids: BTreeMap<(FunctionId, ValueId), DataId>,
}

struct RootDescriptors {
    ids: BTreeMap<Type, DataId>,
    frames: BTreeMap<FunctionId, DataId>,
    zero_frames: BTreeMap<FunctionId, DataId>,
}

struct ManagedDescriptors {
    ids: BTreeMap<Type, DataId>,
}

struct JsonDescriptors {
    ids: BTreeMap<Type, DataId>,
}

struct FunctionRoots {
    count: usize,
    frame: Option<StackSlot>,
    local_entries: BTreeMap<LocalId, usize>,
    value_entries: BTreeMap<ValueId, usize>,
    value_slots: BTreeMap<ValueId, StackSlot>,
    descriptors: BTreeMap<Type, GlobalValue>,
}

#[derive(Clone)]
enum RootDescriptorNode {
    Scalar {
        size: usize,
        align: usize,
    },
    Pointer {
        size: usize,
        align: usize,
    },
    Struct {
        size: usize,
        align: usize,
        fields: Vec<(usize, RootDescriptorNode)>,
    },
    Enum {
        size: usize,
        align: usize,
        variants: Vec<Vec<(usize, RootDescriptorNode)>>,
    },
}

fn declare_string_data(
    module: &mut ObjectModule,
    program: &Program,
) -> Result<StringData, CodegenError> {
    let mut ids = BTreeMap::new();
    for function in &program.functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                let Inst::StringLiteral { result, value } = instruction else {
                    continue;
                };
                let name = format!("scatto_str_{}_{}", function.id.as_u32(), result.as_u32());
                let data_id = module
                    .declare_data(&name, Linkage::Local, false, false)
                    .map_err(|error| CodegenError::Module(error.to_string()))?;
                let contents = if value.is_empty() {
                    vec![0u8]
                } else {
                    value.as_bytes().to_vec()
                };
                let mut description = DataDescription::new();
                description.define(contents.into_boxed_slice());
                description.set_align(1);
                module
                    .define_data(data_id, &description)
                    .map_err(|error| CodegenError::Module(error.to_string()))?;
                ids.insert((function.id, *result), data_id);
            }
        }
    }
    Ok(StringData { ids })
}

fn json_codec_targets(program: &Program) -> (Vec<Type>, Vec<Type>) {
    let mut decode = std::collections::BTreeSet::new();
    let mut encode = std::collections::BTreeSet::new();
    for instruction in program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
    {
        match instruction {
            Inst::JsonDecode { target, .. } => {
                decode.insert(*target);
            }
            Inst::JsonEncode { target, .. } => {
                encode.insert(*target);
            }
            _ => {}
        }
    }
    (decode.into_iter().collect(), encode.into_iter().collect())
}

fn declare_root_descriptors(
    module: &mut ObjectModule,
    program: &Program,
    layouts: &Layouts,
) -> Result<RootDescriptors, CodegenError> {
    let mut types = std::collections::BTreeSet::new();
    for function in &program.functions {
        types.extend(collect_function_root_types(program, layouts, function)?);
    }
    let mut ids = BTreeMap::new();
    for (index, (ty, _)) in types.into_iter().enumerate() {
        let name = format!("scatto_root_{index}");
        let data_id = module
            .declare_data(&name, Linkage::Local, false, false)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        let bytes = build_root_descriptor(program, layouts, ty)?;
        let mut description = DataDescription::new();
        description.define(bytes.into_boxed_slice());
        description.set_align(8);
        module
            .define_data(data_id, &description)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        ids.insert(ty, data_id);
    }
    let mut frames = BTreeMap::new();
    let mut zero_frames = BTreeMap::new();
    for function in &program.functions {
        let Some(frame) = &function.async_frame else {
            continue;
        };
        let name = format!("scatto_frame_root_{}", function.id.as_u32());
        let data_id = module
            .declare_data(&name, Linkage::Local, false, false)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        let bytes = build_frame_root_descriptor(program, layouts, frame)?;
        let mut description = DataDescription::new();
        description.define(bytes.into_boxed_slice());
        description.set_align(8);
        module
            .define_data(data_id, &description)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        frames.insert(function.id, data_id);

        let name = format!("scatto_frame_zero_{}", function.id.as_u32());
        let data_id = module
            .declare_data(&name, Linkage::Local, false, false)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        let mut description = DataDescription::new();
        description.define_zeroinit(frame.size);
        description.set_align(u64::try_from(frame.align).map_err(|_| {
            CodegenError::Internal("frame alignment exceeds data alignment".to_owned())
        })?);
        module
            .define_data(data_id, &description)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        zero_frames.insert(function.id, data_id);
    }
    Ok(RootDescriptors {
        ids,
        frames,
        zero_frames,
    })
}

fn declare_managed_descriptors(
    module: &mut ObjectModule,
    program: &Program,
    layouts: &Layouts,
    additional_types: impl IntoIterator<Item = Type>,
) -> Result<ManagedDescriptors, CodegenError> {
    let mut all_types = std::collections::BTreeSet::new();
    for function in &program.functions {
        collect_container_types(layouts, function.signature.return_type, &mut all_types, 0)?;
        for parameter in &function.signature.parameters {
            collect_container_types(layouts, *parameter, &mut all_types, 0)?;
        }
        for local in &function.locals {
            collect_container_types(layouts, local.ty, &mut all_types, 0)?;
        }
        for ty in managed_value_types(program, layouts, function)?.into_values() {
            collect_container_types(layouts, ty, &mut all_types, 0)?;
        }
    }
    for ty in additional_types {
        collect_container_types(layouts, ty, &mut all_types, 0)?;
    }

    let mut ids = BTreeMap::new();
    for (index, ty) in all_types
        .into_iter()
        .filter(|ty| matches!(layouts.kind(*ty), TypeKind::Array(_) | TypeKind::Map(_, _)))
        .enumerate()
    {
        let (kind, child, key_kind) = match layouts.kind(ty).clone() {
            TypeKind::Array(element) => (scatto_abi::OBJECT_KIND_ARRAY, element, None),
            TypeKind::Map(key, value) => (
                scatto_abi::OBJECT_KIND_MAP,
                value,
                Some(map_key_kind(program, key)?),
            ),
            _ => {
                return Err(CodegenError::Internal(
                    "container descriptor requested for a non-container type".to_owned(),
                ));
            }
        };
        let layout = layouts.layout(child).ok_or_else(|| {
            CodegenError::Internal(format!(
                "container child `{}` has no native layout",
                layouts.name(child)
            ))
        })?;
        let child_node = layout_descriptor_node(program, layouts, child, 0)?;
        let mut blob = vec![0u8; scatto_abi::ROOT_HEADER_SIZE];
        write_u32(&mut blob, 0, scatto_abi::ROOT_DESCRIPTOR_MAGIC)?;
        write_u16(&mut blob, 4, scatto_abi::ROOT_DESCRIPTOR_VERSION)?;
        let wrapper_kind = if kind == scatto_abi::OBJECT_KIND_ARRAY {
            scatto_abi::ROOT_KIND_ARRAY
        } else {
            scatto_abi::ROOT_KIND_MAP
        };
        write_u16(&mut blob, 6, wrapper_kind)?;
        write_u32(&mut blob, 8, as_u32(layout.size())?)?;
        write_u32(&mut blob, 12, as_u32(layout.align())?)?;
        if let Some(key_kind) = key_kind {
            write_u32(&mut blob, 16, key_kind)?;
        }
        write_u32(&mut blob, 20, 1)?;
        let child_offset = blob.len();
        write_u32(&mut blob, 24, as_u32(child_offset)?)?;
        let mut headers = vec![0usize];
        append_descriptor(&mut blob, &child_node, &mut headers)?;
        let blob_size = as_u32(blob.len())?;
        for header in headers {
            write_u32(&mut blob, header + 36, blob_size)?;
        }

        let wrapper_name = format!("scatto_container_root_{index}");
        let wrapper_id = module
            .declare_data(&wrapper_name, Linkage::Local, false, false)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        let mut wrapper = DataDescription::new();
        wrapper.define(blob.into_boxed_slice());
        wrapper.set_align(8);
        module
            .define_data(wrapper_id, &wrapper)
            .map_err(|error| CodegenError::Module(error.to_string()))?;

        let object_name = format!("scatto_container_object_{index}");
        let object_id = module
            .declare_data(&object_name, Linkage::Local, false, false)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        let mut object = DataDescription::new();
        let mut bytes = vec![0u8; scatto_abi::OBJECT_DESCRIPTOR_SIZE];
        write_u32(&mut bytes, 0, scatto_abi::OBJECT_DESCRIPTOR_MAGIC)?;
        write_u16(&mut bytes, 4, scatto_abi::OBJECT_DESCRIPTOR_VERSION)?;
        write_u16(&mut bytes, 6, kind)?;
        let object_align = layout.align().max(8);
        write_u32(&mut bytes, 8, as_u32(object_align)?)?;
        write_u32(&mut bytes, 12, as_u32(object_align)?)?;
        write_u32(&mut bytes, 24, 0)?;
        write_u32(&mut bytes, 28, 0)?;
        object.define(bytes.into_boxed_slice());
        object.set_align(8);
        let wrapper_global = module.declare_data_in_data(wrapper_id, &mut object);
        object.write_data_addr(16, wrapper_global, 0);
        module
            .define_data(object_id, &object)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        ids.insert(ty, object_id);
    }
    Ok(ManagedDescriptors { ids })
}

fn collect_container_types(
    layouts: &Layouts,
    ty: Type,
    types: &mut std::collections::BTreeSet<Type>,
    depth: usize,
) -> Result<(), CodegenError> {
    if depth >= 128 || !types.insert(ty) {
        return Ok(());
    }
    match layouts.kind(ty).clone() {
        TypeKind::Array(element) => {
            collect_container_types(layouts, element, types, depth + 1)?;
        }
        TypeKind::Map(key, value) => {
            collect_container_types(layouts, key, types, depth + 1)?;
            collect_container_types(layouts, value, types, depth + 1)?;
        }
        TypeKind::Tuple(fields) => {
            for field in fields {
                collect_container_types(layouts, field, types, depth + 1)?;
            }
        }
        TypeKind::Option(payload) => {
            collect_container_types(layouts, payload, types, depth + 1)?;
        }
        TypeKind::Result(ok, error) => {
            collect_container_types(layouts, ok, types, depth + 1)?;
            collect_container_types(layouts, error, types, depth + 1)?;
        }
        TypeKind::Nominal { .. } => {
            if let Some(fields) = layouts.fields(ty) {
                for field in fields {
                    collect_container_types(layouts, field, types, depth + 1)?;
                }
            } else if let Some(variants) = layouts.variants(ty) {
                for field in variants.into_iter().flatten() {
                    collect_container_types(layouts, field, types, depth + 1)?;
                }
            }
        }
        TypeKind::Error
        | TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::String
        | TypeKind::Bytes
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::RegexPattern
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonValue
        | TypeKind::JsonError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Task(_)
        | TypeKind::Opaque(_)
        | TypeKind::Resource(_)
        | TypeKind::Parameter(_) => {}
    }
    Ok(())
}

fn map_key_kind(program: &Program, key: Type) -> Result<u32, CodegenError> {
    let key = distinct_underlying(program, key).unwrap_or(key);
    Ok(match program.types.kind(key) {
        TypeKind::Bool => scatto_abi::KEY_KIND_BOOL,
        TypeKind::Integer {
            bits: 8,
            signed: true,
        } => scatto_abi::KEY_KIND_I8,
        TypeKind::Integer {
            bits: 16,
            signed: true,
        } => scatto_abi::KEY_KIND_I16,
        TypeKind::Integer {
            bits: 32,
            signed: true,
        } => scatto_abi::KEY_KIND_I32,
        TypeKind::Integer {
            bits: 64,
            signed: true,
        } => scatto_abi::KEY_KIND_I64,
        TypeKind::Integer {
            bits: 8,
            signed: false,
        } => scatto_abi::KEY_KIND_U8,
        TypeKind::Integer {
            bits: 16,
            signed: false,
        } => scatto_abi::KEY_KIND_U16,
        TypeKind::Integer {
            bits: 32,
            signed: false,
        } => scatto_abi::KEY_KIND_U32,
        TypeKind::Integer {
            bits: 64,
            signed: false,
        } => scatto_abi::KEY_KIND_U64,
        TypeKind::String => scatto_abi::KEY_KIND_STRING,
        TypeKind::Bytes => scatto_abi::KEY_KIND_BYTES,
        _ => {
            return Err(CodegenError::Internal(
                "map key has no supported Hash representation".to_owned(),
            ));
        }
    })
}

fn prepare_function_roots(
    builder: &mut FunctionBuilder<'_>,
    module: &ObjectModule,
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    root_descriptors: &RootDescriptors,
    include_locals: bool,
) -> Result<FunctionRoots, CodegenError> {
    let managed_values = managed_value_types(program, layouts, function)?;
    let mut local_entries = BTreeMap::new();
    let mut next_entry = 0usize;
    if include_locals {
        for local in &function.locals {
            if contains_managed(program, layouts, local.ty)? {
                local_entries.insert(local.id, next_entry);
                next_entry += 1;
            }
        }
    }
    let mut value_entries = BTreeMap::new();
    let mut value_slots = BTreeMap::new();
    for (value, ty) in &managed_values {
        value_entries.insert(*value, next_entry);
        next_entry += 1;
        let layout = layouts
            .layout(*ty)
            .ok_or_else(|| CodegenError::Internal("managed value type has no layout".to_owned()))?;
        value_slots.insert(*value, create_stack_slot(builder, layout));
    }
    let count = next_entry;
    let frame = if count == 0 {
        None
    } else {
        let bytes = count
            .checked_mul(16)
            .and_then(|bytes| u32::try_from(bytes).ok())
            .ok_or_else(|| {
                CodegenError::Internal("root frame exceeds u32 stack-slot size".to_owned())
            })?;
        Some(builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            bytes,
            3,
        )))
    };
    let mut descriptors = BTreeMap::new();
    for local in &function.locals {
        if local_entries.contains_key(&local.id) {
            let data = root_descriptors.ids.get(&local.ty).ok_or_else(|| {
                CodegenError::Internal("managed local has no root descriptor".to_owned())
            })?;
            descriptors
                .entry(local.ty)
                .or_insert_with(|| module.declare_data_in_func(*data, builder.func));
        }
    }
    for (value, ty) in &managed_values {
        if value_entries.contains_key(value) {
            let data = root_descriptors.ids.get(ty).ok_or_else(|| {
                CodegenError::Internal("managed value has no root descriptor".to_owned())
            })?;
            descriptors
                .entry(*ty)
                .or_insert_with(|| module.declare_data_in_func(*data, builder.func));
        }
    }
    for block in &function.blocks {
        for instruction in &block.instructions {
            let payload = match instruction {
                Inst::ProcessCall { .. } => Some(Type::ProcessTaskPayload),
                Inst::HttpRequest { payload, .. }
                | Inst::HttpStreamNext { payload, .. }
                | Inst::HttpBody { payload, .. }
                | Inst::HttpServerStartTask { payload, .. }
                | Inst::HttpServerStopTask { payload, .. }
                | Inst::HttpServerRunTask { payload, .. } => Some(*payload),
                _ => None,
            };
            let Some(payload) = payload else {
                continue;
            };
            if !contains_managed(program, layouts, payload)? {
                continue;
            }
            let data = root_descriptors.ids.get(&payload).ok_or_else(|| {
                CodegenError::Internal("task payload has no root descriptor".to_owned())
            })?;
            descriptors
                .entry(payload)
                .or_insert_with(|| module.declare_data_in_func(*data, builder.func));
        }
    }
    if function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .any(|instruction| matches!(instruction, Inst::HttpServerRunTask { .. }))
    {
        for ty in [Type::ServerRequestResult, Type::ServerActionResult] {
            if !contains_managed(program, layouts, ty)? {
                continue;
            }
            let data = root_descriptors.ids.get(&ty).ok_or_else(|| {
                CodegenError::Internal("http server driver root descriptor is missing".to_owned())
            })?;
            descriptors
                .entry(ty)
                .or_insert_with(|| module.declare_data_in_func(*data, builder.func));
        }
        for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
            if let Inst::HttpServerRunTask {
                next_payload,
                reply_payload,
                ..
            } = instruction
            {
                for ty in [*next_payload, *reply_payload] {
                    if !contains_managed(program, layouts, ty)? {
                        continue;
                    }
                    let data = root_descriptors.ids.get(&ty).ok_or_else(|| {
                        CodegenError::Internal(
                            "http server driver payload descriptor is missing".to_owned(),
                        )
                    })?;
                    descriptors
                        .entry(ty)
                        .or_insert_with(|| module.declare_data_in_func(*data, builder.func));
                }
            }
        }
    }
    Ok(FunctionRoots {
        count,
        frame,
        local_entries,
        value_entries,
        value_slots,
        descriptors,
    })
}

fn async_header_offset(frame: &scatto_mir::AsyncFrame, index: u8) -> Result<usize, CodegenError> {
    frame
        .fields
        .iter()
        .find_map(|field| {
            (field.kind == scatto_mir::AsyncFrameFieldKind::Header { index })
                .then_some(field.offset)
        })
        .ok_or_else(|| CodegenError::Internal(format!("async frame header {index} has no offset")))
}

fn async_local_offsets(
    frame: &scatto_mir::AsyncFrame,
) -> Result<BTreeMap<LocalId, usize>, CodegenError> {
    let mut offsets = BTreeMap::new();
    for field in &frame.fields {
        let local = match field.kind {
            scatto_mir::AsyncFrameFieldKind::Parameter { local }
            | scatto_mir::AsyncFrameFieldKind::Local { local } => local,
            scatto_mir::AsyncFrameFieldKind::Result
            | scatto_mir::AsyncFrameFieldKind::Header { .. } => continue,
        };
        if offsets.insert(local, field.offset).is_some() {
            return Err(CodegenError::Internal(
                "async frame has duplicate local offsets".to_owned(),
            ));
        }
    }
    Ok(offsets)
}

fn initialize_root_frame(
    builder: &mut FunctionBuilder<'_>,
    roots: &FunctionRoots,
) -> Result<(), CodegenError> {
    let Some(frame) = roots.frame else {
        return Ok(());
    };
    let zero = builder.ins().iconst(types::I64, 0);
    for index in 0..roots.count {
        let offset = root_frame_offset(index)?;
        let entry = builder.ins().stack_addr(types::I64, frame, offset);
        builder.ins().store(MemFlagsData::trusted(), zero, entry, 0);
        builder.ins().store(MemFlagsData::trusted(), zero, entry, 8);
    }
    Ok(())
}

fn set_root_entry(
    builder: &mut FunctionBuilder<'_>,
    roots: &FunctionRoots,
    index: usize,
    slot: StackSlot,
    ty: Type,
) -> Result<(), CodegenError> {
    let Some(frame) = roots.frame else {
        return Err(CodegenError::Internal(
            "managed value has no root frame".to_owned(),
        ));
    };
    let descriptor = roots.descriptors.get(&ty).copied().ok_or_else(|| {
        CodegenError::Internal("managed value has no descriptor global".to_owned())
    })?;
    let entry = builder
        .ins()
        .stack_addr(types::I64, frame, root_frame_offset(index)?);
    let address = builder.ins().stack_addr(types::I64, slot, 0);
    let descriptor = builder.ins().symbol_value(types::I64, descriptor);
    builder
        .ins()
        .store(MemFlagsData::trusted(), address, entry, 0);
    builder
        .ins()
        .store(MemFlagsData::trusted(), descriptor, entry, 8);
    Ok(())
}

fn push_root_frame(
    builder: &mut FunctionBuilder<'_>,
    runtime_refs: &RuntimeRefs,
    roots: &FunctionRoots,
) -> Result<(), CodegenError> {
    let Some(frame) = roots.frame else {
        return Ok(());
    };
    let entries = builder.ins().stack_addr(types::I64, frame, 0);
    let count = builder.ins().iconst(
        types::I64,
        i64::try_from(roots.count)
            .map_err(|_| CodegenError::Internal("root count exceeds i64".to_owned()))?,
    );
    builder
        .ins()
        .call(runtime_refs.roots_push, &[entries, count]);
    Ok(())
}

fn root_frame_offset(index: usize) -> Result<i32, CodegenError> {
    let offset = index
        .checked_mul(16)
        .ok_or_else(|| CodegenError::Internal("root frame offset overflow".to_owned()))?;
    i32::try_from(offset)
        .map_err(|_| CodegenError::Internal("root frame offset exceeds i32".to_owned()))
}

fn collect_function_root_types(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
) -> Result<BTreeMap<Type, ()>, CodegenError> {
    let mut types = BTreeMap::new();
    for local in &function.locals {
        if contains_managed(program, layouts, local.ty)? {
            types.insert(local.ty, ());
        }
    }
    for ty in managed_value_types(program, layouts, function)?.into_values() {
        if contains_managed(program, layouts, ty)? {
            types.insert(ty, ());
        }
    }
    for block in &function.blocks {
        for instruction in &block.instructions {
            if matches!(instruction, Inst::ProcessCall { .. }) {
                types.insert(Type::ProcessTaskPayload, ());
            }
            if let Inst::TaskCreate { payload, .. }
            | Inst::HttpRequest { payload, .. }
            | Inst::HttpStreamNext { payload, .. }
            | Inst::HttpBody { payload, .. }
            | Inst::HttpServerStartTask { payload, .. }
            | Inst::HttpServerStopTask { payload, .. }
            | Inst::HttpServerRunTask { payload, .. } = instruction
                && contains_managed(program, layouts, *payload)?
            {
                types.insert(*payload, ());
            }
        }
    }
    if function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .any(|instruction| matches!(instruction, Inst::HttpServerRunTask { .. }))
    {
        for ty in [
            Type::ServerRequestResult,
            Type::ServerUnitResult,
            Type::ServerActionResult,
            Type::ServerResponseResult,
        ] {
            if contains_managed(program, layouts, ty)? {
                types.insert(ty, ());
            }
        }
        for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
            if let Inst::HttpServerRunTask {
                next_payload,
                reply_payload,
                ..
            } = instruction
            {
                for ty in [*next_payload, *reply_payload] {
                    if contains_managed(program, layouts, ty)? {
                        types.insert(ty, ());
                    }
                }
            }
        }
    }
    if contains_managed(program, layouts, function.signature.return_type)? {
        types.insert(function.signature.return_type, ());
    }
    Ok(types)
}

fn managed_value_types(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
) -> Result<BTreeMap<ValueId, Type>, CodegenError> {
    let mut managed = BTreeMap::new();
    for block in &function.blocks {
        let mut values = BTreeMap::new();
        for instruction in &block.instructions {
            let Some((result, ty)) =
                instruction_result_type(program, layouts, function, instruction, &values)?
            else {
                continue;
            };
            values.insert(result, ty);
            if contains_managed(program, layouts, ty)? {
                managed.insert(result, ty);
            }
        }
    }
    Ok(managed)
}

fn instruction_result_type(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    instruction: &Inst,
    values: &BTreeMap<ValueId, Type>,
) -> Result<Option<(ValueId, Type)>, CodegenError> {
    let result = match instruction {
        Inst::Const { result, value } => (
            *result,
            match *value {
                Constant::Unit => Type::Unit,
                Constant::Bool(_) => Type::Bool,
                Constant::Integer { ty, .. } | Constant::Float { ty, .. } => ty,
                Constant::HttpError(_) => Type::HttpError,
                Constant::DbError(_) => Type::DbError,
                Constant::RefinementError(_) => Type::RefinementError,
                Constant::HttpMethod(_) => Type::HttpMethod,
                Constant::ServerMethod(_) => Type::ServerMethod,
                Constant::ServerError(_) => Type::ServerError,
            },
        ),
        Inst::StringLiteral { result, .. } => (*result, Type::String),
        Inst::LoadLocal { result, local } => (
            *result,
            find_local(function, *local)
                .map_err(|_| CodegenError::Internal("missing local for MIR value".to_owned()))?
                .ty,
        ),
        Inst::StoreLocal { .. } => return Ok(None),
        Inst::Unary {
            result,
            operator,
            operand,
        } => (
            *result,
            match operator {
                UnaryOp::Not => Type::Bool,
                UnaryOp::Negate => *values.get(operand).ok_or_else(|| {
                    CodegenError::Internal("unary operand has no inferred type".to_owned())
                })?,
            },
        ),
        Inst::Binary {
            result,
            operator,
            left,
            ..
        } => (
            *result,
            match operator {
                BinaryOp::Less
                | BinaryOp::LessEqual
                | BinaryOp::Greater
                | BinaryOp::GreaterEqual
                | BinaryOp::Equal
                | BinaryOp::NotEqual => Type::Bool,
                _ => *values.get(left).ok_or_else(|| {
                    CodegenError::Internal("binary left operand has no inferred type".to_owned())
                })?,
            },
        ),
        Inst::CheckedNumeric {
            result, operator, ..
        } => (
            *result,
            match operator {
                NumericOp::ToI32 => Type::I32NumericResult,
                _ => Type::IntNumericResult,
            },
        ),
        Inst::Aggregate { result, ty, .. } => (*result, *ty),
        Inst::DistinctWrap {
            result,
            declaration,
            ..
        } => (
            *result,
            program
                .types
                .nominal_type(*declaration)
                .ok_or_else(|| CodegenError::Internal("distinct type is missing".to_owned()))?,
        ),
        Inst::DistinctUnwrap {
            result,
            declaration,
            ..
        } => (
            *result,
            declaration_underlying(program, *declaration).ok_or_else(|| {
                CodegenError::Internal("distinct underlying type is missing".to_owned())
            })?,
        ),
        Inst::TaskCombinator {
            result,
            destination,
            ..
        } => (
            *result,
            find_local(function, *destination)
                .map_err(|_| {
                    CodegenError::Internal(
                        "task combinator destination has no MIR local".to_owned(),
                    )
                })?
                .ty,
        ),
        Inst::Extract {
            result,
            base,
            index,
        } => {
            let base_ty = *values.get(base).ok_or_else(|| {
                CodegenError::Internal("extract base has no inferred type".to_owned())
            })?;
            let fields = layouts.fields(base_ty).ok_or_else(|| {
                CodegenError::Internal("extract base has no field layout".to_owned())
            })?;
            let ty = fields.get(*index as usize).copied().ok_or_else(|| {
                CodegenError::Internal("extract field index has no type".to_owned())
            })?;
            (*result, ty)
        }
        Inst::ExtractVariant {
            result,
            base,
            tag,
            index,
        } => {
            let base_ty = *values.get(base).ok_or_else(|| {
                CodegenError::Internal("variant base has no inferred type".to_owned())
            })?;
            let variants = layouts.variants(base_ty).ok_or_else(|| {
                CodegenError::Internal("variant base has no variant layout".to_owned())
            })?;
            let ty = variants
                .get(*tag as usize)
                .and_then(|fields| fields.get(*index as usize))
                .copied()
                .ok_or_else(|| {
                    CodegenError::Internal("variant field index has no type".to_owned())
                })?;
            (*result, ty)
        }
        Inst::Call {
            result,
            function: target,
            ..
        } => (
            *result,
            program
                .functions
                .get(target.as_u32() as usize)
                .filter(|candidate| candidate.id == *target)
                .ok_or_else(|| {
                    CodegenError::Internal("call target has no function signature".to_owned())
                })?
                .signature
                .return_type,
        ),
        Inst::TaskCreate {
            result,
            function: target,
            ..
        } => {
            let target_function = program
                .functions
                .get(target.as_u32() as usize)
                .filter(|candidate| candidate.id == *target)
                .ok_or_else(|| {
                    CodegenError::Internal("task target has no function signature".to_owned())
                })?;
            let ty = program
                .types
                .task_type(target_function.signature.return_type)
                .ok_or_else(|| CodegenError::Internal("task target has no Task type".to_owned()))?;
            (*result, ty)
        }
        Inst::TaskAwait { result, task, .. } => {
            let task_ty = *values.get(task).ok_or_else(|| {
                CodegenError::Internal("await operand has no inferred type".to_owned())
            })?;
            let payload = program
                .types
                .task_payload(task_ty)
                .ok_or_else(|| CodegenError::Internal("await operand is not a Task".to_owned()))?;
            (*result, payload)
        }
        Inst::TimeSleep {
            result, payload, ..
        } => {
            let ty = program.types.task_type(*payload).ok_or_else(|| {
                CodegenError::Internal("time.sleep Task type is missing".to_owned())
            })?;
            (*result, ty)
        }
        Inst::ConsolePrintInt { result, .. }
        | Inst::ConsolePrintString { result, .. }
        | Inst::TestAssertEqInt { result, .. }
        | Inst::TestAssertBool { result, .. } => (*result, Type::Unit),
        Inst::TextCharCount { result, .. } => (*result, Type::Int),
        Inst::TextDecode { result, .. } => (*result, Type::StringCharsetResult),
        Inst::TextFromUtf8 { result, .. } | Inst::TextSlice { result, .. } => {
            (*result, Type::StringTextResult)
        }
        Inst::TextToUtf8 { result, .. } => (*result, Type::Bytes),
        Inst::ArrayEmpty { result, element } => {
            let ty = program.types.array_type(*element).ok_or_else(|| {
                CodegenError::Internal("array element type has no array type".to_owned())
            })?;
            (*result, ty)
        }
        Inst::ArrayLen { result, .. } => (*result, Type::Int),
        Inst::ArrayGet { result, array, .. } => {
            let array_ty = values.get(array).copied().ok_or_else(|| {
                CodegenError::Internal("array.get argument has no inferred type".to_owned())
            })?;
            let TypeKind::Array(element) = program.types.kind(array_ty) else {
                return Err(CodegenError::Internal(
                    "array.get argument is not an array".to_owned(),
                ));
            };
            let ty = program
                .types
                .option_type(*element)
                .ok_or_else(|| CodegenError::Internal("array.get result has no type".to_owned()))?;
            (*result, ty)
        }
        Inst::ArrayPush { result, array, .. } | Inst::ArrayReverse { result, array } => {
            let ty = values.get(array).copied().ok_or_else(|| {
                CodegenError::Internal("array.push argument has no inferred type".to_owned())
            })?;
            (*result, ty)
        }
        Inst::ArraySet { result, array, .. } | Inst::ArraySlice { result, array, .. } => {
            let array_ty = values.get(array).copied().ok_or_else(|| {
                CodegenError::Internal("array.set argument has no inferred type".to_owned())
            })?;
            let ty = program
                .types
                .result_type(array_ty, Type::IndexError)
                .ok_or_else(|| CodegenError::Internal("array.set result has no type".to_owned()))?;
            (*result, ty)
        }
        Inst::ArrayConcat { result, left, .. } => {
            let array_ty = values.get(left).copied().ok_or_else(|| {
                CodegenError::Internal("array.concat argument has no inferred type".to_owned())
            })?;
            let ty = program
                .types
                .result_type(array_ty, Type::CollectionError)
                .ok_or_else(|| {
                    CodegenError::Internal("array.concat result has no type".to_owned())
                })?;
            (*result, ty)
        }
        Inst::MapEmpty { result, key, value } => {
            let ty = program.types.map_type(*key, *value).ok_or_else(|| {
                CodegenError::Internal("map.empty type is not registered".to_owned())
            })?;
            (*result, ty)
        }
        Inst::MapLen { result, .. } => (*result, Type::Int),
        Inst::MapKeys { result, map } => {
            let map_ty = values.get(map).copied().ok_or_else(|| {
                CodegenError::Internal("map.keys argument has no inferred type".to_owned())
            })?;
            let TypeKind::Map(key, _) = program.types.kind(map_ty) else {
                return Err(CodegenError::Internal(
                    "map.keys argument is not a map".to_owned(),
                ));
            };
            let array_ty = program.types.array_type(*key).ok_or_else(|| {
                CodegenError::Internal("map.keys result Array type is not registered".to_owned())
            })?;
            (*result, array_ty)
        }
        Inst::MapValues {
            result, array_type, ..
        }
        | Inst::MapEntries {
            result, array_type, ..
        } => (*result, *array_type),
        Inst::MapEntryAt {
            result, pair_type, ..
        } => (*result, *pair_type),
        Inst::MapGet { result, map, .. } => {
            let map_ty = values.get(map).copied().ok_or_else(|| {
                CodegenError::Internal("map.get argument has no inferred type".to_owned())
            })?;
            let TypeKind::Map(_, value) = program.types.kind(map_ty) else {
                return Err(CodegenError::Internal(
                    "map.get argument is not a map".to_owned(),
                ));
            };
            let ty = program
                .types
                .option_type(*value)
                .ok_or_else(|| CodegenError::Internal("map.get result has no type".to_owned()))?;
            (*result, ty)
        }
        Inst::MapContainsKey { result, .. } => (*result, Type::Bool),
        Inst::MapInsert { result, map, .. } | Inst::MapInsertUnique { result, map, .. } => {
            let ty = values.get(map).copied().ok_or_else(|| {
                CodegenError::Internal("map.insert argument has no inferred type".to_owned())
            })?;
            (*result, ty)
        }
        Inst::MapRemove { result, map, .. } => {
            let ty = values.get(map).copied().ok_or_else(|| {
                CodegenError::Internal("map.remove argument has no inferred type".to_owned())
            })?;
            (*result, ty)
        }
        Inst::FsOpen { result, .. } => (*result, Type::ReadFileResult),
        Inst::FsRead { result, .. } => (*result, Type::BytesFsResult),
        Inst::FsReadChunk { result, .. } => (*result, Type::BytesFsResult),
        Inst::ResourceClose { result, .. } => (*result, Type::Unit),
        Inst::FsWriteAtomic { result, .. } => (*result, Type::UnitFsResult),
        Inst::EnvGet { result, .. } => (*result, Type::EnvGetResult),
        Inst::EnvArgs { result } => (*result, Type::StringArray),
        Inst::PathNormalize { result, .. } | Inst::PathJoin { result, .. } => {
            (*result, Type::PathStringResult)
        }
        Inst::PathParent { result, .. }
        | Inst::PathFileName { result, .. }
        | Inst::PathExtension { result, .. }
        | Inst::PathStem { result, .. } => (*result, Type::PathOptionStringResult),
        Inst::PathIsAbsolute { result, .. } => (*result, Type::PathBoolResult),
        Inst::RandomSecureBytes { result, .. } => (*result, Type::BytesRandomResult),
        Inst::JsonParse { result, .. }
        | Inst::JsonField { result, .. }
        | Inst::JsonArrayGet { result, .. } => (*result, Type::JsonValueResult),
        Inst::JsonDecode {
            result,
            result_type,
            ..
        } => (*result, *result_type),
        Inst::JsonEncode { result, .. } => (*result, Type::StringJsonResult),
        Inst::JsonBuild { result, .. } => (*result, Type::JsonValueResult),
        Inst::JsonHasField { result, .. } => (*result, Type::BoolJsonResult),
        Inst::JsonStringify { result, .. } | Inst::JsonAsString { result, .. } => {
            (*result, Type::StringJsonResult)
        }
        Inst::CompressCall { result, .. } => (*result, Type::BytesCompressResult),
        Inst::JsonAsInt { result, .. }
        | Inst::JsonArrayLen { result, .. }
        | Inst::JsonObjectLen { result, .. } => (*result, Type::IntJsonResult),
        Inst::JsonObjectKeys { result, .. } => (*result, Type::StringArrayJsonResult),
        Inst::JsonAsBool { result, .. } => (*result, Type::BoolJsonResult),
        Inst::JsonAsFloat { result, .. } => (*result, Type::FloatJsonResult),
        Inst::JsonIsNull { result, .. } => (*result, Type::Bool),
        Inst::TomlParse { result, .. } => (*result, Type::TomlDocumentResult),
        Inst::TomlGetString { result, .. } => (*result, Type::TomlStringResult),
        Inst::TomlGetInt { result, .. } => (*result, Type::TomlIntResult),
        Inst::TomlGetBool { result, .. } => (*result, Type::TomlBoolResult),
        Inst::TomlApplySchema { result, .. } => (*result, Type::TomlSchemaResult),
        Inst::RegexCompile { result, .. } => (*result, Type::RegexPatternResult),
        Inst::RegexIsMatch { result, .. } => (*result, Type::RegexBoolResult),
        Inst::RegexFind { result, .. } => (*result, Type::RegexFindResult),
        Inst::RegexReplaceAll { result, .. } => (*result, Type::RegexStringResult),
        Inst::HtmlParse { result, .. } => (*result, Type::HtmlDocumentResult),
        Inst::HtmlSelect { result, .. } => (*result, Type::HtmlNodeArrayResult),
        Inst::HtmlText { result, .. } => (*result, Type::HtmlStringResult),
        Inst::HtmlAttribute { result, .. } => (*result, Type::OptionString),
        Inst::TimeMonotonicMs { result } | Inst::TimeUnixMs { result } => (*result, Type::Int),
        Inst::HttpDefaults { result }
        | Inst::HttpOptions { result, .. }
        | Inst::HttpWithHeader { result, .. } => (*result, Type::RequestOptions),
        Inst::HttpSessionOptions { result, .. } | Inst::HttpWithRedirectOrigin { result, .. } => {
            (*result, Type::SessionOptionsResult)
        }
        Inst::HttpHeader { result, .. } => (*result, Type::Header),
        Inst::HttpRequest { result, stream, .. } => {
            let awaited = if *stream {
                Type::ResponseStreamHttpResult
            } else {
                Type::ResponseHttpResult
            };
            let ty = program.types.task_type(awaited).ok_or_else(|| {
                CodegenError::Internal("HTTP request Task type is missing".to_owned())
            })?;
            (*result, ty)
        }
        Inst::ProcessCall { result, .. } => (*result, Type::ProcessCallTask),
        Inst::HttpValue {
            result, builtin, ..
        } => (*result, builtin.return_type()),
        Inst::HttpBody { result, mode, .. } => {
            let awaited = match mode {
                scatto_mir::HttpBodyMode::Bytes => Type::BytesHttpResult,
                scatto_mir::HttpBodyMode::Text => Type::StringHttpResult,
            };
            let ty = program.types.task_type(awaited).ok_or_else(|| {
                CodegenError::Internal("http body Task type is missing".to_owned())
            })?;
            (*result, ty)
        }
        Inst::HttpClose { result, .. } => (*result, Type::Unit),
        Inst::SqliteCall {
            result,
            result_type,
            ..
        } => (*result, *result_type),
        Inst::HttpSessionCreate { result, .. } => (*result, Type::HttpSessionResult),
        Inst::HttpStreamNext { result, .. } => {
            let ty = program
                .types
                .task_type(Type::StreamChunkHttpResult)
                .ok_or_else(|| {
                    CodegenError::Internal("http.stream_next Task type is missing".to_owned())
                })?;
            (*result, ty)
        }
        Inst::HttpStreamStatus { result, .. } => (*result, Type::Int),
        Inst::HttpResponseStatus { result, .. } => (*result, Type::Int),
        Inst::HttpStreamHeaderValues { result, .. } => (*result, Type::StringArray),
        Inst::HttpStreamClose { result, .. } => (*result, Type::Unit),
        Inst::HttpSessionClose { result, .. } => (*result, Type::Unit),
        Inst::HttpResponseHeaderValues { result, .. } => (*result, Type::StringArray),
        Inst::HttpServerValue { result, op, .. } => (*result, op.result_type()),
        Inst::HttpServerStartTask { result, .. } => {
            let ty = program
                .types
                .task_type(Type::ServerHandleResult)
                .ok_or_else(|| {
                    CodegenError::Internal("http_server.start Task type is missing".to_owned())
                })?;
            (*result, ty)
        }
        Inst::HttpServerStopTask { result, .. } => {
            let ty = program
                .types
                .task_type(Type::ServerUnitResult)
                .ok_or_else(|| {
                    CodegenError::Internal("http_server.stop Task type is missing".to_owned())
                })?;
            (*result, ty)
        }
        Inst::HttpServerRunTask { result, .. } => {
            let ty = program
                .types
                .task_type(Type::ServerUnitResult)
                .ok_or_else(|| {
                    CodegenError::Internal("http_server.run Task type is missing".to_owned())
                })?;
            (*result, ty)
        }
    };
    Ok(Some(result))
}

fn contains_managed(program: &Program, layouts: &Layouts, ty: Type) -> Result<bool, CodegenError> {
    match layouts.kind(ty).clone() {
        TypeKind::String
        | TypeKind::Bytes
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::RegexPattern
        | TypeKind::Array(_)
        | TypeKind::Map(_, _)
        | TypeKind::JsonValue
        | TypeKind::Opaque(
            OpaqueKind::RequestOptions
            | OpaqueKind::Header
            | OpaqueKind::SessionOptions
            | OpaqueKind::ServerOptions
            | OpaqueKind::ServerRoute
            | OpaqueKind::ServerHeader
            | OpaqueKind::ServerResponse
            | OpaqueKind::ServerRequest
            | OpaqueKind::ServerAction
            | OpaqueKind::TomlDocument
            | OpaqueKind::SqlValue,
        )
        | TypeKind::JsonError
        | TypeKind::TomlSchemaError => Ok(true),
        TypeKind::Nominal { .. }
            if distinct_underlying_for_layout(program, layouts, ty).is_some() =>
        {
            contains_managed(
                program,
                layouts,
                distinct_underlying_for_layout(program, layouts, ty).ok_or_else(|| {
                    CodegenError::Internal("distinct underlying type is missing".to_owned())
                })?,
            )
        }
        TypeKind::Tuple(_) | TypeKind::Nominal { .. } => {
            if let Some(fields) = layouts.fields(ty) {
                for field in fields {
                    if contains_managed(program, layouts, field)? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            if let Some(variants) = layouts.variants(ty) {
                for payload in variants.into_iter().flatten() {
                    if contains_managed(program, layouts, payload)? {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        }
        TypeKind::Option(payload) => contains_managed(program, layouts, payload),
        TypeKind::Result(ok, error) => {
            Ok(contains_managed(program, layouts, ok)?
                || contains_managed(program, layouts, error)?)
        }
        TypeKind::Error
        | TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::TomlError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Task(_)
        | TypeKind::Opaque(
            OpaqueKind::HttpError
            | OpaqueKind::RefinementError
            | OpaqueKind::HttpMethod
            | OpaqueKind::ServerMethod
            | OpaqueKind::ServerError
            | OpaqueKind::DbError
            | OpaqueKind::SqlKind,
        )
        | TypeKind::Resource(_)
        | TypeKind::Parameter(_) => Ok(false),
    }
}

fn root_descriptor_node(
    program: &Program,
    layouts: &Layouts,
    ty: Type,
    depth: usize,
) -> Result<RootDescriptorNode, CodegenError> {
    if depth >= 128 {
        return Err(CodegenError::Internal(
            "root descriptor exceeds the 128-level depth limit".to_owned(),
        ));
    }
    let layout = layouts.layout(ty).ok_or_else(|| {
        CodegenError::Internal(format!(
            "managed type `{}` has no native layout",
            layouts.name(ty)
        ))
    })?;
    match layouts.kind(ty).clone() {
        TypeKind::Nominal { .. }
            if distinct_underlying_for_layout(program, layouts, ty).is_some() =>
        {
            root_descriptor_node(
                program,
                layouts,
                distinct_underlying_for_layout(program, layouts, ty).ok_or_else(|| {
                    CodegenError::Internal("distinct underlying type is missing".to_owned())
                })?,
                depth + 1,
            )
        }
        TypeKind::String
        | TypeKind::Bytes
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::RegexPattern
        | TypeKind::Array(_)
        | TypeKind::Map(_, _)
        | TypeKind::Opaque(
            OpaqueKind::RequestOptions
            | OpaqueKind::Header
            | OpaqueKind::SessionOptions
            | OpaqueKind::ServerOptions
            | OpaqueKind::ServerRoute
            | OpaqueKind::ServerHeader
            | OpaqueKind::ServerResponse
            | OpaqueKind::ServerRequest
            | OpaqueKind::ServerAction
            | OpaqueKind::TomlDocument
            | OpaqueKind::SqlValue,
        ) => Ok(RootDescriptorNode::Pointer {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::JsonValue => Ok(RootDescriptorNode::Struct {
            size: layout.size(),
            align: layout.align(),
            fields: vec![(
                0,
                RootDescriptorNode::Pointer {
                    size: std::mem::size_of::<usize>(),
                    align: std::mem::align_of::<usize>(),
                },
            )],
        }),
        TypeKind::JsonError => Ok(RootDescriptorNode::Enum {
            size: layout.size(),
            align: layout.align(),
            variants: vec![
                vec![(
                    8,
                    RootDescriptorNode::Pointer {
                        size: std::mem::size_of::<usize>(),
                        align: std::mem::align_of::<usize>(),
                    },
                )];
                6
            ],
        }),
        TypeKind::CompressError => Ok(RootDescriptorNode::Enum {
            size: layout.size(),
            align: layout.align(),
            variants: vec![Vec::new(); 2],
        }),
        TypeKind::TomlError => Ok(RootDescriptorNode::Scalar {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::Task(_) => Ok(RootDescriptorNode::Scalar {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::Tuple(_) | TypeKind::Nominal { .. } if layouts.fields(ty).is_some() => {
            let fields = layouts.fields(ty).unwrap_or_default();
            let mut descriptor_fields = Vec::new();
            for (index, field) in fields.into_iter().enumerate() {
                if !contains_managed(program, layouts, field)? {
                    continue;
                }
                let offset = layouts.field_offset(ty, index).ok_or_else(|| {
                    CodegenError::Internal("managed struct field has no offset".to_owned())
                })?;
                descriptor_fields.push((
                    offset,
                    root_descriptor_node(program, layouts, field, depth + 1)?,
                ));
            }
            Ok(RootDescriptorNode::Struct {
                size: layout.size(),
                align: layout.align(),
                fields: descriptor_fields,
            })
        }
        TypeKind::Option(_)
        | TypeKind::Result(_, _)
        | TypeKind::TomlSchemaError
        | TypeKind::Nominal { .. } => {
            let variants = layouts.variants(ty).ok_or_else(|| {
                CodegenError::Internal("managed enum type has no variant layout".to_owned())
            })?;
            let mut descriptor_variants = Vec::with_capacity(variants.len());
            for (tag, fields) in variants.into_iter().enumerate() {
                let mut descriptor_fields = Vec::new();
                for (index, field) in fields.into_iter().enumerate() {
                    if !contains_managed(program, layouts, field)? {
                        continue;
                    }
                    let offset = layouts
                        .variant_field_offset(ty, tag as u32, index)
                        .ok_or_else(|| {
                            CodegenError::Internal("managed enum field has no offset".to_owned())
                        })?;
                    descriptor_fields.push((
                        offset,
                        root_descriptor_node(program, layouts, field, depth + 1)?,
                    ));
                }
                descriptor_variants.push(descriptor_fields);
            }
            Ok(RootDescriptorNode::Enum {
                size: layout.size(),
                align: layout.align(),
                variants: descriptor_variants,
            })
        }
        TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::PathError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::ProcessError
        | TypeKind::TaskError
        | TypeKind::Opaque(
            OpaqueKind::HttpError
            | OpaqueKind::RefinementError
            | OpaqueKind::HttpMethod
            | OpaqueKind::ServerMethod
            | OpaqueKind::ServerError
            | OpaqueKind::DbError
            | OpaqueKind::SqlKind,
        )
        | TypeKind::Resource(_) => Ok(RootDescriptorNode::Scalar {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::Tuple(_) => Ok(RootDescriptorNode::Struct {
            size: layout.size(),
            align: layout.align(),
            fields: Vec::new(),
        }),
        TypeKind::Error | TypeKind::Parameter(_) => Err(CodegenError::Internal(
            "root descriptor requested for an unresolved type".to_owned(),
        )),
    }
}

fn build_root_descriptor(
    program: &Program,
    layouts: &Layouts,
    ty: Type,
) -> Result<Vec<u8>, CodegenError> {
    let node = root_descriptor_node(program, layouts, ty, 0)?;
    let mut blob = Vec::new();
    let mut headers = Vec::new();
    append_descriptor(&mut blob, &node, &mut headers)?;
    let blob_size = u32::try_from(blob.len())
        .map_err(|_| CodegenError::Internal("root descriptor blob exceeds u32".to_owned()))?;
    for header in headers {
        write_u32(&mut blob, header + 36, blob_size)?;
    }
    Ok(blob)
}

fn build_frame_root_descriptor(
    program: &Program,
    layouts: &Layouts,
    frame: &scatto_mir::AsyncFrame,
) -> Result<Vec<u8>, CodegenError> {
    let mut fields = Vec::new();
    for field in &frame.fields {
        if matches!(field.kind, scatto_mir::AsyncFrameFieldKind::Header { .. }) {
            continue;
        }
        fields.push((
            field.offset,
            root_descriptor_node(program, layouts, field.ty, 1)?,
        ));
    }
    let node = RootDescriptorNode::Struct {
        size: frame.size,
        align: frame.align,
        fields,
    };
    let mut blob = Vec::new();
    let mut headers = Vec::new();
    append_descriptor(&mut blob, &node, &mut headers)?;
    let blob_size = u32::try_from(blob.len())
        .map_err(|_| CodegenError::Internal("root descriptor blob exceeds u32".to_owned()))?;
    for header in headers {
        write_u32(&mut blob, header + 36, blob_size)?;
    }
    Ok(blob)
}

fn layout_descriptor_node(
    program: &Program,
    layouts: &Layouts,
    ty: Type,
    depth: usize,
) -> Result<RootDescriptorNode, CodegenError> {
    if depth >= 128 {
        return Err(CodegenError::Internal(
            "container descriptor exceeds the 128-level depth limit".to_owned(),
        ));
    }
    let layout = layouts.layout(ty).ok_or_else(|| {
        CodegenError::Internal(format!(
            "container type `{}` has no native layout",
            layouts.name(ty)
        ))
    })?;
    match layouts.kind(ty).clone() {
        TypeKind::Nominal { .. }
            if distinct_underlying_for_layout(program, layouts, ty).is_some() =>
        {
            layout_descriptor_node(
                program,
                layouts,
                distinct_underlying_for_layout(program, layouts, ty).ok_or_else(|| {
                    CodegenError::Internal("distinct underlying type is missing".to_owned())
                })?,
                depth + 1,
            )
        }
        TypeKind::String
        | TypeKind::Bytes
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::RegexPattern
        | TypeKind::Array(_)
        | TypeKind::Map(_, _)
        | TypeKind::Opaque(
            OpaqueKind::RequestOptions
            | OpaqueKind::Header
            | OpaqueKind::SessionOptions
            | OpaqueKind::ServerOptions
            | OpaqueKind::ServerRoute
            | OpaqueKind::ServerHeader
            | OpaqueKind::ServerResponse
            | OpaqueKind::ServerRequest
            | OpaqueKind::ServerAction
            | OpaqueKind::TomlDocument
            | OpaqueKind::SqlValue,
        ) => Ok(RootDescriptorNode::Pointer {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::JsonValue => Ok(RootDescriptorNode::Struct {
            size: layout.size(),
            align: layout.align(),
            fields: vec![(
                0,
                RootDescriptorNode::Pointer {
                    size: std::mem::size_of::<usize>(),
                    align: std::mem::align_of::<usize>(),
                },
            )],
        }),
        TypeKind::JsonError => Ok(RootDescriptorNode::Enum {
            size: layout.size(),
            align: layout.align(),
            variants: vec![
                vec![(
                    8,
                    RootDescriptorNode::Pointer {
                        size: std::mem::size_of::<usize>(),
                        align: std::mem::align_of::<usize>(),
                    },
                )];
                6
            ],
        }),
        TypeKind::Task(_) => Ok(RootDescriptorNode::Scalar {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::Tuple(_) | TypeKind::Nominal { .. } if layouts.fields(ty).is_some() => {
            let fields = layouts.fields(ty).unwrap_or_default();
            let mut descriptor_fields = Vec::new();
            for (index, field) in fields.into_iter().enumerate() {
                if !contains_managed(program, layouts, field)? {
                    continue;
                }
                let offset = layouts.field_offset(ty, index).ok_or_else(|| {
                    CodegenError::Internal("container field has no offset".to_owned())
                })?;
                descriptor_fields.push((
                    offset,
                    layout_descriptor_node(program, layouts, field, depth + 1)?,
                ));
            }
            Ok(RootDescriptorNode::Struct {
                size: layout.size(),
                align: layout.align(),
                fields: descriptor_fields,
            })
        }
        TypeKind::Option(_)
        | TypeKind::Result(_, _)
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::Nominal { .. } => {
            let variants = layouts.variants(ty).ok_or_else(|| {
                CodegenError::Internal("container enum has no variant layout".to_owned())
            })?;
            let mut descriptor_variants = Vec::with_capacity(variants.len());
            for (tag, fields) in variants.into_iter().enumerate() {
                let mut descriptor_fields = Vec::new();
                for (index, field) in fields.into_iter().enumerate() {
                    if !contains_managed(program, layouts, field)? {
                        continue;
                    }
                    let offset = layouts
                        .variant_field_offset(ty, tag as u32, index)
                        .ok_or_else(|| {
                            CodegenError::Internal(
                                "container variant field has no offset".to_owned(),
                            )
                        })?;
                    descriptor_fields.push((
                        offset,
                        layout_descriptor_node(program, layouts, field, depth + 1)?,
                    ));
                }
                descriptor_variants.push(descriptor_fields);
            }
            Ok(RootDescriptorNode::Enum {
                size: layout.size(),
                align: layout.align(),
                variants: descriptor_variants,
            })
        }
        TypeKind::Error | TypeKind::Parameter(_) => Err(CodegenError::Internal(
            "container descriptor requested for an unresolved type".to_owned(),
        )),
        TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Integer { .. }
        | TypeKind::Float { .. }
        | TypeKind::NumericError
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Opaque(
            OpaqueKind::HttpError
            | OpaqueKind::RefinementError
            | OpaqueKind::HttpMethod
            | OpaqueKind::ServerMethod
            | OpaqueKind::ServerError
            | OpaqueKind::DbError
            | OpaqueKind::SqlKind,
        )
        | TypeKind::Resource(_) => Ok(RootDescriptorNode::Scalar {
            size: layout.size(),
            align: layout.align(),
        }),
        TypeKind::Tuple(_) => Ok(RootDescriptorNode::Struct {
            size: layout.size(),
            align: layout.align(),
            fields: Vec::new(),
        }),
    }
}

fn append_descriptor(
    blob: &mut Vec<u8>,
    node: &RootDescriptorNode,
    headers: &mut Vec<usize>,
) -> Result<usize, CodegenError> {
    let header = blob.len();
    blob.resize(header + scatto_abi::ROOT_HEADER_SIZE, 0);
    headers.push(header);
    write_u32(blob, header, scatto_abi::ROOT_DESCRIPTOR_MAGIC)?;
    write_u16(blob, header + 4, scatto_abi::ROOT_DESCRIPTOR_VERSION)?;
    match node {
        RootDescriptorNode::Scalar { size, align } => {
            write_u16(blob, header + 6, scatto_abi::ROOT_KIND_SCALAR)?;
            write_u32(blob, header + 8, as_u32(*size)?)?;
            write_u32(blob, header + 12, as_u32(*align)?)?;
        }
        RootDescriptorNode::Pointer { size, align } => {
            write_u16(blob, header + 6, scatto_abi::ROOT_KIND_POINTER)?;
            write_u32(blob, header + 8, as_u32(*size)?)?;
            write_u32(blob, header + 12, as_u32(*align)?)?;
        }
        RootDescriptorNode::Struct {
            size,
            align,
            fields,
        } => {
            write_u16(blob, header + 6, scatto_abi::ROOT_KIND_STRUCT)?;
            write_u32(blob, header + 8, as_u32(*size)?)?;
            write_u32(blob, header + 12, as_u32(*align)?)?;
            write_u32(blob, header + 20, as_u32(fields.len())?)?;
            let fields_offset = blob.len();
            write_u32(blob, header + 24, as_u32(fields_offset)?)?;
            blob.resize(
                fields_offset + fields.len() * scatto_abi::ROOT_FIELD_RECORD_SIZE,
                0,
            );
            for (index, (offset, child)) in fields.iter().enumerate() {
                let nested = append_descriptor(blob, child, headers)?;
                let record = fields_offset + index * scatto_abi::ROOT_FIELD_RECORD_SIZE;
                write_u32(blob, record, as_u32(*offset)?)?;
                write_u32(blob, record + 8, as_u32(nested)?)?;
            }
        }
        RootDescriptorNode::Enum {
            size,
            align,
            variants,
        } => {
            write_u16(blob, header + 6, scatto_abi::ROOT_KIND_ENUM)?;
            write_u32(blob, header + 8, as_u32(*size)?)?;
            write_u32(blob, header + 12, as_u32(*align)?)?;
            write_u32(blob, header + 28, as_u32(variants.len())?)?;
            let variants_offset = blob.len();
            write_u32(blob, header + 32, as_u32(variants_offset)?)?;
            blob.resize(
                variants_offset + variants.len() * scatto_abi::ROOT_VARIANT_RECORD_SIZE,
                0,
            );
            for (tag, fields) in variants.iter().enumerate() {
                let variant_record = variants_offset + tag * scatto_abi::ROOT_VARIANT_RECORD_SIZE;
                write_u32(blob, variant_record, as_u32(tag)?)?;
                write_u32(blob, variant_record + 4, as_u32(fields.len())?)?;
                let fields_offset = blob.len();
                write_u32(blob, variant_record + 8, as_u32(fields_offset)?)?;
                blob.resize(
                    fields_offset + fields.len() * scatto_abi::ROOT_FIELD_RECORD_SIZE,
                    0,
                );
                for (index, (offset, child)) in fields.iter().enumerate() {
                    let nested = append_descriptor(blob, child, headers)?;
                    let record = fields_offset + index * scatto_abi::ROOT_FIELD_RECORD_SIZE;
                    write_u32(blob, record, as_u32(*offset)?)?;
                    write_u32(blob, record + 8, as_u32(nested)?)?;
                }
            }
        }
    }
    Ok(header)
}

fn as_u32(value: usize) -> Result<u32, CodegenError> {
    u32::try_from(value)
        .map_err(|_| CodegenError::Internal("root descriptor value exceeds u32".to_owned()))
}

fn write_u16(blob: &mut [u8], offset: usize, value: u16) -> Result<(), CodegenError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| CodegenError::Internal("root descriptor offset overflow".to_owned()))?;
    let target = blob
        .get_mut(offset..end)
        .ok_or_else(|| CodegenError::Internal("root descriptor write out of bounds".to_owned()))?;
    target.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn write_u32(blob: &mut [u8], offset: usize, value: u32) -> Result<(), CodegenError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodegenError::Internal("root descriptor offset overflow".to_owned()))?;
    let target = blob
        .get_mut(offset..end)
        .ok_or_else(|| CodegenError::Internal("root descriptor write out of bounds".to_owned()))?;
    target.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

struct MirFunctionInputs<'a> {
    runtime_ids: &'a RuntimeIds,
    string_data: &'a StringData,
    root_descriptors: &'a RootDescriptors,
    managed_descriptors: &'a ManagedDescriptors,
    json_descriptors: &'a JsonDescriptors,
    declared: &'a [DeclaredFunction],
    async_polls: &'a AsyncPolls,
    array_updates: &'a scatto_mir::ArrayUpdatePlan,
    trusted_access: bool,
    trusted_map_access: bool,
    scalar_local_ssa: bool,
    program: &'a Program,
    layouts: &'a Layouts,
    range_proofs: &'a scatto_mir::RangeProofs,
}

fn define_mir_function(
    module: &mut ObjectModule,
    inputs: &MirFunctionInputs<'_>,
    function: &Function,
    declaration: &DeclaredFunction,
) -> Result<(), CodegenError> {
    if function.is_async {
        return Ok(());
    }
    let MirFunctionInputs {
        runtime_ids,
        string_data,
        root_descriptors,
        managed_descriptors,
        json_descriptors,
        declared,
        async_polls,
        array_updates,
        trusted_access,
        trusted_map_access,
        scalar_local_ssa,
        program,
        layouts,
        range_proofs,
    } = inputs;
    let mut context = Context::new();
    context.func = ClifFunction::with_name_signature(
        UserFuncName::user(0, declaration.id.as_u32()),
        declaration.signature.clone(),
    );
    let mut builder_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let local_vars = declare_scalar_local_variables(
            &mut builder,
            program,
            layouts,
            function,
            *scalar_local_ssa,
        )?;
        let slots = declare_local_slots(&mut builder, program, layouts, function, &local_vars)?;
        let roots = prepare_function_roots(
            &mut builder,
            module,
            program,
            layouts,
            function,
            root_descriptors,
            true,
        )?;
        let prologue = builder.create_block();
        let blocks: Vec<_> = function
            .blocks
            .iter()
            .map(|_| builder.create_block())
            .collect();

        builder.switch_to_block(prologue);
        builder.append_block_params_for_function_params(prologue);
        let function_refs = declared
            .iter()
            .map(|target| module.declare_func_in_func(target.id, builder.func))
            .collect::<Vec<_>>();
        let poll_refs = async_polls
            .ids
            .iter()
            .map(|(function, poll)| (*function, module.declare_func_in_func(*poll, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let runtime_refs = RuntimeRefs {
            console: module.declare_func_in_func(runtime_ids.console, builder.func),
            console_string: module.declare_func_in_func(runtime_ids.console_string, builder.func),
            test_assert_eq: module.declare_func_in_func(runtime_ids.test_assert_eq, builder.func),
            test_assert_bool: module
                .declare_func_in_func(runtime_ids.test_assert_bool, builder.func),
            trap: module.declare_func_in_func(runtime_ids.trap, builder.func),
            copy_bytes: module.declare_func_in_func(runtime_ids.copy_bytes, builder.func),
            roots_push: module.declare_func_in_func(runtime_ids.roots_push, builder.func),
            roots_pop: module.declare_func_in_func(runtime_ids.roots_pop, builder.func),
            string_new: module.declare_func_in_func(runtime_ids.string_new, builder.func),
            text_equal: module.declare_func_in_func(runtime_ids.text_equal, builder.func),
            text_char_count: module.declare_func_in_func(runtime_ids.text_char_count, builder.func),
            text_from_utf8: module.declare_func_in_func(runtime_ids.text_from_utf8, builder.func),
            text_decode: module.declare_func_in_func(runtime_ids.text_decode, builder.func),
            text_decode_http: module
                .declare_func_in_func(runtime_ids.text_decode_http, builder.func),
            text_decode_html: module
                .declare_func_in_func(runtime_ids.text_decode_html, builder.func),
            text_to_utf8: module.declare_func_in_func(runtime_ids.text_to_utf8, builder.func),
            text_slice: module.declare_func_in_func(runtime_ids.text_slice, builder.func),
            array_empty: module.declare_func_in_func(runtime_ids.array_empty, builder.func),
            array_len: module.declare_func_in_func(runtime_ids.array_len, builder.func),
            array_len_trusted: runtime_ids
                .array_len_trusted
                .map(|id| module.declare_func_in_func(id, builder.func)),
            array_get: module.declare_func_in_func(runtime_ids.array_get, builder.func),
            array_get_trusted: runtime_ids
                .array_get_trusted
                .map(|id| module.declare_func_in_func(id, builder.func)),
            array_push: module.declare_func_in_func(runtime_ids.array_push, builder.func),
            array_push_unique: module
                .declare_func_in_func(runtime_ids.array_push_unique, builder.func),
            array_set: module.declare_func_in_func(runtime_ids.array_set, builder.func),
            array_slice: module.declare_func_in_func(runtime_ids.array_slice, builder.func),
            array_concat: module.declare_func_in_func(runtime_ids.array_concat, builder.func),
            array_reverse: module.declare_func_in_func(runtime_ids.array_reverse, builder.func),
            array_set_unique: module
                .declare_func_in_func(runtime_ids.array_set_unique, builder.func),
            map_empty: module.declare_func_in_func(runtime_ids.map_empty, builder.func),
            map_len: module.declare_func_in_func(runtime_ids.map_len, builder.func),
            map_keys: module.declare_func_in_func(runtime_ids.map_keys, builder.func),
            map_values: module.declare_func_in_func(runtime_ids.map_values, builder.func),
            map_entries: module.declare_func_in_func(runtime_ids.map_entries, builder.func),
            map_entry_at: module.declare_func_in_func(runtime_ids.map_entry_at, builder.func),
            map_get: module.declare_func_in_func(runtime_ids.map_get, builder.func),
            map_get_trusted: runtime_ids
                .map_get_trusted
                .map(|id| module.declare_func_in_func(id, builder.func)),
            map_insert: module.declare_func_in_func(runtime_ids.map_insert, builder.func),
            map_insert_unique: module
                .declare_func_in_func(runtime_ids.map_insert_unique, builder.func),
            map_remove: module.declare_func_in_func(runtime_ids.map_remove, builder.func),
            fs_open: module.declare_func_in_func(runtime_ids.fs_open, builder.func),
            fs_read: module.declare_func_in_func(runtime_ids.fs_read, builder.func),
            fs_read_chunk: module.declare_func_in_func(runtime_ids.fs_read_chunk, builder.func),
            fs_close_read: module.declare_func_in_func(runtime_ids.fs_close_read, builder.func),
            fs_write_atomic: module.declare_func_in_func(runtime_ids.fs_write_atomic, builder.func),
            env_get: module.declare_func_in_func(runtime_ids.env_get, builder.func),
            env_args: module.declare_func_in_func(runtime_ids.env_args, builder.func),
            path_normalize: module.declare_func_in_func(runtime_ids.path_normalize, builder.func),
            path_join: module.declare_func_in_func(runtime_ids.path_join, builder.func),
            path_parent: module.declare_func_in_func(runtime_ids.path_parent, builder.func),
            path_file_name: module.declare_func_in_func(runtime_ids.path_file_name, builder.func),
            path_extension: module.declare_func_in_func(runtime_ids.path_extension, builder.func),
            path_stem: module.declare_func_in_func(runtime_ids.path_stem, builder.func),
            path_is_absolute: module
                .declare_func_in_func(runtime_ids.path_is_absolute, builder.func),
            random_secure_bytes: module
                .declare_func_in_func(runtime_ids.random_secure_bytes, builder.func),
            json_parse: module.declare_func_in_func(runtime_ids.json_parse, builder.func),
            json_stringify: module.declare_func_in_func(runtime_ids.json_stringify, builder.func),
            json_field: module.declare_func_in_func(runtime_ids.json_field, builder.func),
            json_has_field: module.declare_func_in_func(runtime_ids.json_has_field, builder.func),
            json_array_len: module.declare_func_in_func(runtime_ids.json_array_len, builder.func),
            json_object_len: module.declare_func_in_func(runtime_ids.json_object_len, builder.func),
            json_object_keys: module
                .declare_func_in_func(runtime_ids.json_object_keys, builder.func),
            json_array_get: module.declare_func_in_func(runtime_ids.json_array_get, builder.func),
            json_as_string: module.declare_func_in_func(runtime_ids.json_as_string, builder.func),
            json_as_int: module.declare_func_in_func(runtime_ids.json_as_int, builder.func),
            json_as_bool: module.declare_func_in_func(runtime_ids.json_as_bool, builder.func),
            json_as_float: module.declare_func_in_func(runtime_ids.json_as_float, builder.func),
            json_is_null: module.declare_func_in_func(runtime_ids.json_is_null, builder.func),
            json_build: module.declare_func_in_func(runtime_ids.json_build, builder.func),
            json_decode: module.declare_func_in_func(runtime_ids.json_decode, builder.func),
            json_encode: module.declare_func_in_func(runtime_ids.json_encode, builder.func),
            json_decode_service: module
                .declare_func_in_func(runtime_ids.json_decode_service, builder.func),
            json_encode_service: module
                .declare_func_in_func(runtime_ids.json_encode_service, builder.func),
            toml_parse: module.declare_func_in_func(runtime_ids.toml_parse, builder.func),
            toml_get: module.declare_func_in_func(runtime_ids.toml_get, builder.func),
            toml_apply_schema: module
                .declare_func_in_func(runtime_ids.toml_apply_schema, builder.func),
            regex_compile: module.declare_func_in_func(runtime_ids.regex_compile, builder.func),
            regex_is_match: module.declare_func_in_func(runtime_ids.regex_is_match, builder.func),
            regex_find: module.declare_func_in_func(runtime_ids.regex_find, builder.func),
            regex_replace_all: module
                .declare_func_in_func(runtime_ids.regex_replace_all, builder.func),
            html_parse: module.declare_func_in_func(runtime_ids.html_parse, builder.func),
            html_select: module.declare_func_in_func(runtime_ids.html_select, builder.func),
            html_text: module.declare_func_in_func(runtime_ids.html_text, builder.func),
            html_attribute: module.declare_func_in_func(runtime_ids.html_attribute, builder.func),
            time_sleep: module.declare_func_in_func(runtime_ids.time_sleep, builder.func),
            time_monotonic_ms: module
                .declare_func_in_func(runtime_ids.time_monotonic_ms, builder.func),
            time_unix_ms: module.declare_func_in_func(runtime_ids.time_unix_ms, builder.func),
            task_new: module.declare_func_in_func(runtime_ids.task_new, builder.func),
            task_await: module.declare_func_in_func(runtime_ids.task_await, builder.func),
            task_await_into: module.declare_func_in_func(runtime_ids.task_await_into, builder.func),
            task_join: module.declare_func_in_func(runtime_ids.task_join, builder.func),
            task_checkpoint: module.declare_func_in_func(runtime_ids.task_checkpoint, builder.func),
            http_defaults: module.declare_func_in_func(runtime_ids.http_defaults, builder.func),
            http_options: module.declare_func_in_func(runtime_ids.http_options, builder.func),
            http_header: module.declare_func_in_func(runtime_ids.http_header, builder.func),
            http_with_header: module
                .declare_func_in_func(runtime_ids.http_with_header, builder.func),
            http_session_options: module
                .declare_func_in_func(runtime_ids.http_session_options, builder.func),
            http_with_redirect_origin: module
                .declare_func_in_func(runtime_ids.http_with_redirect_origin, builder.func),
            http_session: module.declare_func_in_func(runtime_ids.http_session, builder.func),
            http_session_close: module
                .declare_func_in_func(runtime_ids.http_session_close, builder.func),
            http_stream_next_task: module
                .declare_func_in_func(runtime_ids.http_stream_next_task, builder.func),
            http_stream_status: module
                .declare_func_in_func(runtime_ids.http_stream_status, builder.func),
            http_stream_header_values: module
                .declare_func_in_func(runtime_ids.http_stream_header_values, builder.func),
            http_stream_close: module
                .declare_func_in_func(runtime_ids.http_stream_close, builder.func),
            http_response_header_values: module
                .declare_func_in_func(runtime_ids.http_response_header_values, builder.func),
            http_response_status: module
                .declare_func_in_func(runtime_ids.http_response_status, builder.func),
            http_request_task: module
                .declare_func_in_func(runtime_ids.http_request_task, builder.func),
            process_call: module.declare_func_in_func(runtime_ids.process_call, builder.func),
            http_value: module.declare_func_in_func(runtime_ids.http_value, builder.func),
            http_body_task: module.declare_func_in_func(runtime_ids.http_body_task, builder.func),
            http_close: module.declare_func_in_func(runtime_ids.http_close, builder.func),
            http_server_value: module
                .declare_func_in_func(runtime_ids.http_server_value, builder.func),
            http_server_start_task: module
                .declare_func_in_func(runtime_ids.http_server_start_task, builder.func),
            http_server_stop_task: module
                .declare_func_in_func(runtime_ids.http_server_stop_task, builder.func),
            http_server_run_task: module
                .declare_func_in_func(runtime_ids.http_server_run_task, builder.func),
            http_adapter_submit: module
                .declare_func_in_func(runtime_ids.http_adapter_submit, builder.func),
            http_adapter_session_open: module
                .declare_func_in_func(runtime_ids.http_adapter_session_open, builder.func),
            http_adapter_session_close: module
                .declare_func_in_func(runtime_ids.http_adapter_session_close, builder.func),
            http_adapter_cookie_state: module
                .declare_func_in_func(runtime_ids.http_adapter_cookie_state, builder.func),
            http_adapter_stream_next: module
                .declare_func_in_func(runtime_ids.http_adapter_stream_next, builder.func),
            http_adapter_stream_close: module
                .declare_func_in_func(runtime_ids.http_adapter_stream_close, builder.func),
            http_server_adapter_submit: module
                .declare_func_in_func(runtime_ids.http_server_adapter_submit, builder.func),
            sqlite_call: module.declare_func_in_func(runtime_ids.sqlite_call, builder.func),
            sql_value_call: module.declare_func_in_func(runtime_ids.sql_value_call, builder.func),
            compress_call: module.declare_func_in_func(runtime_ids.compress_call, builder.func),
        };
        let string_globals = string_data
            .ids
            .iter()
            .filter(|((owner, _), _)| *owner == function.id)
            .map(|((_, value), data)| (*value, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let managed_globals = managed_descriptors
            .ids
            .iter()
            .map(|(ty, data)| (*ty, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let json_descriptor_globals = json_descriptors
            .ids
            .iter()
            .map(|(ty, data)| (*ty, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let frame_globals = root_descriptors
            .frames
            .iter()
            .map(|(function, data)| (*function, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let frame_zero_globals = root_descriptors
            .zero_frames
            .iter()
            .map(|(function, data)| (*function, module.declare_data_in_func(*data, builder.func)))
            .collect::<BTreeMap<_, _>>();
        let arguments = builder.block_params(prologue).to_vec();
        initialize_root_frame(&mut builder, &roots)?;
        let mut argument_index = 0;
        let return_slot = if is_aggregate_type(program, function.signature.return_type) {
            let slot = create_stack_slot(
                &mut builder,
                layouts
                    .layout(function.signature.return_type)
                    .ok_or_else(|| {
                        CodegenError::Internal("aggregate return has no layout".to_owned())
                    })?,
            );
            let pointer = *arguments.first().ok_or_else(|| {
                CodegenError::Internal(format!(
                    "function {} is missing the hidden aggregate return pointer",
                    function.id.as_u32()
                ))
            })?;
            builder.ins().stack_store(types::I64, pointer, slot, 0);
            argument_index += 1;
            Some(slot)
        } else {
            None
        };
        for parameter in &function.params {
            let local = find_local(function, *parameter)?;
            if local.ty == Type::Unit {
                continue;
            }
            let argument = *arguments.get(argument_index).ok_or_else(|| {
                CodegenError::Internal(format!(
                    "function {} is missing ABI argument {argument_index}",
                    function.id.as_u32()
                ))
            })?;
            if let Some(variable) = local_var(&local_vars, *parameter)? {
                builder.def_var(variable, argument);
            } else if let Some(local_slot) = slot(&slots, *parameter)? {
                if is_aggregate_type(program, local.ty) {
                    let destination = builder.ins().stack_addr(types::I64, local_slot, 0);
                    let size = usize_to_i64(
                        layouts
                            .layout(local.ty)
                            .ok_or_else(|| {
                                CodegenError::Internal(
                                    "aggregate parameter has no layout".to_owned(),
                                )
                            })?
                            .size(),
                    )?;
                    let size = builder.ins().iconst(types::I64, size);
                    builder
                        .ins()
                        .call(runtime_refs.copy_bytes, &[destination, argument, size]);
                } else {
                    if machine_type(program, local.ty).is_none() {
                        return Err(CodegenError::Internal(
                            "scalar parameter has no machine type".to_owned(),
                        ));
                    }
                    builder
                        .ins()
                        .stack_store(types::I64, argument, local_slot, 0);
                }
            } else {
                return Err(CodegenError::Internal(format!(
                    "parameter {} has neither an SSA variable nor a stack slot",
                    parameter.as_u32()
                )));
            }
            if let (Some(entry), Some(local_slot)) = (
                roots.local_entries.get(parameter).copied(),
                slot(&slots, *parameter)?,
            ) {
                set_root_entry(&mut builder, &roots, entry, local_slot, local.ty)?;
            }
            argument_index += 1;
        }
        if argument_index != arguments.len() {
            return Err(CodegenError::Internal(format!(
                "function {} has {} unused ABI arguments",
                function.id.as_u32(),
                arguments.len() - argument_index
            )));
        }
        push_root_frame(&mut builder, &runtime_refs, &roots)?;
        let entry = map_block(function.entry, &blocks)?;
        builder.ins().jump(entry, &[]);
        let mut emitter = FunctionEmitter {
            builder: &mut builder,
            program,
            layouts,
            range_proofs,
            array_updates,
            function,
            blocks: &blocks,
            slots: &slots,
            local_vars: &local_vars,
            function_refs: &function_refs,
            poll_refs: &poll_refs,
            runtime_refs: &runtime_refs,
            string_globals: &string_globals,
            managed_globals: &managed_globals,
            json_descriptor_globals: &json_descriptor_globals,
            frame_globals: &frame_globals,
            frame_zero_globals: &frame_zero_globals,
            roots: &roots,
            return_slot,
            trusted_access: *trusted_access && !function.is_async && function.async_frame.is_none(),
            trusted_map_access: *trusted_map_access
                && !function.is_async
                && function.async_frame.is_none(),
            async_context: None,
            current_block: None,
            values: BTreeMap::new(),
            value_types: BTreeMap::new(),
        };
        for block in &function.blocks {
            emitter.emit_block(block)?;
        }
        builder.seal_all_blocks();
    }

    module
        .define_function(declaration.id, &mut context)
        .map_err(|error| CodegenError::Module(format!("{error:?}")))
}

struct ExportWrapperInputs<'a> {
    declared: &'a [DeclaredFunction],
    mode: NativeExportMode,
    program: &'a Program,
    async_polls: &'a AsyncPolls,
    runtime_ids: &'a RuntimeIds,
    root_descriptors: &'a RootDescriptors,
}

fn define_export_wrapper(
    module: &mut ObjectModule,
    wrapper_id: FuncId,
    signature: ClifSignature,
    target_id: FunctionId,
    inputs: &ExportWrapperInputs<'_>,
) -> Result<(), CodegenError> {
    let ExportWrapperInputs {
        declared,
        mode,
        program,
        async_polls,
        runtime_ids,
        root_descriptors,
    } = inputs;
    let target = declared
        .get(target_id.as_u32() as usize)
        .ok_or_else(|| CodegenError::Internal("export target disappeared".to_owned()))?;
    let target_function = program
        .functions
        .get(target_id.as_u32() as usize)
        .filter(|function| function.id == target_id)
        .ok_or_else(|| CodegenError::Internal("export target disappeared".to_owned()))?;
    let mut context = Context::new();
    context.func =
        ClifFunction::with_name_signature(UserFuncName::user(0, wrapper_id.as_u32()), signature);
    let mut builder_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let entry = builder.create_block();
        builder.switch_to_block(entry);
        builder.seal_block(entry);
        match *mode {
            NativeExportMode::Value => {
                let target_ref = module.declare_func_in_func(target.id, builder.func);
                let call = builder.ins().call(target_ref, &[]);
                if let Some(result) = builder.inst_results(call).first().copied() {
                    builder.ins().return_(&[result]);
                } else {
                    builder.ins().return_(&[]);
                }
            }
            NativeExportMode::ProcessMain => {
                if target_function.is_async {
                    let frame = target_function.async_frame.as_ref().ok_or_else(|| {
                        CodegenError::Internal(
                            "async process entry has no frame description".to_owned(),
                        )
                    })?;
                    let frame_slot =
                        create_stack_slot(&mut builder, Layout::new(frame.size, frame.align));
                    let frame_address = builder.ins().stack_addr(types::I64, frame_slot, 0);
                    let zero_data = root_descriptors
                        .zero_frames
                        .get(&target_id)
                        .copied()
                        .ok_or_else(|| {
                            CodegenError::Internal(
                                "async process entry has no zero frame".to_owned(),
                            )
                        })?;
                    let zero = module.declare_data_in_func(zero_data, builder.func);
                    let zero = builder.ins().symbol_value(types::I64, zero);
                    let frame_size = builder.ins().iconst(types::I64, usize_to_i64(frame.size)?);
                    let copy_bytes =
                        module.declare_func_in_func(runtime_ids.copy_bytes, builder.func);
                    builder
                        .ins()
                        .call(copy_bytes, &[frame_address, zero, frame_size]);
                    let descriptor_data = root_descriptors
                        .frames
                        .get(&target_id)
                        .copied()
                        .ok_or_else(|| {
                            CodegenError::Internal(
                                "async process entry has no frame descriptor".to_owned(),
                            )
                        })?;
                    let descriptor = module.declare_data_in_func(descriptor_data, builder.func);
                    let descriptor = builder.ins().symbol_value(types::I64, descriptor);
                    let poll = async_polls.ids.get(&target_id).copied().ok_or_else(|| {
                        CodegenError::Internal(
                            "async process entry has no poll function".to_owned(),
                        )
                    })?;
                    let poll_ref = module.declare_func_in_func(poll, builder.func);
                    let poll = builder.ins().func_addr(types::I64, poll_ref);
                    let align = builder.ins().iconst(types::I64, usize_to_i64(frame.align)?);
                    let task_new = module.declare_func_in_func(runtime_ids.task_new, builder.func);
                    let call = builder.ins().call(
                        task_new,
                        &[poll, frame_address, frame_size, align, descriptor],
                    );
                    let handle = builder.inst_results(call).first().copied().ok_or_else(|| {
                        CodegenError::Internal(
                            "async process entry task_new returned no handle".to_owned(),
                        )
                    })?;
                    let zero = builder.ins().iconst(types::I64, 0);
                    let valid = builder.ins().icmp(IntCC::NotEqual, handle, zero);
                    let create_ok = builder.create_block();
                    let create_failed = builder.create_block();
                    builder
                        .ins()
                        .brif(valid, create_ok, &[], create_failed, &[]);
                    builder.switch_to_block(create_failed);
                    let failure = builder.ins().iconst(types::I32, 1);
                    builder.ins().return_(&[failure]);
                    builder.switch_to_block(create_ok);
                    let task_await =
                        module.declare_func_in_func(runtime_ids.task_await, builder.func);
                    let call = builder.ins().call(task_await, &[handle, zero, zero, zero]);
                    let status = builder.inst_results(call).first().copied().ok_or_else(|| {
                        CodegenError::Internal(
                            "async process entry task_await returned no status".to_owned(),
                        )
                    })?;
                    builder.ins().return_(&[status]);
                } else {
                    let target_ref = module.declare_func_in_func(target.id, builder.func);
                    builder.ins().call(target_ref, &[]);
                    let success = builder.ins().iconst(types::I32, 0);
                    builder.ins().return_(&[success]);
                }
            }
        }
        builder.seal_all_blocks();
    }
    module
        .define_function(wrapper_id, &mut context)
        .map_err(|error| CodegenError::Module(format!("{error:?}")))
}

struct AsyncContext<'a> {
    frame: &'a scatto_mir::AsyncFrame,
    frame_value: cranelift_codegen::ir::Value,
    local_offsets: BTreeMap<LocalId, usize>,
    header_offset: i32,
    resume_states: BTreeMap<BlockId, u32>,
}

struct FunctionEmitter<'a, 'b> {
    builder: &'a mut FunctionBuilder<'b>,
    program: &'a Program,
    layouts: &'a Layouts,
    range_proofs: &'a scatto_mir::RangeProofs,
    function: &'a Function,
    blocks: &'a [Block],
    slots: &'a [Option<StackSlot>],
    local_vars: &'a [Option<Variable>],
    function_refs: &'a [FuncRef],
    poll_refs: &'a BTreeMap<FunctionId, FuncRef>,
    runtime_refs: &'a RuntimeRefs,
    string_globals: &'a BTreeMap<ValueId, GlobalValue>,
    managed_globals: &'a BTreeMap<Type, GlobalValue>,
    json_descriptor_globals: &'a BTreeMap<Type, GlobalValue>,
    frame_globals: &'a BTreeMap<FunctionId, GlobalValue>,
    frame_zero_globals: &'a BTreeMap<FunctionId, GlobalValue>,
    roots: &'a FunctionRoots,
    array_updates: &'a scatto_mir::ArrayUpdatePlan,
    trusted_access: bool,
    trusted_map_access: bool,
    return_slot: Option<StackSlot>,
    async_context: Option<AsyncContext<'a>>,
    current_block: Option<BlockId>,
    values: BTreeMap<ValueId, MachineValue>,
    value_types: BTreeMap<ValueId, Type>,
}

impl FunctionEmitter<'_, '_> {
    fn define_sqlite_optional_result(
        &mut self,
        result: ValueId,
        result_type: Type,
        output: cranelift_codegen::ir::Value,
    ) -> Result<(), CodegenError> {
        let TypeKind::Result(ok_type, _) = self.program.types.kind(result_type) else {
            return Err(CodegenError::Internal(
                "optional SQL decoder result is not Result<Option<T>, DbError>".to_owned(),
            ));
        };
        let TypeKind::Option(payload_type) = self.program.types.kind(*ok_type) else {
            return Err(CodegenError::Internal(
                "optional SQL decoder success type is not Option<T>".to_owned(),
            ));
        };
        let layout = self.layouts.layout(result_type).ok_or_else(|| {
            CodegenError::Internal("optional SQL decoder result has no layout".to_owned())
        })?;
        let slot = create_stack_slot(self.builder, layout);
        let address = self.builder.ins().stack_addr(types::I64, slot, 0);
        let result_tag = self
            .builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), output, 0);
        let option_or_error_tag =
            self.builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), output, 8);
        let payload = self
            .builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), output, 16);
        let result_tag32 = self.builder.ins().ireduce(types::I32, result_tag);
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), result_tag32, address, 0);
        let union_offset = self
            .layouts
            .variant_field_offset(result_type, 0, 0)
            .ok_or_else(|| {
                CodegenError::Internal(
                    "optional SQL decoder result payload has no offset".to_owned(),
                )
            })?;
        self.builder.ins().store(
            MemFlagsData::trusted(),
            option_or_error_tag,
            address,
            i32::try_from(union_offset).map_err(|_| {
                CodegenError::Internal("result payload offset exceeds i32".to_owned())
            })?,
        );

        let write_option_payload = self.builder.create_block();
        let done = self.builder.create_block();
        let is_ok = self.builder.ins().icmp_imm_u(IntCC::Equal, result_tag, 1);
        self.builder
            .ins()
            .brif(is_ok, write_option_payload, &[], done, &[]);
        self.builder.switch_to_block(write_option_payload);
        let option_union_offset = self
            .layouts
            .variant_field_offset(*ok_type, 1, 0)
            .ok_or_else(|| {
                CodegenError::Internal("optional SQL decoder payload has no offset".to_owned())
            })?;
        let payload_offset = union_offset
            .checked_add(option_union_offset)
            .ok_or_else(|| CodegenError::Internal("optional payload offset overflow".to_owned()))?;
        let payload_machine_type = machine_type(self.program, *payload_type).ok_or_else(|| {
            CodegenError::Internal("optional SQL decoder payload has no machine type".to_owned())
        })?;
        let value = if payload_machine_type == types::F64 {
            self.builder
                .ins()
                .bitcast(types::F64, MemFlagsData::new(), payload)
        } else if payload_machine_type == types::I64 {
            payload
        } else {
            self.builder.ins().ireduce(payload_machine_type, payload)
        };
        self.builder.ins().store(
            MemFlagsData::trusted(),
            value,
            address,
            i32::try_from(payload_offset).map_err(|_| {
                CodegenError::Internal("optional payload offset exceeds i32".to_owned())
            })?,
        );
        self.builder.ins().jump(done, &[]);
        self.builder.switch_to_block(done);
        self.define(result, MachineValue::Aggregate(address), result_type)
    }

    fn emit_block(&mut self, block: &scatto_mir::Block) -> Result<(), CodegenError> {
        let target = map_block(block.id, self.blocks)?;
        self.builder.switch_to_block(target);
        self.current_block = Some(block.id);
        self.values.clear();
        for (index, instruction) in block.instructions.iter().enumerate() {
            self.emit_instruction(block.id, index, instruction)?;
        }
        self.emit_terminator(&block.terminator)
    }

    fn emit_instruction(
        &mut self,
        block: BlockId,
        instruction_index: usize,
        instruction: &Inst,
    ) -> Result<(), CodegenError> {
        match instruction {
            Inst::Const { result, value } => {
                let (value, ty) = match *value {
                    Constant::Unit => (MachineValue::Unit, Type::Unit),
                    Constant::Bool(value) => (
                        MachineValue::Scalar(
                            self.builder.ins().iconst(types::I8, i64::from(value)),
                        ),
                        Type::Bool,
                    ),
                    Constant::Integer { value, ty } => {
                        let machine_type = machine_type(self.program, ty).ok_or_else(|| {
                            CodegenError::Internal(
                                "integer constant has no machine type".to_owned(),
                            )
                        })?;
                        (
                            MachineValue::Scalar(
                                self.builder.ins().iconst(machine_type, value as i64),
                            ),
                            ty,
                        )
                    }
                    Constant::Float { bits, ty } => {
                        let machine_value = match self.program.types.kind(ty) {
                            TypeKind::Float { bits: 32 } => {
                                let value = f64::from_bits(bits) as f32;
                                self.builder
                                    .ins()
                                    .f32const(Ieee32::with_bits(value.to_bits()))
                            }
                            TypeKind::Float { bits: 64 } => {
                                self.builder.ins().f64const(Ieee64::with_bits(bits))
                            }
                            _ => {
                                return Err(CodegenError::Internal(
                                    "float constant has an invalid type".to_owned(),
                                ));
                            }
                        };
                        (MachineValue::Scalar(machine_value), ty)
                    }
                    Constant::HttpError(tag) => (
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, i64::from(tag))),
                        Type::HttpError,
                    ),
                    Constant::DbError(tag) => (
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, i64::from(tag))),
                        Type::DbError,
                    ),
                    Constant::RefinementError(tag) => (
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, i64::from(tag))),
                        Type::RefinementError,
                    ),
                    Constant::HttpMethod(tag) => (
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, i64::from(tag))),
                        Type::HttpMethod,
                    ),
                    Constant::ServerMethod(tag) => (
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, i64::from(tag))),
                        Type::ServerMethod,
                    ),
                    Constant::ServerError(tag) => (
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, i64::from(tag))),
                        Type::ServerError,
                    ),
                };
                self.define(*result, value, ty)
            }
            Inst::StringLiteral { result, value } => {
                let global = self.string_globals.get(result).copied().ok_or_else(|| {
                    CodegenError::Internal("string literal has no emitted data".to_owned())
                })?;
                let data = self.builder.ins().symbol_value(types::I64, global);
                let length = self.builder.ins().iconst(
                    types::I64,
                    i64::try_from(value.len()).map_err(|_| {
                        CodegenError::Internal("string literal exceeds i64 length".to_owned())
                    })?,
                );
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.string_new, &[data, length]);
                let pointer = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(pointer), Type::String)
            }
            Inst::LoadLocal { result, local } => {
                let target = find_local(self.function, *local)?;
                let ty = target.ty;
                if self.async_context.is_some() {
                    let value = if ty == Type::Unit {
                        MachineValue::Unit
                    } else {
                        let offset = self.async_local_offset(*local)?;
                        let address = self.async_address(offset);
                        if is_aggregate_type(self.program, ty) {
                            MachineValue::Aggregate(address)
                        } else {
                            MachineValue::Scalar(self.builder.ins().load(
                                machine_type(self.program, ty).ok_or_else(|| {
                                    CodegenError::Internal(format!(
                                        "local {} has no machine type",
                                        local.as_u32()
                                    ))
                                })?,
                                MemFlagsData::trusted(),
                                address,
                                0,
                            ))
                        }
                    };
                    return self.define(*result, value, ty);
                }
                let value = if ty == Type::Unit {
                    MachineValue::Unit
                } else if is_aggregate_type(self.program, ty) {
                    let slot = slot(self.slots, *local)?.ok_or_else(|| {
                        CodegenError::Internal(format!(
                            "aggregate local {} has no native stack slot",
                            local.as_u32()
                        ))
                    })?;
                    MachineValue::Aggregate(self.builder.ins().stack_addr(types::I64, slot, 0))
                } else if let Some(variable) = local_var(self.local_vars, *local)? {
                    MachineValue::Scalar(self.builder.use_var(variable))
                } else {
                    let slot = slot(self.slots, *local)?.ok_or_else(|| {
                        CodegenError::Internal(format!(
                            "local {} has no native stack slot",
                            local.as_u32()
                        ))
                    })?;
                    MachineValue::Scalar(self.builder.ins().stack_load(
                        types::I64,
                        machine_type(self.program, ty).ok_or_else(|| {
                            CodegenError::Internal(format!(
                                "local {} has no machine type",
                                local.as_u32()
                            ))
                        })?,
                        slot,
                        0,
                    ))
                };
                self.define(*result, value, ty)
            }
            Inst::StoreLocal { local, value } => {
                let target = find_local(self.function, *local)?;
                if target.ty == Type::Unit {
                    return Ok(());
                }
                if self.async_context.is_some() {
                    let offset = self.async_local_offset(*local)?;
                    let address = self.async_address(offset);
                    if is_aggregate_type(self.program, target.ty) {
                        let source = self.aggregate_address(*value)?;
                        self.copy_bytes_to_address(address, source, target.ty)?;
                    } else {
                        if machine_type(self.program, target.ty).is_none() {
                            return Err(CodegenError::Internal(
                                "stored local has no machine type".to_owned(),
                            ));
                        }
                        let value = self.scalar(*value)?;
                        self.builder
                            .ins()
                            .store(MemFlagsData::trusted(), value, address, 0);
                    }
                    return Ok(());
                }
                if let Some(variable) = local_var(self.local_vars, *local)? {
                    let value = self.scalar(*value)?;
                    self.builder.def_var(variable, value);
                    return Ok(());
                }
                let slot = slot(self.slots, *local)?.ok_or_else(|| {
                    CodegenError::Internal(format!(
                        "local {} has no native stack slot",
                        local.as_u32()
                    ))
                })?;
                if is_aggregate_type(self.program, target.ty) {
                    let source = self.aggregate_address(*value)?;
                    self.copy_bytes_to_slot(slot, source, target.ty)?;
                } else {
                    if machine_type(self.program, target.ty).is_none() {
                        return Err(CodegenError::Internal(
                            "stored local has no machine type".to_owned(),
                        ));
                    }
                    let value = self.scalar(*value)?;
                    self.builder.ins().stack_store(types::I64, value, slot, 0);
                }
                if let Some(entry) = self.roots.local_entries.get(local).copied() {
                    set_root_entry(self.builder, self.roots, entry, slot, target.ty)?;
                }
                Ok(())
            }
            Inst::Unary {
                result,
                operator,
                operand,
            } => {
                let operand_ty = self.value_type(*operand)?;
                let value = match operator {
                    UnaryOp::Negate if is_integer_type(self.program, operand_ty) => {
                        self.integer_negate(*operand, operand_ty)?
                    }
                    UnaryOp::Negate if is_float_type(self.program, operand_ty) => {
                        let operand = self.scalar(*operand)?;
                        self.builder.ins().fneg(operand)
                    }
                    UnaryOp::Negate => {
                        return Err(CodegenError::Internal(
                            "unary minus reached codegen for a non-numeric type".to_owned(),
                        ));
                    }
                    UnaryOp::Not => {
                        let operand = self.scalar(*operand)?;
                        self.builder.ins().bxor_imm_u(operand, 1)
                    }
                };
                let result_ty = match operator {
                    UnaryOp::Negate => operand_ty,
                    UnaryOp::Not => Type::Bool,
                };
                self.define(*result, MachineValue::Scalar(value), result_ty)
            }
            Inst::Binary {
                result,
                operator,
                left,
                right,
            } => {
                let operand_ty = self.value_type(*left)?;
                let value = match operator {
                    BinaryOp::Equal => self.equality(*left, *right, true)?,
                    BinaryOp::NotEqual => self.equality(*left, *right, false)?,
                    BinaryOp::Less
                    | BinaryOp::LessEqual
                    | BinaryOp::Greater
                    | BinaryOp::GreaterEqual
                        if is_integer_type(self.program, operand_ty) =>
                    {
                        self.integer_compare(*operator, *left, *right, operand_ty)?
                    }
                    BinaryOp::Less
                    | BinaryOp::LessEqual
                    | BinaryOp::Greater
                    | BinaryOp::GreaterEqual
                        if is_float_type(self.program, operand_ty) =>
                    {
                        self.float_compare(*operator, *left, *right)?
                    }
                    _ if is_integer_type(self.program, operand_ty) => {
                        let has_proof =
                            self.range_proofs
                                .contains(self.function.id, block, instruction_index);
                        let supported_proof_type = operand_ty == Type::Int
                            || matches!(integer_bits(self.program, operand_ty)?, 8 | 16 | 32);
                        let proved_no_overflow = has_proof && supported_proof_type;
                        self.integer_binary(
                            *operator,
                            *left,
                            *right,
                            operand_ty,
                            proved_no_overflow,
                        )?
                    }
                    _ if is_float_type(self.program, operand_ty) => {
                        self.float_binary(*operator, *left, *right)?
                    }
                    _ => {
                        return Err(CodegenError::Internal(
                            "binary operation reached codegen for an unsupported type".to_owned(),
                        ));
                    }
                };
                let result_ty = match operator {
                    BinaryOp::Less
                    | BinaryOp::LessEqual
                    | BinaryOp::Greater
                    | BinaryOp::GreaterEqual
                    | BinaryOp::Equal
                    | BinaryOp::NotEqual => Type::Bool,
                    _ => operand_ty,
                };
                self.define(*result, MachineValue::Scalar(value), result_ty)
            }
            Inst::CheckedNumeric {
                result,
                operator,
                arguments,
            } => {
                let (address, ty) = self.checked_numeric(*operator, arguments)?;
                self.define(*result, MachineValue::Aggregate(address), ty)
            }
            Inst::Aggregate {
                result,
                ty,
                variant,
                fields,
            } => {
                let pointer = self.construct_aggregate(*ty, *variant, fields)?;
                self.define(*result, MachineValue::Aggregate(pointer), *ty)
            }
            Inst::Extract {
                result,
                base,
                index,
            } => {
                let base_ty = self.value_type(*base)?;
                let (value, ty) = self.extract_field(*base, base_ty, *index)?;
                self.define(*result, value, ty)
            }
            Inst::ExtractVariant {
                result,
                base,
                tag,
                index,
            } => {
                let base_ty = self.value_type(*base)?;
                let (value, ty) = self.extract_variant_field(*base, base_ty, *tag, *index)?;
                self.define(*result, value, ty)
            }
            Inst::DistinctWrap {
                result,
                declaration,
                value,
            } => {
                let scalar = self.scalar(*value)?;
                let ty = self
                    .program
                    .types
                    .nominal_type(*declaration)
                    .ok_or_else(|| CodegenError::Internal("distinct type is missing".to_owned()))?;
                self.define(*result, MachineValue::Scalar(scalar), ty)
            }
            Inst::DistinctUnwrap {
                result,
                declaration,
                value,
            } => {
                let scalar = self.scalar(*value)?;
                let ty = declaration_underlying(self.program, *declaration).ok_or_else(|| {
                    CodegenError::Internal("distinct underlying type is missing".to_owned())
                })?;
                self.define(*result, MachineValue::Scalar(scalar), ty)
            }
            Inst::TaskCreate {
                result,
                function,
                arguments,
                payload,
            } => {
                let target = self
                    .program
                    .functions
                    .get(function.as_u32() as usize)
                    .filter(|candidate| candidate.id == *function)
                    .ok_or_else(|| {
                        CodegenError::Internal("task target function is missing".to_owned())
                    })?;
                let frame = target.async_frame.as_ref().ok_or_else(|| {
                    CodegenError::Internal("task target has no async frame".to_owned())
                })?;
                if frame.payload != *payload {
                    return Err(CodegenError::Internal(
                        "task payload does not match the async frame".to_owned(),
                    ));
                }
                if self.layouts.layout(*payload).is_none() {
                    return Err(CodegenError::Internal(
                        "task payload has no layout".to_owned(),
                    ));
                }
                let payload_slot =
                    create_stack_slot(self.builder, Layout::new(frame.size, frame.align));
                let payload_address = self.builder.ins().stack_addr(types::I64, payload_slot, 0);
                let zero = self
                    .frame_zero_globals
                    .get(function)
                    .copied()
                    .ok_or_else(|| {
                        CodegenError::Internal("task frame zero global is missing".to_owned())
                    })?;
                let zero = self.builder.ins().symbol_value(types::I64, zero);
                let frame_size = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(frame.size)?);
                self.builder.ins().call(
                    self.runtime_refs.copy_bytes,
                    &[payload_address, zero, frame_size],
                );
                for (index, argument) in arguments.iter().enumerate() {
                    let offset =
                        self.layouts
                            .field_offset(*payload, index + 1)
                            .ok_or_else(|| {
                                CodegenError::Internal(
                                    "task argument has no field offset".to_owned(),
                                )
                            })?;
                    let argument_ty = self.value_type(*argument)?;
                    if is_aggregate_type(self.program, argument_ty) {
                        let destination = self.builder.ins().stack_addr(
                            types::I64,
                            payload_slot,
                            i32::try_from(offset).map_err(|_| {
                                CodegenError::Internal(
                                    "task argument offset exceeds i32".to_owned(),
                                )
                            })?,
                        );
                        let source = self.aggregate_address(*argument)?;
                        let size = usize_to_i64(
                            self.layouts
                                .layout(argument_ty)
                                .ok_or_else(|| {
                                    CodegenError::Internal(
                                        "task aggregate argument has no layout".to_owned(),
                                    )
                                })?
                                .size(),
                        )?;
                        let size = self.builder.ins().iconst(types::I64, size);
                        self.builder
                            .ins()
                            .call(self.runtime_refs.copy_bytes, &[destination, source, size]);
                    } else if let Some(machine_ty) = machine_type(self.program, argument_ty) {
                        let value = self.scalar(*argument)?;
                        self.builder.ins().stack_store(
                            machine_ty,
                            value,
                            payload_slot,
                            i32::try_from(offset).map_err(|_| {
                                CodegenError::Internal(
                                    "task argument offset exceeds i32".to_owned(),
                                )
                            })?,
                        );
                    }
                }
                let poll = *self.poll_refs.get(function).ok_or_else(|| {
                    CodegenError::Internal("task poll function is missing".to_owned())
                })?;
                let poll = self.builder.ins().func_addr(types::I64, poll);
                let payload_size = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(frame.size)?);
                let payload_align = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(frame.align)?);
                let descriptor = self.frame_globals.get(function).copied().ok_or_else(|| {
                    CodegenError::Internal("task frame descriptor global is missing".to_owned())
                })?;
                let descriptor = self.builder.ins().symbol_value(types::I64, descriptor);
                let call = self.builder.ins().call(
                    self.runtime_refs.task_new,
                    &[
                        poll,
                        payload_address,
                        payload_size,
                        payload_align,
                        descriptor,
                    ],
                );
                let task = self.call_result(call)?;
                let task_ty = self
                    .program
                    .types
                    .task_type(target.signature.return_type)
                    .ok_or_else(|| {
                        CodegenError::Internal("task target has no Task type".to_owned())
                    })?;
                self.define(*result, MachineValue::Scalar(task), task_ty)
            }
            Inst::TaskAwait {
                result,
                task,
                destination,
            } => {
                if self.async_context.is_some() {
                    return self.emit_async_await(*result, *task, *destination);
                }
                let task_ty = self.value_type(*task)?;
                let payload = self.program.types.task_payload(task_ty).ok_or_else(|| {
                    CodegenError::Internal("await operand is not a Task".to_owned())
                })?;
                let payload_layout = self.layouts.layout(payload).ok_or_else(|| {
                    CodegenError::Internal("task result has no layout".to_owned())
                })?;
                let output_slot = (payload_layout.size() != 0)
                    .then(|| create_stack_slot(self.builder, payload_layout));
                let output = if let Some(slot) = output_slot {
                    self.builder.ins().stack_addr(types::I64, slot, 0)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let offset = self.builder.ins().iconst(types::I64, 0);
                let result_size = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(payload_layout.size())?);
                let task = self.scalar(*task)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.task_await,
                    &[task, output, offset, result_size],
                );
                let status = self.call_result(call)?;
                let ok_block = self.builder.create_block();
                let fail_block = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder
                    .ins()
                    .brif(success, ok_block, &[], fail_block, &[]);
                self.builder.switch_to_block(fail_block);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok_block);
                let value = if payload == Type::Unit {
                    MachineValue::Unit
                } else if is_aggregate_type(self.program, payload) {
                    MachineValue::Aggregate(output)
                } else {
                    let machine_ty = machine_type(self.program, payload).ok_or_else(|| {
                        CodegenError::Internal("task result has no machine type".to_owned())
                    })?;
                    let slot = output_slot.ok_or_else(|| {
                        CodegenError::Internal("scalar task result has no storage".to_owned())
                    })?;
                    MachineValue::Scalar(self.builder.ins().stack_load(
                        types::I64,
                        machine_ty,
                        slot,
                        0,
                    ))
                };
                self.define(*result, value, payload)
            }
            Inst::TaskCombinator {
                result,
                combinator,
                destination,
                first,
                second,
                first_output,
                second_output,
                error_output,
            } => self.emit_task_combinator(
                *result,
                *combinator,
                *destination,
                *first,
                *second,
                *first_output,
                *second_output,
                *error_output,
            ),
            Inst::HttpDefaults { result } => {
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.http_defaults, &[]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::RequestOptions)
            }
            Inst::HttpOptions {
                result,
                timeout,
                redirects,
                body_limit,
            } => {
                let timeout = self.scalar(*timeout)?;
                let redirects = self.scalar(*redirects)?;
                let body_limit = self.scalar(*body_limit)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.http_options,
                    &[timeout, redirects, body_limit],
                );
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::RequestOptions)
            }
            Inst::HttpHeader {
                result,
                name,
                value,
            } => {
                let name = self.scalar(*name)?;
                let value = self.scalar(*value)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.http_header, &[name, value]);
                let result_value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(result_value), Type::Header)
            }
            Inst::HttpWithHeader {
                result,
                options,
                header,
            } => {
                let options = self.scalar(*options)?;
                let header = self.scalar(*header)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.http_with_header, &[options, header]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::RequestOptions)
            }
            Inst::HttpSessionOptions {
                result,
                max_idle_connections,
                max_idle_connections_per_host,
                max_idle_age_ms,
                cookie_jar,
            } => {
                let slot = self.text_result_slot(Type::SessionOptionsResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                let max_idle_connections = self.scalar(*max_idle_connections)?;
                let max_idle_connections_per_host = self.scalar(*max_idle_connections_per_host)?;
                let max_idle_age_ms = self.scalar(*max_idle_age_ms)?;
                let cookie_jar = self.scalar(*cookie_jar)?;
                let cookie_jar = self.builder.ins().uextend(types::I64, cookie_jar);
                self.builder.ins().call(
                    self.runtime_refs.http_session_options,
                    &[
                        max_idle_connections,
                        max_idle_connections_per_host,
                        max_idle_age_ms,
                        cookie_jar,
                        output,
                    ],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::SessionOptionsResult,
                )
            }
            Inst::HttpWithRedirectOrigin {
                result,
                options,
                origin,
            } => {
                let slot = self.text_result_slot(Type::SessionOptionsResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                let options = self.scalar(*options)?;
                let origin = self.scalar(*origin)?;
                self.builder.ins().call(
                    self.runtime_refs.http_with_redirect_origin,
                    &[options, origin, output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::SessionOptionsResult,
                )
            }
            Inst::HttpRequest {
                result,
                session,
                method_and_body,
                url,
                options,
                stream,
                payload,
            } => {
                let zero = self.builder.ins().iconst(types::I64, 0);
                let session = match session {
                    Some(session) => self.scalar(*session)?,
                    None => zero,
                };
                let (method, body) = match method_and_body {
                    Some((method, body)) => {
                        let method = self.scalar(*method)?;
                        (
                            self.builder.ins().ireduce(types::I32, method),
                            self.scalar(*body)?,
                        )
                    }
                    None => (
                        self.builder
                            .ins()
                            .iconst(types::I32, scatto_abi::HttpMethod::Get as i64),
                        zero,
                    ),
                };
                let url = self.scalar(*url)?;
                let options = self.scalar(*options)?;
                let submit = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_submit);
                let stream_close = if *stream {
                    self.builder
                        .ins()
                        .func_addr(types::I64, self.runtime_refs.http_adapter_stream_close)
                } else {
                    zero
                };
                let descriptor = self.task_payload_descriptor(*payload)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.http_request_task,
                    &[
                        session,
                        method,
                        url,
                        body,
                        options,
                        submit,
                        stream_close,
                        descriptor,
                    ],
                );
                let value = self.call_result(call)?;
                let awaited = if *stream {
                    Type::ResponseStreamHttpResult
                } else {
                    Type::ResponseHttpResult
                };
                let task_type = self.program.types.task_type(awaited).ok_or_else(|| {
                    CodegenError::Internal("HTTP request Task type is missing".to_owned())
                })?;
                self.define(*result, MachineValue::Scalar(value), task_type)
            }
            Inst::ProcessCall {
                result,
                arguments: [executable, idl_sha256, method, request, timeout_ms],
            } => {
                let executable = self.scalar(*executable)?;
                let idl_sha256 = self.scalar(*idl_sha256)?;
                let method = self.scalar(*method)?;
                let request = self.scalar(*request)?;
                let timeout_ms = self.scalar(*timeout_ms)?;
                let descriptor = self.task_payload_descriptor(Type::ProcessTaskPayload)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.process_call,
                    &[
                        executable, idl_sha256, method, request, timeout_ms, descriptor,
                    ],
                );
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::ProcessCallTask)
            }
            Inst::HttpValue {
                result,
                builtin,
                arguments,
            } => {
                use scatto_mir::BuiltinFunction as B;
                let opcode = match builtin {
                    B::HttpResponseUrl => scatto_abi::HTTP_VALUE_RESPONSE_URL,
                    B::HttpStreamUrl => scatto_abi::HTTP_VALUE_STREAM_URL,
                    B::HttpResolveUrl => scatto_abi::HTTP_VALUE_RESOLVE_URL,
                    B::HttpFormEncode => scatto_abi::HTTP_VALUE_FORM_ENCODE,
                    B::HttpWithQuery => scatto_abi::HTTP_VALUE_WITH_QUERY,
                    B::HttpCookieSnapshot => scatto_abi::HTTP_VALUE_COOKIE_SNAPSHOT,
                    B::HttpRestoreCookies => scatto_abi::HTTP_VALUE_RESTORE_COOKIES,
                    _ => {
                        return Err(CodegenError::Internal(
                            "invalid HTTP value operation".to_owned(),
                        ));
                    }
                };
                let a = self.scalar(arguments[0])?;
                let zero = self.builder.ins().iconst(types::I64, 0);
                let b = match arguments.get(1) {
                    Some(b) => self.scalar(*b)?,
                    None => zero,
                };
                let result_type = builtin.return_type();
                let is_result =
                    matches!(self.program.types.kind(result_type), TypeKind::Result(_, _));
                let output = if is_result {
                    let slot = self.text_result_slot(result_type)?;
                    self.builder.ins().stack_addr(types::I64, slot, 0)
                } else {
                    zero
                };
                let opcode = self.builder.ins().iconst(types::I32, i64::from(opcode));
                let adapter = if matches!(builtin, B::HttpCookieSnapshot | B::HttpRestoreCookies) {
                    self.builder
                        .ins()
                        .func_addr(types::I64, self.runtime_refs.http_adapter_cookie_state)
                } else {
                    zero
                };
                let call = self.builder.ins().call(
                    self.runtime_refs.http_value,
                    &[opcode, a, b, adapter, output],
                );
                let value = if is_result {
                    MachineValue::Aggregate(output)
                } else {
                    MachineValue::Scalar(self.call_result(call)?)
                };
                self.define(*result, value, result_type)
            }
            Inst::HttpBody {
                result,
                mode,
                response,
                max_bytes,
                payload,
            } => {
                let response = self.scalar(*response)?;
                let max_bytes = self.scalar(*max_bytes)?;
                let mode_value = self.builder.ins().iconst(
                    types::I32,
                    i64::from(match mode {
                        scatto_mir::HttpBodyMode::Bytes => scatto_abi::HTTP_BODY_MODE_BYTES,
                        scatto_mir::HttpBodyMode::Text => scatto_abi::HTTP_BODY_MODE_TEXT,
                    }),
                );
                let descriptor = self.task_payload_descriptor(*payload)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.http_body_task,
                    &[response, max_bytes, mode_value, descriptor],
                );
                let value = self.call_result(call)?;
                let awaited = match mode {
                    scatto_mir::HttpBodyMode::Bytes => Type::BytesHttpResult,
                    scatto_mir::HttpBodyMode::Text => Type::StringHttpResult,
                };
                let task_type = self.program.types.task_type(awaited).ok_or_else(|| {
                    CodegenError::Internal("http body Task type is missing".to_owned())
                })?;
                self.define(*result, MachineValue::Scalar(value), task_type)
            }
            Inst::HttpClose { result, response } => {
                let response = self.scalar(*response)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.http_close, &[response]);
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder.ins().brif(success, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::HttpSessionCreate { result, options } => {
                let options = self.scalar(*options)?;
                let adapter_open = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_session_open);
                let adapter_close = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_session_close);
                let slot = self.text_result_slot(Type::HttpSessionResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(
                    self.runtime_refs.http_session,
                    &[options, adapter_open, adapter_close, output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::HttpSessionResult,
                )
            }
            Inst::HttpStreamNext {
                result,
                stream,
                max_chunk_bytes,
                payload,
            } => {
                let stream = self.scalar(*stream)?;
                let max_chunk_bytes = self.scalar(*max_chunk_bytes)?;
                let adapter_next = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_stream_next);
                let descriptor = self.task_payload_descriptor(*payload)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.http_stream_next_task,
                    &[stream, max_chunk_bytes, adapter_next, descriptor],
                );
                let value = self.call_result(call)?;
                let task_type = self
                    .program
                    .types
                    .task_type(Type::StreamChunkHttpResult)
                    .ok_or_else(|| {
                        CodegenError::Internal("http.stream_next Task type is missing".to_owned())
                    })?;
                self.define(*result, MachineValue::Scalar(value), task_type)
            }
            Inst::HttpSessionClose { result, session } => {
                let session = self.scalar(*session)?;
                let adapter_close = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_session_close);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_session_close,
                    &[session, adapter_close],
                );
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder.ins().brif(success, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::HttpResponseHeaderValues {
                result,
                response,
                name,
            } => {
                let response = self.scalar(*response)?;
                let name = self.scalar(*name)?;
                let descriptor = self.container_descriptor(Type::StringArray)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.http_response_header_values,
                    &[response, name, descriptor],
                );
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::StringArray)
            }
            Inst::HttpResponseStatus { result, response } => {
                let response = self.scalar(*response)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.http_response_status, &[response]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::HttpStreamStatus { result, stream } => {
                let stream = self.scalar(*stream)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.http_stream_status, &[stream]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::HttpStreamHeaderValues {
                result,
                stream,
                name,
            } => {
                let stream = self.scalar(*stream)?;
                let name = self.scalar(*name)?;
                let descriptor = self.container_descriptor(Type::StringArray)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.http_stream_header_values,
                    &[stream, name, descriptor],
                );
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::StringArray)
            }
            Inst::HttpStreamClose { result, stream } => {
                let stream = self.scalar(*stream)?;
                let adapter_close = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_stream_close);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_stream_close,
                    &[stream, adapter_close],
                );
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder.ins().brif(success, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::SqliteCall {
                result,
                builtin,
                arguments,
                result_type,
            } => {
                let operation = sqlite_operation(*builtin).ok_or_else(|| {
                    CodegenError::Internal("non-SQLite builtin reached SQLite codegen".to_owned())
                })?;
                if arguments.len() > 4 {
                    return Err(CodegenError::Internal(
                        "SQLite builtin exceeds dispatcher arity".to_owned(),
                    ));
                }
                let arg_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    32,
                    3,
                ));
                let arg_address = self.builder.ins().stack_addr(types::I64, arg_slot, 0);
                for (index, (argument, argument_type)) in
                    arguments.iter().zip(builtin.parameter_types()).enumerate()
                {
                    let mut value = self.scalar(*argument)?;
                    let value_type =
                        machine_type(self.program, *argument_type).ok_or_else(|| {
                            CodegenError::Internal("SQLite argument has no machine type".to_owned())
                        })?;
                    if value_type == types::F64 {
                        value = self
                            .builder
                            .ins()
                            .bitcast(types::I64, MemFlagsData::new(), value);
                    } else if value_type != types::I64 {
                        value = self.builder.ins().uextend(types::I64, value);
                    }
                    self.builder.ins().store(
                        MemFlagsData::trusted(),
                        value,
                        arg_address,
                        i32::try_from(index * 8).map_err(|_| {
                            CodegenError::Internal("SQLite argument offset overflow".to_owned())
                        })?,
                    );
                }
                let output_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    if sqlite_optional_codec(*builtin) {
                        24
                    } else {
                        16
                    },
                    3,
                ));
                let output = self.builder.ins().stack_addr(types::I64, output_slot, 0);
                let op = self.builder.ins().iconst(types::I32, i64::from(operation));
                let count = self
                    .builder
                    .ins()
                    .iconst(types::I64, arguments.len() as i64);
                let value_array_desc = if matches!(
                    *builtin,
                    BuiltinFunction::SqliteQuery
                        | BuiltinFunction::SqliteQueryInt
                        | BuiltinFunction::SqlValidateRow
                        | BuiltinFunction::SqliteStatementQuery
                        | BuiltinFunction::SqliteStatementExecute
                ) {
                    self.container_descriptor(Type::SqlValueArray)?
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let rows_desc = match *builtin {
                    BuiltinFunction::SqliteQuery => {
                        self.container_descriptor(Type::SqlValueArrayArray)?
                    }
                    BuiltinFunction::SqliteStatementQuery => {
                        self.container_descriptor(Type::SqlValueArrayArray)?
                    }
                    BuiltinFunction::SqlValidateRow => {
                        self.container_descriptor(Type::SqlKindArray)?
                    }
                    _ => self.builder.ins().iconst(types::I64, 0),
                };
                let dispatcher = if sqlite_value_builtin(*builtin) {
                    self.runtime_refs.sql_value_call
                } else {
                    self.runtime_refs.sqlite_call
                };
                let call = self.builder.ins().call(
                    dispatcher,
                    &[op, arg_address, count, value_array_desc, rows_desc, output],
                );
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder.ins().brif(success, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);
                if sqlite_optional_codec(*builtin) {
                    self.define_sqlite_optional_result(*result, *result_type, output)
                } else if *result_type == Type::Unit {
                    self.define(*result, MachineValue::Unit, Type::Unit)
                } else {
                    let tag =
                        self.builder
                            .ins()
                            .load(types::I64, MemFlagsData::trusted(), output, 0);
                    let payload =
                        self.builder
                            .ins()
                            .load(types::I64, MemFlagsData::trusted(), output, 8);
                    if let TypeKind::Result(ok_type, error_type) =
                        self.program.types.kind(*result_type)
                    {
                        let layout = self.layouts.layout(*result_type).ok_or_else(|| {
                            CodegenError::Internal("SQLite result type has no layout".to_owned())
                        })?;
                        let slot = create_stack_slot(self.builder, layout);
                        let address = self.builder.ins().stack_addr(types::I64, slot, 0);
                        let tag32 = self.builder.ins().ireduce(types::I32, tag);
                        self.builder
                            .ins()
                            .store(MemFlagsData::trusted(), tag32, address, 0);
                        let error_offset = self
                            .layouts
                            .variant_field_offset(*result_type, 0, 0)
                            .ok_or_else(|| {
                                CodegenError::Internal(
                                    "SQLite Result error payload has no offset".to_owned(),
                                )
                            })?;
                        if *ok_type != Type::Unit {
                            let ok_offset = self
                                .layouts
                                .variant_field_offset(*result_type, 1, 0)
                                .ok_or_else(|| {
                                CodegenError::Internal(
                                    "SQLite Result success payload has no offset".to_owned(),
                                )
                            })?;
                            self.builder.ins().store(
                                MemFlagsData::trusted(),
                                payload,
                                address,
                                ok_offset as i32,
                            );
                        }
                        // The runtime encodes DbError as a small integer in the same word.
                        self.builder.ins().store(
                            MemFlagsData::trusted(),
                            payload,
                            address,
                            error_offset as i32,
                        );
                        let _ = error_type;
                        self.define(*result, MachineValue::Aggregate(address), *result_type)
                    } else {
                        if *builtin == BuiltinFunction::SqlKindNullable {
                            // `nullable_kind` is total for every source-created
                            // SqlKind. If runtime validation fails, do not
                            // reinterpret its DbError payload as a descriptor.
                            let valid = self.builder.create_block();
                            let invalid = self.builder.create_block();
                            let success_tag = self.builder.ins().iconst(types::I64, 1);
                            let succeeded = self.builder.ins().icmp(IntCC::Equal, tag, success_tag);
                            self.builder.ins().brif(succeeded, valid, &[], invalid, &[]);
                            self.builder.switch_to_block(invalid);
                            self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                            self.builder.switch_to_block(valid);
                        }
                        let value_type =
                            machine_type(self.program, *result_type).ok_or_else(|| {
                                CodegenError::Internal(
                                    "SQLite scalar result has no machine type".to_owned(),
                                )
                            })?;
                        let value = if value_type == types::I64 {
                            payload
                        } else if value_type == types::F64 {
                            self.builder
                                .ins()
                                .bitcast(types::F64, MemFlagsData::new(), payload)
                        } else {
                            self.builder.ins().ireduce(value_type, payload)
                        };
                        self.define(*result, MachineValue::Scalar(value), *result_type)
                    }
                }
            }
            Inst::HttpServerValue {
                result,
                op,
                arguments,
            } => {
                let result_type = op.result_type();
                let slot = self.text_result_slot(result_type)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                let mut values = Vec::with_capacity(9);
                for argument in arguments {
                    values.push(self.scalar(*argument)?);
                }
                while values.len() < 9 {
                    values.push(self.builder.ins().iconst(types::I64, 0));
                }
                let opcode = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(op.as_u32()));
                let mut call_arguments = Vec::with_capacity(11);
                call_arguments.push(opcode);
                call_arguments.extend(values);
                call_arguments.push(output);
                self.builder
                    .ins()
                    .call(self.runtime_refs.http_server_value, &call_arguments);
                if matches!(self.program.types.kind(result_type), TypeKind::Result(_, _)) {
                    let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                    self.define(*result, MachineValue::Aggregate(value), result_type)
                } else {
                    let value = self
                        .builder
                        .ins()
                        .stack_load(types::I64, types::I64, slot, 0);
                    self.define(*result, MachineValue::Scalar(value), result_type)
                }
            }
            Inst::HttpServerStartTask {
                result,
                options,
                routes,
                payload,
            } => {
                let options = self.scalar(*options)?;
                let routes = self.scalar(*routes)?;
                let descriptor = self.task_payload_descriptor(*payload)?;
                let submit = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_server_adapter_submit);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_server_start_task,
                    &[options, routes, descriptor, submit],
                );
                let value = self.call_result(call)?;
                let task_type = self
                    .program
                    .types
                    .task_type(Type::ServerHandleResult)
                    .ok_or_else(|| {
                        CodegenError::Internal("http_server.start Task type is missing".to_owned())
                    })?;
                self.define(*result, MachineValue::Scalar(value), task_type)
            }
            Inst::HttpServerStopTask {
                result,
                server,
                payload,
            } => {
                let server = self.scalar(*server)?;
                let descriptor = self.task_payload_descriptor(*payload)?;
                let submit = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_server_adapter_submit);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_server_stop_task,
                    &[server, descriptor, submit],
                );
                let value = self.call_result(call)?;
                let task_type = self
                    .program
                    .types
                    .task_type(Type::ServerUnitResult)
                    .ok_or_else(|| {
                        CodegenError::Internal("http_server.stop Task type is missing".to_owned())
                    })?;
                self.define(*result, MachineValue::Scalar(value), task_type)
            }
            Inst::HttpServerRunTask {
                result,
                server,
                handler,
                payload: _,
                next_payload,
                reply_payload,
            } => {
                let handler_function = self
                    .program
                    .functions
                    .get(handler.as_u32() as usize)
                    .ok_or_else(|| {
                        CodegenError::Internal("http_server.run handler is missing".to_owned())
                    })?;
                let frame = handler_function.async_frame.as_ref().ok_or_else(|| {
                    CodegenError::Internal("http_server.run handler has no async frame".to_owned())
                })?;
                let route_offset = frame
                    .fields
                    .iter()
                    .find_map(|field| match field.kind {
                        scatto_mir::AsyncFrameFieldKind::Parameter { local }
                            if Some(local) == handler_function.params.first().copied() =>
                        {
                            Some(field.offset)
                        }
                        _ => None,
                    })
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "http_server.run handler route offset is missing".to_owned(),
                        )
                    })?;
                let request_offset = frame
                    .fields
                    .iter()
                    .find_map(|field| match field.kind {
                        scatto_mir::AsyncFrameFieldKind::Parameter { local }
                            if Some(local) == handler_function.params.get(1).copied() =>
                        {
                            Some(field.offset)
                        }
                        _ => None,
                    })
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "http_server.run handler request offset is missing".to_owned(),
                        )
                    })?;
                let poll = *self.poll_refs.get(handler).ok_or_else(|| {
                    CodegenError::Internal("http_server.run handler poll is missing".to_owned())
                })?;
                let poll = self.builder.ins().func_addr(types::I64, poll);
                let descriptor = self.frame_globals.get(handler).copied().ok_or_else(|| {
                    CodegenError::Internal(
                        "http_server.run handler frame descriptor is missing".to_owned(),
                    )
                })?;
                let descriptor = self.builder.ins().symbol_value(types::I64, descriptor);
                let next_descriptor = self.task_payload_descriptor(*next_payload)?;
                let reply_descriptor = self.task_payload_descriptor(*reply_payload)?;
                let result_layout =
                    self.layouts
                        .layout(Type::ServerActionResult)
                        .ok_or_else(|| {
                            CodegenError::Internal(
                                "http_server.run handler result has no layout".to_owned(),
                            )
                        })?;
                let server = self.scalar(*server)?;
                let payload_size = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(frame.size)?);
                let payload_align = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(frame.align)?);
                let route_offset = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(route_offset)?);
                let request_offset = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(request_offset)?);
                let result_size = self
                    .builder
                    .ins()
                    .iconst(types::I64, usize_to_i64(result_layout.size())?);
                let submit = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_server_adapter_submit);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_server_run_task,
                    &[
                        server,
                        poll,
                        descriptor,
                        payload_size,
                        payload_align,
                        route_offset,
                        request_offset,
                        result_size,
                        next_descriptor,
                        reply_descriptor,
                        submit,
                    ],
                );
                let value = self.call_result(call)?;
                let task_type = self
                    .program
                    .types
                    .task_type(Type::ServerUnitResult)
                    .ok_or_else(|| {
                        CodegenError::Internal("http_server.run Task type is missing".to_owned())
                    })?;
                self.define(*result, MachineValue::Scalar(value), task_type)
            }
            Inst::Call {
                result,
                function,
                arguments,
            } => {
                let target = self
                    .function_refs
                    .get(function.as_u32() as usize)
                    .copied()
                    .ok_or_else(|| {
                        CodegenError::Internal(format!(
                            "call targets missing function {}",
                            function.as_u32()
                        ))
                    })?;
                let target_signature = self.target_signature(*function)?.parameters.clone();
                let return_type = self.target_signature(*function)?.return_type;
                let mut machine_arguments = Vec::with_capacity(
                    arguments.len() + usize::from(is_aggregate_type(self.program, return_type)),
                );
                let return_slot = if is_aggregate_type(self.program, return_type) {
                    let layout = self.layouts.layout(return_type).ok_or_else(|| {
                        CodegenError::Internal("aggregate call result has no layout".to_owned())
                    })?;
                    let slot = create_stack_slot(self.builder, layout);
                    machine_arguments.push(self.builder.ins().stack_addr(types::I64, slot, 0));
                    Some(slot)
                } else {
                    None
                };
                for (argument, expected) in arguments.iter().zip(target_signature) {
                    if is_aggregate_type(self.program, expected) {
                        machine_arguments.push(self.aggregate_address(*argument)?);
                    } else if expected != Type::Unit {
                        machine_arguments.push(self.scalar(*argument)?);
                    }
                }
                let call = self.builder.ins().call(target, &machine_arguments);
                let value = if return_type == Type::Unit {
                    MachineValue::Unit
                } else if let Some(slot) = return_slot {
                    MachineValue::Aggregate(self.builder.ins().stack_addr(types::I64, slot, 0))
                } else {
                    MachineValue::Scalar(self.call_result(call)?)
                };
                self.define(*result, value, return_type)
            }
            Inst::ConsolePrintInt { result, argument } => {
                let argument = self.scalar(*argument)?;
                self.builder
                    .ins()
                    .call(self.runtime_refs.console, &[argument]);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::ConsolePrintString { result, argument } => {
                let argument = self.scalar(*argument)?;
                self.builder
                    .ins()
                    .call(self.runtime_refs.console_string, &[argument]);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::TextCharCount { result, argument } => {
                let argument = self.scalar(*argument)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.text_char_count, &[argument]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::TextFromUtf8 { result, argument } => {
                let argument = self.scalar(*argument)?;
                let slot = self.text_result_slot(Type::StringTextResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.text_from_utf8, &[argument, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringTextResult,
                )
            }
            Inst::TextDecode {
                result,
                input,
                encoding,
                mode,
            } => {
                let input = self.scalar(*input)?;
                let encoding = self.scalar(*encoding)?;
                let callee = match mode {
                    TextDecodeMode::Charset => self.runtime_refs.text_decode,
                    TextDecodeMode::HttpContentType => self.runtime_refs.text_decode_http,
                    TextDecodeMode::Html => self.runtime_refs.text_decode_html,
                };
                let slot = self.text_result_slot(Type::StringCharsetResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(callee, &[input, encoding, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringCharsetResult,
                )
            }
            Inst::TextToUtf8 { result, argument } => {
                let argument = self.scalar(*argument)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.text_to_utf8, &[argument]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Bytes)
            }
            Inst::TextSlice {
                result,
                string,
                start,
                end,
            } => {
                let string = self.scalar(*string)?;
                let start = self.scalar(*start)?;
                let end = self.scalar(*end)?;
                let slot = self.text_result_slot(Type::StringTextResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.text_slice, &[string, start, end, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringTextResult,
                )
            }
            Inst::ArrayEmpty { result, element } => {
                let array_ty = self.program.types.array_type(*element).ok_or_else(|| {
                    CodegenError::Internal("array.empty type is not registered".to_owned())
                })?;
                let descriptor = self.container_descriptor(array_ty)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.array_empty, &[descriptor]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), array_ty)
            }
            Inst::ArrayLen { result, array } => {
                let call = if self.trusted_access {
                    let array_ty = self.value_type(*array)?;
                    let descriptor = self.container_descriptor(array_ty)?;
                    self.ensure_trusted_root(*array)?;
                    let array = self.scalar(*array)?;
                    let trusted = self.runtime_refs.array_len_trusted.ok_or_else(|| {
                        CodegenError::Internal("trusted array length import is missing".to_owned())
                    })?;
                    self.builder.ins().call(trusted, &[array, descriptor])
                } else {
                    let array = self.scalar(*array)?;
                    self.builder
                        .ins()
                        .call(self.runtime_refs.array_len, &[array])
                };
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::ArrayGet {
                result,
                array,
                index,
            } => {
                let array_ty = self.value_type(*array)?;
                let TypeKind::Array(element) = self.program.types.kind(array_ty) else {
                    return Err(CodegenError::Internal(
                        "array.get argument is not an array".to_owned(),
                    ));
                };
                let option_ty = self.program.types.option_type(*element).ok_or_else(|| {
                    CodegenError::Internal("array.get result type is not registered".to_owned())
                })?;
                let array_value = self.scalar(*array)?;
                let index = self.scalar(*index)?;
                let call = if self.trusted_access {
                    let descriptor = self.container_descriptor(array_ty)?;
                    self.ensure_trusted_root(*array)?;
                    let trusted = self.runtime_refs.array_get_trusted.ok_or_else(|| {
                        CodegenError::Internal("trusted array get import is missing".to_owned())
                    })?;
                    self.builder
                        .ins()
                        .call(trusted, &[array_value, index, descriptor])
                } else {
                    self.builder
                        .ins()
                        .call(self.runtime_refs.array_get, &[array_value, index])
                };
                let address = self.call_result(call)?;
                let value = self.option_from_address(option_ty, address)?;
                self.define(*result, MachineValue::Aggregate(value), option_ty)
            }
            Inst::ArrayPush {
                result,
                array,
                value,
            } => {
                let array_ty = self.value_type(*array)?;
                let descriptor = self.container_descriptor(array_ty)?;
                let array = self.scalar(*array)?;
                let element = self.value_address(*value)?;
                let callee =
                    if self
                        .array_updates
                        .in_place_push(self.function.id, block, instruction_index)
                    {
                        self.runtime_refs.array_push_unique
                    } else {
                        self.runtime_refs.array_push
                    };
                let call = self
                    .builder
                    .ins()
                    .call(callee, &[array, descriptor, element]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), array_ty)
            }
            Inst::ArraySet {
                result,
                array,
                index,
                value,
            } => {
                let array_ty = self.value_type(*array)?;
                let result_ty = self
                    .program
                    .types
                    .result_type(array_ty, Type::IndexError)
                    .ok_or_else(|| {
                        CodegenError::Internal("array.set result type is not registered".to_owned())
                    })?;
                let descriptor = self.container_descriptor(array_ty)?;
                let array = self.scalar(*array)?;
                let index = self.scalar(*index)?;
                let element = self.value_address(*value)?;
                let callee =
                    if self
                        .array_updates
                        .in_place_set(self.function.id, block, instruction_index)
                    {
                        self.runtime_refs.array_set_unique
                    } else {
                        self.runtime_refs.array_set
                    };
                let call = self
                    .builder
                    .ins()
                    .call(callee, &[array, index, descriptor, element]);
                let pointer = self.call_result(call)?;
                let value = self.array_result(result_ty, pointer)?;
                self.define(*result, MachineValue::Aggregate(value), result_ty)
            }
            Inst::ArraySlice {
                result,
                array,
                start,
                end,
            } => {
                let array_ty = self.value_type(*array)?;
                let result_ty = self
                    .program
                    .types
                    .result_type(array_ty, Type::IndexError)
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "array.slice result type is not registered".to_owned(),
                        )
                    })?;
                let array = self.scalar(*array)?;
                let start = self.scalar(*start)?;
                let end = self.scalar(*end)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.array_slice, &[array, start, end]);
                let pointer = self.call_result(call)?;
                let value = self.array_result(result_ty, pointer)?;
                self.define(*result, MachineValue::Aggregate(value), result_ty)
            }
            Inst::ArrayReverse { result, array } => {
                let array_ty = self.value_type(*array)?;
                let array = self.scalar(*array)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.array_reverse, &[array]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), array_ty)
            }
            Inst::ArrayConcat {
                result,
                left,
                right,
            } => {
                let array_ty = self.value_type(*left)?;
                let result_ty = self
                    .program
                    .types
                    .result_type(array_ty, Type::CollectionError)
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "array.concat result type is not registered".to_owned(),
                        )
                    })?;
                let left = self.scalar(*left)?;
                let right = self.scalar(*right)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.array_concat, &[left, right]);
                let pointer = self.call_result(call)?;
                let value = self.array_result(result_ty, pointer)?;
                self.define(*result, MachineValue::Aggregate(value), result_ty)
            }
            Inst::MapEmpty { result, key, value } => {
                let map_ty = self.program.types.map_type(*key, *value).ok_or_else(|| {
                    CodegenError::Internal("map.empty type is not registered".to_owned())
                })?;
                let descriptor = self.container_descriptor(map_ty)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.map_empty, &[descriptor]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), map_ty)
            }
            Inst::MapLen { result, map } => {
                let map = self.scalar(*map)?;
                let call = self.builder.ins().call(self.runtime_refs.map_len, &[map]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::MapKeys { result, map } => {
                let map_ty = self.value_type(*map)?;
                let TypeKind::Map(key_ty, _) = self.program.types.kind(map_ty) else {
                    return Err(CodegenError::Internal(
                        "map.keys argument is not a map".to_owned(),
                    ));
                };
                let array_ty = self.program.types.array_type(*key_ty).ok_or_else(|| {
                    CodegenError::Internal(
                        "map.keys result Array type is not registered".to_owned(),
                    )
                })?;
                let map_descriptor = self.container_descriptor(map_ty)?;
                let array_descriptor = self.container_descriptor(array_ty)?;
                let map = self.scalar(*map)?;
                let call = self.builder.ins().call(
                    self.runtime_refs.map_keys,
                    &[map, map_descriptor, array_descriptor],
                );
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), array_ty)
            }
            Inst::MapValues {
                result,
                map,
                array_type,
            }
            | Inst::MapEntries {
                result,
                map,
                array_type,
            } => {
                let callee = if matches!(instruction, Inst::MapValues { .. }) {
                    self.runtime_refs.map_values
                } else {
                    self.runtime_refs.map_entries
                };
                let array_descriptor = self.container_descriptor(*array_type)?;
                let map = self.scalar(*map)?;
                let call = self.builder.ins().call(callee, &[map, array_descriptor]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), *array_type)
            }
            Inst::MapEntryAt {
                result,
                map,
                index,
                pair_type,
            } => {
                let map = self.scalar(*map)?;
                let index = self.scalar(*index)?;
                let layout = self.layouts.layout(*pair_type).ok_or_else(|| {
                    CodegenError::Internal("Map iteration tuple has no layout".to_owned())
                })?;
                let slot = create_stack_slot(self.builder, layout);
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.map_entry_at, &[map, index, output]);
                self.define(*result, MachineValue::Aggregate(output), *pair_type)
            }
            Inst::MapRemove { result, map, key } => {
                let map_ty = self.value_type(*map)?;
                let TypeKind::Map(key_ty, _) = self.program.types.kind(map_ty) else {
                    return Err(CodegenError::Internal(
                        "map.remove argument is not a map".to_owned(),
                    ));
                };
                let key_kind = map_key_kind(self.program, *key_ty)?;
                let map_value = self.scalar(*map)?;
                let descriptor = self.container_descriptor(map_ty)?;
                let key_word = self.scalar_as_i64(*key)?;
                let key_kind = self.builder.ins().iconst(types::I32, i64::from(key_kind));
                let call = self.builder.ins().call(
                    self.runtime_refs.map_remove,
                    &[map_value, descriptor, key_kind, key_word],
                );
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), map_ty)
            }
            Inst::MapGet { result, map, key } => {
                let map_ty = self.value_type(*map)?;
                let TypeKind::Map(key_ty, value_ty) = self.program.types.kind(map_ty) else {
                    return Err(CodegenError::Internal(
                        "map.get argument is not a map".to_owned(),
                    ));
                };
                let (key_ty, value_ty) = (*key_ty, *value_ty);
                let option_ty = self.program.types.option_type(value_ty).ok_or_else(|| {
                    CodegenError::Internal("map.get result type is not registered".to_owned())
                })?;
                let key_kind = map_key_kind(self.program, key_ty)?;
                let map_value = self.scalar(*map)?;
                let key_word = self.scalar_as_i64(*key)?;
                let key_underlying = distinct_underlying(self.program, key_ty).unwrap_or(key_ty);
                let key_is_managed = matches!(
                    self.program.types.kind(key_underlying),
                    TypeKind::String | TypeKind::Bytes
                );
                let call = if self.trusted_map_access && !key_is_managed {
                    let descriptor = self.container_descriptor(map_ty)?;
                    self.ensure_trusted_root(*map)?;
                    let trusted = self.runtime_refs.map_get_trusted.ok_or_else(|| {
                        CodegenError::Internal("trusted map get import is missing".to_owned())
                    })?;
                    self.builder
                        .ins()
                        .call(trusted, &[map_value, descriptor, key_word])
                } else {
                    let key_kind = self.builder.ins().iconst(types::I32, i64::from(key_kind));
                    self.builder
                        .ins()
                        .call(self.runtime_refs.map_get, &[map_value, key_kind, key_word])
                };
                let address = self.call_result(call)?;
                let value = self.option_from_address(option_ty, address)?;
                self.define(*result, MachineValue::Aggregate(value), option_ty)
            }
            Inst::MapContainsKey { result, map, key } => {
                let map_ty = self.value_type(*map)?;
                let TypeKind::Map(key_ty, _) = self.program.types.kind(map_ty) else {
                    return Err(CodegenError::Internal(
                        "map.contains_key argument is not a map".to_owned(),
                    ));
                };
                let key_kind = map_key_kind(self.program, *key_ty)?;
                let map = self.scalar(*map)?;
                let key_word = self.scalar_as_i64(*key)?;
                let key_kind = self.builder.ins().iconst(types::I32, i64::from(key_kind));
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.map_get, &[map, key_kind, key_word]);
                let address = self.call_result(call)?;
                let zero = self.builder.ins().iconst(types::I64, 0);
                let present = self.builder.ins().icmp(IntCC::NotEqual, address, zero);
                self.define(*result, MachineValue::Scalar(present), Type::Bool)
            }
            Inst::MapInsert {
                result,
                map,
                key,
                value,
            }
            | Inst::MapInsertUnique {
                result,
                map,
                key,
                value,
            } => {
                let map_ty = self.value_type(*map)?;
                let TypeKind::Map(key_ty, _) = self.program.types.kind(map_ty) else {
                    return Err(CodegenError::Internal(
                        "map.insert argument is not a map".to_owned(),
                    ));
                };
                let key_kind = map_key_kind(self.program, *key_ty)?;
                let descriptor = self.container_descriptor(map_ty)?;
                let map = self.scalar(*map)?;
                let key_word = self.scalar_as_i64(*key)?;
                let key_kind = self.builder.ins().iconst(types::I32, i64::from(key_kind));
                let element = self.value_address(*value)?;
                let target = if matches!(instruction, Inst::MapInsertUnique { .. }) {
                    self.runtime_refs.map_insert_unique
                } else {
                    self.runtime_refs.map_insert
                };
                let call = self
                    .builder
                    .ins()
                    .call(target, &[map, descriptor, key_kind, key_word, element]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), map_ty)
            }
            Inst::FsOpen { result, path } => {
                let path = self.scalar(*path)?;
                let slot = self.text_result_slot(Type::ReadFileResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.fs_open, &[path, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::ReadFileResult,
                )
            }
            Inst::FsRead {
                result,
                path,
                max_bytes,
            } => {
                let path = self.scalar(*path)?;
                let max_bytes = self.scalar(*max_bytes)?;
                let slot = self.text_result_slot(Type::BytesFsResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.fs_read, &[path, max_bytes, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::BytesFsResult)
            }
            Inst::FsReadChunk {
                result,
                file,
                max_bytes,
            } => {
                let file = self.scalar(*file)?;
                let max_bytes = self.scalar(*max_bytes)?;
                let slot = self.text_result_slot(Type::BytesFsResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.fs_read_chunk, &[file, max_bytes, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::BytesFsResult)
            }
            Inst::ResourceClose { result, resource } => {
                let resource_type = self.value_type(*resource)?;
                let resource = self.scalar(*resource)?;
                if matches!(
                    resource_type,
                    Type::SqliteConnection | Type::SqliteStatement | Type::SqliteTransaction
                ) {
                    let arg_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ));
                    let args = self.builder.ins().stack_addr(types::I64, arg_slot, 0);
                    self.builder
                        .ins()
                        .store(MemFlagsData::trusted(), resource, args, 0);
                    let output_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        16,
                        3,
                    ));
                    let output = self.builder.ins().stack_addr(types::I64, output_slot, 0);
                    let operation = if resource_type == Type::SqliteStatement {
                        scatto_abi::sqlite::SQLITE_OP_STATEMENT_CLOSE
                    } else if resource_type == Type::SqliteTransaction {
                        scatto_abi::sqlite::SQLITE_OP_TRANSACTION_ROLLBACK
                    } else {
                        scatto_abi::sqlite::SQLITE_OP_CLOSE
                    };
                    let op = self.builder.ins().iconst(types::I32, i64::from(operation));
                    let count = self.builder.ins().iconst(types::I64, 1);
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    let call = self.builder.ins().call(
                        self.runtime_refs.sqlite_call,
                        &[op, args, count, zero, zero, output],
                    );
                    let status = self.call_result(call)?;
                    let ok = self.builder.create_block();
                    let fail = self.builder.create_block();
                    let status_ok = self.builder.ins().icmp_imm_u(IntCC::Equal, status, 0);
                    self.builder.ins().brif(status_ok, ok, &[], fail, &[]);
                    self.builder.switch_to_block(ok);
                    let tag =
                        self.builder
                            .ins()
                            .load(types::I64, MemFlagsData::trusted(), output, 0);
                    let tag_ok = self.builder.ins().icmp_imm_u(IntCC::Equal, tag, 1);
                    let cleanup_ok = if matches!(
                        resource_type,
                        Type::SqliteConnection | Type::SqliteStatement | Type::SqliteTransaction
                    ) {
                        let error_payload =
                            self.builder
                                .ins()
                                .load(types::I64, MemFlagsData::trusted(), output, 8);
                        let tag_error = self.builder.ins().icmp_imm_u(IntCC::Equal, tag, 0);
                        let error_closed = self.builder.ins().icmp_imm_u(
                            IntCC::Equal,
                            error_payload,
                            i64::from(scatto_mir::DbErrorVariant::Closed.index()),
                        );
                        let error_is_closed = self.builder.ins().band(tag_error, error_closed);
                        let error_is_ignored = if resource_type == Type::SqliteTransaction {
                            // The adapter returns Sqlite only after confirming
                            // autocommit or retiring the parent connection.
                            let error_sqlite = self.builder.ins().icmp_imm_u(
                                IntCC::Equal,
                                error_payload,
                                i64::from(scatto_mir::DbErrorVariant::Sqlite.index()),
                            );
                            let error_acceptable =
                                self.builder.ins().bor(error_closed, error_sqlite);
                            self.builder.ins().band(tag_error, error_acceptable)
                        } else {
                            error_is_closed
                        };
                        self.builder.ins().bor(tag_ok, error_is_ignored)
                    } else {
                        tag_ok
                    };
                    let done = self.builder.create_block();
                    self.builder.ins().brif(cleanup_ok, done, &[], fail, &[]);
                    self.builder.switch_to_block(fail);
                    self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                    self.builder.switch_to_block(done);
                } else {
                    self.builder
                        .ins()
                        .call(self.runtime_refs.fs_close_read, &[resource]);
                }
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::FsWriteAtomic { result, path, data } => {
                let path = self.scalar(*path)?;
                let data = self.scalar(*data)?;
                let slot = self.text_result_slot(Type::UnitFsResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.fs_write_atomic, &[path, data, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::UnitFsResult)
            }
            Inst::EnvGet { result, name } => {
                let name = self.scalar(*name)?;
                let slot = self.text_result_slot(Type::EnvGetResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.env_get, &[name, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::EnvGetResult)
            }
            Inst::EnvArgs { result } => {
                let descriptor = self.container_descriptor(Type::StringArray)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.env_args, &[descriptor]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::StringArray)
            }
            Inst::PathNormalize { result, input } => {
                let input = self.scalar(*input)?;
                let slot = self.text_result_slot(Type::PathStringResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.path_normalize, &[input, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::PathStringResult,
                )
            }
            Inst::PathJoin {
                result,
                base,
                child,
            } => {
                let base = self.scalar(*base)?;
                let child = self.scalar(*child)?;
                let slot = self.text_result_slot(Type::PathStringResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.path_join, &[base, child, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::PathStringResult,
                )
            }
            Inst::PathParent { result, input }
            | Inst::PathFileName { result, input }
            | Inst::PathExtension { result, input }
            | Inst::PathStem { result, input } => {
                let input = self.scalar(*input)?;
                let slot = self.text_result_slot(Type::PathOptionStringResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                let runtime = match instruction {
                    Inst::PathParent { .. } => self.runtime_refs.path_parent,
                    Inst::PathFileName { .. } => self.runtime_refs.path_file_name,
                    Inst::PathExtension { .. } => self.runtime_refs.path_extension,
                    Inst::PathStem { .. } => self.runtime_refs.path_stem,
                    _ => unreachable!("path decomposition instruction is restricted"),
                };
                self.builder.ins().call(runtime, &[input, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::PathOptionStringResult,
                )
            }
            Inst::PathIsAbsolute { result, input } => {
                let input = self.scalar(*input)?;
                let slot = self.text_result_slot(Type::PathBoolResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.path_is_absolute, &[input, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::PathBoolResult,
                )
            }
            Inst::RandomSecureBytes { result, length } => {
                let length = self.scalar(*length)?;
                let slot = self.text_result_slot(Type::BytesRandomResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.random_secure_bytes, &[length, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::BytesRandomResult,
                )
            }
            Inst::JsonParse { result, input } => {
                let input = self.scalar(*input)?;
                let slot = self.text_result_slot(Type::JsonValueResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_parse, &[input, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::JsonValueResult,
                )
            }
            Inst::JsonDecode {
                result,
                input,
                target,
                result_type,
                profile,
            } => {
                if self.value_type(*input)? != Type::String {
                    return Err(CodegenError::Internal(
                        "json.decode input changed from String after MIR verification".to_owned(),
                    ));
                }
                let expected_result_type = self
                    .program
                    .types
                    .result_type(*target, Type::JsonError)
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "json.decode target has no Result<T, JsonError> type".to_owned(),
                        )
                    })?;
                if expected_result_type != *result_type {
                    return Err(CodegenError::Internal(
                        "json.decode result type changed after MIR verification".to_owned(),
                    ));
                }
                let input = self.scalar(*input)?;
                let descriptor = self
                    .json_descriptor_globals
                    .get(target)
                    .copied()
                    .ok_or_else(|| {
                        CodegenError::Internal(format!(
                            "JSON decode target `{}` has no descriptor",
                            self.program.types.name(*target)
                        ))
                    })?;
                let descriptor = self.builder.ins().symbol_value(types::I64, descriptor);
                let slot = self.text_result_slot(*result_type)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                match profile {
                    JsonDecodeProfile::Scatto => {
                        self.builder
                            .ins()
                            .call(self.runtime_refs.json_decode, &[input, descriptor, output]);
                    }
                    JsonDecodeProfile::ServiceRequest | JsonDecodeProfile::ServiceResponse => {
                        let response = self.builder.ins().iconst(
                            types::I32,
                            if matches!(profile, JsonDecodeProfile::ServiceResponse) {
                                i64::from(scatto_abi::json_service::DECODE_RESPONSE)
                            } else {
                                i64::from(scatto_abi::json_service::DECODE_REQUEST)
                            },
                        );
                        self.builder.ins().call(
                            self.runtime_refs.json_decode_service,
                            &[input, descriptor, output, response],
                        );
                    }
                }
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), *result_type)
            }
            Inst::JsonEncode {
                result,
                input,
                target,
                profile,
            } => {
                if self.value_type(*input)? != *target {
                    return Err(CodegenError::Internal(
                        "json.encode target changed from the input type after MIR verification"
                            .to_owned(),
                    ));
                }
                let input_layout = self.layouts.layout(*target).ok_or_else(|| {
                    CodegenError::Internal("json.encode target has no native layout".to_owned())
                })?;
                let input = if input_layout.size() == 0 {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    self.value_address(*input)?
                };
                let descriptor = self
                    .json_descriptor_globals
                    .get(target)
                    .copied()
                    .ok_or_else(|| {
                        CodegenError::Internal(format!(
                            "JSON encode target `{}` has no descriptor",
                            self.program.types.name(*target)
                        ))
                    })?;
                let descriptor = self.builder.ins().symbol_value(types::I64, descriptor);
                let slot = self.text_result_slot(Type::StringJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                let encode = match profile {
                    JsonEncodeProfile::Scatto => self.runtime_refs.json_encode,
                    JsonEncodeProfile::ServiceContract => self.runtime_refs.json_encode_service,
                };
                self.builder
                    .ins()
                    .call(encode, &[input, descriptor, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringJsonResult,
                )
            }
            Inst::JsonBuild {
                result,
                operation,
                arguments,
            } => {
                let expected = operation.argument_types();
                if arguments.len() != expected.len() {
                    return Err(CodegenError::Internal(format!(
                        "json build operation {operation:?} expects {} verified argument(s), found {}",
                        expected.len(),
                        arguments.len()
                    )));
                }
                if expected.len() > 3 {
                    return Err(CodegenError::Internal(
                        "json build operation exceeds the runtime ABI argument capacity".to_owned(),
                    ));
                }

                // The runtime ABI has three argument words followed by the
                // aggregate result pointer. Zero unused words to keep every
                // operation on the same fixed signature.
                let zero = self.builder.ins().iconst(types::I64, 0);
                let mut words = [zero; 3];
                for (index, (argument, expected_type)) in
                    arguments.iter().zip(expected.iter()).enumerate()
                {
                    let actual_type = self.value_type(*argument)?;
                    if actual_type != *expected_type {
                        return Err(CodegenError::Internal(format!(
                            "json build operation {operation:?} argument type changed after MIR verification: expected {expected_type:?}, found {actual_type:?}"
                        )));
                    }
                    words[index] = if *expected_type == Type::JsonValue {
                        self.aggregate_address(*argument)?
                    } else {
                        let scalar = self.scalar(*argument)?;
                        let scalar_type =
                            machine_type(self.program, *expected_type).ok_or_else(|| {
                                CodegenError::Internal(
                                    "json build scalar argument has no machine type".to_owned(),
                                )
                            })?;
                        if scalar_type == types::F64 {
                            self.builder
                                .ins()
                                .bitcast(types::I64, MemFlagsData::new(), scalar)
                        } else if scalar_type == types::I64 {
                            scalar
                        } else {
                            self.builder.ins().uextend(types::I64, scalar)
                        }
                    };
                }

                let operation = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(operation.as_u32()));
                let slot = self.text_result_slot(Type::JsonValueResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(
                    self.runtime_refs.json_build,
                    &[operation, words[0], words[1], words[2], output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::JsonValueResult,
                )
            }
            Inst::JsonStringify { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::StringJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_stringify, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringJsonResult,
                )
            }
            Inst::CompressCall {
                result,
                operation,
                input,
                max_output,
            } => {
                if self.value_type(*input)? != Type::Bytes
                    || self.value_type(*max_output)? != Type::Int
                {
                    return Err(CodegenError::Internal(
                        "std.compress argument types changed after MIR verification".to_owned(),
                    ));
                }
                let operation = self.builder.ins().iconst(types::I32, i64::from(*operation));
                let input = self.scalar(*input)?;
                let max_output = self.scalar(*max_output)?;
                let slot = self.text_result_slot(Type::BytesCompressResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(
                    self.runtime_refs.compress_call,
                    &[operation, input, max_output, output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::BytesCompressResult,
                )
            }
            Inst::JsonField {
                result,
                value,
                name,
            } => {
                let value = self.aggregate_address(*value)?;
                let name = self.scalar(*name)?;
                let slot = self.text_result_slot(Type::JsonValueResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_field, &[value, name, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::JsonValueResult,
                )
            }
            Inst::JsonArrayLen { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::IntJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_array_len, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::IntJsonResult)
            }
            Inst::JsonObjectLen { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::IntJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_object_len, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::IntJsonResult)
            }
            Inst::JsonObjectKeys { result, value } => {
                let value = self.aggregate_address(*value)?;
                let descriptor = self.container_descriptor(Type::StringArray)?;
                let slot = self.text_result_slot(Type::StringArrayJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(
                    self.runtime_refs.json_object_keys,
                    &[value, descriptor, output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringArrayJsonResult,
                )
            }
            Inst::JsonHasField {
                result,
                value,
                name,
            } => {
                let value = self.aggregate_address(*value)?;
                let name = self.scalar(*name)?;
                let slot = self.text_result_slot(Type::BoolJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_has_field, &[value, name, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::BoolJsonResult,
                )
            }
            Inst::JsonArrayGet {
                result,
                value,
                index,
            } => {
                let value = self.aggregate_address(*value)?;
                let index = self.value_address(*index)?;
                let slot = self.text_result_slot(Type::JsonValueResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_array_get, &[value, index, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::JsonValueResult,
                )
            }
            Inst::JsonAsString { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::StringJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_as_string, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::StringJsonResult,
                )
            }
            Inst::JsonAsInt { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::IntJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_as_int, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::IntJsonResult)
            }
            Inst::JsonAsBool { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::BoolJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_as_bool, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::BoolJsonResult,
                )
            }
            Inst::JsonAsFloat { result, value } => {
                let value = self.aggregate_address(*value)?;
                let slot = self.text_result_slot(Type::FloatJsonResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.json_as_float, &[value, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::FloatJsonResult,
                )
            }
            Inst::JsonIsNull { result, value } => {
                let value = self.aggregate_address(*value)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.json_is_null, &[value]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Bool)
            }
            Inst::TomlParse { result, input } => {
                let input = self.scalar(*input)?;
                let slot = self.text_result_slot(Type::TomlDocumentResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.toml_parse, &[input, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::TomlDocumentResult,
                )
            }
            Inst::TomlGetString {
                result,
                document,
                path,
            } => self.emit_toml_get(
                *result,
                Type::TomlStringResult,
                *document,
                *path,
                scatto_abi::TOML_GET_STRING,
            ),
            Inst::TomlGetInt {
                result,
                document,
                path,
            } => self.emit_toml_get(
                *result,
                Type::TomlIntResult,
                *document,
                *path,
                scatto_abi::TOML_GET_INT,
            ),
            Inst::TomlGetBool {
                result,
                document,
                path,
            } => self.emit_toml_get(
                *result,
                Type::TomlBoolResult,
                *document,
                *path,
                scatto_abi::TOML_GET_BOOL,
            ),
            Inst::TomlApplySchema {
                result,
                document,
                schema,
            } => {
                let document = self.scalar(*document)?;
                let schema = self.scalar(*schema)?;
                let slot = self.text_result_slot(Type::TomlSchemaResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(
                    self.runtime_refs.toml_apply_schema,
                    &[document, schema, output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::TomlSchemaResult,
                )
            }
            Inst::RegexCompile { result, source } => self.emit_regex_result(
                *result,
                Type::RegexPatternResult,
                self.runtime_refs.regex_compile,
                &[*source],
            ),
            Inst::RegexIsMatch {
                result,
                pattern,
                input,
            } => self.emit_regex_result(
                *result,
                Type::RegexBoolResult,
                self.runtime_refs.regex_is_match,
                &[*pattern, *input],
            ),
            Inst::RegexFind {
                result,
                pattern,
                input,
            } => self.emit_regex_result(
                *result,
                Type::RegexFindResult,
                self.runtime_refs.regex_find,
                &[*pattern, *input],
            ),
            Inst::RegexReplaceAll {
                result,
                pattern,
                input,
                replacement,
            } => self.emit_regex_result(
                *result,
                Type::RegexStringResult,
                self.runtime_refs.regex_replace_all,
                &[*pattern, *input, *replacement],
            ),
            Inst::HtmlParse { result, input } => {
                let input = self.scalar(*input)?;
                let slot = self.text_result_slot(Type::HtmlDocumentResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.html_parse, &[input, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::HtmlDocumentResult,
                )
            }
            Inst::HtmlSelect {
                result,
                document,
                selector,
            } => {
                let document = self.scalar(*document)?;
                let selector = self.scalar(*selector)?;
                let descriptor = self.container_descriptor(Type::HtmlNodeArray)?;
                let slot = self.text_result_slot(Type::HtmlNodeArrayResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder.ins().call(
                    self.runtime_refs.html_select,
                    &[document, selector, descriptor, output],
                );
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::HtmlNodeArrayResult,
                )
            }
            Inst::HtmlText { result, node } => {
                let node = self.scalar(*node)?;
                let slot = self.text_result_slot(Type::HtmlStringResult)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.html_text, &[node, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(
                    *result,
                    MachineValue::Aggregate(value),
                    Type::HtmlStringResult,
                )
            }
            Inst::HtmlAttribute { result, node, name } => {
                let node = self.scalar(*node)?;
                let name = self.scalar(*name)?;
                let slot = self.text_result_slot(Type::OptionString)?;
                let output = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.builder
                    .ins()
                    .call(self.runtime_refs.html_attribute, &[node, name, output]);
                let value = self.builder.ins().stack_addr(types::I64, slot, 0);
                self.define(*result, MachineValue::Aggregate(value), Type::OptionString)
            }
            Inst::TimeMonotonicMs { result } => {
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.time_monotonic_ms, &[]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::TimeSleep {
                result,
                delay,
                payload,
            } => {
                let delay = self.scalar(*delay)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.time_sleep, &[delay]);
                let handle = self.call_result(call)?;
                let task_type = self.program.types.task_type(*payload).ok_or_else(|| {
                    CodegenError::Internal("time.sleep Task type is missing".to_owned())
                })?;
                self.define(*result, MachineValue::Scalar(handle), task_type)
            }
            Inst::TimeUnixMs { result } => {
                let call = self.builder.ins().call(self.runtime_refs.time_unix_ms, &[]);
                let value = self.call_result(call)?;
                self.define(*result, MachineValue::Scalar(value), Type::Int)
            }
            Inst::TestAssertEqInt {
                result,
                expected,
                actual,
            } => {
                let expected = self.scalar(*expected)?;
                let actual = self.scalar(*actual)?;
                self.builder
                    .ins()
                    .call(self.runtime_refs.test_assert_eq, &[expected, actual]);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
            Inst::TestAssertBool { result, condition } => {
                let condition = self.scalar(*condition)?;
                self.builder
                    .ins()
                    .call(self.runtime_refs.test_assert_bool, &[condition]);
                self.define(*result, MachineValue::Unit, Type::Unit)
            }
        }
    }

    fn emit_terminator(&mut self, terminator: &Terminator) -> Result<(), CodegenError> {
        match terminator {
            Terminator::Goto(target) => {
                let target = map_block(*target, self.blocks)?;
                self.builder.ins().jump(target, &[]);
            }
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let condition = self.scalar(*condition)?;
                let then_block = map_block(*then_block, self.blocks)?;
                let else_block = map_block(*else_block, self.blocks)?;
                self.builder
                    .ins()
                    .brif(condition, then_block, &[], else_block, &[]);
            }
            Terminator::SwitchTag {
                value,
                cases,
                default,
            } => {
                let tag = if matches!(
                    self.program.types.kind(self.value_type(*value)?),
                    TypeKind::Opaque(
                        OpaqueKind::HttpError | OpaqueKind::HttpMethod | OpaqueKind::DbError
                    )
                ) {
                    let raw = self.scalar(*value)?;
                    self.builder.ins().ireduce(types::I32, raw)
                } else {
                    let base = self.aggregate_address(*value)?;
                    self.builder
                        .ins()
                        .load(types::I32, MemFlagsData::trusted(), base, 0)
                };
                let default = map_block(*default, self.blocks)?;
                if cases.is_empty() {
                    self.builder.ins().jump(default, &[]);
                } else {
                    for (index, (case_tag, target)) in cases.iter().enumerate() {
                        let target = map_block(*target, self.blocks)?;
                        let case_value =
                            self.builder.ins().iconst(types::I32, i64::from(*case_tag));
                        let matches = self.builder.ins().icmp(IntCC::Equal, tag, case_value);
                        if index + 1 == cases.len() {
                            self.builder.ins().brif(matches, target, &[], default, &[]);
                        } else {
                            let next = self.builder.create_block();
                            self.builder.ins().brif(matches, target, &[], next, &[]);
                            self.builder.switch_to_block(next);
                        }
                    }
                }
            }
            Terminator::Checkpoint { next, cleanup } => {
                let current_block = self.current_block.ok_or_else(|| {
                    CodegenError::Internal("checkpoint has no current block".to_owned())
                })?;
                let resume_state = self
                    .async_context
                    .as_ref()
                    .and_then(|context| context.resume_states.get(&current_block).copied())
                    .ok_or_else(|| {
                        CodegenError::Internal("checkpoint block has no resume state".to_owned())
                    })?;
                let next = map_block(*next, self.blocks)?;
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.task_checkpoint, &[]);
                let status = self.call_result(call)?;
                let yield_block = self.builder.create_block();
                let after_yield = self.builder.create_block();
                let cancelled_block = self.builder.create_block();
                let yield_result = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(scatto_abi::TASK_CHECKPOINT_YIELD));
                let should_yield = self.builder.ins().icmp(IntCC::Equal, status, yield_result);
                self.builder
                    .ins()
                    .brif(should_yield, yield_block, &[], after_yield, &[]);

                self.builder.switch_to_block(after_yield);
                let cancelled_result = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(scatto_abi::TASK_CHECKPOINT_CANCELLED));
                let should_cancel = self
                    .builder
                    .ins()
                    .icmp(IntCC::Equal, status, cancelled_result);
                self.builder
                    .ins()
                    .brif(should_cancel, cancelled_block, &[], next, &[]);

                self.builder.switch_to_block(yield_block);
                self.store_async_state(resume_state)?;
                self.store_async_resume_reason(scatto_abi::TASK_RESUME_REASON_BUDGET)?;
                let yielded = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(scatto_abi::TASK_STATUS_YIELD));
                self.emit_poll_return(yielded)?;

                self.builder.switch_to_block(cancelled_block);
                self.emit_checkpoint_cleanup(cleanup)?;
                self.store_async_state(scatto_abi::TASK_RESUME_DONE)?;
                self.store_async_resume_reason(scatto_abi::TASK_RESUME_REASON_CANCEL)?;
                let cancelled = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(scatto_abi::TASK_STATUS_CANCELLED));
                self.emit_poll_return(cancelled)?;
            }
            Terminator::Return(value) => {
                if self.async_context.is_some() {
                    return self.emit_async_return(*value);
                }
                let return_type = self.function.signature.return_type;
                if return_type == Type::Unit {
                    self.pop_root_frame();
                    self.builder.ins().return_(&[]);
                } else if is_aggregate_type(self.program, return_type) {
                    let value = value.ok_or_else(|| {
                        CodegenError::Internal("aggregate return has no value".to_owned())
                    })?;
                    let return_slot = self.return_slot.ok_or_else(|| {
                        CodegenError::Internal(
                            "aggregate return has no hidden result slot".to_owned(),
                        )
                    })?;
                    let destination =
                        self.builder
                            .ins()
                            .stack_load(types::I64, types::I64, return_slot, 0);
                    let source = self.aggregate_address(value)?;
                    let size = usize_to_i64(
                        self.layouts
                            .layout(return_type)
                            .ok_or_else(|| {
                                CodegenError::Internal("aggregate return has no layout".to_owned())
                            })?
                            .size(),
                    )?;
                    let size = self.builder.ins().iconst(types::I64, size);
                    self.builder
                        .ins()
                        .call(self.runtime_refs.copy_bytes, &[destination, source, size]);
                    self.pop_root_frame();
                    self.builder.ins().return_(&[]);
                } else {
                    let value = value.ok_or_else(|| {
                        CodegenError::Internal("non-Unit return has no value".to_owned())
                    })?;
                    let value = self.scalar(value)?;
                    self.pop_root_frame();
                    self.builder.ins().return_(&[value]);
                }
            }
            Terminator::Trap(code) => {
                let code = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(code.abi_code()));
                self.builder.ins().call(self.runtime_refs.trap, &[code]);
                self.builder.ins().trap(ClifTrapCode::unwrap_user(1));
            }
        }
        Ok(())
    }

    fn emit_async_return(&mut self, value: Option<ValueId>) -> Result<(), CodegenError> {
        let return_type = self.function.signature.return_type;
        if return_type != Type::Unit {
            let value = value.ok_or_else(|| {
                CodegenError::Internal("non-Unit async return has no value".to_owned())
            })?;
            let result_offset = self
                .async_context
                .as_ref()
                .map(|context| context.frame.result_offset)
                .ok_or_else(|| {
                    CodegenError::Internal("async return requested outside a poll".to_owned())
                })?;
            let address = self.async_address(result_offset);
            if is_aggregate_type(self.program, return_type) {
                let source = self.aggregate_address(value)?;
                self.copy_bytes_to_address(address, source, return_type)?;
            } else {
                let value = self.scalar(value)?;
                if machine_type(self.program, return_type).is_none() {
                    return Err(CodegenError::Internal(
                        "async return type has no machine type".to_owned(),
                    ));
                }
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), value, address, 0);
            }
        }
        self.store_async_state(scatto_abi::TASK_RESUME_DONE)?;
        let ready = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(scatto_abi::TASK_STATUS_READY));
        self.emit_poll_return(ready)
    }

    fn emit_checkpoint_cleanup(&mut self, locals: &[LocalId]) -> Result<(), CodegenError> {
        for local in locals {
            let target = find_local(self.function, *local)?;
            if !self.program.types.is_direct_resource(target.ty) {
                return Err(CodegenError::Internal(format!(
                    "checkpoint cleanup local {} is not a resource",
                    local.as_u32()
                )));
            }
            let offset = self.async_local_offset(*local)?;
            let address = self.async_address(offset);
            let machine_type = machine_type(self.program, target.ty).ok_or_else(|| {
                CodegenError::Internal(format!(
                    "checkpoint cleanup local {} has no machine type",
                    local.as_u32()
                ))
            })?;
            let resource =
                self.builder
                    .ins()
                    .load(machine_type, MemFlagsData::trusted(), address, 0);
            if target.ty == Type::HttpSession {
                let adapter_close = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_session_close);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_session_close,
                    &[resource, adapter_close],
                );
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder.ins().brif(success, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);
            } else if target.ty == Type::ReadFile {
                self.builder
                    .ins()
                    .call(self.runtime_refs.fs_close_read, &[resource]);
            } else if target.ty == Type::ResponseStream {
                let adapter_close = self
                    .builder
                    .ins()
                    .func_addr(types::I64, self.runtime_refs.http_adapter_stream_close);
                let call = self.builder.ins().call(
                    self.runtime_refs.http_stream_close,
                    &[resource, adapter_close],
                );
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let zero = self.builder.ins().iconst(types::I32, 0);
                let success = self.builder.ins().icmp(IntCC::Equal, status, zero);
                self.builder.ins().brif(success, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);
            } else if matches!(
                target.ty,
                Type::SqliteConnection | Type::SqliteStatement | Type::SqliteTransaction
            ) {
                let arg_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = self.builder.ins().stack_addr(types::I64, arg_slot, 0);
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), resource, args, 0);
                let output_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    16,
                    3,
                ));
                let output = self.builder.ins().stack_addr(types::I64, output_slot, 0);
                let operation = if target.ty == Type::SqliteStatement {
                    scatto_abi::sqlite::SQLITE_OP_STATEMENT_CLOSE
                } else if target.ty == Type::SqliteTransaction {
                    scatto_abi::sqlite::SQLITE_OP_TRANSACTION_ROLLBACK
                } else {
                    scatto_abi::sqlite::SQLITE_OP_CLOSE
                };
                let op = self.builder.ins().iconst(types::I32, i64::from(operation));
                let count = self.builder.ins().iconst(types::I64, 1);
                let zero = self.builder.ins().iconst(types::I64, 0);
                let call = self.builder.ins().call(
                    self.runtime_refs.sqlite_call,
                    &[op, args, count, zero, zero, output],
                );
                let status = self.call_result(call)?;
                let ok = self.builder.create_block();
                let fail = self.builder.create_block();
                let status_ok = self.builder.ins().icmp_imm_u(IntCC::Equal, status, 0);
                self.builder.ins().brif(status_ok, ok, &[], fail, &[]);
                self.builder.switch_to_block(fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(ok);

                let tag = self
                    .builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), output, 0);
                let payload =
                    self.builder
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), output, 8);
                let tag_ok = self.builder.ins().icmp_imm_u(IntCC::Equal, tag, 1);
                let tag_error = self.builder.ins().icmp_imm_u(IntCC::Equal, tag, 0);
                let error_closed = self.builder.ins().icmp_imm_u(
                    IntCC::Equal,
                    payload,
                    i64::from(scatto_mir::DbErrorVariant::Closed.index()),
                );
                let mut cleanup_ok = self.builder.ins().band(tag_error, error_closed);
                if target.ty == Type::SqliteTransaction {
                    let error_sqlite = self.builder.ins().icmp_imm_u(
                        IntCC::Equal,
                        payload,
                        i64::from(scatto_mir::DbErrorVariant::Sqlite.index()),
                    );
                    let acceptable_error = self.builder.ins().bor(error_closed, error_sqlite);
                    cleanup_ok = self.builder.ins().band(tag_error, acceptable_error);
                }
                let cleanup_ok = self.builder.ins().bor(tag_ok, cleanup_ok);
                let done = self.builder.create_block();
                let cleanup_fail = self.builder.create_block();
                self.builder
                    .ins()
                    .brif(cleanup_ok, done, &[], cleanup_fail, &[]);
                self.builder.switch_to_block(cleanup_fail);
                self.emit_unconditional_trap(TrapCode::InternalUnreachable);
                self.builder.switch_to_block(done);
            } else {
                return Err(CodegenError::Internal(format!(
                    "async checkpoint cleanup local {} has no per-kind close path",
                    local.as_u32(),
                )));
            }
        }
        Ok(())
    }

    fn emit_async_await(
        &mut self,
        result: ValueId,
        task: ValueId,
        destination: LocalId,
    ) -> Result<(), CodegenError> {
        let task_ty = self.value_type(task)?;
        let payload = self
            .program
            .types
            .task_payload(task_ty)
            .ok_or_else(|| CodegenError::Internal("await operand is not a Task".to_owned()))?;
        let payload_layout = self
            .layouts
            .layout(payload)
            .ok_or_else(|| CodegenError::Internal("task result has no layout".to_owned()))?;
        let destination_offset = self.async_local_offset(destination)?;
        let resume_state = self
            .current_block
            .and_then(|block| {
                self.async_context
                    .as_ref()
                    .and_then(|context| context.resume_states.get(&block).copied())
            })
            .ok_or_else(|| {
                CodegenError::Internal("await instruction has no resume state".to_owned())
            })?;
        let task = self.scalar(task)?;
        let offset = self
            .builder
            .ins()
            .iconst(types::I64, usize_to_i64(destination_offset)?);
        let size = self
            .builder
            .ins()
            .iconst(types::I64, usize_to_i64(payload_layout.size())?);
        let call = self
            .builder
            .ins()
            .call(self.runtime_refs.task_await_into, &[task, offset, size]);
        let status = self.call_result(call)?;
        let ready_block = self.builder.create_block();
        let pending_block = self.builder.create_block();
        let fail_block = self.builder.create_block();
        let zero = self.builder.ins().iconst(types::I32, 0);
        let is_ready = self.builder.ins().icmp(IntCC::Equal, status, zero);
        let not_ready = self.builder.create_block();
        self.builder
            .ins()
            .brif(is_ready, ready_block, &[], not_ready, &[]);
        self.builder.switch_to_block(not_ready);
        let pending = self.builder.ins().iconst(types::I32, 1);
        let is_pending = self.builder.ins().icmp(IntCC::Equal, status, pending);
        self.builder
            .ins()
            .brif(is_pending, pending_block, &[], fail_block, &[]);

        self.builder.switch_to_block(pending_block);
        self.store_async_state(resume_state)?;
        self.store_async_resume_reason(scatto_abi::TASK_RESUME_REASON_AWAIT)?;
        let pending = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(scatto_abi::TASK_STATUS_PENDING));
        self.emit_poll_return(pending)?;

        self.builder.switch_to_block(fail_block);
        let failure = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(scatto_abi::TASK_STATUS_FAILURE));
        self.emit_poll_return(failure)?;

        self.builder.switch_to_block(ready_block);
        let address = self.async_address(destination_offset);
        let value = if payload == Type::Unit {
            MachineValue::Unit
        } else if is_aggregate_type(self.program, payload) {
            MachineValue::Aggregate(address)
        } else {
            MachineValue::Scalar(self.builder.ins().load(
                machine_type(self.program, payload).ok_or_else(|| {
                    CodegenError::Internal("task result has no machine type".to_owned())
                })?,
                MemFlagsData::trusted(),
                address,
                0,
            ))
        };
        self.define(result, value, payload)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_task_combinator(
        &mut self,
        result: ValueId,
        combinator: scatto_mir::TaskCombinator,
        destination: LocalId,
        first: ValueId,
        second: Option<ValueId>,
        first_output: LocalId,
        second_output: Option<LocalId>,
        error_output: Option<LocalId>,
    ) -> Result<(), CodegenError> {
        if self.async_context.is_none() {
            return Err(CodegenError::Internal(
                "task combinator emitted outside an async poll".to_owned(),
            ));
        }
        let result_ty = find_local(self.function, destination)?.ty;
        let result_layout = self.layouts.layout(result_ty).ok_or_else(|| {
            CodegenError::Internal("task combinator result has no layout".to_owned())
        })?;
        let destination_offset = self.async_local_offset(destination)?;
        let first_output_ty = find_local(self.function, first_output)?.ty;
        let first_output_layout = self.layouts.layout(first_output_ty).ok_or_else(|| {
            CodegenError::Internal("task combinator first output has no layout".to_owned())
        })?;
        let first_output_offset = self.async_local_offset(first_output)?;
        let second_output_info = second_output
            .map(|local| {
                let ty = find_local(self.function, local)?.ty;
                let layout = self.layouts.layout(ty).ok_or_else(|| {
                    CodegenError::Internal("task combinator second output has no layout".to_owned())
                })?;
                Ok::<_, CodegenError>((self.async_local_offset(local)?, layout.size()))
            })
            .transpose()?;
        let error_output_info = error_output
            .map(|local| {
                let ty = find_local(self.function, local)?.ty;
                let layout = self.layouts.layout(ty).ok_or_else(|| {
                    CodegenError::Internal("task combinator error output has no layout".to_owned())
                })?;
                Ok::<_, CodegenError>((self.async_local_offset(local)?, layout.size()))
            })
            .transpose()?;

        let TypeKind::Result(outer_ok, _) = self.program.types.kind(result_ty) else {
            return Err(CodegenError::Internal(
                "task combinator result is not a Result".to_owned(),
            ));
        };
        let outer_payload_offset = self.layouts.payload_offset(result_ty).ok_or_else(|| {
            CodegenError::Internal("task combinator result payload offset is missing".to_owned())
        })?;
        let mut inner_payload_offset = 0usize;
        let mut first_field_offset = 0usize;
        let first_field_size;
        let mut second_field_offset = 0usize;
        let mut second_field_size = 0usize;
        let mut first_ok_offset = 0usize;
        let mut first_ok_size = 0usize;
        let mut first_err_offset = 0usize;
        let mut first_err_size = 0usize;
        let mut second_ok_offset = 0usize;
        let mut second_ok_size = 0usize;
        let mut second_err_offset = 0usize;
        let mut second_err_size = 0usize;

        match combinator {
            scatto_mir::TaskCombinator::Join2 => {
                let fields = self.layouts.fields(*outer_ok).ok_or_else(|| {
                    CodegenError::Internal("task combinator join result is not a tuple".to_owned())
                })?;
                if fields.len() != 2 {
                    return Err(CodegenError::Internal(
                        "task combinator join result arity changed".to_owned(),
                    ));
                }
                first_field_offset = self.layouts.field_offset(*outer_ok, 0).ok_or_else(|| {
                    CodegenError::Internal("task combinator first field is missing".to_owned())
                })?;
                second_field_offset = self.layouts.field_offset(*outer_ok, 1).ok_or_else(|| {
                    CodegenError::Internal("task combinator second field is missing".to_owned())
                })?;
                first_field_size = self
                    .layouts
                    .layout(fields[0])
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "task combinator first field has no layout".to_owned(),
                        )
                    })?
                    .size();
                second_field_size = self
                    .layouts
                    .layout(fields[1])
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "task combinator second field has no layout".to_owned(),
                        )
                    })?
                    .size();
            }
            scatto_mir::TaskCombinator::TryJoin2 => {
                let TypeKind::Result(inner_ok, _) = self.program.types.kind(*outer_ok) else {
                    return Err(CodegenError::Internal(
                        "try_join2 outer payload is not a Result".to_owned(),
                    ));
                };
                inner_payload_offset = self.layouts.payload_offset(*outer_ok).ok_or_else(|| {
                    CodegenError::Internal("try_join2 inner payload offset is missing".to_owned())
                })?;
                let fields = self.layouts.fields(*inner_ok).ok_or_else(|| {
                    CodegenError::Internal("try_join2 inner payload is not a tuple".to_owned())
                })?;
                if fields.len() != 2 {
                    return Err(CodegenError::Internal(
                        "try_join2 tuple arity changed".to_owned(),
                    ));
                }
                first_field_offset = self.layouts.field_offset(*inner_ok, 0).ok_or_else(|| {
                    CodegenError::Internal("try_join2 first field is missing".to_owned())
                })?;
                second_field_offset = self.layouts.field_offset(*inner_ok, 1).ok_or_else(|| {
                    CodegenError::Internal("try_join2 second field is missing".to_owned())
                })?;
                first_field_size = self
                    .layouts
                    .layout(fields[0])
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 first field has no layout".to_owned())
                    })?
                    .size();
                second_field_size = self
                    .layouts
                    .layout(fields[1])
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 second field has no layout".to_owned())
                    })?
                    .size();
                first_ok_offset = self
                    .layouts
                    .variant_field_offset(first_output_ty, 1, 0)
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 first ok offset is missing".to_owned())
                    })?;
                first_err_offset = self
                    .layouts
                    .variant_field_offset(first_output_ty, 0, 0)
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 first error offset is missing".to_owned())
                    })?;
                let first_output_fields =
                    self.layouts.variants(first_output_ty).ok_or_else(|| {
                        CodegenError::Internal("try_join2 first result has no variants".to_owned())
                    })?;
                first_ok_size = self
                    .layouts
                    .layout(first_output_fields[1][0])
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 first ok has no layout".to_owned())
                    })?
                    .size();
                first_err_size = self
                    .layouts
                    .layout(first_output_fields[0][0])
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 first error has no layout".to_owned())
                    })?
                    .size();
                let second_output_ty = second_output
                    .map(|local| find_local(self.function, local).map(|local| local.ty))
                    .transpose()?
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 has no second output type".to_owned())
                    })?;
                second_ok_offset = self
                    .layouts
                    .variant_field_offset(second_output_ty, 1, 0)
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 second ok offset is missing".to_owned())
                    })?;
                second_err_offset = self
                    .layouts
                    .variant_field_offset(second_output_ty, 0, 0)
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "try_join2 second error offset is missing".to_owned(),
                        )
                    })?;
                let second_output_fields =
                    self.layouts.variants(second_output_ty).ok_or_else(|| {
                        CodegenError::Internal("try_join2 second result has no variants".to_owned())
                    })?;
                second_ok_size = self
                    .layouts
                    .layout(second_output_fields[1][0])
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 second ok has no layout".to_owned())
                    })?
                    .size();
                second_err_size = self
                    .layouts
                    .layout(second_output_fields[0][0])
                    .ok_or_else(|| {
                        CodegenError::Internal("try_join2 second error has no layout".to_owned())
                    })?
                    .size();
            }
            scatto_mir::TaskCombinator::Timeout => {
                first_field_size = self
                    .layouts
                    .layout(*outer_ok)
                    .ok_or_else(|| {
                        CodegenError::Internal("timeout result payload has no layout".to_owned())
                    })?
                    .size();
            }
        }

        let spec_layout = Layout::new(std::mem::size_of::<scatto_abi::TaskJoinSpec>(), 8);
        let spec_slot = create_stack_slot(self.builder, spec_layout);
        let spec_base = self.builder.ins().stack_addr(types::I64, spec_slot, 0);
        let mode = match combinator {
            scatto_mir::TaskCombinator::Join2 => scatto_abi::TASK_JOIN_MODE_JOIN2,
            scatto_mir::TaskCombinator::TryJoin2 => scatto_abi::TASK_JOIN_MODE_TRY_JOIN2,
            scatto_mir::TaskCombinator::Timeout => scatto_abi::TASK_JOIN_MODE_TIMEOUT,
        };
        let timeout_ms = if combinator == scatto_mir::TaskCombinator::Timeout {
            self.scalar(second.ok_or_else(|| {
                CodegenError::Internal("timeout combinator has no timeout value".to_owned())
            })?)?
        } else {
            self.builder.ins().iconst(types::I64, 0)
        };
        let mut store = |field: usize, value: u64| -> Result<(), CodegenError> {
            let value = i64::try_from(value).map_err(|_| {
                CodegenError::Internal("task join spec value exceeds i64".to_owned())
            })?;
            let value = self.builder.ins().iconst(types::I64, value);
            self.builder
                .ins()
                .store(MemFlagsData::trusted(), value, spec_base, field as i32);
            Ok(())
        };
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, magic),
            scatto_abi::TASK_JOIN_SPEC_MAGIC,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, version),
            scatto_abi::TASK_JOIN_SPEC_VERSION,
        )?;
        store(std::mem::offset_of!(scatto_abi::TaskJoinSpec, mode), mode)?;
        store(std::mem::offset_of!(scatto_abi::TaskJoinSpec, flags), 0)?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, result_offset),
            destination_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, result_size),
            result_layout.size() as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, outer_payload_offset),
            outer_payload_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, inner_payload_offset),
            inner_payload_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_field_offset),
            first_field_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_field_size),
            first_field_size as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_field_offset),
            second_field_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_field_size),
            second_field_size as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_ok_offset),
            first_ok_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_ok_size),
            first_ok_size as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_err_offset),
            first_err_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_err_size),
            first_err_size as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_ok_offset),
            second_ok_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_ok_size),
            second_ok_size as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_err_offset),
            second_err_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_err_size),
            second_err_size as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_output_offset),
            first_output_offset as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, first_output_size),
            first_output_layout.size() as u64,
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_output_offset),
            second_output_info.map_or(0, |info| info.0 as u64),
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, second_output_size),
            second_output_info.map_or(0, |info| info.1 as u64),
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, error_output_offset),
            error_output_info.map_or(0, |info| info.0 as u64),
        )?;
        store(
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, error_output_size),
            error_output_info.map_or(0, |info| info.1 as u64),
        )?;
        self.builder.ins().store(
            MemFlagsData::trusted(),
            timeout_ms,
            spec_base,
            std::mem::offset_of!(scatto_abi::TaskJoinSpec, timeout_ms) as i32,
        );

        let first_value = self.scalar(first)?;
        let second_value = if combinator == scatto_mir::TaskCombinator::Timeout {
            self.builder.ins().iconst(types::I64, 0)
        } else {
            self.scalar(second.ok_or_else(|| {
                CodegenError::Internal("join combinator has no second task".to_owned())
            })?)?
        };
        let call = self.builder.ins().call(
            self.runtime_refs.task_join,
            &[first_value, second_value, spec_base],
        );
        let status = self.call_result(call)?;
        let fail_block = self.builder.create_block();
        let ok_block = self.builder.create_block();
        let failure = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(scatto_abi::TASK_JOIN_FAILURE));
        let failed = self.builder.ins().icmp(IntCC::Equal, status, failure);
        self.builder
            .ins()
            .brif(failed, fail_block, &[], ok_block, &[]);
        self.builder.switch_to_block(fail_block);
        self.emit_unconditional_trap(TrapCode::InternalUnreachable);
        self.builder.switch_to_block(ok_block);
        let result_address = self.async_address(destination_offset);
        self.define(result, MachineValue::Aggregate(result_address), result_ty)
    }

    fn store_async_state(&mut self, state: u32) -> Result<(), CodegenError> {
        let (frame, header_offset) = self
            .async_context
            .as_ref()
            .map(|context| (context.frame_value, context.header_offset))
            .ok_or_else(|| {
                CodegenError::Internal("async state requested outside a poll".to_owned())
            })?;
        let state = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(state as i32));
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), state, frame, header_offset);
        Ok(())
    }

    fn store_async_resume_reason(&mut self, reason: u32) -> Result<(), CodegenError> {
        let context = self.async_context.as_ref().ok_or_else(|| {
            CodegenError::Internal("async resume reason requested outside a poll".to_owned())
        })?;
        let frame = context.frame_value;
        let resume_reason_offset = async_header_offset(context.frame, 1)?;
        let resume_reason_offset = i32::try_from(resume_reason_offset).map_err(|_| {
            CodegenError::Internal("async resume reason offset exceeds i32".to_owned())
        })?;
        let reason_value = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(reason as i32));
        self.builder.ins().store(
            MemFlagsData::trusted(),
            reason_value,
            frame,
            resume_reason_offset,
        );
        Ok(())
    }

    fn emit_poll_return(
        &mut self,
        status: cranelift_codegen::ir::Value,
    ) -> Result<(), CodegenError> {
        self.pop_root_frame();
        self.builder.ins().return_(&[status]);
        Ok(())
    }

    fn pop_root_frame(&mut self) {
        if self.roots.frame.is_some() {
            self.builder.ins().call(self.runtime_refs.roots_pop, &[]);
        }
    }

    fn equality(
        &mut self,
        left: ValueId,
        right: ValueId,
        equal: bool,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let ty = self.value_type(left)?;
        if self.value_type(right)? != ty {
            return Err(CodegenError::Internal(
                "equality operands have different types".to_owned(),
            ));
        }
        if ty == Type::Unit {
            return Ok(self.builder.ins().iconst(types::I8, i64::from(equal)));
        }
        if is_float_type(self.program, ty) {
            let condition = if equal {
                FloatCC::Equal
            } else {
                FloatCC::NotEqual
            };
            let left = self.scalar(left)?;
            let right = self.scalar(right)?;
            return Ok(self.builder.ins().fcmp(condition, left, right));
        }
        if is_text_type(self.program, ty) {
            let left = self.scalar(left)?;
            let right = self.scalar(right)?;
            let call = self
                .builder
                .ins()
                .call(self.runtime_refs.text_equal, &[left, right]);
            let result = self.call_result(call)?;
            return if equal {
                Ok(result)
            } else {
                Ok(self.builder.ins().bxor_imm_u(result, 1))
            };
        }
        if !is_aggregate_type(self.program, ty) {
            let condition = if equal { IntCC::Equal } else { IntCC::NotEqual };
            let left = self.scalar(left)?;
            let right = self.scalar(right)?;
            return Ok(self.builder.ins().icmp(condition, left, right));
        }

        let result_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            1,
            0,
        ));
        let one = self.builder.ins().iconst(types::I8, 1);
        self.builder
            .ins()
            .stack_store(types::I64, one, result_slot, 0);
        let left_address = self.aggregate_address(left)?;
        let right_address = self.aggregate_address(right)?;
        self.structural_equality(ty, left_address, right_address, result_slot, 0)?;
        let result = self
            .builder
            .ins()
            .stack_load(types::I64, types::I8, result_slot, 0);
        if equal {
            Ok(result)
        } else {
            Ok(self.builder.ins().bxor_imm_u(result, 1))
        }
    }

    fn structural_equality(
        &mut self,
        ty: Type,
        left: cranelift_codegen::ir::Value,
        right: cranelift_codegen::ir::Value,
        result_slot: StackSlot,
        depth: usize,
    ) -> Result<(), CodegenError> {
        if depth >= 128 {
            return Err(CodegenError::Internal(
                "aggregate equality exceeds the nesting limit".to_owned(),
            ));
        }
        if ty == Type::Unit {
            return Ok(());
        }
        if !is_aggregate_type(self.program, ty) {
            if is_text_type(self.program, ty) {
                let machine_type = machine_type(self.program, ty).ok_or_else(|| {
                    CodegenError::Internal("text field has no machine type".to_owned())
                })?;
                let left = self
                    .builder
                    .ins()
                    .load(machine_type, MemFlagsData::trusted(), left, 0);
                let right =
                    self.builder
                        .ins()
                        .load(machine_type, MemFlagsData::trusted(), right, 0);
                let call = self
                    .builder
                    .ins()
                    .call(self.runtime_refs.text_equal, &[left, right]);
                let comparison = self.call_result(call)?;
                return self.and_equality_result(result_slot, comparison);
            }
            let (left, right) = if is_float_type(self.program, ty) {
                let machine_type = machine_type(self.program, ty).ok_or_else(|| {
                    CodegenError::Internal("float field has no machine type".to_owned())
                })?;
                (
                    self.builder
                        .ins()
                        .load(machine_type, MemFlagsData::trusted(), left, 0),
                    self.builder
                        .ins()
                        .load(machine_type, MemFlagsData::trusted(), right, 0),
                )
            } else {
                let machine_type = machine_type(self.program, ty).ok_or_else(|| {
                    CodegenError::Internal("scalar field has no machine type".to_owned())
                })?;
                (
                    self.builder
                        .ins()
                        .load(machine_type, MemFlagsData::trusted(), left, 0),
                    self.builder
                        .ins()
                        .load(machine_type, MemFlagsData::trusted(), right, 0),
                )
            };
            let comparison = if is_float_type(self.program, ty) {
                self.builder.ins().fcmp(FloatCC::Equal, left, right)
            } else {
                self.builder.ins().icmp(IntCC::Equal, left, right)
            };
            return self.and_equality_result(result_slot, comparison);
        }

        if let Some(fields) = self.layouts.fields(ty) {
            for (index, field) in fields.iter().enumerate() {
                let offset = self.layouts.field_offset(ty, index).ok_or_else(|| {
                    CodegenError::Internal("aggregate field offset disappeared".to_owned())
                })?;
                let offset = i32::try_from(offset).map_err(|_| {
                    CodegenError::Internal("aggregate field offset exceeds i32".to_owned())
                })?;
                let left_field = self.builder.ins().iadd_imm_u(left, i64::from(offset));
                let right_field = self.builder.ins().iadd_imm_u(right, i64::from(offset));
                self.structural_equality(*field, left_field, right_field, result_slot, depth + 1)?;
            }
            return Ok(());
        }

        let variants = self.layouts.variants(ty).ok_or_else(|| {
            CodegenError::Internal("aggregate has neither fields nor variants".to_owned())
        })?;
        let left_tag = self
            .builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), left, 0);
        let right_tag = self
            .builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), right, 0);
        let tags_equal = self.builder.ins().icmp(IntCC::Equal, left_tag, right_tag);
        self.and_equality_result(result_slot, tags_equal)?;

        let dispatch = self.builder.create_block();
        let join = self.builder.create_block();
        self.builder
            .ins()
            .brif(tags_equal, dispatch, &[], join, &[]);

        let invalid = self.builder.create_block();
        let mut current_dispatch = dispatch;
        for (tag, payload) in variants.iter().enumerate() {
            let case_block = self.builder.create_block();
            let next_dispatch = self.builder.create_block();
            self.builder.switch_to_block(current_dispatch);
            let tag_value = self.builder.ins().iconst(types::I32, tag as i64);
            let matches = self.builder.ins().icmp(IntCC::Equal, left_tag, tag_value);
            if tag + 1 == variants.len() {
                self.builder
                    .ins()
                    .brif(matches, case_block, &[], invalid, &[]);
            } else {
                self.builder
                    .ins()
                    .brif(matches, case_block, &[], next_dispatch, &[]);
            }

            self.builder.switch_to_block(case_block);
            for (index, field) in payload.iter().enumerate() {
                let offset = self
                    .layouts
                    .variant_field_offset(ty, tag as u32, index)
                    .ok_or_else(|| {
                        CodegenError::Internal(
                            "aggregate payload field offset disappeared".to_owned(),
                        )
                    })?;
                let offset = i32::try_from(offset).map_err(|_| {
                    CodegenError::Internal("aggregate payload field offset exceeds i32".to_owned())
                })?;
                let left_field = self.builder.ins().iadd_imm_u(left, i64::from(offset));
                let right_field = self.builder.ins().iadd_imm_u(right, i64::from(offset));
                self.structural_equality(*field, left_field, right_field, result_slot, depth + 1)?;
            }
            self.builder.ins().jump(join, &[]);
            current_dispatch = next_dispatch;
        }

        self.builder.switch_to_block(invalid);
        self.emit_unconditional_trap(TrapCode::InternalUnreachable);
        self.builder.switch_to_block(join);
        Ok(())
    }

    fn and_equality_result(
        &mut self,
        result_slot: StackSlot,
        comparison: cranelift_codegen::ir::Value,
    ) -> Result<(), CodegenError> {
        let accumulated = self
            .builder
            .ins()
            .stack_load(types::I64, types::I8, result_slot, 0);
        let combined = self.builder.ins().band(accumulated, comparison);
        self.builder
            .ins()
            .stack_store(types::I64, combined, result_slot, 0);
        Ok(())
    }

    fn construct_aggregate(
        &mut self,
        ty: Type,
        variant: Option<u32>,
        fields: &[ValueId],
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let layout = self.layouts.layout(ty).ok_or_else(|| {
            CodegenError::Internal("aggregate constructor has no layout".to_owned())
        })?;
        let slot = create_stack_slot(self.builder, layout);
        let base = self.builder.ins().stack_addr(types::I64, slot, 0);
        if let Some(tag) = variant {
            let tag = self.builder.ins().iconst(types::I32, i64::from(tag));
            self.builder
                .ins()
                .store(MemFlagsData::trusted(), tag, base, 0);
        }
        let field_types = if let Some(tag) = variant {
            self.layouts
                .variants(ty)
                .and_then(|variants| variants.get(tag as usize).cloned())
                .ok_or_else(|| {
                    CodegenError::Internal("aggregate variant has no payload".to_owned())
                })?
        } else {
            self.layouts.fields(ty).ok_or_else(|| {
                CodegenError::Internal("aggregate constructor has no fields".to_owned())
            })?
        };
        for (index, (field, field_ty)) in fields.iter().zip(field_types).enumerate() {
            if field_ty == Type::Unit {
                continue;
            }
            let offset = match variant {
                Some(tag) => self.layouts.variant_field_offset(ty, tag, index),
                None => self.layouts.field_offset(ty, index),
            }
            .ok_or_else(|| {
                CodegenError::Internal("aggregate field offset disappeared".to_owned())
            })?;
            if is_aggregate_type(self.program, field_ty) {
                let source = self.aggregate_address(*field)?;
                let destination = self.builder.ins().iadd_imm_u(base, offset as i64);
                let size = usize_to_i64(
                    self.layouts
                        .layout(field_ty)
                        .ok_or_else(|| {
                            CodegenError::Internal("aggregate field has no layout".to_owned())
                        })?
                        .size(),
                )?;
                let size = self.builder.ins().iconst(types::I64, size);
                self.builder
                    .ins()
                    .call(self.runtime_refs.copy_bytes, &[destination, source, size]);
            } else {
                let field_value = self.scalar(*field)?;
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), field_value, base, offset as i32);
            }
        }
        Ok(base)
    }

    fn extract_field(
        &mut self,
        base: ValueId,
        base_ty: Type,
        index: u32,
    ) -> Result<(MachineValue, Type), CodegenError> {
        let fields = self.layouts.fields(base_ty).ok_or_else(|| {
            CodegenError::Internal("field extraction requires a tuple or struct".to_owned())
        })?;
        let field_ty = *fields.get(index as usize).ok_or_else(|| {
            CodegenError::Internal("field index is outside the aggregate".to_owned())
        })?;
        let offset = self
            .layouts
            .field_offset(base_ty, index as usize)
            .ok_or_else(|| CodegenError::Internal("field offset disappeared".to_owned()))?;
        let address = self.aggregate_address(base)?;
        self.load_member(address, offset, field_ty)
    }

    fn extract_variant_field(
        &mut self,
        base: ValueId,
        base_ty: Type,
        tag: u32,
        index: u32,
    ) -> Result<(MachineValue, Type), CodegenError> {
        let variants = self.layouts.variants(base_ty).ok_or_else(|| {
            CodegenError::Internal("payload extraction requires a tagged aggregate".to_owned())
        })?;
        let payload = variants.get(tag as usize).ok_or_else(|| {
            CodegenError::Internal("payload tag is outside the aggregate".to_owned())
        })?;
        let field_ty = *payload.get(index as usize).ok_or_else(|| {
            CodegenError::Internal("payload index is outside the aggregate".to_owned())
        })?;
        let offset = self
            .layouts
            .variant_field_offset(base_ty, tag, index as usize)
            .ok_or_else(|| CodegenError::Internal("payload offset disappeared".to_owned()))?;
        let address = self.aggregate_address(base)?;
        self.load_member(address, offset, field_ty)
    }

    fn load_member(
        &mut self,
        base: cranelift_codegen::ir::Value,
        offset: usize,
        ty: Type,
    ) -> Result<(MachineValue, Type), CodegenError> {
        if ty == Type::Unit {
            return Ok((MachineValue::Unit, ty));
        }
        let address = if offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_u(base, offset as i64)
        };
        if is_aggregate_type(self.program, ty) {
            Ok((MachineValue::Aggregate(address), ty))
        } else {
            let machine_type = machine_type(self.program, ty).ok_or_else(|| {
                CodegenError::Internal("aggregate member has no machine type".to_owned())
            })?;
            let value = self
                .builder
                .ins()
                .load(machine_type, MemFlagsData::trusted(), address, 0);
            Ok((MachineValue::Scalar(value), ty))
        }
    }

    fn integer_negate(
        &mut self,
        value: ValueId,
        ty: Type,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let machine_type = machine_type(self.program, ty)
            .ok_or_else(|| CodegenError::Internal("integer type has no machine type".to_owned()))?;
        let signed = integer_signedness(self.program, ty)?;
        let zero = self.builder.ins().iconst(machine_type, 0);
        let operand = self.scalar(value)?;
        let (result, overflow) = if signed {
            self.builder.ins().ssub_overflow(zero, operand)
        } else {
            self.builder.ins().usub_overflow(zero, operand)
        };
        self.trap_if(overflow, TrapCode::IntegerOverflow)?;
        Ok(result)
    }

    fn integer_binary(
        &mut self,
        operator: BinaryOp,
        left: ValueId,
        right: ValueId,
        ty: Type,
        proved_no_overflow: bool,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let machine_type = machine_type(self.program, ty)
            .ok_or_else(|| CodegenError::Internal("integer type has no machine type".to_owned()))?;
        let signed = integer_signedness(self.program, ty)?;
        let bits = integer_bits(self.program, ty)?;
        let left = self.scalar(left)?;
        let right = self.scalar(right)?;
        match operator {
            BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply => {
                if proved_no_overflow {
                    return Ok(match operator {
                        BinaryOp::Add => self.builder.ins().iadd(left, right),
                        BinaryOp::Subtract => self.builder.ins().isub(left, right),
                        BinaryOp::Multiply => self.builder.ins().imul(left, right),
                        _ => unreachable!("matched integer arithmetic operator"),
                    });
                }
                let (result, overflow) = match (operator, signed) {
                    (BinaryOp::Add, true) => self.builder.ins().sadd_overflow(left, right),
                    (BinaryOp::Add, false) => self.builder.ins().uadd_overflow(left, right),
                    (BinaryOp::Subtract, true) => self.builder.ins().ssub_overflow(left, right),
                    (BinaryOp::Subtract, false) => self.builder.ins().usub_overflow(left, right),
                    (BinaryOp::Multiply, true) => self.builder.ins().smul_overflow(left, right),
                    (BinaryOp::Multiply, false) => self.builder.ins().umul_overflow(left, right),
                    _ => unreachable!(),
                };
                self.trap_if(overflow, TrapCode::IntegerOverflow)?;
                Ok(result)
            }
            BinaryOp::Divide | BinaryOp::Remainder => {
                let zero = self.builder.ins().iconst(machine_type, 0);
                let is_zero = self.builder.ins().icmp(IntCC::Equal, right, zero);
                self.trap_if(is_zero, TrapCode::DivideByZero)?;
                if signed {
                    let negative_one = self.builder.ins().iconst(machine_type, -1);
                    let is_negative_one =
                        self.builder.ins().icmp(IntCC::Equal, right, negative_one);
                    let minimum = self
                        .builder
                        .ins()
                        .iconst(machine_type, signed_min(bits) as i64);
                    let is_minimum = self.builder.ins().icmp(IntCC::Equal, left, minimum);
                    let overflow = self.builder.ins().band(is_negative_one, is_minimum);
                    self.trap_if(overflow, TrapCode::IntegerMinDivNegOne)?;
                }
                Ok(match (operator, signed) {
                    (BinaryOp::Divide, true) => self.builder.ins().sdiv(left, right),
                    (BinaryOp::Divide, false) => self.builder.ins().udiv(left, right),
                    (BinaryOp::Remainder, true) => self.builder.ins().srem(left, right),
                    (BinaryOp::Remainder, false) => self.builder.ins().urem(left, right),
                    _ => unreachable!(),
                })
            }
            _ => Err(CodegenError::Internal(
                "invalid integer binary operator reached codegen".to_owned(),
            )),
        }
    }

    fn checked_numeric(
        &mut self,
        operator: NumericOp,
        arguments: &[ValueId],
    ) -> Result<(cranelift_codegen::ir::Value, Type), CodegenError> {
        match operator {
            NumericOp::CheckedAdd | NumericOp::CheckedSub | NumericOp::CheckedMul => {
                let [left, right] = arguments else {
                    return Err(CodegenError::Internal(
                        "checked binary operation has the wrong argument count".to_owned(),
                    ));
                };
                let left = self.scalar(*left)?;
                let right = self.scalar(*right)?;
                let (value, error) = match operator {
                    NumericOp::CheckedAdd => self.builder.ins().sadd_overflow(left, right),
                    NumericOp::CheckedSub => self.builder.ins().ssub_overflow(left, right),
                    NumericOp::CheckedMul => self.builder.ins().smul_overflow(left, right),
                    _ => unreachable!("checked binary operation"),
                };
                let result_ty = Type::IntNumericResult;
                let layout = self.layouts.layout(result_ty).ok_or_else(|| {
                    CodegenError::Internal("checked numeric result has no layout".to_owned())
                })?;
                let slot = create_stack_slot(self.builder, layout);
                let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                let error_tag = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(NumericErrorVariant::Overflow.index()));
                let payload = self.builder.ins().select(error, error_tag, value);
                let error_result_tag = self.builder.ins().iconst(types::I32, 0);
                let ok_result_tag = self.builder.ins().iconst(types::I32, 1);
                let tag = self
                    .builder
                    .ins()
                    .select(error, error_result_tag, ok_result_tag);
                let payload_offset = self.layouts.payload_offset(result_ty).ok_or_else(|| {
                    CodegenError::Internal("checked numeric payload offset is missing".to_owned())
                })?;
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), tag, base, 0);
                self.builder.ins().store(
                    MemFlagsData::trusted(),
                    payload,
                    base,
                    i32::try_from(payload_offset).map_err(|_| {
                        CodegenError::Internal(
                            "checked numeric payload offset exceeds i32".to_owned(),
                        )
                    })?,
                );
                Ok((base, result_ty))
            }
            NumericOp::CheckedDiv => {
                let [left, right] = arguments else {
                    return Err(CodegenError::Internal(
                        "checked division has the wrong argument count".to_owned(),
                    ));
                };
                let left = self.scalar(*left)?;
                let right = self.scalar(*right)?;
                let zero = self.builder.ins().iconst(types::I64, 0);
                let one = self.builder.ins().iconst(types::I64, 1);
                let negative_one = self.builder.ins().iconst(types::I64, -1);
                let minimum = self.builder.ins().iconst(types::I64, i64::MIN);
                let is_zero = self.builder.ins().icmp(IntCC::Equal, right, zero);
                let is_negative_one = self.builder.ins().icmp(IntCC::Equal, right, negative_one);
                let is_minimum = self.builder.ins().icmp(IntCC::Equal, left, minimum);
                let overflow = self.builder.ins().band(is_negative_one, is_minimum);
                let error = self.builder.ins().bor(is_zero, overflow);
                let safe_right = self.builder.ins().select(is_zero, one, right);
                let safe_left = self.builder.ins().select(overflow, zero, left);
                let value = self.builder.ins().sdiv(safe_left, safe_right);
                let overflow_tag = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(NumericErrorVariant::Overflow.index()));
                let division_by_zero_tag = self.builder.ins().iconst(
                    types::I64,
                    i64::from(NumericErrorVariant::DivisionByZero.index()),
                );
                let error_tag =
                    self.builder
                        .ins()
                        .select(is_zero, division_by_zero_tag, overflow_tag);
                let payload = self.builder.ins().select(error, error_tag, value);
                let result_ty = Type::IntNumericResult;
                let layout = self.layouts.layout(result_ty).ok_or_else(|| {
                    CodegenError::Internal("checked numeric result has no layout".to_owned())
                })?;
                let slot = create_stack_slot(self.builder, layout);
                let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                let error_result_tag = self.builder.ins().iconst(types::I32, 0);
                let ok_result_tag = self.builder.ins().iconst(types::I32, 1);
                let tag = self
                    .builder
                    .ins()
                    .select(error, error_result_tag, ok_result_tag);
                let payload_offset = self.layouts.payload_offset(result_ty).ok_or_else(|| {
                    CodegenError::Internal("checked numeric payload offset is missing".to_owned())
                })?;
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), tag, base, 0);
                self.builder.ins().store(
                    MemFlagsData::trusted(),
                    payload,
                    base,
                    i32::try_from(payload_offset).map_err(|_| {
                        CodegenError::Internal(
                            "checked numeric payload offset exceeds i32".to_owned(),
                        )
                    })?,
                );
                Ok((base, result_ty))
            }
            NumericOp::ToI32 => {
                let [value] = arguments else {
                    return Err(CodegenError::Internal(
                        "to_i32 has the wrong argument count".to_owned(),
                    ));
                };
                let value = self.scalar(*value)?;
                let minimum = self.builder.ins().iconst(types::I64, i64::from(i32::MIN));
                let maximum = self.builder.ins().iconst(types::I64, i64::from(i32::MAX));
                let below = self
                    .builder
                    .ins()
                    .icmp(IntCC::SignedLessThan, value, minimum);
                let above = self
                    .builder
                    .ins()
                    .icmp(IntCC::SignedGreaterThan, value, maximum);
                let error = self.builder.ins().bor(below, above);
                let narrowed = self.builder.ins().ireduce(types::I32, value);
                let error_tag = self.builder.ins().iconst(
                    types::I32,
                    i64::from(NumericErrorVariant::OutOfRange.index()),
                );
                let payload = self.builder.ins().select(error, error_tag, narrowed);
                let error_result_tag = self.builder.ins().iconst(types::I32, 0);
                let ok_result_tag = self.builder.ins().iconst(types::I32, 1);
                let tag = self
                    .builder
                    .ins()
                    .select(error, error_result_tag, ok_result_tag);
                let result_ty = Type::I32NumericResult;
                let layout = self.layouts.layout(result_ty).ok_or_else(|| {
                    CodegenError::Internal("checked conversion result has no layout".to_owned())
                })?;
                let slot = create_stack_slot(self.builder, layout);
                let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                let payload_offset = self.layouts.payload_offset(result_ty).ok_or_else(|| {
                    CodegenError::Internal(
                        "checked conversion payload offset is missing".to_owned(),
                    )
                })?;
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), tag, base, 0);
                self.builder.ins().store(
                    MemFlagsData::trusted(),
                    payload,
                    base,
                    i32::try_from(payload_offset).map_err(|_| {
                        CodegenError::Internal(
                            "checked conversion payload offset exceeds i32".to_owned(),
                        )
                    })?,
                );
                Ok((base, result_ty))
            }
        }
    }

    fn integer_compare(
        &mut self,
        operator: BinaryOp,
        left: ValueId,
        right: ValueId,
        ty: Type,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let signed = integer_signedness(self.program, ty)?;
        let condition = match (operator, signed) {
            (BinaryOp::Less, true) => IntCC::SignedLessThan,
            (BinaryOp::LessEqual, true) => IntCC::SignedLessThanOrEqual,
            (BinaryOp::Greater, true) => IntCC::SignedGreaterThan,
            (BinaryOp::GreaterEqual, true) => IntCC::SignedGreaterThanOrEqual,
            (BinaryOp::Less, false) => IntCC::UnsignedLessThan,
            (BinaryOp::LessEqual, false) => IntCC::UnsignedLessThanOrEqual,
            (BinaryOp::Greater, false) => IntCC::UnsignedGreaterThan,
            (BinaryOp::GreaterEqual, false) => IntCC::UnsignedGreaterThanOrEqual,
            _ => {
                return Err(CodegenError::Internal(
                    "invalid integer comparison reached codegen".to_owned(),
                ));
            }
        };
        let left = self.scalar(left)?;
        let right = self.scalar(right)?;
        Ok(self.builder.ins().icmp(condition, left, right))
    }

    fn float_binary(
        &mut self,
        operator: BinaryOp,
        left: ValueId,
        right: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let left = self.scalar(left)?;
        let right = self.scalar(right)?;
        Ok(match operator {
            BinaryOp::Add => self.builder.ins().fadd(left, right),
            BinaryOp::Subtract => self.builder.ins().fsub(left, right),
            BinaryOp::Multiply => self.builder.ins().fmul(left, right),
            BinaryOp::Divide => self.builder.ins().fdiv(left, right),
            _ => {
                return Err(CodegenError::Internal(
                    "invalid float binary operator reached codegen".to_owned(),
                ));
            }
        })
    }

    fn float_compare(
        &mut self,
        operator: BinaryOp,
        left: ValueId,
        right: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let condition = match operator {
            BinaryOp::Less => FloatCC::LessThan,
            BinaryOp::LessEqual => FloatCC::LessThanOrEqual,
            BinaryOp::Greater => FloatCC::GreaterThan,
            BinaryOp::GreaterEqual => FloatCC::GreaterThanOrEqual,
            _ => {
                return Err(CodegenError::Internal(
                    "invalid float comparison reached codegen".to_owned(),
                ));
            }
        };
        let left = self.scalar(left)?;
        let right = self.scalar(right)?;
        Ok(self.builder.ins().fcmp(condition, left, right))
    }

    fn trap_if(
        &mut self,
        condition: cranelift_codegen::ir::Value,
        code: TrapCode,
    ) -> Result<(), CodegenError> {
        let trap_block = self.builder.create_block();
        let continue_block = self.builder.create_block();
        self.builder
            .ins()
            .brif(condition, trap_block, &[], continue_block, &[]);
        self.builder.switch_to_block(trap_block);
        self.emit_unconditional_trap(code);
        self.builder.switch_to_block(continue_block);
        Ok(())
    }

    fn emit_unconditional_trap(&mut self, code: TrapCode) {
        let code = self
            .builder
            .ins()
            .iconst(types::I32, i64::from(code.abi_code()));
        self.builder.ins().call(self.runtime_refs.trap, &[code]);
        self.builder.ins().trap(ClifTrapCode::unwrap_user(1));
    }

    fn copy_bytes_to_slot(
        &mut self,
        destination_slot: StackSlot,
        source: cranelift_codegen::ir::Value,
        ty: Type,
    ) -> Result<(), CodegenError> {
        let destination = self
            .builder
            .ins()
            .stack_addr(types::I64, destination_slot, 0);
        let size = usize_to_i64(
            self.layouts
                .layout(ty)
                .ok_or_else(|| CodegenError::Internal("copied type has no layout".to_owned()))?
                .size(),
        )?;
        let size = self.builder.ins().iconst(types::I64, size);
        self.builder
            .ins()
            .call(self.runtime_refs.copy_bytes, &[destination, source, size]);
        Ok(())
    }

    fn copy_bytes_to_address(
        &mut self,
        destination: cranelift_codegen::ir::Value,
        source: cranelift_codegen::ir::Value,
        ty: Type,
    ) -> Result<(), CodegenError> {
        let size = usize_to_i64(
            self.layouts
                .layout(ty)
                .ok_or_else(|| CodegenError::Internal("copied type has no layout".to_owned()))?
                .size(),
        )?;
        let size = self.builder.ins().iconst(types::I64, size);
        self.builder
            .ins()
            .call(self.runtime_refs.copy_bytes, &[destination, source, size]);
        Ok(())
    }

    fn async_local_offset(&self, local: LocalId) -> Result<usize, CodegenError> {
        self.async_context
            .as_ref()
            .and_then(|context| context.local_offsets.get(&local).copied())
            .ok_or_else(|| {
                CodegenError::Internal(format!(
                    "async local {} has no frame offset",
                    local.as_u32()
                ))
            })
    }

    fn async_address(&mut self, offset: usize) -> cranelift_codegen::ir::Value {
        let frame = self
            .async_context
            .as_ref()
            .expect("async address requested outside an async poll")
            .frame_value;
        if offset == 0 {
            return frame;
        }
        let offset = i64::try_from(offset).expect("async frame offset exceeds i64");
        self.builder.ins().iadd_imm_s(frame, offset)
    }

    fn container_descriptor(
        &mut self,
        ty: Type,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let global = self.managed_globals.get(&ty).copied().ok_or_else(|| {
            CodegenError::Internal(format!(
                "container type `{}` has no descriptor",
                self.program.types.name(ty)
            ))
        })?;
        Ok(self.builder.ins().symbol_value(types::I64, global))
    }

    /// Trusted reads bypass the runtime reverse map, so both root maps must
    /// contain the managed MIR operand before selecting the helper.
    fn ensure_trusted_root(&self, value: ValueId) -> Result<(), CodegenError> {
        if self.roots.value_entries.contains_key(&value)
            && self.roots.value_slots.contains_key(&value)
        {
            return Ok(());
        }
        Err(CodegenError::Internal(format!(
            "trusted container value {} has no GC root",
            value.as_u32()
        )))
    }

    fn task_payload_descriptor(
        &mut self,
        ty: Type,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        if let Some(global) = self.roots.descriptors.get(&ty).copied() {
            return Ok(self.builder.ins().symbol_value(types::I64, global));
        }
        if !contains_managed(self.program, self.layouts, ty)? {
            return Ok(self.builder.ins().iconst(types::I64, 0));
        }
        Err(CodegenError::Internal(format!(
            "task payload `{}` has no root descriptor",
            self.program.types.name(ty)
        )))
    }

    fn value_address(
        &mut self,
        value: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let ty = self.value_type(value)?;
        if ty == Type::Unit {
            return Ok(self.builder.ins().iconst(types::I64, 0));
        }
        if is_aggregate_type(self.program, ty) {
            return self.aggregate_address(value);
        }
        let layout = self.layouts.layout(ty).ok_or_else(|| {
            CodegenError::Internal("value has no layout for container storage".to_owned())
        })?;
        let slot = create_stack_slot(self.builder, layout);
        let scalar = self.scalar(value)?;
        let address = self.builder.ins().stack_addr(types::I64, slot, 0);
        // Cranelift lowers stack_store using its controlling type as the
        // address width. Keep the address I64 even for Bool or narrow numbers.
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), scalar, address, 0);
        Ok(address)
    }

    fn option_from_address(
        &mut self,
        option_ty: Type,
        address: cranelift_codegen::ir::Value,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let payload_ty = match self.program.types.kind(option_ty) {
            TypeKind::Option(payload) => *payload,
            _ => {
                return Err(CodegenError::Internal(
                    "option result has a non-Option type".to_owned(),
                ));
            }
        };
        let layout = self
            .layouts
            .layout(option_ty)
            .ok_or_else(|| CodegenError::Internal("option result has no layout".to_owned()))?;
        let slot = create_stack_slot(self.builder, layout);
        let base = self.builder.ins().stack_addr(types::I64, slot, 0);
        let present = self.builder.ins().icmp_imm_u(IntCC::NotEqual, address, 0);
        let one = self.builder.ins().iconst(types::I32, 1);
        let zero = self.builder.ins().iconst(types::I32, 0);
        let tag = self.builder.ins().select(present, one, zero);
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), tag, base, 0);

        if payload_ty != Type::Unit {
            let payload_offset = self.layouts.payload_offset(option_ty).ok_or_else(|| {
                CodegenError::Internal("option payload has no layout offset".to_owned())
            })?;
            let payload = self.builder.create_block();
            let join = self.builder.create_block();
            self.builder.ins().brif(present, payload, &[], join, &[]);
            self.builder.switch_to_block(payload);
            let destination = self.builder.ins().iadd_imm_u(
                base,
                i64::try_from(payload_offset).map_err(|_| {
                    CodegenError::Internal("option payload offset exceeds i64".to_owned())
                })?,
            );
            if is_aggregate_type(self.program, payload_ty) {
                let size = usize_to_i64(
                    self.layouts
                        .layout(payload_ty)
                        .ok_or_else(|| {
                            CodegenError::Internal("option payload has no layout".to_owned())
                        })?
                        .size(),
                )?;
                let size = self.builder.ins().iconst(types::I64, size);
                self.builder
                    .ins()
                    .call(self.runtime_refs.copy_bytes, &[destination, address, size]);
            } else {
                let machine_type = machine_type(self.program, payload_ty).ok_or_else(|| {
                    CodegenError::Internal("option payload has no machine type".to_owned())
                })?;
                let value =
                    self.builder
                        .ins()
                        .load(machine_type, MemFlagsData::trusted(), address, 0);
                self.builder
                    .ins()
                    .store(MemFlagsData::trusted(), value, destination, 0);
            }
            self.builder.ins().jump(join, &[]);
            self.builder.switch_to_block(join);
        }
        Ok(base)
    }

    fn array_result(
        &mut self,
        result_ty: Type,
        pointer: cranelift_codegen::ir::Value,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let layout = self
            .layouts
            .layout(result_ty)
            .ok_or_else(|| CodegenError::Internal("array result has no layout".to_owned()))?;
        let slot = create_stack_slot(self.builder, layout);
        let base = self.builder.ins().stack_addr(types::I64, slot, 0);
        let success = self.builder.ins().icmp_imm_u(IntCC::NotEqual, pointer, 0);
        let one = self.builder.ins().iconst(types::I32, 1);
        let zero = self.builder.ins().iconst(types::I32, 0);
        let tag = self.builder.ins().select(success, one, zero);
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), tag, base, 0);
        let payload_offset = self.layouts.payload_offset(result_ty).ok_or_else(|| {
            CodegenError::Internal("array result payload has no offset".to_owned())
        })?;
        let payload = self.builder.ins().iadd_imm_u(
            base,
            i64::try_from(payload_offset).map_err(|_| {
                CodegenError::Internal("array result payload offset exceeds i64".to_owned())
            })?,
        );
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), pointer, payload, 0);
        Ok(base)
    }

    fn scalar_as_i64(
        &mut self,
        value: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let ty = self.value_type(value)?;
        let raw = self.scalar(value)?;
        let source = machine_type(self.program, ty).ok_or_else(|| {
            CodegenError::Internal("container key has no machine type".to_owned())
        })?;
        if source == types::I64 {
            return Ok(raw);
        }
        let signed = matches!(
            self.program.types.kind(ty),
            TypeKind::Integer { signed: true, .. }
        );
        Ok(if signed {
            self.builder.ins().sextend(types::I64, raw)
        } else {
            self.builder.ins().uextend(types::I64, raw)
        })
    }

    fn emit_regex_result(
        &mut self,
        result: ValueId,
        ty: Type,
        function: FuncRef,
        operands: &[ValueId],
    ) -> Result<(), CodegenError> {
        let slot = self.text_result_slot(ty)?;
        let output = self.builder.ins().stack_addr(types::I64, slot, 0);
        let mut arguments = [output; 4];
        for (index, operand) in operands.iter().enumerate() {
            arguments[index] = self.scalar(*operand)?;
        }
        self.builder
            .ins()
            .call(function, &arguments[..=operands.len()]);
        let value = self.builder.ins().stack_addr(types::I64, slot, 0);
        self.define(result, MachineValue::Aggregate(value), ty)
    }

    fn emit_toml_get(
        &mut self,
        result: ValueId,
        result_type: Type,
        document: ValueId,
        path: ValueId,
        kind: u64,
    ) -> Result<(), CodegenError> {
        let document = self.scalar(document)?;
        let path = self.scalar(path)?;
        let kind = self.builder.ins().iconst(types::I64, kind as i64);
        let slot = self.text_result_slot(result_type)?;
        let output = self.builder.ins().stack_addr(types::I64, slot, 0);
        self.builder
            .ins()
            .call(self.runtime_refs.toml_get, &[document, path, kind, output]);
        let value = self.builder.ins().stack_addr(types::I64, slot, 0);
        self.define(result, MachineValue::Aggregate(value), result_type)
    }

    fn text_result_slot(&mut self, ty: Type) -> Result<StackSlot, CodegenError> {
        let layout = self.layouts.layout(ty).ok_or_else(|| {
            CodegenError::Internal("text result type has no native layout".to_owned())
        })?;
        Ok(create_stack_slot(self.builder, layout))
    }

    fn call_result(
        &self,
        call: cranelift_codegen::ir::Inst,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        self.builder
            .inst_results(call)
            .first()
            .copied()
            .ok_or_else(|| CodegenError::Internal("runtime call returned no value".to_owned()))
    }

    fn scalar(&self, value: ValueId) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        match self.values.get(&value) {
            Some(MachineValue::Scalar(value)) => Ok(*value),
            Some(MachineValue::Unit) => Err(CodegenError::Internal(format!(
                "Unit value {} used as a machine scalar",
                value.as_u32()
            ))),
            Some(MachineValue::Aggregate(_)) => Err(CodegenError::Internal(format!(
                "aggregate value {} used as a machine scalar",
                value.as_u32()
            ))),
            None => Err(CodegenError::Internal(format!(
                "value {} is not available in its MIR block",
                value.as_u32()
            ))),
        }
    }

    fn aggregate_address(
        &self,
        value: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        match self.values.get(&value) {
            Some(MachineValue::Aggregate(value)) => Ok(*value),
            Some(MachineValue::Scalar(_)) | Some(MachineValue::Unit) => {
                Err(CodegenError::Internal(format!(
                    "non-aggregate value {} used as aggregate storage",
                    value.as_u32()
                )))
            }
            None => Err(CodegenError::Internal(format!(
                "value {} is not available in its MIR block",
                value.as_u32()
            ))),
        }
    }

    fn value_type(&self, id: ValueId) -> Result<Type, CodegenError> {
        self.value_types.get(&id).copied().ok_or_else(|| {
            CodegenError::Internal(format!("value {} has no recorded MIR type", id.as_u32()))
        })
    }

    fn define(&mut self, id: ValueId, value: MachineValue, ty: Type) -> Result<(), CodegenError> {
        let mut value = value;
        if contains_managed(self.program, self.layouts, ty)? {
            let slot = self.roots.value_slots.get(&id).copied().ok_or_else(|| {
                CodegenError::Internal(format!("managed value {} has no root slot", id.as_u32()))
            })?;
            match value {
                MachineValue::Scalar(machine) => {
                    self.builder.ins().stack_store(types::I64, machine, slot, 0);
                }
                MachineValue::Aggregate(source) => {
                    self.copy_bytes_to_slot(slot, source, ty)?;
                    value =
                        MachineValue::Aggregate(self.builder.ins().stack_addr(types::I64, slot, 0));
                }
                MachineValue::Unit => {
                    return Err(CodegenError::Internal(
                        "managed value has Unit representation".to_owned(),
                    ));
                }
            }
            let entry = self.roots.value_entries.get(&id).copied().ok_or_else(|| {
                CodegenError::Internal(format!("managed value {} has no root entry", id.as_u32()))
            })?;
            set_root_entry(self.builder, self.roots, entry, slot, ty)?;
        }
        if self.values.insert(id, value).is_some() {
            return Err(CodegenError::Internal(format!(
                "value {} defined twice during code generation",
                id.as_u32()
            )));
        }
        self.value_types.insert(id, ty);
        Ok(())
    }

    fn target_signature(
        &self,
        function: FunctionId,
    ) -> Result<&scatto_mir::Signature, CodegenError> {
        self.program
            .functions
            .get(function.as_u32() as usize)
            .filter(|candidate| candidate.id == function)
            .map(|candidate| &candidate.signature)
            .ok_or_else(|| {
                CodegenError::Internal(format!(
                    "call target function {} is missing",
                    function.as_u32()
                ))
            })
    }
}

fn declare_local_slots(
    builder: &mut FunctionBuilder<'_>,
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    local_vars: &[Option<Variable>],
) -> Result<Vec<Option<StackSlot>>, CodegenError> {
    function
        .locals
        .iter()
        .map(|local| {
            if local.ty == Type::Unit || local_var(local_vars, local.id)?.is_some() {
                return Ok(None);
            }
            if !is_aggregate_type(program, local.ty) && machine_type(program, local.ty).is_none() {
                return Err(CodegenError::Internal(format!(
                    "local {} has no native representation",
                    local.id.as_u32()
                )));
            }
            let layout = layouts.layout(local.ty).ok_or_else(|| {
                CodegenError::Internal(format!("local {} type has no layout", local.id.as_u32()))
            })?;
            Ok(Some(create_stack_slot(builder, layout)))
        })
        .collect()
}

fn declare_scalar_local_variables(
    builder: &mut FunctionBuilder<'_>,
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    enabled: bool,
) -> Result<Vec<Option<Variable>>, CodegenError> {
    function
        .locals
        .iter()
        .map(|local| {
            if !scalar_local_variable_eligible(program, layouts, function, local, enabled)? {
                return Ok(None);
            }
            let Some(machine_type) = machine_type(program, local.ty) else {
                return Ok(None);
            };
            Ok(Some(builder.declare_var(machine_type)))
        })
        .collect()
}

fn scalar_local_variable_eligible(
    program: &Program,
    layouts: &Layouts,
    function: &Function,
    local: &scatto_mir::Local,
    enabled: bool,
) -> Result<bool, CodegenError> {
    let eligible_kind = matches!(
        local.kind,
        LocalKind::Parameter | LocalKind::Let | LocalKind::Temporary
    );
    Ok(enabled
        && !function.is_async
        && function.async_frame.is_none()
        && eligible_kind
        && local.ty != Type::Unit
        && !is_aggregate_type(program, local.ty)
        && machine_type(program, local.ty).is_some()
        && !contains_managed(program, layouts, local.ty)?)
}

fn local_var(
    variables: &[Option<Variable>],
    id: LocalId,
) -> Result<Option<Variable>, CodegenError> {
    variables
        .get(id.as_u32() as usize)
        .copied()
        .ok_or_else(|| CodegenError::Internal(format!("missing SSA local {}", id.as_u32())))
}

fn program_uses_trusted_map_get(
    program: &Program,
    layouts: &Layouts,
) -> Result<bool, CodegenError> {
    for function in &program.functions {
        if function.is_async || function.async_frame.is_some() {
            continue;
        }
        for block in &function.blocks {
            let mut values = BTreeMap::new();
            for instruction in &block.instructions {
                if let Inst::MapGet { map, .. } = instruction
                    && let Some(map_ty) = values.get(map).copied()
                    && let TypeKind::Map(key_ty, _) = program.types.kind(map_ty)
                {
                    let key_ty = distinct_underlying(program, *key_ty).unwrap_or(*key_ty);
                    if !matches!(
                        program.types.kind(key_ty),
                        TypeKind::String | TypeKind::Bytes
                    ) {
                        return Ok(true);
                    }
                }
                if let Some((result, ty)) =
                    instruction_result_type(program, layouts, function, instruction, &values)?
                {
                    values.insert(result, ty);
                }
            }
        }
    }
    Ok(false)
}

fn program_uses_trusted_array_reads(program: &Program) -> bool {
    program
        .functions
        .iter()
        .filter(|function| !function.is_async && function.async_frame.is_none())
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.instructions)
        .any(|instruction| matches!(instruction, Inst::ArrayLen { .. } | Inst::ArrayGet { .. }))
}

fn declare_runtime_imports(
    module: &mut ObjectModule,
    call_conv: CallConv,
    trusted_access: bool,
    trusted_map_access: bool,
    program: &Program,
    layouts: &Layouts,
) -> Result<RuntimeIds, CodegenError> {
    let trusted_array_reads = trusted_access && program_uses_trusted_array_reads(program);
    let trusted_map_get = trusted_map_access && program_uses_trusted_map_get(program, layouts)?;
    Ok(RuntimeIds {
        console: import(
            module,
            scatto_abi::RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
            call_conv,
            &[types::I64],
            None,
        )?,
        console_string: import(
            module,
            scatto_abi::RUNTIME_CONSOLE_PRINT_STRING_SYMBOL,
            call_conv,
            &[types::I64],
            None,
        )?,
        test_assert_eq: import(
            module,
            scatto_abi::RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        test_assert_bool: import(
            module,
            scatto_abi::RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
            call_conv,
            &[types::I8],
            None,
        )?,
        trap: import(
            module,
            scatto_abi::RUNTIME_TRAP_SYMBOL,
            call_conv,
            &[types::I32],
            None,
        )?,
        copy_bytes: import(
            module,
            scatto_abi::RUNTIME_COPY_BYTES_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        roots_push: import(
            module,
            scatto_abi::RUNTIME_ROOTS_PUSH_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        roots_pop: import(
            module,
            scatto_abi::RUNTIME_ROOTS_POP_SYMBOL,
            call_conv,
            &[],
            None,
        )?,
        string_new: import(
            module,
            scatto_abi::RUNTIME_STRING_NEW_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        text_equal: import(
            module,
            scatto_abi::RUNTIME_TEXT_EQUAL_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I8),
        )?,
        text_char_count: import(
            module,
            scatto_abi::RUNTIME_TEXT_CHAR_COUNT_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        text_from_utf8: import(
            module,
            scatto_abi::RUNTIME_TEXT_FROM_UTF8_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        text_decode: import(
            module,
            scatto_abi::RUNTIME_TEXT_DECODE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        text_decode_http: import(
            module,
            scatto_abi::RUNTIME_TEXT_DECODE_HTTP_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        text_decode_html: import(
            module,
            scatto_abi::RUNTIME_TEXT_DECODE_HTML_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        text_to_utf8: import(
            module,
            scatto_abi::RUNTIME_TEXT_TO_UTF8_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        text_slice: import(
            module,
            scatto_abi::RUNTIME_TEXT_SLICE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            None,
        )?,
        array_empty: import(
            module,
            scatto_abi::RUNTIME_ARRAY_EMPTY_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        array_len: import(
            module,
            scatto_abi::RUNTIME_ARRAY_LEN_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        array_len_trusted: trusted_array_reads
            .then(|| {
                import(
                    module,
                    scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
                    call_conv,
                    &[types::I64, types::I64],
                    Some(types::I64),
                )
            })
            .transpose()?,
        array_get: import(
            module,
            scatto_abi::RUNTIME_ARRAY_GET_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        array_get_trusted: trusted_array_reads
            .then(|| {
                import(
                    module,
                    scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
                    call_conv,
                    &[types::I64, types::I64, types::I64],
                    Some(types::I64),
                )
            })
            .transpose()?,
        array_push: import(
            module,
            scatto_abi::RUNTIME_ARRAY_PUSH_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        array_push_unique: import(
            module,
            scatto_abi::RUNTIME_ARRAY_PUSH_UNIQUE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        array_set: import(
            module,
            scatto_abi::RUNTIME_ARRAY_SET_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        array_slice: import(
            module,
            scatto_abi::RUNTIME_ARRAY_SLICE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        array_concat: import(
            module,
            scatto_abi::RUNTIME_ARRAY_CONCAT_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        array_reverse: import(
            module,
            scatto_abi::RUNTIME_ARRAY_REVERSE_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        array_set_unique: import(
            module,
            scatto_abi::RUNTIME_ARRAY_SET_UNIQUE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        map_empty: import(
            module,
            scatto_abi::RUNTIME_MAP_EMPTY_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        map_len: import(
            module,
            scatto_abi::RUNTIME_MAP_LEN_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        map_keys: import(
            module,
            scatto_abi::RUNTIME_MAP_KEYS_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        map_values: import(
            module,
            scatto_abi::RUNTIME_MAP_VALUES_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        map_entries: import(
            module,
            scatto_abi::RUNTIME_MAP_ENTRIES_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        map_entry_at: import(
            module,
            scatto_abi::RUNTIME_MAP_ENTRY_AT_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        map_get: import(
            module,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL,
            call_conv,
            &[types::I64, types::I32, types::I64],
            Some(types::I64),
        )?,
        map_get_trusted: trusted_map_get
            .then(|| {
                import(
                    module,
                    scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL,
                    call_conv,
                    &[types::I64, types::I64, types::I64],
                    Some(types::I64),
                )
            })
            .transpose()?,
        map_insert: import(
            module,
            scatto_abi::RUNTIME_MAP_INSERT_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I32, types::I64, types::I64],
            Some(types::I64),
        )?,
        map_insert_unique: import(
            module,
            scatto_abi::RUNTIME_MAP_INSERT_UNIQUE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I32, types::I64, types::I64],
            Some(types::I64),
        )?,
        map_remove: import(
            module,
            scatto_abi::RUNTIME_MAP_REMOVE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I32, types::I64],
            Some(types::I64),
        )?,
        fs_open: import(
            module,
            scatto_abi::RUNTIME_FS_OPEN_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        fs_read: import(
            module,
            scatto_abi::RUNTIME_FS_READ_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        fs_read_chunk: import(
            module,
            scatto_abi::RUNTIME_FS_READ_CHUNK_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        fs_close_read: import(
            module,
            scatto_abi::RUNTIME_FS_CLOSE_READ_SYMBOL,
            call_conv,
            &[types::I64],
            None,
        )?,
        fs_write_atomic: import(
            module,
            scatto_abi::RUNTIME_FS_WRITE_ATOMIC_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        env_get: import(
            module,
            scatto_abi::RUNTIME_ENV_GET_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        env_args: import(
            module,
            scatto_abi::RUNTIME_ENV_ARGS_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        path_normalize: import(
            module,
            scatto_abi::RUNTIME_PATH_NORMALIZE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        path_join: import(
            module,
            scatto_abi::RUNTIME_PATH_JOIN_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        path_parent: import(
            module,
            scatto_abi::RUNTIME_PATH_PARENT_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        path_file_name: import(
            module,
            scatto_abi::RUNTIME_PATH_FILE_NAME_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        path_extension: import(
            module,
            scatto_abi::RUNTIME_PATH_EXTENSION_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        path_stem: import(
            module,
            scatto_abi::RUNTIME_PATH_STEM_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        path_is_absolute: import(
            module,
            scatto_abi::RUNTIME_PATH_IS_ABSOLUTE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        random_secure_bytes: import(
            module,
            scatto_abi::RUNTIME_RANDOM_SECURE_BYTES_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_parse: import(
            module,
            scatto_abi::RUNTIME_JSON_PARSE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_stringify: import(
            module,
            scatto_abi::RUNTIME_JSON_STRINGIFY_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_field: import(
            module,
            scatto_abi::RUNTIME_JSON_FIELD_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        json_has_field: import(
            module,
            scatto_abi::RUNTIME_JSON_HAS_FIELD_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        json_array_len: import(
            module,
            scatto_abi::RUNTIME_JSON_ARRAY_LEN_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_object_len: import(
            module,
            scatto_abi::RUNTIME_JSON_OBJECT_LEN_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_object_keys: import(
            module,
            scatto_abi::RUNTIME_JSON_OBJECT_KEYS_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        json_array_get: import(
            module,
            scatto_abi::RUNTIME_JSON_ARRAY_GET_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        json_as_string: import(
            module,
            scatto_abi::RUNTIME_JSON_AS_STRING_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_as_int: import(
            module,
            scatto_abi::RUNTIME_JSON_AS_INT_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_as_bool: import(
            module,
            scatto_abi::RUNTIME_JSON_AS_BOOL_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_as_float: import(
            module,
            scatto_abi::RUNTIME_JSON_AS_FLOAT_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        json_is_null: import(
            module,
            scatto_abi::RUNTIME_JSON_IS_NULL_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I8),
        )?,
        json_build: import(
            module,
            scatto_abi::RUNTIME_JSON_BUILD_SYMBOL,
            call_conv,
            &[types::I32, types::I64, types::I64, types::I64, types::I64],
            None,
        )?,
        json_decode: import(
            module,
            scatto_abi::RUNTIME_JSON_DECODE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        json_encode: import(
            module,
            scatto_abi::RUNTIME_JSON_ENCODE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        json_decode_service: import(
            module,
            scatto_abi::RUNTIME_JSON_DECODE_SERVICE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I32],
            None,
        )?,
        json_encode_service: import(
            module,
            scatto_abi::RUNTIME_JSON_ENCODE_SERVICE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        toml_parse: import(
            module,
            scatto_abi::RUNTIME_TOML_PARSE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        toml_get: import(
            module,
            scatto_abi::RUNTIME_TOML_GET_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            None,
        )?,
        toml_apply_schema: import(
            module,
            scatto_abi::RUNTIME_TOML_APPLY_SCHEMA_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        regex_compile: import(
            module,
            scatto_abi::RUNTIME_REGEX_COMPILE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        regex_is_match: import(
            module,
            scatto_abi::RUNTIME_REGEX_IS_MATCH_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        regex_find: import(
            module,
            scatto_abi::RUNTIME_REGEX_FIND_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        regex_replace_all: import(
            module,
            scatto_abi::RUNTIME_REGEX_REPLACE_ALL_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            None,
        )?,
        html_parse: import(
            module,
            scatto_abi::RUNTIME_HTML_PARSE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        html_select: import(
            module,
            scatto_abi::RUNTIME_HTML_SELECT_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            None,
        )?,
        html_text: import(
            module,
            scatto_abi::RUNTIME_HTML_TEXT_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            None,
        )?,
        html_attribute: import(
            module,
            scatto_abi::RUNTIME_HTML_ATTRIBUTE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            None,
        )?,
        time_sleep: import(
            module,
            scatto_abi::RUNTIME_TIME_SLEEP_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        time_monotonic_ms: import(
            module,
            scatto_abi::RUNTIME_TIME_MONOTONIC_MS_SYMBOL,
            call_conv,
            &[],
            Some(types::I64),
        )?,
        time_unix_ms: import(
            module,
            scatto_abi::RUNTIME_TIME_UNIX_MS_SYMBOL,
            call_conv,
            &[],
            Some(types::I64),
        )?,
        task_new: import(
            module,
            scatto_abi::RUNTIME_TASK_NEW_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        task_await: import(
            module,
            scatto_abi::RUNTIME_TASK_AWAIT_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        task_await_into: import(
            module,
            scatto_abi::RUNTIME_TASK_AWAIT_INTO_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        task_join: import(
            module,
            scatto_abi::RUNTIME_TASK_JOIN_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        task_checkpoint: import(
            module,
            scatto_abi::RUNTIME_TASK_CHECKPOINT_SYMBOL,
            call_conv,
            &[],
            Some(types::I32),
        )?,
        http_defaults: import(
            module,
            scatto_abi::RUNTIME_HTTP_DEFAULTS_SYMBOL,
            call_conv,
            &[],
            Some(types::I64),
        )?,
        http_options: import(
            module,
            scatto_abi::RUNTIME_HTTP_OPTIONS_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_header: import(
            module,
            scatto_abi::RUNTIME_HTTP_HEADER_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        http_with_header: import(
            module,
            scatto_abi::RUNTIME_HTTP_WITH_HEADER_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I64),
        )?,
        http_session_options: import(
            module,
            scatto_abi::RUNTIME_HTTP_SESSION_OPTIONS_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        http_with_redirect_origin: import(
            module,
            scatto_abi::RUNTIME_HTTP_WITH_REDIRECT_ORIGIN_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        http_session: import(
            module,
            scatto_abi::RUNTIME_HTTP_SESSION_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        http_session_close: import(
            module,
            scatto_abi::RUNTIME_HTTP_SESSION_CLOSE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I32),
        )?,
        http_stream_next_task: import(
            module,
            scatto_abi::RUNTIME_HTTP_STREAM_NEXT_TASK_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_stream_status: import(
            module,
            scatto_abi::RUNTIME_HTTP_STREAM_STATUS_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        http_stream_header_values: import(
            module,
            scatto_abi::RUNTIME_HTTP_STREAM_HEADER_VALUES_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_stream_close: import(
            module,
            scatto_abi::RUNTIME_HTTP_STREAM_CLOSE_SYMBOL,
            call_conv,
            &[types::I64, types::I64],
            Some(types::I32),
        )?,
        http_response_header_values: import(
            module,
            scatto_abi::RUNTIME_HTTP_RESPONSE_HEADER_VALUES_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_response_status: import(
            module,
            scatto_abi::RUNTIME_HTTP_RESPONSE_STATUS_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
        http_request_task: import(
            module,
            scatto_abi::RUNTIME_HTTP_REQUEST_TASK_SYMBOL,
            call_conv,
            &[
                types::I64,
                types::I32,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I64),
        )?,
        process_call: import(
            module,
            scatto_abi::RUNTIME_PROCESS_CALL_SYMBOL,
            call_conv,
            &[
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I64),
        )?,
        http_value: import(
            module,
            scatto_abi::RUNTIME_HTTP_VALUE_SYMBOL,
            call_conv,
            &[types::I32, types::I64, types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_body_task: import(
            module,
            scatto_abi::RUNTIME_HTTP_BODY_TASK_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I32, types::I64],
            Some(types::I64),
        )?,
        http_close: import(
            module,
            scatto_abi::RUNTIME_HTTP_CLOSE_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I32),
        )?,
        http_server_value: import(
            module,
            scatto_abi::RUNTIME_HTTP_SERVER_VALUE_SYMBOL,
            call_conv,
            &[
                types::I32,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I32),
        )?,
        http_server_start_task: import(
            module,
            scatto_abi::RUNTIME_HTTP_SERVER_START_TASK_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_server_stop_task: import(
            module,
            scatto_abi::RUNTIME_HTTP_SERVER_STOP_TASK_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I64),
        )?,
        http_server_run_task: import(
            module,
            scatto_abi::RUNTIME_HTTP_SERVER_RUN_TASK_SYMBOL,
            call_conv,
            &[
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I64),
        )?,
        http_adapter_submit: import(
            module,
            scatto_abi::NET_ADAPTER_SUBMIT_REQUEST_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I32),
        )?,
        http_adapter_session_open: import(
            module,
            scatto_abi::NET_ADAPTER_SESSION_OPEN_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        http_adapter_session_close: import(
            module,
            scatto_abi::NET_ADAPTER_SESSION_CLOSE_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I32),
        )?,
        http_adapter_cookie_state: import(
            module,
            scatto_abi::NET_ADAPTER_COOKIE_STATE_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        http_adapter_stream_next: import(
            module,
            scatto_abi::NET_ADAPTER_STREAM_NEXT_SYMBOL,
            call_conv,
            &[types::I64, types::I64, types::I64, types::I64],
            Some(types::I32),
        )?,
        http_adapter_stream_close: import(
            module,
            scatto_abi::NET_ADAPTER_STREAM_CLOSE_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I32),
        )?,
        http_server_adapter_submit: import(
            module,
            scatto_abi::http_server::HTTP_SERVER_ADAPTER_SUBMIT_SYMBOL,
            call_conv,
            &[
                types::I64,
                types::I32,
                types::I32,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I32),
        )?,
        sqlite_call: import(
            module,
            scatto_abi::sqlite::SQLITE_RUNTIME_CALL_SYMBOL,
            call_conv,
            &[
                types::I32,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I32),
        )?,
        sql_value_call: import(
            module,
            scatto_abi::sqlite::SQL_VALUE_RUNTIME_CALL_SYMBOL,
            call_conv,
            &[
                types::I32,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
                types::I64,
            ],
            Some(types::I32),
        )?,
        compress_call: import(
            module,
            scatto_abi::RUNTIME_COMPRESS_CALL_SYMBOL,
            call_conv,
            &[types::I32, types::I64, types::I64, types::I64],
            None,
        )?,
    })
}

fn import(
    module: &mut ObjectModule,
    symbol: &str,
    call_conv: CallConv,
    parameters: &[cranelift_codegen::ir::Type],
    result: Option<cranelift_codegen::ir::Type>,
) -> Result<FuncId, CodegenError> {
    let mut signature = ClifSignature::new(call_conv);
    signature
        .params
        .extend(parameters.iter().copied().map(AbiParam::new));
    signature.returns.extend(result.map(AbiParam::new));
    let id = module
        .declare_function(symbol, Linkage::Import, &signature)
        .map_err(|error| CodegenError::Module(error.to_string()))?;
    Ok(id)
}

fn clif_signature(
    program: &Program,
    parameters: &[Type],
    return_type: Type,
    call_conv: CallConv,
) -> ClifSignature {
    let mut signature = ClifSignature::new(call_conv);
    if is_aggregate_type(program, return_type) {
        signature.params.push(AbiParam::new(types::I64));
    }
    for parameter in parameters {
        if is_aggregate_type(program, *parameter) {
            signature.params.push(AbiParam::new(types::I64));
        } else if let Some(ty) = machine_type(program, *parameter) {
            signature.params.push(AbiParam::new(ty));
        }
    }
    if let Some(ty) = machine_type(program, return_type) {
        signature.returns.push(AbiParam::new(ty));
    }
    signature
}

fn process_entry_signature(call_conv: CallConv) -> ClifSignature {
    let mut signature = ClifSignature::new(call_conv);
    signature.returns.push(AbiParam::new(types::I32));
    signature
}

fn machine_type(program: &Program, ty: Type) -> Option<cranelift_codegen::ir::Type> {
    match program.types.kind(ty) {
        TypeKind::Nominal { .. } if is_distinct_type(program, ty) => {
            machine_type(program, distinct_underlying(program, ty)?)
        }
        TypeKind::Unit => None,
        TypeKind::Bool => Some(types::I8),
        TypeKind::Integer { bits, .. } => match bits {
            8 => Some(types::I8),
            16 => Some(types::I16),
            32 => Some(types::I32),
            64 => Some(types::I64),
            _ => None,
        },
        TypeKind::Float { bits } => match bits {
            32 => Some(types::F32),
            64 => Some(types::F64),
            _ => None,
        },
        TypeKind::String
        | TypeKind::Bytes
        | TypeKind::HtmlDocument
        | TypeKind::HtmlNode
        | TypeKind::RegexPattern
        | TypeKind::Array(_)
        | TypeKind::Map(_, _)
        | TypeKind::Task(_)
        | TypeKind::Opaque(_)
        | TypeKind::Resource(_) => Some(types::I64),
        TypeKind::Tuple(_)
        | TypeKind::Option(_)
        | TypeKind::Result(_, _)
        | TypeKind::NumericError
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonValue
        | TypeKind::JsonError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::PathError
        | TypeKind::TaskError
        | TypeKind::Nominal { .. } => None,
        TypeKind::Error | TypeKind::Parameter(_) => None,
    }
}

fn is_aggregate_type(program: &Program, ty: Type) -> bool {
    match program.types.kind(ty) {
        TypeKind::Nominal { .. } => !is_distinct_type(program, ty),
        TypeKind::Tuple(_)
        | TypeKind::Option(_)
        | TypeKind::Result(_, _)
        | TypeKind::NumericError
        | TypeKind::TextError
        | TypeKind::CharsetError
        | TypeKind::IndexError
        | TypeKind::CollectionError
        | TypeKind::FsError
        | TypeKind::EnvError
        | TypeKind::RandomError
        | TypeKind::JsonValue
        | TypeKind::JsonError
        | TypeKind::TomlError
        | TypeKind::TomlSchemaError
        | TypeKind::HtmlError
        | TypeKind::RegexError
        | TypeKind::CompressError
        | TypeKind::ProcessError
        | TypeKind::PathError
        | TypeKind::TaskError => true,
        _ => false,
    }
}

fn is_distinct_type(program: &Program, ty: Type) -> bool {
    distinct_underlying(program, ty).is_some_and(Type::is_distinct_underlying)
}

fn distinct_underlying(program: &Program, ty: Type) -> Option<Type> {
    let TypeKind::Nominal { declaration, .. } = program.types.kind(ty) else {
        return None;
    };
    declaration_underlying(program, *declaration)
}

fn declaration_underlying(program: &Program, declaration: NominalTypeId) -> Option<Type> {
    program
        .type_declarations
        .iter()
        .find(|candidate| candidate.id == declaration)
        .and_then(|candidate| candidate.underlying_type)
}

fn distinct_underlying_for_layout(program: &Program, layouts: &Layouts, ty: Type) -> Option<Type> {
    let TypeKind::Nominal { declaration, .. } = layouts.kind(ty) else {
        return None;
    };
    declaration_underlying(program, *declaration)
        .filter(|underlying| underlying.is_distinct_underlying())
}

fn is_integer_type(program: &Program, ty: Type) -> bool {
    matches!(program.types.kind(ty), TypeKind::Integer { .. })
}

fn is_float_type(program: &Program, ty: Type) -> bool {
    matches!(program.types.kind(ty), TypeKind::Float { .. })
}

fn is_text_type(program: &Program, ty: Type) -> bool {
    matches!(program.types.kind(ty), TypeKind::String | TypeKind::Bytes)
}

fn integer_signedness(program: &Program, ty: Type) -> Result<bool, CodegenError> {
    match program.types.kind(ty) {
        TypeKind::Integer { signed, .. } => Ok(*signed),
        _ => Err(CodegenError::Internal(
            "expected an integer type during code generation".to_owned(),
        )),
    }
}

fn integer_bits(program: &Program, ty: Type) -> Result<u16, CodegenError> {
    match program.types.kind(ty) {
        TypeKind::Integer { bits, .. } => Ok(*bits),
        _ => Err(CodegenError::Internal(
            "expected an integer type during code generation".to_owned(),
        )),
    }
}

fn signed_min(bits: u16) -> i128 {
    -(1_i128 << (bits - 1))
}

fn create_stack_slot(builder: &mut FunctionBuilder<'_>, layout: scatto_mir::Layout) -> StackSlot {
    let align_shift = layout.align().trailing_zeros() as u8;
    builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        u32::try_from(layout.size()).expect("verified layout fits the stack-slot size"),
        align_shift,
    ))
}

fn sqlite_operation(builtin: BuiltinFunction) -> Option<i32> {
    use scatto_abi::sqlite::*;
    Some(match builtin {
        BuiltinFunction::SqliteOpenReadOnly => SQLITE_OP_OPEN_READ_ONLY,
        BuiltinFunction::SqliteOpenReadWrite => SQLITE_OP_OPEN_READ_WRITE,
        BuiltinFunction::SqliteQuery => SQLITE_OP_QUERY,
        BuiltinFunction::SqliteQueryInt => SQLITE_OP_QUERY_INT,
        BuiltinFunction::SqliteQueryInt2 => SQLITE_OP_QUERY_INT2,
        BuiltinFunction::SqliteExecute => SQLITE_OP_EXECUTE,
        BuiltinFunction::SqliteClose => SQLITE_OP_CLOSE,
        BuiltinFunction::SqlitePrepare => SQLITE_OP_PREPARE,
        BuiltinFunction::SqliteBegin => SQLITE_OP_TRANSACTION_BEGIN,
        BuiltinFunction::SqliteCommit => SQLITE_OP_TRANSACTION_COMMIT,
        BuiltinFunction::SqliteRollback => SQLITE_OP_TRANSACTION_ROLLBACK,
        BuiltinFunction::SqliteStatementQuery => SQLITE_OP_STATEMENT_QUERY,
        BuiltinFunction::SqliteStatementQueryInt2 => SQLITE_OP_STATEMENT_QUERY_INT2,
        BuiltinFunction::SqliteStatementExecute => SQLITE_OP_STATEMENT_EXECUTE,
        BuiltinFunction::SqliteCloseStatement => SQLITE_OP_STATEMENT_CLOSE,
        BuiltinFunction::SqlValueNull => SQLITE_OP_VALUE_NULL,
        BuiltinFunction::SqlValueInt => SQLITE_OP_VALUE_INT,
        BuiltinFunction::SqlValueFloat => SQLITE_OP_VALUE_FLOAT,
        BuiltinFunction::SqlValueText => SQLITE_OP_VALUE_TEXT,
        BuiltinFunction::SqlValueBlob => SQLITE_OP_VALUE_BLOB,
        BuiltinFunction::SqlValueBool => SQLITE_OP_VALUE_BOOL,
        BuiltinFunction::SqlValueAsInt => SQLITE_OP_VALUE_AS_INT,
        BuiltinFunction::SqlValueAsFloat => SQLITE_OP_VALUE_AS_FLOAT,
        BuiltinFunction::SqlValueAsText => SQLITE_OP_VALUE_AS_TEXT,
        BuiltinFunction::SqlValueAsBlob => SQLITE_OP_VALUE_AS_BLOB,
        BuiltinFunction::SqlValueAsBool => SQLITE_OP_VALUE_AS_BOOL,
        BuiltinFunction::SqlValueAsOptionalInt => SQLITE_OP_VALUE_AS_OPTIONAL_INT,
        BuiltinFunction::SqlValueAsOptionalFloat => SQLITE_OP_VALUE_AS_OPTIONAL_FLOAT,
        BuiltinFunction::SqlValueAsOptionalText => SQLITE_OP_VALUE_AS_OPTIONAL_TEXT,
        BuiltinFunction::SqlValueAsOptionalBlob => SQLITE_OP_VALUE_AS_OPTIONAL_BLOB,
        BuiltinFunction::SqlValueAsOptionalBool => SQLITE_OP_VALUE_AS_OPTIONAL_BOOL,
        BuiltinFunction::SqlValueIsNull => SQLITE_OP_VALUE_IS_NULL,
        BuiltinFunction::SqlKindNull => SQLITE_OP_KIND_NULL,
        BuiltinFunction::SqlKindInt => SQLITE_OP_KIND_INT,
        BuiltinFunction::SqlKindFloat => SQLITE_OP_KIND_FLOAT,
        BuiltinFunction::SqlKindText => SQLITE_OP_KIND_TEXT,
        BuiltinFunction::SqlKindBlob => SQLITE_OP_KIND_BLOB,
        BuiltinFunction::SqlKindBool => SQLITE_OP_KIND_BOOL,
        BuiltinFunction::SqlKindNullable => SQLITE_OP_KIND_NULLABLE,
        BuiltinFunction::SqlValidateRow => SQLITE_OP_VALIDATE_ROW,
        _ => return None,
    })
}

fn sqlite_optional_codec(builtin: BuiltinFunction) -> bool {
    matches!(
        builtin,
        BuiltinFunction::SqlValueAsOptionalInt
            | BuiltinFunction::SqlValueAsOptionalFloat
            | BuiltinFunction::SqlValueAsOptionalText
            | BuiltinFunction::SqlValueAsOptionalBlob
            | BuiltinFunction::SqlValueAsOptionalBool
    )
}

fn sqlite_value_builtin(builtin: BuiltinFunction) -> bool {
    builtin.is_sql_value_codec()
        || matches!(
            builtin,
            BuiltinFunction::SqlKindNull
                | BuiltinFunction::SqlKindInt
                | BuiltinFunction::SqlKindFloat
                | BuiltinFunction::SqlKindText
                | BuiltinFunction::SqlKindBlob
                | BuiltinFunction::SqlKindBool
                | BuiltinFunction::SqlKindNullable
                | BuiltinFunction::SqlValidateRow
        )
}

fn usize_to_i64(value: usize) -> Result<i64, CodegenError> {
    i64::try_from(value).map_err(|_| CodegenError::Internal("layout size exceeds i64".to_owned()))
}

fn map_block(id: BlockId, blocks: &[Block]) -> Result<Block, CodegenError> {
    blocks
        .get(id.as_u32() as usize)
        .copied()
        .ok_or_else(|| CodegenError::Internal(format!("missing MIR block {}", id.as_u32())))
}

fn slot(slots: &[Option<StackSlot>], id: LocalId) -> Result<Option<StackSlot>, CodegenError> {
    slots
        .get(id.as_u32() as usize)
        .copied()
        .ok_or_else(|| CodegenError::Internal(format!("missing MIR local {}", id.as_u32())))
}

fn find_local(function: &Function, id: LocalId) -> Result<&scatto_mir::Local, CodegenError> {
    function
        .locals
        .get(id.as_u32() as usize)
        .filter(|local| local.id == id)
        .ok_or_else(|| CodegenError::Internal(format!("missing MIR local {}", id.as_u32())))
}

fn internal_symbol(id: FunctionId) -> String {
    format!("{INTERNAL_SYMBOL_PREFIX}{}", id.as_u32())
}

#[cfg(test)]
mod tests {
    use scatto_mir::{
        AsyncFrame, AsyncFrameField, AsyncFrameFieldKind, AsyncResumePoint, Local, LocalKind,
        Signature, TrapCode, TypeTable,
    };

    use super::*;

    fn scalar_program(value: i64) -> Program {
        Program {
            types: TypeTable::default(),
            type_declarations: Vec::new(),
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.sctt".to_owned(),
                module_path: "main".to_owned(),
                name: "main".to_owned(),
                is_async: false,
                async_frame: None,
                signature: Signature {
                    parameters: Vec::new(),
                    return_type: Type::Int,
                },
                params: Vec::new(),
                locals: Vec::new(),
                entry: BlockId::new(0),
                blocks: vec![scatto_mir::Block {
                    id: BlockId::new(0),
                    instructions: vec![Inst::Const {
                        result: ValueId::new(0),
                        value: Constant::Integer {
                            value: i128::from(value),
                            ty: Type::Int,
                        },
                    }],
                    terminator: Terminator::Return(Some(ValueId::new(0))),
                }],
            }],
        }
    }

    fn unit_program() -> Program {
        Program {
            types: TypeTable::default(),
            type_declarations: Vec::new(),
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.sctt".to_owned(),
                module_path: "main".to_owned(),
                name: "main".to_owned(),
                is_async: false,
                async_frame: None,
                signature: Signature {
                    parameters: Vec::new(),
                    return_type: Type::Unit,
                },
                params: Vec::new(),
                locals: Vec::new(),
                entry: BlockId::new(0),
                blocks: vec![scatto_mir::Block {
                    id: BlockId::new(0),
                    instructions: Vec::new(),
                    terminator: Terminator::Return(None),
                }],
            }],
        }
    }

    #[test]
    fn toml_schema_result_root_descriptor_scans_only_managed_payloads() {
        let program = unit_program();
        let layouts = Layouts::new(&program).expect("layouts");
        assert!(contains_managed(&program, &layouts, Type::TomlSchemaError).expect("managed"));
        assert!(contains_managed(&program, &layouts, Type::TomlSchemaResult).expect("managed"));

        let descriptor = root_descriptor_node(&program, &layouts, Type::TomlSchemaResult, 0)
            .expect("schema result root descriptor");
        let RootDescriptorNode::Enum {
            size,
            align,
            variants,
        } = descriptor
        else {
            panic!("TomlSchemaResult must use a tagged root descriptor");
        };
        assert_eq!((size, align), (24, 8));
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[0].len(), 1);
        assert_eq!(variants[0][0].0, 8);
        let RootDescriptorNode::Enum {
            size: error_size,
            align: error_align,
            variants: error_variants,
        } = &variants[0][0].1
        else {
            panic!("TomlSchemaError payload must use a tagged root descriptor");
        };
        assert_eq!((*error_size, *error_align), (16, 8));
        assert_eq!(error_variants.len(), 6);
        assert!(error_variants[0].is_empty(), "Syntax carries only an Int");
        for variant in &error_variants[1..=4] {
            assert_eq!(variant.len(), 1);
            assert_eq!(variant[0].0, 8);
            assert!(matches!(
                &variant[0].1,
                RootDescriptorNode::Pointer { size: 8, align: 8 }
            ));
        }
        assert!(error_variants[5].is_empty(), "Limit carries no payload");
        assert_eq!(variants[1].len(), 1);
        assert_eq!(variants[1][0].0, 8);
        assert!(matches!(
            &variants[1][0].1,
            RootDescriptorNode::Pointer { size: 8, align: 8 }
        ));
    }

    fn time_sleep_program() -> Program {
        let mut types = TypeTable::default();
        let result_type = types.result(Type::Unit, Type::TaskError);
        let task_type = types.task(result_type);
        let frame_payload = types.tuple(vec![Type::Unit]);
        let mut program = Program {
            types,
            type_declarations: Vec::new(),
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.sctt".to_owned(),
                module_path: "main".to_owned(),
                name: "main".to_owned(),
                is_async: true,
                async_frame: None,
                signature: Signature {
                    parameters: Vec::new(),
                    return_type: Type::Unit,
                },
                params: Vec::new(),
                locals: vec![
                    Local {
                        id: LocalId::new(0),
                        name: None,
                        ty: task_type,
                        kind: LocalKind::Temporary,
                    },
                    Local {
                        id: LocalId::new(1),
                        name: None,
                        ty: result_type,
                        kind: LocalKind::Temporary,
                    },
                ],
                entry: BlockId::new(0),
                blocks: vec![
                    scatto_mir::Block {
                        id: BlockId::new(0),
                        instructions: vec![
                            Inst::Const {
                                result: ValueId::new(0),
                                value: Constant::Integer {
                                    value: 7,
                                    ty: Type::Int,
                                },
                            },
                            Inst::TimeSleep {
                                result: ValueId::new(1),
                                delay: ValueId::new(0),
                                payload: result_type,
                            },
                            Inst::StoreLocal {
                                local: LocalId::new(0),
                                value: ValueId::new(1),
                            },
                        ],
                        terminator: Terminator::Goto(BlockId::new(1)),
                    },
                    scatto_mir::Block {
                        id: BlockId::new(1),
                        instructions: vec![
                            Inst::LoadLocal {
                                result: ValueId::new(2),
                                local: LocalId::new(0),
                            },
                            Inst::TaskAwait {
                                result: ValueId::new(3),
                                task: ValueId::new(2),
                                destination: LocalId::new(1),
                            },
                        ],
                        terminator: Terminator::Return(None),
                    },
                ],
            }],
        };
        program.functions[0].async_frame = Some(AsyncFrame {
            version: scatto_mir::ASYNC_FRAME_VERSION,
            payload: frame_payload,
            size: 32,
            align: 8,
            source_end: 0,
            result_offset: 0,
            resume_state_count: 1,
            fields: vec![
                AsyncFrameField {
                    offset: 0,
                    ty: Type::Unit,
                    kind: AsyncFrameFieldKind::Result,
                },
                AsyncFrameField {
                    offset: 0,
                    ty: Type::U32,
                    kind: AsyncFrameFieldKind::Header { index: 0 },
                },
                AsyncFrameField {
                    offset: 4,
                    ty: Type::U32,
                    kind: AsyncFrameFieldKind::Header { index: 1 },
                },
                AsyncFrameField {
                    offset: 8,
                    ty: Type::U32,
                    kind: AsyncFrameFieldKind::Header { index: 2 },
                },
                AsyncFrameField {
                    offset: 12,
                    ty: Type::U32,
                    kind: AsyncFrameFieldKind::Header { index: 3 },
                },
                AsyncFrameField {
                    offset: 16,
                    ty: task_type,
                    kind: AsyncFrameFieldKind::Local {
                        local: LocalId::new(0),
                    },
                },
                AsyncFrameField {
                    offset: 24,
                    ty: result_type,
                    kind: AsyncFrameFieldKind::Local {
                        local: LocalId::new(1),
                    },
                },
            ],
            resume_points: vec![AsyncResumePoint {
                state: 1,
                block: BlockId::new(1),
                instruction: 0,
            }],
        });
        program
    }

    #[test]
    fn time_sleep_task_uses_the_declared_runtime_import() {
        let object =
            emit_program_object(&time_sleep_program(), None).expect("time.sleep async object");
        assert!(object_has_symbol(
            &object,
            scatto_abi::RUNTIME_TIME_SLEEP_SYMBOL
        ));
    }

    #[test]
    fn process_call_roots_both_result_variants_and_imports_the_runtime() {
        use scatto_abi::process_bridge::{
            PROCESS_ERROR_DETAIL_OFFSET, PROCESS_RESULT_PAYLOAD_OFFSET, PROCESS_RESULT_SIZE,
            PROCESS_TASK_PAYLOAD_SIZE,
        };

        let mut program = unit_program();
        let instructions = &mut program.functions[0].blocks[0].instructions;
        let arguments = [
            ValueId::new(0),
            ValueId::new(1),
            ValueId::new(2),
            ValueId::new(3),
            ValueId::new(4),
        ];
        for (result, value) in arguments.into_iter().zip(["worker", "hash", "echo", "{}"]) {
            instructions.push(Inst::StringLiteral {
                result,
                value: value.to_owned(),
            });
        }
        instructions.push(Inst::Const {
            result: arguments[4],
            value: Constant::Integer {
                value: 200,
                ty: Type::Int,
            },
        });
        instructions.push(Inst::ProcessCall {
            result: ValueId::new(5),
            arguments,
        });

        let layouts = Layouts::new(&program).expect("layouts");
        let required = collect_function_root_types(&program, &layouts, &program.functions[0])
            .expect("required roots");
        assert!(required.contains_key(&Type::ProcessTaskPayload));
        let descriptor = root_descriptor_node(&program, &layouts, Type::ProcessTaskPayload, 0)
            .expect("process task root descriptor");
        let RootDescriptorNode::Struct {
            size,
            align,
            fields,
        } = descriptor
        else {
            panic!("process task payload must have a struct descriptor");
        };
        assert_eq!((size, align), (PROCESS_TASK_PAYLOAD_SIZE, 8));
        let [(0, result)] = fields.as_slice() else {
            panic!("process task payload must root its result field");
        };
        let RootDescriptorNode::Enum {
            size,
            align,
            variants,
        } = result
        else {
            panic!("process result must have a tagged root descriptor");
        };
        assert_eq!((*size, *align), (PROCESS_RESULT_SIZE, 8));
        let [err, ok] = variants.as_slice() else {
            panic!("process result must have two tags");
        };
        assert!(matches!(
            ok.as_slice(),
            [(
                PROCESS_RESULT_PAYLOAD_OFFSET,
                RootDescriptorNode::Pointer { size: 8, align: 8 }
            )]
        ));
        let [(PROCESS_RESULT_PAYLOAD_OFFSET, RootDescriptorNode::Struct { fields, .. })] =
            err.as_slice()
        else {
            panic!("process error must have a descriptor for its tuple");
        };
        let detail_offset = PROCESS_ERROR_DETAIL_OFFSET - PROCESS_RESULT_PAYLOAD_OFFSET;
        assert!(matches!(
            fields.as_slice(),
            [(offset, RootDescriptorNode::Pointer { size: 8, align: 8 })] if *offset == detail_offset
        ));

        for profile in [CodegenProfile::Debug, CodegenProfile::Release] {
            let object = emit_program_object_with_profile(&program, None, profile)
                .expect("std.process.call object");
            assert!(object_has_symbol(
                &object,
                scatto_abi::RUNTIME_PROCESS_CALL_SYMBOL
            ));
        }
    }

    #[test]
    fn scalar_local_ssa_policy_is_conservative() {
        let mut program = scalar_program(0);
        let tuple = program.types.tuple(vec![Type::Int, Type::Bool]);
        let local = |id, ty, kind| Local {
            id: LocalId::new(id),
            name: None,
            ty,
            kind,
        };
        program.functions[0].locals = vec![
            local(0, Type::Int, LocalKind::Parameter),
            local(1, Type::Bool, LocalKind::Let),
            local(2, Type::Int, LocalKind::Temporary),
            local(3, Type::Int, LocalKind::Using),
            local(4, Type::Unit, LocalKind::Let),
            local(5, Type::String, LocalKind::Let),
            local(6, tuple, LocalKind::Let),
        ];
        let layouts = Layouts::new(&program).expect("layouts");
        let function = &program.functions[0];

        for id in [0, 1, 2] {
            assert!(
                scalar_local_variable_eligible(
                    &program,
                    &layouts,
                    function,
                    &function.locals[id],
                    true,
                )
                .expect("eligibility")
            );
        }
        for id in [3, 4, 5, 6] {
            assert!(
                !scalar_local_variable_eligible(
                    &program,
                    &layouts,
                    function,
                    &function.locals[id],
                    true,
                )
                .expect("eligibility")
            );
        }

        program.functions[0].is_async = true;
        let function = &program.functions[0];
        assert!(
            !scalar_local_variable_eligible(
                &program,
                &layouts,
                function,
                &function.locals[0],
                true,
            )
            .expect("async eligibility")
        );
        assert!(
            !scalar_local_variable_eligible(
                &program,
                &layouts,
                function,
                &function.locals[0],
                false,
            )
            .expect("disabled eligibility")
        );
    }

    fn container_read_program(map_key: Type) -> Program {
        let mut types = TypeTable::default();
        let array_ty = types.array(Type::Int);
        let option_int = types.option(Type::Int);
        let map_ty = types.map(map_key, Type::Int);
        let option_map_value = types.option(Type::Int);
        let mut instructions = vec![
            Inst::ArrayEmpty {
                result: ValueId::new(0),
                element: Type::Int,
            },
            Inst::Const {
                result: ValueId::new(1),
                value: Constant::Integer {
                    value: 42,
                    ty: Type::Int,
                },
            },
            Inst::ArrayPush {
                result: ValueId::new(2),
                array: ValueId::new(0),
                value: ValueId::new(1),
            },
            Inst::ArrayLen {
                result: ValueId::new(3),
                array: ValueId::new(2),
            },
            Inst::Const {
                result: ValueId::new(4),
                value: Constant::Integer {
                    value: 0,
                    ty: Type::Int,
                },
            },
            Inst::ArrayGet {
                result: ValueId::new(5),
                array: ValueId::new(2),
                index: ValueId::new(4),
            },
            Inst::MapEmpty {
                result: ValueId::new(6),
                key: map_key,
                value: Type::Int,
            },
        ];
        let key_value = match map_key {
            Type::String => {
                instructions.push(Inst::StringLiteral {
                    result: ValueId::new(7),
                    value: "key".to_owned(),
                });
                ValueId::new(7)
            }
            Type::Bytes => {
                instructions.push(Inst::StringLiteral {
                    result: ValueId::new(7),
                    value: "key".to_owned(),
                });
                instructions.push(Inst::TextToUtf8 {
                    result: ValueId::new(8),
                    argument: ValueId::new(7),
                });
                ValueId::new(8)
            }
            _ => {
                instructions.push(Inst::Const {
                    result: ValueId::new(7),
                    value: Constant::Integer {
                        value: 7,
                        ty: map_key,
                    },
                });
                ValueId::new(7)
            }
        };
        instructions.extend([
            Inst::MapInsert {
                result: ValueId::new(9),
                map: ValueId::new(6),
                key: key_value,
                value: ValueId::new(1),
            },
            Inst::MapLen {
                result: ValueId::new(11),
                map: ValueId::new(9),
            },
            Inst::MapGet {
                result: ValueId::new(10),
                map: ValueId::new(9),
                key: key_value,
            },
        ]);
        Program {
            types,
            type_declarations: Vec::new(),
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.sctt".to_owned(),
                module_path: "main".to_owned(),
                name: "main".to_owned(),
                is_async: false,
                async_frame: None,
                signature: Signature {
                    parameters: Vec::new(),
                    return_type: Type::Unit,
                },
                params: Vec::new(),
                locals: vec![
                    Local {
                        id: LocalId::new(0),
                        name: None,
                        ty: array_ty,
                        kind: LocalKind::Temporary,
                    },
                    Local {
                        id: LocalId::new(1),
                        name: None,
                        ty: option_int,
                        kind: LocalKind::Temporary,
                    },
                    Local {
                        id: LocalId::new(2),
                        name: None,
                        ty: map_ty,
                        kind: LocalKind::Temporary,
                    },
                    Local {
                        id: LocalId::new(3),
                        name: None,
                        ty: option_map_value,
                        kind: LocalKind::Temporary,
                    },
                ],
                entry: BlockId::new(0),
                blocks: vec![scatto_mir::Block {
                    id: BlockId::new(0),
                    instructions,
                    terminator: Terminator::Return(None),
                }],
            }],
        }
    }

    fn map_only_read_program() -> Program {
        let mut program = container_read_program(Type::Int);
        program.functions[0].blocks[0]
            .instructions
            .retain(|instruction| {
                !matches!(
                    instruction,
                    Inst::ArrayEmpty { .. }
                        | Inst::ArrayPush { .. }
                        | Inst::ArrayLen { .. }
                        | Inst::ArrayGet { .. }
                )
            });
        program
    }

    fn object_has_symbol(object: &[u8], symbol: &str) -> bool {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_OBJECT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "scatto-container-read-{}-{}.o",
            std::process::id(),
            NEXT_OBJECT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, object).expect("write native object for symbol inspection");
        let output = std::process::Command::new("nm")
            .args(["-u", "-j"])
            .arg(&path)
            .output()
            .expect("run nm to inspect native undefined symbols");
        let _ = std::fs::remove_file(path);
        assert!(
            output.status.success(),
            "nm failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|name| name.trim_start_matches('_') == symbol)
    }

    #[test]
    fn native_debug_release_and_switch_select_trusted_reads_safely() {
        let int_program = container_read_program(Type::Int);
        let debug = emit_program_object_with_profile_and_trusted_access(
            &int_program,
            None,
            CodegenProfile::Debug,
            true,
            true,
        )
        .expect("Debug object");
        for symbol in [
            scatto_abi::RUNTIME_ARRAY_LEN_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_SYMBOL,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL,
            scatto_abi::RUNTIME_MAP_LEN_SYMBOL,
        ] {
            assert!(
                object_has_symbol(&debug, symbol),
                "missing checked {symbol}"
            );
        }
        for symbol in [
            scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL,
        ] {
            assert!(!object_has_symbol(&debug, symbol), "Debug emitted {symbol}");
        }

        let release = emit_program_object_with_profile_and_trusted_access(
            &int_program,
            None,
            CodegenProfile::Release,
            true,
            false,
        )
        .expect("Release object");
        for symbol in [
            scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
        ] {
            assert!(
                object_has_symbol(&release, symbol),
                "missing trusted {symbol}"
            );
        }
        assert!(object_has_symbol(
            &release,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL
        ));
        assert!(!object_has_symbol(
            &release,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));

        let release_with_map = emit_program_object_with_profile_and_trusted_access(
            &int_program,
            None,
            CodegenProfile::Release,
            true,
            true,
        )
        .expect("Release object with trusted Map opt-in");
        for symbol in [
            scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL,
        ] {
            assert!(
                object_has_symbol(&release_with_map, symbol),
                "missing {symbol}"
            );
        }

        let switch_off = emit_program_object_with_profile_and_trusted_access(
            &int_program,
            None,
            CodegenProfile::Release,
            false,
            true,
        )
        .expect("Release object with trusted-access switch off");
        for symbol in [
            scatto_abi::RUNTIME_ARRAY_LEN_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_SYMBOL,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL,
        ] {
            assert!(
                object_has_symbol(&switch_off, symbol),
                "missing checked {symbol}"
            );
        }
        assert!(!object_has_symbol(
            &switch_off,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));

        let string_program = container_read_program(Type::String);
        let string_release = emit_program_object_with_profile_and_trusted_access(
            &string_program,
            None,
            CodegenProfile::Release,
            true,
            true,
        )
        .expect("Release String-key object");
        assert!(object_has_symbol(
            &string_release,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL
        ));
        assert!(!object_has_symbol(
            &string_release,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));

        let bytes_program = container_read_program(Type::Bytes);
        let bytes_release = emit_program_object_with_profile_and_trusted_access(
            &bytes_program,
            None,
            CodegenProfile::Release,
            true,
            true,
        )
        .expect("Release Bytes-key object");
        assert!(object_has_symbol(
            &bytes_release,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL
        ));
        assert!(!object_has_symbol(
            &bytes_release,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));
    }

    #[test]
    fn trusted_array_imports_are_only_declared_for_array_reads() {
        let program = map_only_read_program();
        assert!(!program_uses_trusted_array_reads(&program));

        let off = emit_program_object_with_profile_and_trusted_access(
            &program,
            None,
            CodegenProfile::Release,
            false,
            false,
        )
        .expect("Map-only Release object with trusted reads off");
        let array_only = emit_program_object_with_profile_and_trusted_access(
            &program,
            None,
            CodegenProfile::Release,
            true,
            false,
        )
        .expect("Map-only Release object with Array reads enabled");

        for symbol in [
            scatto_abi::RUNTIME_ARRAY_LEN_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL,
            scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL,
        ] {
            assert_eq!(
                object_has_symbol(&off, symbol),
                object_has_symbol(&array_only, symbol),
                "Map-only trusted switch changed Array import {symbol}"
            );
        }
        assert!(object_has_symbol(
            &off,
            scatto_abi::RUNTIME_ARRAY_LEN_SYMBOL
        ));
        assert!(object_has_symbol(
            &off,
            scatto_abi::RUNTIME_ARRAY_GET_SYMBOL
        ));
        assert!(!object_has_symbol(
            &array_only,
            scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL
        ));
        assert!(!object_has_symbol(
            &array_only,
            scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL
        ));

        let map_opt_in = emit_program_object_with_profile_and_trusted_access(
            &program,
            None,
            CodegenProfile::Release,
            true,
            true,
        )
        .expect("Map-only Release object with Map opt-in");
        assert!(object_has_symbol(
            &map_opt_in,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));
        assert!(!object_has_symbol(
            &map_opt_in,
            scatto_abi::RUNTIME_ARRAY_LEN_TRUSTED_SYMBOL
        ));
        assert!(!object_has_symbol(
            &map_opt_in,
            scatto_abi::RUNTIME_ARRAY_GET_TRUSTED_SYMBOL
        ));
    }

    #[test]
    fn trusted_access_switch_changes_release_cache_identity() {
        let array_only =
            optimization_identity_with_trusted_access(CodegenProfile::Release, true, false, true);
        let all_enabled =
            optimization_identity_with_trusted_access(CodegenProfile::Release, true, true, true);
        let disabled =
            optimization_identity_with_trusted_access(CodegenProfile::Release, false, false, true);
        assert_ne!(array_only, all_enabled);
        assert_ne!(array_only, disabled);
        assert_ne!(all_enabled, disabled);
        assert_eq!(
            optimization_identity_with_switches(CodegenProfile::Debug, true, true, true, true),
            optimization_identity_with_switches(CodegenProfile::Debug, false, false, true, true)
        );
    }

    #[test]
    fn scalar_local_ssa_switch_defaults_on_and_accepts_disable_values() {
        assert!(scalar_local_ssa_enabled_from(None));
        assert!(scalar_local_ssa_enabled_from(Some("1")));
        assert!(scalar_local_ssa_enabled_from(Some("true")));
        assert!(!scalar_local_ssa_enabled_from(Some("0")));
        assert!(!scalar_local_ssa_enabled_from(Some("off")));
        assert!(!scalar_local_ssa_enabled_from(Some("false")));
    }

    #[test]
    fn scalar_local_ssa_switch_changes_debug_and_release_cache_identity() {
        for profile in [CodegenProfile::Debug, CodegenProfile::Release] {
            let enabled = optimization_identity_with_switches(profile, true, false, true, true);
            let disabled = optimization_identity_with_switches(profile, true, false, false, true);
            assert_ne!(enabled, disabled, "{profile:?} cache identity");
        }
    }

    #[test]
    fn condition_switch_defaults_on_and_accepts_disable_values() {
        assert!(condition_branches_enabled_from(None));
        assert!(condition_branches_enabled_from(Some("1")));
        assert!(condition_branches_enabled_from(Some("true")));
        assert!(!condition_branches_enabled_from(Some("0")));
        assert!(!condition_branches_enabled_from(Some("off")));
        assert!(!condition_branches_enabled_from(Some("false")));
    }

    #[test]
    fn condition_switch_changes_debug_and_release_cache_identity() {
        for profile in [CodegenProfile::Debug, CodegenProfile::Release] {
            let enabled = optimization_identity_with_switches(profile, true, false, true, true);
            let disabled = optimization_identity_with_switches(profile, true, false, true, false);
            assert_ne!(enabled, disabled, "{profile:?} cache identity");
        }
    }

    #[test]
    fn async_scalar_map_reads_do_not_request_trusted_runtime_import() {
        let mut program = container_read_program(Type::Int);
        program.functions[0].is_async = true;
        let layouts = Layouts::new(&program).expect("container layouts");
        assert!(
            !program_uses_trusted_map_get(&program, &layouts).expect("analyze trusted map imports")
        );
    }

    #[test]
    fn trusted_map_import_detection_handles_map_parameters_loaded_from_locals() {
        fn map_parameter_program(map_key: Type) -> Program {
            let mut program = container_read_program(map_key);
            let map_ty = program.functions[0].locals[2].ty;
            let option_int = program
                .types
                .option_type(Type::Int)
                .expect("map value option type");
            let key_instruction = if map_key == Type::String {
                Inst::StringLiteral {
                    result: ValueId::new(1),
                    value: "key".to_owned(),
                }
            } else {
                Inst::Const {
                    result: ValueId::new(1),
                    value: Constant::Integer {
                        value: 7,
                        ty: map_key,
                    },
                }
            };
            let function = &mut program.functions[0];
            function.signature.parameters = vec![map_ty];
            function.params = vec![LocalId::new(0)];
            function.locals = vec![
                Local {
                    id: LocalId::new(0),
                    name: Some("map".to_owned()),
                    ty: map_ty,
                    kind: LocalKind::Parameter,
                },
                Local {
                    id: LocalId::new(1),
                    name: None,
                    ty: option_int,
                    kind: LocalKind::Temporary,
                },
            ];
            function.blocks[0].instructions = vec![
                Inst::LoadLocal {
                    result: ValueId::new(0),
                    local: LocalId::new(0),
                },
                key_instruction,
                Inst::MapGet {
                    result: ValueId::new(2),
                    map: ValueId::new(0),
                    key: ValueId::new(1),
                },
            ];
            program
        }

        let program = map_parameter_program(Type::Int);

        let layouts = Layouts::new(&program).expect("container layouts");
        assert!(
            program_uses_trusted_map_get(&program, &layouts).expect("analyze trusted map imports")
        );
        let object = emit_program_object_with_profile_and_trusted_access(
            &program,
            None,
            CodegenProfile::Release,
            true,
            true,
        )
        .expect("sync Map parameter Release object");
        assert!(object_has_symbol(
            &object,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));

        let string_program = map_parameter_program(Type::String);
        let layouts = Layouts::new(&string_program).expect("String map parameter layouts");
        assert!(
            !program_uses_trusted_map_get(&string_program, &layouts)
                .expect("analyze String-key map imports")
        );
        let object = emit_program_object_with_profile_and_trusted_access(
            &string_program,
            None,
            CodegenProfile::Release,
            true,
            true,
        )
        .expect("sync String-key Map parameter Release object");
        assert!(object_has_symbol(
            &object,
            scatto_abi::RUNTIME_MAP_GET_SYMBOL
        ));
        assert!(!object_has_symbol(
            &object,
            scatto_abi::RUNTIME_MAP_GET_TRUSTED_SYMBOL
        ));
    }

    #[test]
    fn native_export_symbols_are_strictly_validated() {
        let function = FunctionId::new(0);
        assert!(NativeExport::new(function, "scatto_test").is_ok());
        assert_eq!(
            NativeExport::new(function, ""),
            Err(NativeExportError::EmptySymbol)
        );
        assert_eq!(
            NativeExport::new(function, "1invalid"),
            Err(NativeExportError::InvalidSymbol)
        );
        assert_eq!(
            NativeExport::new(function, "invalid-name"),
            Err(NativeExportError::InvalidSymbol)
        );
        assert_eq!(
            NativeExport::new(function, "scatto_fn_0"),
            Err(NativeExportError::ReservedPrefix(INTERNAL_SYMBOL_PREFIX))
        );
        assert_eq!(
            NativeExport::new(function, "scatto_rt_trap"),
            Err(NativeExportError::ReservedPrefix(RUNTIME_SYMBOL_PREFIX))
        );
        assert_eq!(
            NativeExport::new(function, "x".repeat(MAX_SYMBOL_BYTES + 1)),
            Err(NativeExportError::SymbolTooLong)
        );
    }

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    #[test]
    fn verified_program_object_is_nonempty_and_deterministic() {
        let program = scalar_program(42);
        let export = NativeExport::new(FunctionId::new(0), "main").unwrap();
        let first = emit_program_object(&program, Some(&export)).unwrap();
        let second = emit_program_object(&program, Some(&export)).unwrap();

        assert!(!first.is_empty());
        assert_eq!(first, second);
        let expected_magic = if cfg!(target_os = "macos") {
            &[0xcf, 0xfa, 0xed, 0xfe]
        } else {
            &[0x7f, b'E', b'L', b'F']
        };
        assert_eq!(&first[..4], expected_magic);
    }

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    #[test]
    fn unit_export_wrapper_has_a_void_c_abi() {
        let program = unit_program();
        let export = NativeExport::new(FunctionId::new(0), "main").unwrap();

        let object = emit_program_object(&program, Some(&export)).unwrap();

        assert!(!object.is_empty());
    }

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    #[test]
    fn invalid_mir_is_rejected_before_object_emission() {
        let mut program = scalar_program(42);
        program.functions[0].blocks[0].terminator = Terminator::Goto(BlockId::new(1));

        assert!(matches!(
            emit_program_object(&program, None),
            Err(CodegenError::InvalidMir(_))
        ));
    }

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    #[test]
    fn export_requires_an_existing_parameterless_function() {
        let program = scalar_program(42);
        let missing = NativeExport::new(FunctionId::new(1), "missing").unwrap();
        assert!(matches!(
            emit_program_object(&program, Some(&missing)),
            Err(CodegenError::InvalidExport(_))
        ));

        let mut parameterized = scalar_program(42);
        parameterized.functions[0].signature.parameters = vec![Type::Int];
        parameterized.functions[0].params = vec![LocalId::new(0)];
        parameterized.functions[0].locals = vec![scatto_mir::Local {
            id: LocalId::new(0),
            name: Some("value".to_owned()),
            ty: Type::Int,
            kind: scatto_mir::LocalKind::Parameter,
        }];
        parameterized.functions[0].blocks[0].instructions = vec![Inst::LoadLocal {
            result: ValueId::new(0),
            local: LocalId::new(0),
        }];
        let parameterized_export = NativeExport::new(FunctionId::new(0), "parameterized").unwrap();
        assert!(matches!(
            emit_program_object(&parameterized, Some(&parameterized_export)),
            Err(CodegenError::InvalidExport(message)) if message.contains("has parameters")
        ));
    }

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    #[test]
    fn trap_terminator_has_a_non_fallthrough_native_path() {
        let mut program = scalar_program(0);
        program.functions[0].blocks[0].instructions.clear();
        program.functions[0].blocks[0].terminator = Terminator::Trap(TrapCode::IntegerOverflow);

        let object = emit_program_object(&program, None).unwrap();
        assert!(!object.is_empty());
    }

    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    #[test]
    fn program_emission_reports_the_unsupported_target() {
        assert!(matches!(
            emit_program_object(&scalar_program(42), None),
            Err(CodegenError::UnsupportedTarget(_))
        ));
    }
}
