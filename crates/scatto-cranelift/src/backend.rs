use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use cranelift_codegen::Context;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    AbiParam, Block, FuncRef, Function as ClifFunction, InstBuilder, Signature as ClifSignature,
    StackSlot, StackSlotData, StackSlotKind, TrapCode as ClifTrapCode, UserFuncName, types,
};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings;
use cranelift_codegen::settings::Configurable;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};
use scatto_mir::{
    BinaryOp, BlockId, Constant, Function, FunctionId, Inst, LocalId, Program, Terminator, Type,
    UnaryOp, ValueId,
};

use super::{CodegenError, SUPPORTED_TRIPLE};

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

struct RuntimeIds {
    console: FuncId,
    test_assert_eq: FuncId,
    test_assert_bool: FuncId,
    trap: FuncId,
    add: FuncId,
    sub: FuncId,
    mul: FuncId,
    div: FuncId,
    rem: FuncId,
    neg: FuncId,
}

struct RuntimeRefs {
    console: FuncRef,
    test_assert_eq: FuncRef,
    test_assert_bool: FuncRef,
    trap: FuncRef,
    add: FuncRef,
    sub: FuncRef,
    mul: FuncRef,
    div: FuncRef,
    rem: FuncRef,
    neg: FuncRef,
}

#[derive(Debug, Clone, Copy)]
enum MachineValue {
    Scalar(cranelift_codegen::ir::Value),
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

pub fn emit_program_object_with_profile(
    program: &Program,
    export: Option<&NativeExport>,
    profile: CodegenProfile,
) -> Result<Vec<u8>, CodegenError> {
    scatto_mir::verify(program).map_err(CodegenError::InvalidMir)?;
    validate_export(program, export)?;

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
    if triple != SUPPORTED_TRIPLE {
        return Err(CodegenError::UnsupportedTarget(triple));
    }
    let call_conv = isa.default_call_conv();
    let object_builder = ObjectBuilder::new(isa, OBJECT_NAME, default_libcall_names())
        .map_err(|error| CodegenError::Module(error.to_string()))?;
    let mut module = ObjectModule::new(object_builder);

    let mut declared = Vec::with_capacity(program.functions.len());
    for function in &program.functions {
        let signature = clif_signature(
            &function.signature.parameters,
            function.signature.return_type,
            call_conv,
        );
        let symbol = internal_symbol(function.id);
        let id = module
            .declare_function(&symbol, Linkage::Local, &signature)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        declared.push(DeclaredFunction { id, signature });
    }

    let runtime_ids = declare_runtime_imports(&mut module, call_conv)?;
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
            NativeExportMode::Value => clif_signature(&[], target.signature.return_type, call_conv),
            NativeExportMode::ProcessMain => process_entry_signature(call_conv),
        };
        let wrapper = module
            .declare_function(export.symbol(), Linkage::Export, &signature)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        Some((wrapper, signature, target.id, export.mode))
    } else {
        None
    };

    for (function, declaration) in program.functions.iter().zip(declared.iter()) {
        define_mir_function(
            &mut module,
            &runtime_ids,
            &declared,
            program,
            function,
            declaration,
        )?;
    }

    if let Some((wrapper_id, wrapper_signature, target_id, mode)) = export_target {
        define_export_wrapper(
            &mut module,
            wrapper_id,
            wrapper_signature,
            &declared,
            target_id,
            mode,
        )?;
    }

    module
        .finish()
        .emit()
        .map_err(|error| CodegenError::Emit(error.to_string()))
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
    Ok(())
}

fn define_mir_function(
    module: &mut ObjectModule,
    runtime_ids: &RuntimeIds,
    declared: &[DeclaredFunction],
    program: &Program,
    function: &Function,
    declaration: &DeclaredFunction,
) -> Result<(), CodegenError> {
    let mut context = Context::new();
    context.func = ClifFunction::with_name_signature(
        UserFuncName::user(0, declaration.id.as_u32()),
        declaration.signature.clone(),
    );
    let mut builder_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let slots = declare_local_slots(&mut builder, function)?;
        let prologue = builder.create_block();
        let blocks: Vec<_> = function
            .blocks
            .iter()
            .map(|_| builder.create_block())
            .collect();

        builder.switch_to_block(prologue);
        builder.append_block_params_for_function_params(prologue);
        let arguments = builder.block_params(prologue).to_vec();
        let mut argument_index = 0;
        for parameter in &function.params {
            let Some(slot) = slot(&slots, *parameter)? else {
                continue;
            };
            let argument = *arguments.get(argument_index).ok_or_else(|| {
                CodegenError::Internal(format!(
                    "function {} is missing ABI argument {argument_index}",
                    function.id.as_u32()
                ))
            })?;
            builder.ins().stack_store(types::I64, argument, slot, 0);
            argument_index += 1;
        }
        if argument_index != arguments.len() {
            return Err(CodegenError::Internal(format!(
                "function {} has {} unused ABI arguments",
                function.id.as_u32(),
                arguments.len() - argument_index
            )));
        }
        let entry = map_block(function.entry, &blocks)?;
        builder.ins().jump(entry, &[]);

        let function_refs = declared
            .iter()
            .map(|target| module.declare_func_in_func(target.id, builder.func))
            .collect::<Vec<_>>();
        let runtime_refs = RuntimeRefs {
            console: module.declare_func_in_func(runtime_ids.console, builder.func),
            test_assert_eq: module.declare_func_in_func(runtime_ids.test_assert_eq, builder.func),
            test_assert_bool: module
                .declare_func_in_func(runtime_ids.test_assert_bool, builder.func),
            trap: module.declare_func_in_func(runtime_ids.trap, builder.func),
            add: module.declare_func_in_func(runtime_ids.add, builder.func),
            sub: module.declare_func_in_func(runtime_ids.sub, builder.func),
            mul: module.declare_func_in_func(runtime_ids.mul, builder.func),
            div: module.declare_func_in_func(runtime_ids.div, builder.func),
            rem: module.declare_func_in_func(runtime_ids.rem, builder.func),
            neg: module.declare_func_in_func(runtime_ids.neg, builder.func),
        };
        let mut emitter = FunctionEmitter {
            builder: &mut builder,
            program,
            function,
            blocks: &blocks,
            slots: &slots,
            function_refs: &function_refs,
            runtime_refs: &runtime_refs,
            values: BTreeMap::new(),
        };
        for block in &function.blocks {
            emitter.emit_block(block)?;
        }
        builder.seal_all_blocks();
    }

    module
        .define_function(declaration.id, &mut context)
        .map_err(|error| CodegenError::Module(error.to_string()))
}

fn define_export_wrapper(
    module: &mut ObjectModule,
    wrapper_id: FuncId,
    signature: ClifSignature,
    declared: &[DeclaredFunction],
    target_id: FunctionId,
    mode: NativeExportMode,
) -> Result<(), CodegenError> {
    let target = declared
        .get(target_id.as_u32() as usize)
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
        let target_ref = module.declare_func_in_func(target.id, builder.func);
        let call = builder.ins().call(target_ref, &[]);
        match mode {
            NativeExportMode::Value => {
                if let Some(result) = builder.inst_results(call).first().copied() {
                    builder.ins().return_(&[result]);
                } else {
                    builder.ins().return_(&[]);
                }
            }
            NativeExportMode::ProcessMain => {
                let success = builder.ins().iconst(types::I32, 0);
                builder.ins().return_(&[success]);
            }
        }
    }
    module
        .define_function(wrapper_id, &mut context)
        .map_err(|error| CodegenError::Module(error.to_string()))
}

struct FunctionEmitter<'a, 'b> {
    builder: &'a mut FunctionBuilder<'b>,
    program: &'a Program,
    function: &'a Function,
    blocks: &'a [Block],
    slots: &'a [Option<StackSlot>],
    function_refs: &'a [FuncRef],
    runtime_refs: &'a RuntimeRefs,
    values: BTreeMap<ValueId, MachineValue>,
}

impl FunctionEmitter<'_, '_> {
    fn emit_block(&mut self, block: &scatto_mir::Block) -> Result<(), CodegenError> {
        let target = map_block(block.id, self.blocks)?;
        self.builder.switch_to_block(target);
        self.values.clear();
        for instruction in &block.instructions {
            self.emit_instruction(instruction)?;
        }
        self.emit_terminator(&block.terminator)
    }

    fn emit_instruction(&mut self, instruction: &Inst) -> Result<(), CodegenError> {
        match instruction {
            Inst::Const { result, value } => {
                let value = match value {
                    Constant::Unit => MachineValue::Unit,
                    Constant::Bool(value) => MachineValue::Scalar(
                        self.builder.ins().iconst(types::I8, i64::from(*value)),
                    ),
                    Constant::Int(value) => {
                        MachineValue::Scalar(self.builder.ins().iconst(types::I64, *value))
                    }
                };
                self.define(*result, value)
            }
            Inst::LoadLocal { result, local } => {
                let target = find_local(self.function, *local)?;
                let value = if target.ty == Type::Unit {
                    MachineValue::Unit
                } else {
                    let slot = slot(self.slots, *local)?.ok_or_else(|| {
                        CodegenError::Internal(format!(
                            "local {} has no native stack slot",
                            local.as_u32()
                        ))
                    })?;
                    MachineValue::Scalar(self.builder.ins().stack_load(
                        types::I64,
                        machine_type(target.ty).ok_or_else(|| {
                            CodegenError::Internal(format!(
                                "local {} has no machine type",
                                local.as_u32()
                            ))
                        })?,
                        slot,
                        0,
                    ))
                };
                self.define(*result, value)
            }
            Inst::StoreLocal { local, value } => {
                let target = find_local(self.function, *local)?;
                if target.ty == Type::Unit {
                    return Ok(());
                }
                let slot = slot(self.slots, *local)?.ok_or_else(|| {
                    CodegenError::Internal(format!(
                        "local {} has no native stack slot",
                        local.as_u32()
                    ))
                })?;
                let value = self.scalar(*value)?;
                self.builder.ins().stack_store(types::I64, value, slot, 0);
                Ok(())
            }
            Inst::Unary {
                result,
                operator,
                operand,
            } => {
                let value = match operator {
                    UnaryOp::Negate => {
                        let operand = self.scalar(*operand)?;
                        let call = self.builder.ins().call(self.runtime_refs.neg, &[operand]);
                        self.call_result(call)?
                    }
                    UnaryOp::Not => {
                        let operand = self.scalar(*operand)?;
                        self.builder.ins().bxor_imm_u(operand, 1)
                    }
                };
                self.define(*result, MachineValue::Scalar(value))
            }
            Inst::Binary {
                result,
                operator,
                left,
                right,
            } => {
                let value = match operator {
                    BinaryOp::Add => self.binary_call(self.runtime_refs.add, *left, *right)?,
                    BinaryOp::Subtract => self.binary_call(self.runtime_refs.sub, *left, *right)?,
                    BinaryOp::Multiply => self.binary_call(self.runtime_refs.mul, *left, *right)?,
                    BinaryOp::Divide => self.binary_call(self.runtime_refs.div, *left, *right)?,
                    BinaryOp::Remainder => {
                        self.binary_call(self.runtime_refs.rem, *left, *right)?
                    }
                    BinaryOp::Less => self.compare(IntCC::SignedLessThan, *left, *right)?,
                    BinaryOp::LessEqual => {
                        self.compare(IntCC::SignedLessThanOrEqual, *left, *right)?
                    }
                    BinaryOp::Greater => self.compare(IntCC::SignedGreaterThan, *left, *right)?,
                    BinaryOp::GreaterEqual => {
                        self.compare(IntCC::SignedGreaterThanOrEqual, *left, *right)?
                    }
                    BinaryOp::Equal => self.equality(*left, *right, true)?,
                    BinaryOp::NotEqual => self.equality(*left, *right, false)?,
                };
                self.define(*result, MachineValue::Scalar(value))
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
                let mut machine_arguments = Vec::with_capacity(arguments.len());
                for (argument, expected) in arguments.iter().zip(target_signature) {
                    if expected != Type::Unit {
                        machine_arguments.push(self.scalar(*argument)?);
                    }
                }
                let call = self.builder.ins().call(target, &machine_arguments);
                let value = if self.target_signature(*function)?.return_type == Type::Unit {
                    MachineValue::Unit
                } else {
                    MachineValue::Scalar(self.call_result(call)?)
                };
                self.define(*result, value)
            }
            Inst::ConsolePrintInt { result, argument } => {
                let argument = self.scalar(*argument)?;
                self.builder
                    .ins()
                    .call(self.runtime_refs.console, &[argument]);
                self.define(*result, MachineValue::Unit)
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
                self.define(*result, MachineValue::Unit)
            }
            Inst::TestAssertBool { result, condition } => {
                let condition = self.scalar(*condition)?;
                self.builder
                    .ins()
                    .call(self.runtime_refs.test_assert_bool, &[condition]);
                self.define(*result, MachineValue::Unit)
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
            Terminator::Return(value) => {
                let values = match (self.function.signature.return_type, value) {
                    (Type::Unit, _) => Vec::new(),
                    (_, Some(value)) => vec![self.scalar(*value)?],
                    (_, None) => {
                        return Err(CodegenError::Internal(
                            "non-Unit return has no value".to_owned(),
                        ));
                    }
                };
                self.builder.ins().return_(&values);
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

    fn binary_call(
        &mut self,
        target: FuncRef,
        left: ValueId,
        right: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let left = self.scalar(left)?;
        let right = self.scalar(right)?;
        let call = self.builder.ins().call(target, &[left, right]);
        self.call_result(call)
    }

    fn compare(
        &mut self,
        condition: IntCC,
        left: ValueId,
        right: ValueId,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        let left = self.scalar(left)?;
        let right = self.scalar(right)?;
        Ok(self.builder.ins().icmp(condition, left, right))
    }

    fn equality(
        &mut self,
        left: ValueId,
        right: ValueId,
        equal: bool,
    ) -> Result<cranelift_codegen::ir::Value, CodegenError> {
        match (self.values.get(&left), self.values.get(&right)) {
            (Some(MachineValue::Unit), Some(MachineValue::Unit)) => {
                Ok(self.builder.ins().iconst(types::I8, i64::from(equal)))
            }
            (Some(MachineValue::Scalar(left)), Some(MachineValue::Scalar(right))) => {
                let condition = if equal { IntCC::Equal } else { IntCC::NotEqual };
                Ok(self.builder.ins().icmp(condition, *left, *right))
            }
            _ => Err(CodegenError::Internal(format!(
                "equality operands {} and {} have incompatible machine values",
                left.as_u32(),
                right.as_u32()
            ))),
        }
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
            None => Err(CodegenError::Internal(format!(
                "value {} is not available in its MIR block",
                value.as_u32()
            ))),
        }
    }

    fn define(&mut self, id: ValueId, value: MachineValue) -> Result<(), CodegenError> {
        if self.values.insert(id, value).is_some() {
            return Err(CodegenError::Internal(format!(
                "value {} defined twice during code generation",
                id.as_u32()
            )));
        }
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
    function: &Function,
) -> Result<Vec<Option<StackSlot>>, CodegenError> {
    function
        .locals
        .iter()
        .map(|local| {
            Ok(match local.ty {
                Type::Unit => None,
                Type::Bool => Some(builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    1,
                    0,
                ))),
                Type::Int => Some(builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ))),
            })
        })
        .collect()
}

fn declare_runtime_imports(
    module: &mut ObjectModule,
    call_conv: CallConv,
) -> Result<RuntimeIds, CodegenError> {
    Ok(RuntimeIds {
        console: import(
            module,
            scatto_abi::RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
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
        add: import_binary_int(module, scatto_abi::RUNTIME_INT_ADD_SYMBOL, call_conv)?,
        sub: import_binary_int(module, scatto_abi::RUNTIME_INT_SUB_SYMBOL, call_conv)?,
        mul: import_binary_int(module, scatto_abi::RUNTIME_INT_MUL_SYMBOL, call_conv)?,
        div: import_binary_int(module, scatto_abi::RUNTIME_INT_DIV_SYMBOL, call_conv)?,
        rem: import_binary_int(module, scatto_abi::RUNTIME_INT_REM_SYMBOL, call_conv)?,
        neg: import(
            module,
            scatto_abi::RUNTIME_INT_NEG_SYMBOL,
            call_conv,
            &[types::I64],
            Some(types::I64),
        )?,
    })
}

fn import_binary_int(
    module: &mut ObjectModule,
    symbol: &str,
    call_conv: CallConv,
) -> Result<FuncId, CodegenError> {
    import(
        module,
        symbol,
        call_conv,
        &[types::I64, types::I64],
        Some(types::I64),
    )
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

fn clif_signature(parameters: &[Type], return_type: Type, call_conv: CallConv) -> ClifSignature {
    let mut signature = ClifSignature::new(call_conv);
    for parameter in parameters {
        if let Some(ty) = machine_type(*parameter) {
            signature.params.push(AbiParam::new(ty));
        }
    }
    if let Some(ty) = machine_type(return_type) {
        signature.returns.push(AbiParam::new(ty));
    }
    signature
}

fn process_entry_signature(call_conv: CallConv) -> ClifSignature {
    let mut signature = ClifSignature::new(call_conv);
    signature.returns.push(AbiParam::new(types::I32));
    signature
}

fn machine_type(ty: Type) -> Option<cranelift_codegen::ir::Type> {
    match ty {
        Type::Unit => None,
        Type::Bool => Some(types::I8),
        Type::Int => Some(types::I64),
    }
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
    use scatto_mir::{Signature, TrapCode};

    use super::*;

    fn scalar_program(value: i64) -> Program {
        Program {
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.scatto".to_owned(),
                module_path: "main".to_owned(),
                name: "main".to_owned(),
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
                        value: Constant::Int(value),
                    }],
                    terminator: Terminator::Return(Some(ValueId::new(0))),
                }],
            }],
        }
    }

    fn unit_program() -> Program {
        Program {
            functions: vec![Function {
                id: FunctionId::new(0),
                source_path: "src/main.scatto".to_owned(),
                module_path: "main".to_owned(),
                name: "main".to_owned(),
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

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn verified_program_object_is_nonempty_and_deterministic() {
        let program = scalar_program(42);
        let export = NativeExport::new(FunctionId::new(0), "main").unwrap();
        let first = emit_program_object(&program, Some(&export)).unwrap();
        let second = emit_program_object(&program, Some(&export)).unwrap();

        assert!(!first.is_empty());
        assert_eq!(first, second);
        assert_eq!(&first[..4], &[0xcf, 0xfa, 0xed, 0xfe]);
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn unit_export_wrapper_has_a_void_c_abi() {
        let program = unit_program();
        let export = NativeExport::new(FunctionId::new(0), "main").unwrap();

        let object = emit_program_object(&program, Some(&export)).unwrap();

        assert!(!object.is_empty());
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn invalid_mir_is_rejected_before_object_emission() {
        let mut program = scalar_program(42);
        program.functions[0].blocks[0].terminator = Terminator::Goto(BlockId::new(1));

        assert!(matches!(
            emit_program_object(&program, None),
            Err(CodegenError::InvalidMir(_))
        ));
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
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

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn trap_terminator_has_a_non_fallthrough_native_path() {
        let mut program = scalar_program(0);
        program.functions[0].blocks[0].instructions.clear();
        program.functions[0].blocks[0].terminator = Terminator::Trap(TrapCode::IntegerOverflow);

        let object = emit_program_object(&program, None).unwrap();
        assert!(!object.is_empty());
    }

    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    #[test]
    fn program_emission_reports_the_unsupported_target() {
        assert!(matches!(
            emit_program_object(&scalar_program(42), None),
            Err(CodegenError::UnsupportedTarget(_))
        ));
    }
}
