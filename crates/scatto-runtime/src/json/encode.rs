//! Writes the shared typed wire format directly from initialized Scatto values.

use std::mem::size_of;

use base64::Engine as _;
use scatto_abi::json_decode as abi;
use scatto_abi::json_service as service_abi;

use super::descriptor::{Descriptor, Node, fits, invalid};
use super::{
    ErrorKind, GC_MAX_ALLOCATION, JSON_MAX_DEPTH, JSON_MAX_NODES, JSON_MAX_PATH_BYTES,
    JSON_NODE_ARRAY, JSON_NODE_BOOL, JSON_NODE_NULL, JSON_NODE_NUMBER, JSON_NODE_OBJECT,
    JSON_NODE_STRING, JsonDocument, JsonFailure, OBJECT_KIND_STRING, alloc_text, document_sizes,
    emit_escaped, push_index, push_key, runtime_failure, write_error_result, write_pointer_result,
};

mod containers;
mod scalars;

// Account for the length word in the final managed String.
const MAX_OUTPUT: usize = GC_MAX_ALLOCATION - size_of::<usize>();

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Scatto,
    ServiceContract,
}

#[derive(Clone, Copy)]
struct Input {
    address: usize,
    size: usize,
}

impl Input {
    fn part(self, offset: usize, size: usize) -> Self {
        if !fits(self.size, offset, size) {
            invalid();
        }
        let address = self
            .address
            .checked_add(offset)
            .unwrap_or_else(|| invalid());
        Self { address, size }
    }

    fn read<const N: usize>(self, offset: usize) -> [u8; N] {
        let word = self.part(offset, N);
        // SAFETY: codec callers use this only for initialized tag, index or
        // pointer words within the checked input range. Alignment is optional.
        unsafe { (word.address as *const [u8; N]).read_unaligned() }
    }

    fn pointer(self) -> usize {
        if self.size != size_of::<usize>() {
            invalid();
        }
        usize::from_ne_bytes(self.read(0))
    }

    fn tag(self) -> usize {
        u32::from_ne_bytes(self.read(0)) as usize
    }

    fn scalar_bytes(&self, kind: u8) -> &[u8] {
        let valid = match kind {
            abi::UNIT => self.size == 0,
            abi::BOOL => self.size == 1,
            abi::SIGNED | abi::UNSIGNED => matches!(self.size, 1 | 2 | 4 | 8),
            abi::FLOAT => matches!(self.size, 4 | 8),
            abi::STRING | abi::BYTES => self.size == size_of::<usize>(),
            _ => false,
        };
        if !valid {
            invalid();
        }
        if self.size == 0 {
            return &[];
        }
        if self.address == 0 {
            invalid();
        }
        // SAFETY: only complete scalar leaves reach this method. Their native
        // sizes above cover initialized storage and exclude aggregate padding.
        unsafe { std::slice::from_raw_parts(self.address as *const u8, self.size) }
    }
}

impl From<(usize, usize)> for Input {
    fn from((address, size): (usize, usize)) -> Self {
        Self { address, size }
    }
}

struct Encoder<'a> {
    descriptor: Descriptor<'a>,
    profile: Profile,
    max_output: usize,
    output: Vec<u8>,
    path: String,
    path_over_limit: bool,
    nodes: usize,
    data: usize,
    refs: usize,
    remaining: usize,
}

impl<'a> Encoder<'a> {
    fn new(descriptor: Descriptor<'a>) -> Self {
        Self::with_profile(descriptor, Profile::Scatto)
    }

    fn new_service(descriptor: Descriptor<'a>) -> Self {
        Self::with_profile(descriptor, Profile::ServiceContract)
    }

    fn with_profile(descriptor: Descriptor<'a>, profile: Profile) -> Self {
        Self {
            descriptor,
            profile,
            max_output: match profile {
                Profile::Scatto => MAX_OUTPUT,
                Profile::ServiceContract => service_abi::DEFAULT_BYTES,
            },
            output: Vec::new(),
            path: String::new(),
            path_over_limit: false,
            nodes: 0,
            data: 0,
            refs: 0,
            remaining: GC_MAX_ALLOCATION,
        }
    }

    fn failure(&self, kind: ErrorKind) -> JsonFailure {
        if self.path_over_limit {
            JsonFailure::new(ErrorKind::Limit, "")
        } else {
            JsonFailure::new(kind, self.path.as_str())
        }
    }

    fn reserve(&mut self, amount: usize) -> Result<(), JsonFailure> {
        if amount > self.max_output.saturating_sub(self.output.len()) {
            return Err(self.failure(ErrorKind::Limit));
        }
        let needed = self.output.len() + amount;
        if needed > self.output.capacity() {
            let capacity = needed
                .max(self.output.capacity().saturating_mul(2))
                .min(self.max_output);
            self.output
                .try_reserve_exact(capacity - self.output.len())
                .map_err(|_| self.failure(ErrorKind::Limit))?;
        }
        Ok(())
    }

    fn push(&mut self, bytes: &[u8]) -> Result<(), JsonFailure> {
        self.reserve(bytes.len())?;
        self.output.extend_from_slice(bytes);
        Ok(())
    }

    fn budget(&mut self, size: Option<usize>) -> Result<(), JsonFailure> {
        self.remaining = size
            .and_then(|size| self.remaining.checked_sub(size))
            .ok_or_else(|| self.failure(ErrorKind::Limit))?;
        Ok(())
    }

    fn document_size(&mut self, nodes: usize, data: usize, refs: usize) -> Result<(), JsonFailure> {
        self.nodes = self.nodes.saturating_add(nodes);
        self.data = self.data.saturating_add(data);
        self.refs = self.refs.saturating_add(refs);
        if self.profile == Profile::ServiceContract && self.nodes > service_abi::MAX_NODES {
            return Err(self.failure(ErrorKind::Limit));
        }
        document_sizes(self.nodes, self.data, self.refs)
            .map(|_| ())
            .map_err(|_| self.failure(ErrorKind::Limit))
    }

    fn container(
        &mut self,
        depth: usize,
        refs: usize,
        opening: &[u8],
    ) -> Result<usize, JsonFailure> {
        let depth_exceeded = match self.profile {
            Profile::Scatto => depth >= JSON_MAX_DEPTH,
            Profile::ServiceContract => depth > service_abi::MAX_DEPTH,
        };
        if depth_exceeded || refs > JSON_MAX_NODES * 3 {
            return Err(self.failure(ErrorKind::Limit));
        }
        self.document_size(1, 0, refs)?;
        self.push(opening)?;
        Ok(depth + 1)
    }

    fn string(&mut self, bytes: &[u8], node: bool) -> Result<(), JsonFailure> {
        self.document_size(usize::from(node), bytes.len(), 0)?;
        self.push(b"\"")?;
        emit_escaped(bytes, |chunk| self.push(chunk))?;
        self.push(b"\"")
    }

    fn child(
        &mut self,
        part: PathPart<'_>,
        f: impl FnOnce(&mut Self) -> Result<(), JsonFailure>,
    ) -> Result<(), JsonFailure> {
        if self.path_over_limit {
            return f(self);
        }
        let saved = self.path.len();
        match part {
            PathPart::Index(index) => push_index(&mut self.path, index),
            PathPart::Key(key) => {
                // Escaping can at most double the key. Compute the exact size
                // before extending the path with attacker-controlled text.
                let escaped = key
                    .iter()
                    .filter(|byte| matches!(byte, b'~' | b'/'))
                    .count();
                if key.len().saturating_add(escaped).saturating_add(saved) >= JSON_MAX_PATH_BYTES {
                    // This is a diagnostic limit. A valid large key still
                    // serializes, and only an error below it loses its path.
                    self.path_over_limit = true;
                } else {
                    push_key(&mut self.path, key);
                }
            }
        }
        if self.path.len() > JSON_MAX_PATH_BYTES {
            self.path_over_limit = true;
        }
        let result = f(self);
        self.path_over_limit = false;
        self.path.truncate(saved);
        result
    }

    fn member(
        &mut self,
        key: &[u8],
        f: impl FnOnce(&mut Self) -> Result<(), JsonFailure>,
    ) -> Result<(), JsonFailure> {
        self.child(PathPart::Key(key), |this| {
            this.string(key, false)?;
            this.push(b":")?;
            f(this)
        })
    }

    fn comma(&mut self, index: usize) -> Result<(), JsonFailure> {
        if index != 0 {
            self.push(b",")?;
        }
        Ok(())
    }

    fn write(&mut self, input: Input, offset: usize, depth: usize) -> Result<(), JsonFailure> {
        if self.profile == Profile::ServiceContract && depth > service_abi::MAX_DEPTH {
            return Err(self.failure(ErrorKind::Limit));
        }
        let node = self.descriptor.node(offset);
        if input.size != node.size || (input.size != 0 && input.address == 0) {
            invalid();
        }
        match node.kind {
            abi::UNIT
            | abi::BOOL
            | abi::SIGNED
            | abi::UNSIGNED
            | abi::FLOAT
            | abi::STRING
            | abi::BYTES => self.scalar(input, node.kind, node.arg),
            abi::VALUE => {
                if self.profile == Profile::ServiceContract {
                    invalid();
                }
                if node.size != 16 {
                    invalid();
                }
                let document = JsonDocument::open(usize::from_ne_bytes(input.read(0)));
                let index = u32::from_ne_bytes(input.read(size_of::<usize>()));
                self.write_view(document, index, depth)
            }
            abi::ARRAY => self.array(input, node, depth),
            abi::MAP => self.map(input, node, depth),
            abi::TUPLE => {
                if self.profile == Profile::ServiceContract {
                    invalid();
                }
                self.sequence(input, node.list, node.count, depth)
            }
            abi::RECORD => self.record(input, node, depth),
            abi::OPTION => match input.tag() {
                0 => {
                    self.document_size(1, 0, 0)?;
                    self.push(b"null")
                }
                1 => {
                    if node.arg < size_of::<u32>() {
                        invalid();
                    }
                    let size = self.descriptor.node(node.list).size;
                    self.write(input.part(node.arg, size), node.list, depth)
                }
                _ => invalid(),
            },
            abi::ENUM => self.enumeration(input, node, depth),
            abi::RESULT => {
                if self.profile == Profile::ServiceContract {
                    invalid();
                }
                self.result(input, node, depth)
            }
            abi::REFINED => {
                let base = self.descriptor.node(node.list);
                if base.size != node.size || !matches!(base.kind, abi::SIGNED | abi::UNSIGNED) {
                    invalid();
                }
                let constraints = self.descriptor.constraints(node.arg, node.count);
                scalars::validate_refinement(input.scalar_bytes(base.kind), base.kind, constraints)
                    .map_err(|kind| self.failure(kind))?;
                self.scalar(input, base.kind, base.arg)
            }
            _ => invalid(),
        }
    }

    fn scalar(&mut self, input: Input, kind: u8, bits: usize) -> Result<(), JsonFailure> {
        let native = input.scalar_bytes(kind);
        let scalar = match self.profile {
            Profile::Scatto => scalars::scalar(kind, native),
            Profile::ServiceContract => scalars::service_scalar(kind, bits, native),
        }
        .map_err(|kind| self.failure(kind))?;
        match scalar {
            scalars::Scalar::Literal(token) => {
                self.document_size(1, 0, 0)?;
                self.push(token)
            }
            scalars::Scalar::Signed(value) => self.number(itoa::Buffer::new().format(value)),
            scalars::Scalar::Unsigned(value) => self.number(itoa::Buffer::new().format(value)),
            scalars::Scalar::Number(token) => self.number(&token),
            scalars::Scalar::JsonString(token) => self.string(token.as_bytes(), true),
            scalars::Scalar::String(bytes) => {
                self.budget(bytes.len().checked_add(size_of::<usize>()))?;
                self.string(bytes, true)
            }
            scalars::Scalar::Bytes(bytes) => {
                self.budget(bytes.len().checked_add(size_of::<usize>()))?;
                self.base64(bytes)
            }
        }
    }

    fn number(&mut self, token: &str) -> Result<(), JsonFailure> {
        self.document_size(1, token.len(), 0)?;
        self.push(token.as_bytes())
    }

    fn base64(&mut self, bytes: &[u8]) -> Result<(), JsonFailure> {
        let length =
            base64::encoded_len(bytes.len(), true).ok_or_else(|| self.failure(ErrorKind::Limit))?;
        self.document_size(1, length, 0)?;
        let added = length
            .checked_add(2)
            .ok_or_else(|| self.failure(ErrorKind::Limit))?;
        self.reserve(added)?;
        self.output.push(b'"');
        let start = self.output.len();
        self.output.resize(start + length, 0);
        let expected = base64::engine::general_purpose::STANDARD
            .encode_slice(bytes, &mut self.output[start..]);
        if expected != Ok(length) {
            runtime_failure("scatto runtime: inconsistent JSON Base64 size\n");
        }
        self.output.push(b'"');
        Ok(())
    }

    fn array(&mut self, input: Input, node: Node, depth: usize) -> Result<(), JsonFailure> {
        let element = self.descriptor.node(node.list);
        let array = containers::array(input.pointer(), node.object, element.size);
        self.budget(array.decoded_payload_size())?;
        let child_depth = self.container(depth, array.len(), b"[")?;
        if self.profile == Profile::Scatto && matches!(element.kind, abi::SIGNED | abi::UNSIGNED) {
            for index in 0..array.len() {
                self.comma(index)?;
                self.write_array_integer(array.element(index).into(), element, index)?;
            }
        } else {
            for index in 0..array.len() {
                self.comma(index)?;
                self.child(PathPart::Index(index), |this| {
                    this.write(array.element(index).into(), node.list, child_depth)
                })?;
            }
        }
        self.push(b"]")
    }

    #[inline]
    fn write_array_integer(
        &mut self,
        input: Input,
        element: Node,
        index: usize,
    ) -> Result<(), JsonFailure> {
        // Plain integers have no children. Only a failure needs the index path.
        match self.scalar(input, element.kind, element.arg) {
            Ok(()) => Ok(()),
            Err(failure) => self.child(PathPart::Index(index), |this| {
                Err(this.failure(failure.kind))
            }),
        }
    }

    fn map(&mut self, input: Input, node: Node, depth: usize) -> Result<(), JsonFailure> {
        let map = containers::map(
            input.pointer(),
            node.object,
            self.descriptor.node(node.list).size,
        );
        self.budget(map.decoded_payload_size())?;
        let child_depth = self.container(depth, map.len().saturating_mul(3), b"{")?;
        for index in 0..map.len() {
            self.comma(index)?;
            let (key, value) = map.entry(index);
            self.member(key, |this| {
                this.budget(key.len().checked_add(size_of::<usize>()))?;
                this.write(value.into(), node.list, child_depth)
            })?;
        }
        self.push(b"}")
    }

    fn sequence(
        &mut self,
        input: Input,
        list: usize,
        count: usize,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        let child_depth = self.container(depth, count, b"[")?;
        for (index, field) in self.descriptor.fields(list, count).enumerate() {
            self.comma(index)?;
            let child = input.part(field.offset, self.descriptor.node(field.node).size);
            self.child(PathPart::Index(index), |this| {
                this.write(child, field.node, child_depth)
            })?;
        }
        self.push(b"]")
    }

    fn record(&mut self, input: Input, node: Node, depth: usize) -> Result<(), JsonFailure> {
        let child_depth = self.container(depth, node.count.saturating_mul(3), b"{")?;
        for (index, field) in self.descriptor.fields(node.list, node.count).enumerate() {
            self.comma(index)?;
            let child = input.part(field.offset, self.descriptor.node(field.node).size);
            self.member(field.name, |this| {
                this.write(child, field.node, child_depth)
            })?;
        }
        self.push(b"}")
    }

    fn enumeration(&mut self, input: Input, node: Node, depth: usize) -> Result<(), JsonFailure> {
        let variant = self
            .descriptor
            .variants(node.list, node.count)
            .nth(input.tag())
            .unwrap_or_else(|| invalid());
        if self.profile == Profile::ServiceContract && variant.count > 1 {
            invalid();
        }
        let child_depth = self.container(depth, if variant.count == 0 { 3 } else { 6 }, b"{")?;
        if self.profile == Profile::ServiceContract && child_depth > service_abi::MAX_DEPTH {
            return Err(self.failure(ErrorKind::Limit));
        }
        self.member(b"tag", |this| this.string(variant.name, true))?;
        if variant.count != 0 {
            self.push(b",")?;
            self.member(b"value", |this| {
                if this.profile == Profile::ServiceContract {
                    let field = this
                        .descriptor
                        .fields(variant.fields, 1)
                        .next()
                        .unwrap_or_else(|| invalid());
                    let child = input.part(field.offset, this.descriptor.node(field.node).size);
                    this.write(child, field.node, child_depth)
                } else {
                    this.sequence(input, variant.fields, variant.count, child_depth)
                }
            })?;
        }
        self.push(b"}")
    }

    fn result(&mut self, input: Input, node: Node, depth: usize) -> Result<(), JsonFailure> {
        if node.count != 2 {
            invalid();
        }
        let field = self
            .descriptor
            .fields(node.list, node.count)
            .nth(input.tag())
            .unwrap_or_else(|| invalid());
        let child = input.part(field.offset, self.descriptor.node(field.node).size);
        let child_depth = self.container(depth, 6, b"{")?;
        self.member(b"tag", |this| this.string(field.name, true))?;
        self.push(b",")?;
        self.member(b"value", |this| this.write(child, field.node, child_depth))?;
        self.push(b"}")
    }

    fn write_view(
        &mut self,
        document: JsonDocument,
        index: u32,
        depth: usize,
    ) -> Result<(), JsonFailure> {
        let node = document.node(index);
        match node.tag {
            JSON_NODE_NULL => {
                self.document_size(1, 0, 0)?;
                self.push(b"null")
            }
            JSON_NODE_BOOL => {
                self.document_size(1, 0, 0)?;
                self.push(if node.data_start == 0 {
                    b"false"
                } else {
                    b"true"
                })
            }
            JSON_NODE_NUMBER => {
                let token = document.data(node);
                self.document_size(1, token.len(), 0)?;
                self.push(token)
            }
            JSON_NODE_STRING => self.string(document.data(node), true),
            JSON_NODE_ARRAY => {
                let count = node.ref_count as usize;
                let child_depth = self.container(depth, count, b"[")?;
                for position in 0..count {
                    self.comma(position)?;
                    let child = document
                        .array_child(node, position)
                        .unwrap_or_else(|| invalid());
                    self.child(PathPart::Index(position), |this| {
                        this.write_view(document, child, child_depth)
                    })?;
                }
                self.push(b"]")
            }
            JSON_NODE_OBJECT => {
                let count = document.object_len(node);
                let child_depth = self.container(depth, count.saturating_mul(3), b"{")?;
                for position in 0..count {
                    self.comma(position)?;
                    let (key, child) = document
                        .object_entry(node, position)
                        .unwrap_or_else(|| invalid());
                    self.member(key, |this| this.write_view(document, child, child_depth))?;
                }
                self.push(b"}")
            }
            _ => invalid(),
        }
    }
}

enum PathPart<'a> {
    Index(usize),
    Key(&'a [u8]),
}

/// Writes a compact JSON `Result<String, JsonError>` for the native input.
///
/// # Safety
///
/// `descriptor` points to a complete compiler-emitted graph with readable
/// relocations. `input` points to the fully initialized values of its native
/// layout, with live rooted managed references. It may be null for a
/// zero-sized layout. `output` is a separate writable 24-byte result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_encode(
    input: *const u8,
    descriptor: *const u8,
    output: *mut u8,
) {
    // SAFETY: this forwards the caller-provided compiler graph and result
    // slot under the exact safety contract documented on this entry point.
    unsafe { encode_with_profile(input, descriptor, output, Profile::Scatto) };
}

/// Writes a compact ServiceContract v1 JSON body from a concrete Scatto value.
///
/// # Safety
///
/// `descriptor` points to a complete compiler-emitted graph with readable
/// relocations. `input` points to the fully initialized values of its native
/// layout, with live rooted managed references. It may be null for a
/// zero-sized layout. `output` is a separate writable 24-byte result slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_encode_service(
    input: *const u8,
    descriptor: *const u8,
    output: *mut u8,
) {
    // SAFETY: this forwards the caller-provided compiler graph and result
    // slot under the exact safety contract documented on this entry point.
    unsafe { encode_with_profile(input, descriptor, output, Profile::ServiceContract) };
}

unsafe fn encode_with_profile(
    input: *const u8,
    descriptor: *const u8,
    output: *mut u8,
    profile: Profile,
) {
    if output.is_null() || !(output as usize).is_multiple_of(size_of::<usize>()) {
        invalid();
    }
    // SAFETY: this call receives the complete graph from generated code.
    let descriptor = unsafe { Descriptor::read(descriptor) };
    let input = Input {
        address: input as usize,
        size: descriptor.node(descriptor.root).size,
    };
    let mut encoder = match profile {
        Profile::Scatto => Encoder::new(descriptor),
        Profile::ServiceContract => Encoder::new_service(descriptor),
    };
    // Managed lookups may reach safepoints. The input stays rooted and Scatto
    // GC preserves its addresses. The final allocation uses owned bytes.
    match encoder.write(input, descriptor.root, 0) {
        Ok(()) => write_pointer_result(output, alloc_text(OBJECT_KIND_STRING, &encoder.output)),
        Err(failure) => write_error_result(output, failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(8))]
    struct UnitDescriptor([u8; abi::HEADER_SIZE + abi::NODE_SIZE]);

    fn unit_descriptor() -> UnitDescriptor {
        let mut bytes = [0; abi::HEADER_SIZE + abi::NODE_SIZE];
        let length = bytes.len() as u32;
        bytes[..4].copy_from_slice(&abi::MAGIC.to_le_bytes());
        bytes[4..6].copy_from_slice(&abi::VERSION.to_le_bytes());
        bytes[8..12].copy_from_slice(&length.to_le_bytes());
        bytes[12..16].copy_from_slice(&(abi::HEADER_SIZE as u32).to_le_bytes());
        bytes[abi::HEADER_SIZE] = abi::UNIT;
        UnitDescriptor(bytes)
    }

    #[test]
    fn oversized_error_paths_do_not_reject_valid_json_keys() {
        let blob = unit_descriptor();
        // SAFETY: the aligned fixture holds a complete initialized graph for Unit.
        let descriptor = unsafe { Descriptor::read(blob.0.as_ptr()) };
        let mut encoder = Encoder::new(descriptor);
        let key = vec![b'x'; JSON_MAX_PATH_BYTES];
        let unit = Input {
            address: 0,
            size: 0,
        };

        let depth = encoder.container(0, 3, b"{").unwrap();
        encoder
            .member(&key, |this| this.write(unit, descriptor.root, depth))
            .unwrap();
        encoder.push(b"}").unwrap();
        let text = std::str::from_utf8(&encoder.output).unwrap();
        super::super::Parser::new_validated(text).parse().unwrap();

        let failure = encoder
            .child(PathPart::Key(&key), |this| {
                Err(this.failure(ErrorKind::Range))
            })
            .unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Limit);
        assert!(failure.path.is_empty());
        let failure = encoder
            .child(PathPart::Key(&key[..key.len() - 1]), |this| {
                Err(this.failure(ErrorKind::Range))
            })
            .unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Range);
        assert_eq!(failure.path.len(), JSON_MAX_PATH_BYTES);
        assert!(encoder.path.is_empty());
    }

    #[test]
    fn integer_array_failure_keeps_its_index_path() {
        let blob = unit_descriptor();
        // SAFETY: the aligned fixture holds a complete initialized graph for Unit.
        let descriptor = unsafe { Descriptor::read(blob.0.as_ptr()) };
        let mut encoder = Encoder::new(descriptor);
        let value = i64::MIN.to_ne_bytes();
        let input = Input {
            address: value.as_ptr() as usize,
            size: value.len(),
        };
        let integer = Node {
            kind: abi::SIGNED,
            size: value.len(),
            count: 0,
            list: 0,
            object: 0,
            arg: 64,
        };
        encoder.path.push_str("/values");
        encoder.write_array_integer(input, integer, 0).unwrap();
        assert_eq!(encoder.output, b"-9223372036854775808");
        encoder.max_output = encoder.output.len();
        let failure = encoder.write_array_integer(input, integer, 1).unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Limit);
        assert_eq!(failure.path, "/values/1");
        assert_eq!(encoder.path, "/values");
    }

    #[test]
    fn oversized_wire_shapes_return_the_bounded_error() {
        let blob = unit_descriptor();
        // SAFETY: the aligned fixture holds a complete initialized graph for Unit.
        let descriptor = unsafe { Descriptor::read(blob.0.as_ptr()) };
        let mut encoder = Encoder::new(descriptor);
        let limit = encoder.container(JSON_MAX_DEPTH, 0, b"[").unwrap_err();
        assert_eq!(limit.kind, ErrorKind::Limit);
        let limit = encoder.document_size(JSON_MAX_NODES + 1, 0, 0).unwrap_err();
        assert_eq!(limit.kind, ErrorKind::Limit);
        let limit = encoder.budget(Some(GC_MAX_ALLOCATION + 1)).unwrap_err();
        assert_eq!(limit.kind, ErrorKind::Limit);
        let limit = encoder.reserve(MAX_OUTPUT + 1).unwrap_err();
        assert_eq!(limit.kind, ErrorKind::Limit);
        assert!(encoder.output.is_empty());
    }
}
