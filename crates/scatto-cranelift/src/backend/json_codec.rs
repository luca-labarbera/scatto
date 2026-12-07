use std::collections::BTreeMap;

use cranelift_module::{DataDescription, DataId, Linkage, Module};
use cranelift_object::ObjectModule;
use scatto_mir::{
    Layouts, Program, RefinementOp, RefinementSubject, Type, TypeDeclKind, TypeKind, Visibility,
};

use super::{CodegenError, ManagedDescriptors, RootDescriptors, as_u32, write_u16, write_u32};

pub(super) fn declare_json_descriptors(
    module: &mut ObjectModule,
    program: &Program,
    layouts: &Layouts,
    root_descriptors: &RootDescriptors,
    managed_descriptors: &ManagedDescriptors,
    decode_targets: impl IntoIterator<Item = Type>,
    encode_targets: impl IntoIterator<Item = Type>,
) -> Result<BTreeMap<Type, DataId>, CodegenError> {
    let mut ids = BTreeMap::new();
    // Profiles alter wire semantics at the runtime entry point, not the native
    // type graph. Merge all encode/decode users by concrete target so each
    // target has one descriptor regardless of how many profiles use it.
    let mut targets = BTreeMap::<Type, bool>::new();
    for target in decode_targets {
        targets.insert(target, true);
    }
    for target in encode_targets {
        targets.entry(target).or_insert(false);
    }

    for (index, (target, decode_enabled)) in targets.into_iter().enumerate() {
        let decode_result = if decode_enabled {
            let result_type = program
                .types
                .result_type(target, Type::JsonError)
                .ok_or_else(|| decode_error("decode target has no Result<T, JsonError> type"))?;
            let result_layout = layouts
                .layout(result_type)
                .ok_or_else(|| decode_error("decode result type has no native layout"))?;
            if result_layout.size() > scatto_abi::json_decode::MAX_SIZE {
                return Err(decode_error(
                    "decode result exceeds the 1 MiB native layout limit",
                ));
            }
            if !result_layout.align().is_power_of_two() || result_layout.align() > 16 {
                return Err(decode_error(
                    "decode result alignment exceeds the runtime root descriptor limit",
                ));
            }
            let root_id = root_descriptors
                .ids
                .get(&result_type)
                .copied()
                .ok_or_else(|| decode_error("decode result has no managed root descriptor"))?;

            let ok_payload_offset = layouts
                .variant_field_offset(result_type, 1, 0)
                .ok_or_else(|| decode_error("decode success payload has no native offset"))?;
            let err_payload_offset = layouts
                .variant_field_offset(result_type, 0, 0)
                .ok_or_else(|| decode_error("decode error payload has no native offset"))?;
            if ok_payload_offset < std::mem::size_of::<u32>()
                || err_payload_offset < std::mem::size_of::<u32>()
                || err_payload_offset % 8 != 0
            {
                return Err(decode_error(
                    "decode result payload offsets violate the native enum layout",
                ));
            }
            Some((
                result_layout,
                ok_payload_offset,
                err_payload_offset,
                root_id,
            ))
        } else {
            None
        };

        let mut graph = DescriptorGraph::new(program, layouts, managed_descriptors);
        let root_node_offset = graph.append_node(target, 0)?;
        let total_size = graph.bytes.len();
        let total_size_u32 = as_u32(total_size)?;
        write_u32(&mut graph.bytes, 0, scatto_abi::json_decode::MAGIC)?;
        write_u16(&mut graph.bytes, 4, scatto_abi::json_decode::VERSION)?;
        write_u16(&mut graph.bytes, 6, 0)?;
        write_u32(&mut graph.bytes, 8, total_size_u32)?;
        write_u32(&mut graph.bytes, 12, as_u32(root_node_offset)?)?;
        if let Some((result_layout, ok_payload_offset, err_payload_offset, _)) = decode_result {
            // Offset 16 and the remaining Result layout metadata are decode-only. Encode-only
            // descriptors intentionally retain zeroes in bytes 16..40; the runtime encoder
            // reads only the common header and graph.
            write_u32(&mut graph.bytes, 24, as_u32(result_layout.size())?)?;
            write_u32(&mut graph.bytes, 28, as_u32(result_layout.align())?)?;
            write_u32(&mut graph.bytes, 32, as_u32(ok_payload_offset)?)?;
            write_u32(&mut graph.bytes, 36, as_u32(err_payload_offset)?)?;
        }

        let symbol = format!("scatto_json_codec_descriptor_{index}");
        let data_id = module
            .declare_data(&symbol, Linkage::Local, false, false)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        let mut description = DataDescription::new();
        description.define(graph.bytes.into_boxed_slice());
        description.set_align(8);
        if let Some((_, _, _, root_id)) = decode_result {
            let root_global = module.declare_data_in_data(root_id, &mut description);
            description.write_data_addr(16, root_global, 0);
        }
        for relocation in graph.relocations {
            let target_global = module.declare_data_in_data(relocation.data, &mut description);
            description.write_data_addr(
                u32::try_from(relocation.offset)
                    .map_err(|_| decode_error("descriptor relocation offset exceeds u32"))?,
                target_global,
                0,
            );
        }
        module
            .define_data(data_id, &description)
            .map_err(|error| CodegenError::Module(error.to_string()))?;
        ids.insert(target, data_id);
    }

    Ok(ids)
}

struct Relocation {
    offset: usize,
    data: DataId,
}

struct DescriptorGraph<'a> {
    program: &'a Program,
    layouts: &'a Layouts,
    managed_descriptors: &'a ManagedDescriptors,
    bytes: Vec<u8>,
    relocations: Vec<Relocation>,
    nodes: BTreeMap<Type, usize>,
}

impl<'a> DescriptorGraph<'a> {
    fn new(
        program: &'a Program,
        layouts: &'a Layouts,
        managed_descriptors: &'a ManagedDescriptors,
    ) -> Self {
        Self {
            program,
            layouts,
            managed_descriptors,
            bytes: vec![0u8; scatto_abi::json_decode::HEADER_SIZE],
            relocations: Vec::new(),
            nodes: BTreeMap::new(),
        }
    }

    fn append_node(&mut self, ty: Type, depth: usize) -> Result<usize, CodegenError> {
        if let Some(offset) = self.nodes.get(&ty).copied() {
            return Ok(offset);
        }
        if depth >= scatto_abi::json_decode::MAX_TARGET_DEPTH {
            return Err(decode_error(
                "decode descriptor exceeds the target depth limit",
            ));
        }

        let kind = self.layouts.kind(ty).clone();
        let nominal = if let TypeKind::Nominal { declaration, .. } = &kind {
            Some(
                self.program
                    .type_declarations
                    .iter()
                    .find(|candidate| candidate.id == *declaration)
                    .cloned()
                    .ok_or_else(|| decode_error("decode target nominal declaration is missing"))?,
            )
        } else {
            None
        };
        if let Some(declaration) = &nominal {
            if declaration.visibility != Visibility::Public {
                return Err(decode_error(
                    "decode target contains a private nominal type",
                ));
            }
            if declaration.refinement.is_some() && declaration.kind != TypeDeclKind::Distinct {
                return Err(decode_error(
                    "JSON decode refinements are supported only on distinct integer types",
                ));
            }
            if declaration.kind == TypeDeclKind::Distinct && declaration.refinement.is_none() {
                let underlying = declaration
                    .underlying_type
                    .ok_or_else(|| decode_error("distinct decode target has no underlying type"))?;
                let offset = self.append_node(underlying, depth + 1)?;
                self.nodes.insert(ty, offset);
                return Ok(offset);
            }
            if declaration.kind == TypeDeclKind::Alias {
                return Err(decode_error(
                    "unresolved type alias reached JSON decode codegen",
                ));
            }
        }

        let layout = self.layouts.layout(ty).ok_or_else(|| {
            decode_error(&format!(
                "decode target `{}` has no native layout",
                self.layouts.name(ty)
            ))
        })?;
        if layout.size() > scatto_abi::json_decode::MAX_SIZE {
            return Err(decode_error(
                "decode target exceeds the 1 MiB native layout limit",
            ));
        }

        let node_offset = self.reserve(scatto_abi::json_decode::NODE_SIZE, 8)?;
        self.nodes.insert(ty, node_offset);
        write_u32(&mut self.bytes, node_offset + 4, as_u32(layout.size())?)?;

        match kind {
            TypeKind::Unit => self.set_kind(node_offset, scatto_abi::json_decode::UNIT)?,
            TypeKind::Bool => self.set_kind(node_offset, scatto_abi::json_decode::BOOL)?,
            TypeKind::Integer { bits, signed } => {
                if !matches!(bits, 8 | 16 | 32 | 64) {
                    return Err(decode_error("JSON decode integer width is unsupported"));
                }
                self.set_kind(
                    node_offset,
                    if signed {
                        scatto_abi::json_decode::SIGNED
                    } else {
                        scatto_abi::json_decode::UNSIGNED
                    },
                )?;
                write_u32(&mut self.bytes, node_offset + 24, u32::from(bits))?;
            }
            TypeKind::Float { bits } => {
                if !matches!(bits, 32 | 64) {
                    return Err(decode_error("JSON decode float width is unsupported"));
                }
                self.set_kind(node_offset, scatto_abi::json_decode::FLOAT)?;
                write_u32(&mut self.bytes, node_offset + 24, u32::from(bits))?;
            }
            TypeKind::String => self.set_kind(node_offset, scatto_abi::json_decode::STRING)?,
            TypeKind::Bytes => self.set_kind(node_offset, scatto_abi::json_decode::BYTES)?,
            TypeKind::JsonValue => self.set_kind(node_offset, scatto_abi::json_decode::VALUE)?,
            TypeKind::Array(element) => {
                self.set_kind(node_offset, scatto_abi::json_decode::ARRAY)?;
                let descriptor = self.container_descriptor(ty)?;
                self.relocations.push(Relocation {
                    offset: node_offset + 16,
                    data: descriptor,
                });
                let child = self.append_node(element, depth + 1)?;
                write_u32(&mut self.bytes, node_offset + 12, as_u32(child)?)?;
            }
            TypeKind::Map(key, value) => {
                if !matches!(self.layouts.kind(key), TypeKind::String) {
                    return Err(decode_error("JSON decode supports only Map<String, T>"));
                }
                self.set_kind(node_offset, scatto_abi::json_decode::MAP)?;
                let descriptor = self.container_descriptor(ty)?;
                self.relocations.push(Relocation {
                    offset: node_offset + 16,
                    data: descriptor,
                });
                let child = self.append_node(value, depth + 1)?;
                write_u32(&mut self.bytes, node_offset + 12, as_u32(child)?)?;
            }
            TypeKind::Tuple(fields) => {
                self.set_kind(node_offset, scatto_abi::json_decode::TUPLE)?;
                let table =
                    self.reserve_records(fields.len(), scatto_abi::json_decode::FIELD_SIZE)?;
                write_u32(&mut self.bytes, node_offset + 8, as_u32(fields.len())?)?;
                write_u32(&mut self.bytes, node_offset + 12, as_u32(table)?)?;
                for (index, field) in fields.into_iter().enumerate() {
                    let record = table + index * scatto_abi::json_decode::FIELD_SIZE;
                    let offset = self
                        .layouts
                        .field_offset(ty, index)
                        .ok_or_else(|| decode_error("tuple field has no native offset"))?;
                    let child = self.append_node(field, depth + 1)?;
                    write_u32(&mut self.bytes, record + 8, as_u32(offset)?)?;
                    write_u32(&mut self.bytes, record + 12, as_u32(child)?)?;
                }
            }
            TypeKind::Option(payload) => {
                self.set_kind(node_offset, scatto_abi::json_decode::OPTION)?;
                let child = self.append_node(payload, depth + 1)?;
                write_u32(&mut self.bytes, node_offset + 12, as_u32(child)?)?;
                let offset = self
                    .layouts
                    .variant_field_offset(ty, 1, 0)
                    .ok_or_else(|| decode_error("Option::Some payload has no native offset"))?;
                write_u32(&mut self.bytes, node_offset + 24, as_u32(offset)?)?;
            }
            TypeKind::Result(ok, error) => {
                self.set_kind(node_offset, scatto_abi::json_decode::RESULT)?;
                write_u32(&mut self.bytes, node_offset + 8, 2)?;
                let table = self.reserve_records(2, scatto_abi::json_decode::FIELD_SIZE)?;
                write_u32(&mut self.bytes, node_offset + 12, as_u32(table)?)?;
                self.write_result_field(table, "Err", error, ty, 0, depth + 1)?;
                self.write_result_field(
                    table + scatto_abi::json_decode::FIELD_SIZE,
                    "Ok",
                    ok,
                    ty,
                    1,
                    depth + 1,
                )?;
            }
            TypeKind::Nominal { .. } => {
                let declaration = nominal
                    .as_ref()
                    .ok_or_else(|| decode_error("decode target nominal declaration is missing"))?;
                match declaration.kind {
                    TypeDeclKind::Struct => {
                        self.set_kind(node_offset, scatto_abi::json_decode::RECORD)?;
                        let fields = self.layouts.fields(ty).ok_or_else(|| {
                            decode_error("record decode target has no instantiated fields")
                        })?;
                        if fields.len() != declaration.fields.len()
                            || declaration
                                .fields
                                .iter()
                                .any(|field| field.visibility != Visibility::Public)
                        {
                            return Err(decode_error(
                                "record decode fields must all be public and instantiated",
                            ));
                        }
                        let table = self
                            .reserve_records(fields.len(), scatto_abi::json_decode::FIELD_SIZE)?;
                        write_u32(&mut self.bytes, node_offset + 8, as_u32(fields.len())?)?;
                        write_u32(&mut self.bytes, node_offset + 12, as_u32(table)?)?;
                        for (index, (field, field_type)) in declaration
                            .fields
                            .iter()
                            .zip(fields.iter().copied())
                            .enumerate()
                        {
                            let record = table + index * scatto_abi::json_decode::FIELD_SIZE;
                            self.write_name(record, &field.name)?;
                            let offset = self
                                .layouts
                                .field_offset(ty, index)
                                .ok_or_else(|| decode_error("record field has no native offset"))?;
                            let child = self.append_node(field_type, depth + 1)?;
                            write_u32(&mut self.bytes, record + 8, as_u32(offset)?)?;
                            write_u32(&mut self.bytes, record + 12, as_u32(child)?)?;
                        }
                    }
                    TypeDeclKind::Enum => {
                        self.set_kind(node_offset, scatto_abi::json_decode::ENUM)?;
                        let variants = self.layouts.variants(ty).ok_or_else(|| {
                            decode_error("enum decode target has no instantiated variants")
                        })?;
                        if variants.len() != declaration.variants.len() || variants.is_empty() {
                            return Err(decode_error(
                                "enum decode variants are missing or inconsistent",
                            ));
                        }
                        let table = self.reserve_records(
                            variants.len(),
                            scatto_abi::json_decode::VARIANT_SIZE,
                        )?;
                        write_u32(&mut self.bytes, node_offset + 8, as_u32(variants.len())?)?;
                        write_u32(&mut self.bytes, node_offset + 12, as_u32(table)?)?;
                        for (variant_index, (variant, payload)) in
                            declaration.variants.iter().zip(variants).enumerate()
                        {
                            let record =
                                table + variant_index * scatto_abi::json_decode::VARIANT_SIZE;
                            self.write_name(record, &variant.name)?;
                            write_u32(&mut self.bytes, record + 8, as_u32(payload.len())?)?;
                            let field_table = if payload.is_empty() {
                                0
                            } else {
                                self.reserve_records(
                                    payload.len(),
                                    scatto_abi::json_decode::FIELD_SIZE,
                                )?
                            };
                            write_u32(&mut self.bytes, record + 12, as_u32(field_table)?)?;
                            for (field_index, field) in payload.into_iter().enumerate() {
                                let field_record =
                                    field_table + field_index * scatto_abi::json_decode::FIELD_SIZE;
                                let offset = self
                                    .layouts
                                    .variant_field_offset(ty, variant_index as u32, field_index)
                                    .ok_or_else(|| {
                                        decode_error("enum payload field has no native offset")
                                    })?;
                                let child = self.append_node(field, depth + 1)?;
                                write_u32(&mut self.bytes, field_record + 8, as_u32(offset)?)?;
                                write_u32(&mut self.bytes, field_record + 12, as_u32(child)?)?;
                            }
                        }
                    }
                    TypeDeclKind::Distinct => {
                        let underlying = declaration.underlying_type.ok_or_else(|| {
                            decode_error("distinct decode target has no underlying type")
                        })?;
                        if declaration.refinement.is_none() {
                            return Err(decode_error(
                                "unrefined distinct decode node was not flattened",
                            ));
                        }
                        if !matches!(self.layouts.kind(underlying), TypeKind::Integer { .. }) {
                            return Err(decode_error(
                                "refined JSON decode supports only integer constraints",
                            ));
                        }
                        self.set_kind(node_offset, scatto_abi::json_decode::REFINED)?;
                        let child = self.append_node(underlying, depth + 1)?;
                        write_u32(&mut self.bytes, node_offset + 12, as_u32(child)?)?;
                        let constraints = &declaration
                            .refinement
                            .as_ref()
                            .ok_or_else(|| decode_error("refined target has no constraints"))?
                            .constraints;
                        if constraints.is_empty() {
                            return Err(decode_error(
                                "refined JSON decode requires at least one integer constraint",
                            ));
                        }
                        if constraints
                            .iter()
                            .any(|constraint| constraint.subject != RefinementSubject::Value)
                        {
                            return Err(decode_error(
                                "length refinements are not supported by JSON decode",
                            ));
                        }
                        let table = self.reserve_records(
                            constraints.len(),
                            scatto_abi::json_decode::CONSTRAINT_SIZE,
                        )?;
                        write_u32(&mut self.bytes, node_offset + 8, as_u32(constraints.len())?)?;
                        write_u32(&mut self.bytes, node_offset + 24, as_u32(table)?)?;
                        for (index, constraint) in constraints.iter().enumerate() {
                            let record = table + index * scatto_abi::json_decode::CONSTRAINT_SIZE;
                            self.bytes[record] = match constraint.op {
                                RefinementOp::Less => scatto_abi::json_decode::LESS,
                                RefinementOp::LessEqual => scatto_abi::json_decode::LESS_EQUAL,
                                RefinementOp::Greater => scatto_abi::json_decode::GREATER,
                                RefinementOp::GreaterEqual => {
                                    scatto_abi::json_decode::GREATER_EQUAL
                                }
                                RefinementOp::Equal => scatto_abi::json_decode::EQUAL,
                                RefinementOp::NotEqual => scatto_abi::json_decode::NOT_EQUAL,
                                RefinementOp::InRange => scatto_abi::json_decode::IN_RANGE,
                            };
                            write_i128(&mut self.bytes, record + 8, constraint.constant)?;
                            let upper = if constraint.op == RefinementOp::InRange {
                                constraint.upper.ok_or_else(|| {
                                    decode_error("in-range refinement has no inclusive upper bound")
                                })?
                            } else {
                                if constraint.upper.is_some() {
                                    return Err(decode_error(
                                        "non-range refinement has an unexpected upper bound",
                                    ));
                                }
                                0
                            };
                            write_i128(&mut self.bytes, record + 24, upper)?;
                        }
                    }
                    TypeDeclKind::Alias => {
                        return Err(decode_error(
                            "unresolved type alias reached JSON decode codegen",
                        ));
                    }
                }
            }
            TypeKind::Error | TypeKind::Parameter(_) => {
                return Err(decode_error("unresolved type reached JSON decode codegen"));
            }
            _ => {
                return Err(decode_error("type is outside the JSON decode profile"));
            }
        }
        self.check_size()?;
        Ok(node_offset)
    }

    fn container_descriptor(&self, ty: Type) -> Result<DataId, CodegenError> {
        self.managed_descriptors
            .ids
            .get(&ty)
            .copied()
            .ok_or_else(|| {
                decode_error(&format!(
                    "container `{}` has no object descriptor",
                    self.layouts.name(ty)
                ))
            })
    }

    fn write_result_field(
        &mut self,
        record: usize,
        name: &str,
        field: Type,
        aggregate: Type,
        tag: u32,
        depth: usize,
    ) -> Result<(), CodegenError> {
        self.write_name(record, name)?;
        let offset = self
            .layouts
            .variant_field_offset(aggregate, tag, 0)
            .ok_or_else(|| decode_error("sum-type field has no native offset"))?;
        let child = self.append_node(field, depth)?;
        write_u32(&mut self.bytes, record + 8, as_u32(offset)?)?;
        write_u32(&mut self.bytes, record + 12, as_u32(child)?)?;
        Ok(())
    }

    fn write_name(&mut self, record: usize, name: &str) -> Result<(), CodegenError> {
        let offset = self.reserve(name.len(), 1)?;
        self.bytes[offset..offset + name.len()].copy_from_slice(name.as_bytes());
        write_u32(&mut self.bytes, record, as_u32(offset)?)?;
        write_u32(&mut self.bytes, record + 4, as_u32(name.len())?)?;
        Ok(())
    }

    fn reserve_records(&mut self, count: usize, record_size: usize) -> Result<usize, CodegenError> {
        let size = count
            .checked_mul(record_size)
            .ok_or_else(|| decode_error("descriptor record table size overflowed"))?;
        self.reserve(size, 8)
    }

    fn reserve(&mut self, size: usize, align: usize) -> Result<usize, CodegenError> {
        let aligned = self
            .bytes
            .len()
            .checked_add(align - 1)
            .map(|value| value & !(align - 1))
            .ok_or_else(|| decode_error("descriptor alignment overflowed"))?;
        let end = aligned
            .checked_add(size)
            .ok_or_else(|| decode_error("descriptor size overflowed"))?;
        if end > scatto_abi::json_decode::MAX_SIZE {
            return Err(decode_error(
                "JSON decode descriptor exceeds the 1 MiB limit",
            ));
        }
        self.bytes.resize(end, 0);
        Ok(aligned)
    }

    fn set_kind(&mut self, node: usize, kind: u8) -> Result<(), CodegenError> {
        let byte = self
            .bytes
            .get_mut(node)
            .ok_or_else(|| decode_error("descriptor node offset is out of bounds"))?;
        *byte = kind;
        Ok(())
    }

    fn check_size(&self) -> Result<(), CodegenError> {
        if self.bytes.len() > scatto_abi::json_decode::MAX_SIZE {
            return Err(decode_error(
                "JSON decode descriptor exceeds the 1 MiB limit",
            ));
        }
        Ok(())
    }
}

fn write_i128(blob: &mut [u8], offset: usize, value: i128) -> Result<(), CodegenError> {
    let end = offset
        .checked_add(16)
        .ok_or_else(|| decode_error("descriptor integer offset overflowed"))?;
    let destination = blob
        .get_mut(offset..end)
        .ok_or_else(|| decode_error("descriptor integer offset is out of bounds"))?;
    destination.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn decode_error(message: &str) -> CodegenError {
    CodegenError::Internal(message.to_owned())
}
