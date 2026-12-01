mod backend;

use std::error::Error;
use std::fmt;

use cranelift_codegen::Context;
use cranelift_codegen::ir::{AbiParam, Function, InstBuilder, Signature, UserFuncName, types};
use cranelift_codegen::settings;
use cranelift_codegen::settings::Configurable;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};

pub use backend::{
    CodegenProfile, NativeExport, NativeExportError, NativeExportMode, emit_program_object,
    emit_program_object_with_profile, optimization_identity,
};

const SUPPORTED_TRIPLES: &[&str] = &["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"];
const OBJECT_NAME: &str = "scatto_bootstrap";
const PRINTED_VALUE: i64 = 42;
const EXIT_VALUE: i32 = 42;

pub(crate) fn is_supported_target(triple: &str) -> bool {
    SUPPORTED_TRIPLES.contains(&triple)
}

#[derive(Debug)]
pub enum CodegenError {
    UnsupportedTarget(String),
    InvalidExport(String),
    InvalidMir(scatto_mir::VerifyError),
    Module(String),
    Emit(String),
    Internal(String),
}

impl fmt::Display for CodegenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedTarget(triple) => write!(
                formatter,
                "native backend supports only {}; host target is {triple}",
                SUPPORTED_TRIPLES.join(", ")
            ),
            Self::InvalidExport(message) => {
                write!(formatter, "invalid native export: {message}")
            }
            Self::InvalidMir(error) => write!(formatter, "MIR verification failed: {error}"),
            Self::Module(message) => write!(formatter, "Cranelift module error: {message}"),
            Self::Emit(message) => write!(formatter, "cannot emit native object: {message}"),
            Self::Internal(message) => {
                write!(formatter, "native backend invariant failed: {message}")
            }
        }
    }
}

impl Error for CodegenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidMir(error) => Some(error),
            _ => None,
        }
    }
}

/// Emits the deterministic M0.2 bootstrap native object.
///
/// Generated code calls the real runtime helper declared in `scatto-abi`, then
/// exits with 42. Language lowering and MIR integration are intentionally not
/// part of this backend spike.
pub fn emit_bootstrap_object() -> Result<Vec<u8>, CodegenError> {
    let isa_builder =
        cranelift_native::builder().map_err(|error| CodegenError::Module(error.to_owned()))?;
    let mut flag_builder = settings::builder();
    flag_builder
        .enable("is_pic")
        .map_err(|error| CodegenError::Module(error.to_string()))?;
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

    let mut entry_signature = Signature::new(call_conv);
    entry_signature.returns.push(AbiParam::new(types::I32));
    let entry_id = module
        .declare_function(
            scatto_abi::ENTRYPOINT_SYMBOL,
            Linkage::Export,
            &entry_signature,
        )
        .map_err(|error| CodegenError::Module(error.to_string()))?;

    let mut print_signature = Signature::new(call_conv);
    print_signature.params.push(AbiParam::new(types::I64));
    let print_id = module
        .declare_function(
            scatto_abi::RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
            Linkage::Import,
            &print_signature,
        )
        .map_err(|error| CodegenError::Module(error.to_string()))?;

    let mut context = Context::new();
    context.func =
        Function::with_name_signature(UserFuncName::user(0, entry_id.as_u32()), entry_signature);
    let mut builder_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let print_function = module.declare_func_in_func(print_id, builder.func);
        let printed_value = builder.ins().iconst(types::I64, PRINTED_VALUE);
        builder.ins().call(print_function, &[printed_value]);

        let exit_value = builder.ins().iconst(types::I32, i64::from(EXIT_VALUE));
        builder.ins().return_(&[exit_value]);
        builder.seal_all_blocks();
    }

    module
        .define_function(entry_id, &mut context)
        .map_err(|error| CodegenError::Module(error.to_string()))?;
    module.clear_context(&mut context);

    module
        .finish()
        .emit()
        .map_err(|error| CodegenError::Emit(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    #[test]
    fn bootstrap_object_is_nonempty_and_deterministic() {
        let first = emit_bootstrap_object().unwrap();
        let second = emit_bootstrap_object().unwrap();

        assert!(!first.is_empty());
        assert_eq!(first, second);
        let expected_magic = if cfg!(target_os = "macos") {
            &[0xcf, 0xfa, 0xed, 0xfe]
        } else {
            &[0x7f, b'E', b'L', b'F']
        };
        assert_eq!(&first[..4], expected_magic);
    }

    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    #[test]
    fn unsupported_target_is_explicit() {
        match emit_bootstrap_object() {
            Err(CodegenError::UnsupportedTarget(message)) => {
                assert!(!message.is_empty());
            }
            other => panic!("expected unsupported target, got {other:?}"),
        }
    }
}
