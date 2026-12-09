//! Materializes one checked, concrete Scatto value from the existing flat JSON document.

use std::mem::size_of;
use std::ptr;

use scatto_abi::json_decode as abi;

use super::{
    ErrorKind, GC_MAX_ALLOCATION, JSON_MAX_PATH_BYTES, JSON_NODE_NULL, JSON_NODE_OBJECT,
    JSON_NODE_STRING, JSON_RESULT_ERR, JSON_RESULT_OK, JsonDocument, JsonFailure,
    OBJECT_KIND_STRING, POINTER_ROOT_DESCRIPTOR, RootEntry, alloc_text, parse_document,
    parse_service_document, runtime_failure, scatto_rt_roots_pop, scatto_rt_roots_push,
};
use crate::{OBJECT_KIND_BYTES, managed_text_bytes};

mod containers;
mod fields;
mod flat_i64;
mod scalars;

use super::descriptor::{DecodeDescriptor, Descriptor, Node, fits, invalid};

struct Output {
    address: usize,
    size: usize,
}

impl Output {
    fn part(&self, offset: usize, size: usize) -> Self {
        if !fits(self.size, offset, size) {
            invalid();
        }
        Self {
            address: self
                .address
                .checked_add(offset)
                .unwrap_or_else(|| invalid()),
            size,
        }
    }

    fn write(&self, offset: usize, bytes: &[u8]) {
        let destination = self.part(offset, bytes.len());
        // SAFETY: this output range is inside the initialized compiler result
        // slot or a live, rooted container payload. Source bytes come from a
        // separate Rust stack buffer or the immutable parsed document.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), destination.address as *mut u8, bytes.len());
        }
    }

    fn tag(&self, tag: u32) {
        self.write(0, &tag.to_ne_bytes());
    }

    fn pointer(&self, pointer: usize) {
        if self.size != size_of::<usize>() {
            invalid();
        }
        self.write(0, &pointer.to_ne_bytes());
    }

    fn clear(&self) {
        // SAFETY: the complete output slot is writable for its declared size.
        unsafe { ptr::write_bytes(self.address as *mut u8, 0, self.size) };
    }
}

struct Roots;

impl Drop for Roots {
    fn drop(&mut self) {
        scatto_rt_roots_pop();
    }
}

struct Decoder<'a> {
    descriptor: Descriptor<'a>,
    document: JsonDocument,
    remaining: usize,
    profile: Profile,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Scatto,
    ServiceRequest,
    ServiceResponse,
}

impl Profile {
    fn is_service(self) -> bool {
        !matches!(self, Self::Scatto)
    }

    fn ignores_unknown_members(self) -> bool {
        matches!(self, Self::ServiceResponse)
    }
}

impl Decoder<'_> {
    fn write_value(
        &mut self,
        index: u32,
        node_offset: usize,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        if depth >= abi::MAX_TARGET_DEPTH {
            invalid();
        }
        let node = self.descriptor.node(node_offset);
        if output.size != node.size {
            invalid();
        }
        match node.kind {
            abi::UNIT
            | abi::BOOL
            | abi::SIGNED
            | abi::UNSIGNED
            | abi::FLOAT
            | abi::STRING
            | abi::BYTES
            | abi::VALUE => self.write_scalar(index, node, output),
            abi::ARRAY => self.write_array(index, node, output, depth),
            abi::MAP => self.write_map(index, node, output, depth),
            abi::TUPLE if !self.profile.is_service() => {
                self.write_sequence(index, node.list, node.count, output, depth)
            }
            abi::RECORD => self.write_record(index, node, output, depth),
            abi::OPTION => {
                let size = self.descriptor.node(node.list).size;
                let child = output.part(node.arg, size);
                if self.document.node(index).tag == JSON_NODE_NULL {
                    output.tag(0);
                    return Ok(());
                }
                if node.arg < size_of::<u32>() {
                    invalid();
                }
                output.tag(1);
                self.write_value(index, node.list, child, depth + 1)
            }
            abi::ENUM => self.write_enum(index, node, output, depth),
            abi::RESULT if !self.profile.is_service() => {
                self.write_result(index, node, output, depth)
            }
            abi::REFINED => self.write_refined(index, node, output),
            _ => invalid(),
        }
    }

    fn write_scalar(&mut self, index: u32, node: Node, output: Output) -> Result<(), JsonFailure> {
        let valid = match node.kind {
            abi::UNIT => node.size == 0,
            abi::BOOL => node.size == 1,
            abi::SIGNED | abi::UNSIGNED => matches!(node.size, 1 | 2 | 4 | 8),
            abi::FLOAT => matches!(node.size, 4 | 8),
            abi::STRING | abi::BYTES => node.size == size_of::<usize>(),
            abi::VALUE => node.size == 16,
            _ => false,
        };
        if !valid {
            invalid();
        }
        // Copy the small document view to avoid holding a borrow of `self`
        // while the allocation budget is updated and managed values are made.
        let document = self.document;
        let scalar = if self.profile.is_service() {
            scalars::service_scalar(&document, index, node.kind, node.size)?
        } else {
            scalars::scalar(&document, index, node.kind, node.size)?
        };
        match scalar {
            scalars::Scalar::Unit => {}
            scalars::Scalar::Inline { bytes, length } => output.write(0, &bytes[..length]),
            scalars::Scalar::String(bytes) => {
                output.pointer(self.text(index, OBJECT_KIND_STRING, bytes)?);
            }
            scalars::Scalar::Bytes(bytes) => {
                output.pointer(self.text(index, OBJECT_KIND_BYTES, &bytes)?);
            }
        }
        Ok(())
    }

    fn write_array(
        &mut self,
        index: u32,
        node: Node,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        if output.size != size_of::<usize>() {
            invalid();
        }
        let array = fields::sequence(&self.document, index, None)?;
        let length = array.ref_count as usize;
        let child_size = self.descriptor.node(node.list).size;
        let parts =
            containers::allocate_array_parts(node.object, length, child_size, self.remaining)
                .map_err(|kind| self.error(index, kind))?;
        output.pointer(parts.pointer);
        self.remaining -= parts.payload_size;
        let payload = Output {
            address: parts.pointer,
            size: parts.payload_size,
        };
        for position in 0..length {
            let child = self.array_element(array, position);
            let offset = parts.data_offset + position * parts.stride;
            self.write_value(
                child,
                node.list,
                payload.part(offset, child_size),
                depth + 1,
            )?;
        }
        Ok(())
    }

    fn write_map(
        &mut self,
        index: u32,
        node: Node,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        if output.size != size_of::<usize>() {
            invalid();
        }
        let object = self.document.node(index);
        if object.tag != JSON_NODE_OBJECT {
            return Err(fields::wrong_type(&self.document, index));
        }
        let length = self.document.object_len(object);
        let child_size = self.descriptor.node(node.list).size;
        let parts = containers::allocate_map_parts(node.object, length, child_size, self.remaining)
            .map_err(|kind| self.error(index, kind))?;
        output.pointer(parts.pointer);
        self.remaining -= parts.payload_size;
        let payload = Output {
            address: parts.pointer,
            size: parts.payload_size,
        };
        for position in 0..length {
            let (key, child) = self
                .document
                .object_entry(object, position)
                .unwrap_or_else(|| runtime_failure("scatto runtime: JSON object entry missing\n"));
            let offset = parts.entries_offset + position * parts.stride;
            let key_pointer = self.text(child, OBJECT_KIND_STRING, key)?;
            payload
                .part(offset, size_of::<usize>())
                .pointer(key_pointer);
            let value = payload.part(offset + parts.value_offset, child_size);
            self.write_value(child, node.list, value, depth + 1)?;
        }
        containers::finish_map(&parts);
        Ok(())
    }

    fn write_record(
        &mut self,
        index: u32,
        node: Node,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        let names = self
            .descriptor
            .fields(node.list, node.count)
            .map(|field| field.name)
            .collect::<Vec<_>>();
        let members = fields::record_members(
            &self.document,
            index,
            &names,
            self.profile.ignores_unknown_members(),
        )?;
        for (field, child) in self.descriptor.fields(node.list, node.count).zip(members) {
            let child =
                child.ok_or_else(|| fields::missing_field(&self.document, index, field.name))?;
            let child_size = self.descriptor.node(field.node).size;
            self.write_value(
                child,
                field.node,
                output.part(field.offset, child_size),
                depth + 1,
            )?;
        }
        Ok(())
    }

    fn write_sequence(
        &mut self,
        index: u32,
        list: usize,
        count: usize,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        let sequence = fields::sequence(&self.document, index, Some(count))?;
        for (position, field) in self.descriptor.fields(list, count).enumerate() {
            let child = self.array_element(sequence, position);
            let child_size = self.descriptor.node(field.node).size;
            self.write_value(
                child,
                field.node,
                output.part(field.offset, child_size),
                depth + 1,
            )?;
        }
        Ok(())
    }

    fn write_enum(
        &mut self,
        index: u32,
        node: Node,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        let short_tag = self.document.node(index).tag == JSON_NODE_STRING;
        if self.profile.is_service() && short_tag {
            return Err(fields::wrong_type(&self.document, index));
        }
        let (tag_index, payload) = if short_tag {
            (index, None)
        } else {
            fields::tagged(
                &self.document,
                index,
                self.profile.ignores_unknown_members(),
            )?
        };
        let name = self.document.data(self.document.node(tag_index));
        let (tag, variant) = self
            .descriptor
            .variants(node.list, node.count)
            .enumerate()
            .find(|(_, variant)| variant.name == name)
            .ok_or_else(|| fields::wrong_type(&self.document, tag_index))?;
        let tag = u32::try_from(tag).unwrap_or_else(|_| invalid());
        if variant.count == 0 {
            if let Some(payload) = payload {
                return Err(fields::wrong_type(&self.document, payload));
            }
            output.tag(tag);
            return Ok(());
        }
        if short_tag {
            return Err(fields::wrong_type(&self.document, index));
        }
        let payload =
            payload.ok_or_else(|| fields::missing_field(&self.document, index, b"value"))?;
        if self.profile.is_service() {
            if variant.count != 1 {
                invalid();
            }
            let field = self
                .descriptor
                .fields(variant.fields, variant.count)
                .next()
                .unwrap_or_else(|| runtime_failure("scatto runtime: enum payload field missing\n"));
            if field.offset < size_of::<u32>() {
                invalid();
            }
            let child_size = self.descriptor.node(field.node).size;
            output.tag(tag);
            return self.write_value(
                payload,
                field.node,
                output.part(field.offset, child_size),
                depth + 1,
            );
        }
        let sequence = fields::sequence(&self.document, payload, Some(variant.count))?;
        output.tag(tag);
        for (position, field) in self
            .descriptor
            .fields(variant.fields, variant.count)
            .enumerate()
        {
            if field.offset < size_of::<u32>() {
                invalid();
            }
            let child = self.array_element(sequence, position);
            let child_size = self.descriptor.node(field.node).size;
            self.write_value(
                child,
                field.node,
                output.part(field.offset, child_size),
                depth + 1,
            )?;
        }
        Ok(())
    }

    fn write_result(
        &mut self,
        index: u32,
        node: Node,
        output: Output,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        if node.count != 2 {
            invalid();
        }
        let (tag_index, payload) = fields::tagged(
            &self.document,
            index,
            self.profile.ignores_unknown_members(),
        )?;
        let name = self.document.data(self.document.node(tag_index));
        let (tag, field) = self
            .descriptor
            .fields(node.list, node.count)
            .enumerate()
            .find(|(_, field)| field.name == name)
            .ok_or_else(|| fields::wrong_type(&self.document, tag_index))?;
        let payload =
            payload.ok_or_else(|| fields::missing_field(&self.document, index, b"value"))?;
        if field.offset < size_of::<u32>() {
            invalid();
        }
        let child_size = self.descriptor.node(field.node).size;
        output.tag(tag as u32);
        self.write_value(
            payload,
            field.node,
            output.part(field.offset, child_size),
            depth + 1,
        )
    }

    fn write_refined(&mut self, index: u32, node: Node, output: Output) -> Result<(), JsonFailure> {
        let base = self.descriptor.node(node.list);
        if !matches!(base.kind, abi::SIGNED | abi::UNSIGNED)
            || base.size != node.size
            || node.count == 0
        {
            invalid();
        }
        let value = if self.profile.is_service() {
            if base.kind != abi::SIGNED {
                invalid();
            }
            scalars::service_integer(&self.document, index, base.size)?
        } else {
            scalars::exact_integer(&self.document, index, base.kind == abi::SIGNED)?
        };
        for (op, constant, upper) in self.descriptor.constraints(node.arg, node.count) {
            let valid = match op {
                abi::LESS => value < constant,
                abi::LESS_EQUAL => value <= constant,
                abi::GREATER => value > constant,
                abi::GREATER_EQUAL => value >= constant,
                abi::EQUAL => value == constant,
                abi::NOT_EQUAL => value != constant,
                abi::IN_RANGE => (constant..=upper).contains(&value),
                _ => invalid(),
            };
            if !valid {
                return Err(self.error(index, ErrorKind::Range));
            }
        }
        self.write_scalar(index, base, output)
    }

    fn text(&mut self, index: u32, kind: u16, bytes: &[u8]) -> Result<usize, JsonFailure> {
        let size = size_of::<usize>()
            .checked_add(bytes.len())
            .ok_or_else(|| self.error(index, ErrorKind::Limit))?;
        self.remaining = self
            .remaining
            .checked_sub(size)
            .ok_or_else(|| self.error(index, ErrorKind::Limit))?;
        Ok(alloc_text(kind, bytes))
    }

    fn array_element(&self, node: super::FlatNode, position: usize) -> u32 {
        self.document
            .array_child(node, position)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON array child missing\n"))
    }

    fn error(&self, index: u32, kind: ErrorKind) -> JsonFailure {
        scalars::error(&self.document, index, kind)
    }
}

fn write_error(output: &Output, offset: usize, failure: JsonFailure) {
    // Clear the old success shape before the allocation can scan this output.
    output.clear();
    let error = output.part(offset, 16);
    let (kind, path) = if failure.path.len() > JSON_MAX_PATH_BYTES {
        (ErrorKind::Limit, "")
    } else {
        (failure.kind, failure.path.as_str())
    };
    output.tag(JSON_RESULT_ERR);
    error.tag(kind.tag());
    let path_pointer = alloc_text(OBJECT_KIND_STRING, path.as_bytes());
    error.part(8, size_of::<usize>()).pointer(path_pointer);
}

fn write_flat_i64_array(
    input: *const u8,
    descriptor: Descriptor<'_>,
    output: &Output,
    ok_offset: usize,
) -> Option<()> {
    let root = descriptor.node(descriptor.root);
    if root.kind != abi::ARRAY || root.size != size_of::<usize>() {
        return None;
    }
    let child = descriptor.node(root.list);
    if child.kind != abi::SIGNED || child.size != size_of::<i64>() {
        return None;
    }
    if input.is_null() {
        runtime_failure("scatto runtime: null JSON input\n");
    }
    // A successful fast parse validates the entire input as ASCII. Misses get
    // the generic decoder's UTF-8 validation without first scanning it here.
    let bytes = managed_text_bytes(input as usize, OBJECT_KIND_STRING);
    let values = flat_i64::array(bytes)?;
    let parts =
        containers::allocate_array_parts(root.object, values.len(), child.size, GC_MAX_ALLOCATION)
            .ok()?;
    let payload = Output {
        address: parts.pointer,
        size: parts.payload_size,
    };
    if parts.stride == child.size {
        payload.write(parts.data_offset, values.as_flattened());
    } else {
        for (index, value) in values.iter().enumerate() {
            payload.write(parts.data_offset + index * parts.stride, value);
        }
    }
    // The signed elements hold no roots. No managed allocation or safepoint
    // occurs between allocation above and publishing the initialized array here.
    output.part(ok_offset, root.size).pointer(parts.pointer);
    output.tag(JSON_RESULT_OK);
    Some(())
}

/// Parses JSON and writes a concretely typed Scatto result.
///
/// # Safety
///
/// `input` is a live rooted String. `descriptor` points to the complete
/// compiler-emitted graph with readable relocated descriptors. `output` is a
/// non-overlapping writable slot of the graph's result size and alignment.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_decode(
    input: *const u8,
    descriptor: *const u8,
    output: *mut u8,
) {
    // SAFETY: the exported function's caller contract is forwarded unchanged
    // to the shared decoder implementation.
    unsafe { decode_impl(input, descriptor, output, Profile::Scatto, parse_document) }
}

/// Decodes a concrete ServiceContract v1 request or response into the same
/// compiler-described result layout used by `decode<T>`.
///
/// # Safety
///
/// `input` is a live rooted String. `descriptor` points to the complete
/// compiler-emitted result graph with readable relocated descriptors. `output`
/// is a non-overlapping writable slot of the graph's result size and alignment.
/// `response` must be 0 for strict request decoding or 1 for tolerant response
/// decoding; all other values fail closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_decode_service(
    input: *const u8,
    descriptor: *const u8,
    output: *mut u8,
    response: u32,
) {
    let profile = match response {
        scatto_abi::json_service::DECODE_REQUEST => Profile::ServiceRequest,
        scatto_abi::json_service::DECODE_RESPONSE => Profile::ServiceResponse,
        _ => runtime_failure("scatto runtime: invalid JSON service decode mode\n"),
    };
    // SAFETY: the exported function's caller contract is forwarded unchanged
    // to the shared decoder implementation.
    unsafe { decode_impl(input, descriptor, output, profile, parse_service_document) }
}

unsafe fn decode_impl(
    input: *const u8,
    descriptor: *const u8,
    output: *mut u8,
    profile: Profile,
    parse: fn(*const u8) -> Result<usize, JsonFailure>,
) {
    // SAFETY: the compiler supplies a live, complete descriptor for the result.
    let descriptor = unsafe { Descriptor::read(descriptor) };
    let DecodeDescriptor {
        root_descriptor,
        size,
        align,
        ok_offset,
        error_offset,
    } = descriptor.decode_result();
    if output.is_null() || !(output as usize).is_multiple_of(align) {
        invalid();
    }
    let output = Output {
        address: output as usize,
        size,
    };
    output.clear();
    if profile == Profile::Scatto
        && write_flat_i64_array(input, descriptor, &output, ok_offset).is_some()
    {
        return;
    }
    let document_pointer = match parse(input) {
        Ok(pointer) => pointer,
        Err(failure) => {
            write_error(&output, error_offset, failure);
            return;
        }
    };
    let mut entries = [
        RootEntry {
            address: &raw const document_pointer as usize,
            descriptor: &POINTER_ROOT_DESCRIPTOR as *const _ as usize,
        },
        RootEntry {
            address: output.address,
            descriptor: root_descriptor,
        },
    ];
    // SAFETY: both entries and the initialized source and result storage live
    // through the matching pop. Zeroed sum payloads are valid to scan.
    unsafe { scatto_rt_roots_push(entries.as_mut_ptr(), entries.len()) };
    let _roots = Roots;
    let document = JsonDocument::open(document_pointer);
    let value = output.part(ok_offset, descriptor.node(descriptor.root).size);
    output.tag(JSON_RESULT_OK);
    let mut decoder = Decoder {
        descriptor,
        document,
        remaining: GC_MAX_ALLOCATION,
        profile,
    };
    if let Err(failure) = decoder.write_value(0, descriptor.root, value, 0) {
        write_error(&output, error_offset, failure);
    }
}
