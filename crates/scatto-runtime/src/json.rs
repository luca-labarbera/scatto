use std::borrow::Cow;
use std::collections::HashSet;
use std::ptr;
use std::str;

use scatto_abi::json_service;

use crate::{
    GC_MAX_ALLOCATION, OBJECT_DESCRIPTOR_MAGIC, OBJECT_DESCRIPTOR_VERSION, OBJECT_KIND_JSON,
    OBJECT_KIND_STRING, ObjectDescriptor, POINTER_ROOT_DESCRIPTOR, ROOT_KIND_ARRAY,
    ROOT_KIND_POINTER, RootEntry, alloc_raw, alloc_text, allocate_array, array_layout,
    object_header, object_payload_size, read_descriptor_u16, runtime_failure, scatto_rt_roots_pop,
    scatto_rt_roots_push, validate_object_descriptor, validate_root_descriptor_header,
    validate_text_object,
};

mod build;
mod decode;
mod descriptor;
mod encode;

const JSON_MAX_DEPTH: usize = 128;
const JSON_MAX_NODES: usize = 1_000_000;
const JSON_INITIAL_NODE_CAPACITY_MAX: usize = 4_096;
const JSON_INITIAL_REF_CAPACITY_MAX: usize = 16_384;
const JSON_INITIAL_DATA_CAPACITY_MAX: usize = 64 * 1024;
const JSON_MAX_PATH_BYTES: usize = 1_048_576;
const JSON_RESULT_SIZE: usize = 24;
const JSON_RESULT_TAG_OFFSET: usize = 0;
const JSON_RESULT_PAYLOAD_OFFSET: usize = 8;
const JSON_RESULT_OK: u32 = 1;
const JSON_RESULT_ERR: u32 = 0;

const JSON_HEADER_SIZE: usize = 16;
const JSON_NODE_SIZE: usize = 24;
const JSON_NODE_NULL: u32 = 0;
const JSON_NODE_BOOL: u32 = 1;
const JSON_NODE_NUMBER: u32 = 2;
const JSON_NODE_STRING: u32 = 3;
const JSON_NODE_ARRAY: u32 = 4;
const JSON_NODE_OBJECT: u32 = 5;
const JSON_NO_PARENT: u32 = u32::MAX;

static JSON_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_JSON,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErrorKind {
    Syntax,
    MissingField,
    WrongType,
    Range,
    Limit,
    DuplicateKey,
}

impl ErrorKind {
    fn tag(self) -> u32 {
        match self {
            Self::Syntax => 0,
            Self::MissingField => 1,
            Self::WrongType => 2,
            Self::Range => 3,
            Self::Limit => 4,
            Self::DuplicateKey => 5,
        }
    }
}

#[derive(Debug)]
struct JsonFailure {
    kind: ErrorKind,
    path: String,
}

impl JsonFailure {
    fn new(kind: ErrorKind, path: impl Into<String>) -> Self {
        Self {
            kind,
            path: path.into(),
        }
    }
}

struct Parser<'a> {
    input: &'a [u8],
    validated_input: Option<&'a str>,
    position: usize,
    path: String,
    document: DocumentBuilder,
    duplicate_key_pool: Vec<HashSet<Cow<'a, str>>>,
    service_contract: bool,
}

impl<'a> Parser<'a> {
    #[cfg(test)]
    fn new(input: &'a [u8]) -> Self {
        Self::with_input(input, None)
    }

    fn new_validated(input: &'a str) -> Self {
        Self::with_input(input.as_bytes(), Some(input))
    }

    fn new_service(input: &'a str) -> Self {
        Self {
            service_contract: true,
            ..Self::new_validated(input)
        }
    }

    fn with_input(input: &'a [u8], validated_input: Option<&'a str>) -> Self {
        Self {
            input,
            validated_input,
            position: 0,
            path: String::new(),
            document: DocumentBuilder::with_input_capacity(input.len()),
            duplicate_key_pool: Vec::new(),
            service_contract: false,
        }
    }

    fn text_range(&self, start: usize, end: usize) -> Result<&'a str, JsonFailure> {
        if let Some(input) = self.validated_input {
            // String chunks end at ASCII quotes/escapes, and numeric tokens
            // contain only ASCII bytes, so their offsets are UTF-8 boundaries.
            // `str::get` checks that invariant safely.
            return input
                .get(start..end)
                .ok_or_else(|| self.failure(ErrorKind::Syntax));
        }
        let bytes = self
            .input
            .get(start..end)
            .ok_or_else(|| self.failure(ErrorKind::Syntax))?;
        str::from_utf8(bytes).map_err(|_| self.failure(ErrorKind::Syntax))
    }

    fn parse(mut self) -> Result<DocumentBuilder, JsonFailure> {
        self.skip_whitespace();
        let root = self.parse_value(JSON_NO_PARENT, 0)?;
        if root != 0 {
            runtime_failure("scatto runtime: invalid JSON root node\n");
        }
        self.skip_whitespace();
        if self.position != self.input.len() {
            return Err(self.failure(ErrorKind::Syntax));
        }
        Ok(self.document)
    }

    fn failure(&self, kind: ErrorKind) -> JsonFailure {
        JsonFailure::new(kind, self.path.clone())
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.position).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.position += 1;
        Some(byte)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
        }
    }

    fn parse_value(&mut self, parent: u32, depth: usize) -> Result<u32, JsonFailure> {
        if self.document.nodes.len() >= JSON_MAX_NODES
            || (self.service_contract
                && (depth > json_service::MAX_DEPTH
                    || self.document.nodes.len() >= json_service::MAX_NODES))
        {
            return Err(self.failure(ErrorKind::Limit));
        }
        let index = self.document.push_node(parent);
        let mut node = FlatNode {
            parent,
            ..FlatNode::default()
        };
        match self.peek() {
            Some(b'n') => {
                self.literal(b"null")?;
                node.tag = JSON_NODE_NULL;
            }
            Some(b't') => {
                self.literal(b"true")?;
                node.tag = JSON_NODE_BOOL;
                node.data_start = 1;
            }
            Some(b'f') => {
                self.literal(b"false")?;
                node.tag = JSON_NODE_BOOL;
            }
            Some(b'"') => {
                let value = self.parse_string()?;
                node.tag = JSON_NODE_STRING;
                append_data(&mut self.document.data, &mut node, value.as_bytes())?;
            }
            Some(b'[') => return self.parse_array(index, depth),
            Some(b'{') => return self.parse_object(index, depth),
            Some(b'-' | b'0'..=b'9') => {
                let value = self.parse_number()?;
                if self.service_contract && !value.parse::<f64>().is_ok_and(f64::is_finite) {
                    return Err(self.failure(ErrorKind::Range));
                }
                node.tag = JSON_NODE_NUMBER;
                append_data(&mut self.document.data, &mut node, value.as_bytes())?;
            }
            _ => return Err(self.failure(ErrorKind::Syntax)),
        }
        self.document.nodes[index as usize] = node;
        Ok(index)
    }

    fn literal(&mut self, literal: &[u8]) -> Result<(), JsonFailure> {
        if self.input.get(self.position..self.position + literal.len()) == Some(literal) {
            self.position += literal.len();
            Ok(())
        } else {
            Err(self.failure(ErrorKind::Syntax))
        }
    }

    fn parse_string(&mut self) -> Result<Cow<'a, str>, JsonFailure> {
        if self.bump() != Some(b'"') {
            return Err(self.failure(ErrorKind::Syntax));
        }
        let mut chunk_start = self.position;
        let mut output = None;
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.failure(ErrorKind::Syntax));
            };
            match byte {
                b'"' => {
                    let end = self.position;
                    self.position += 1;
                    if let Some(mut output) = output {
                        self.append_chunk(&mut output, chunk_start, end)?;
                        return Ok(Cow::Owned(output));
                    }
                    let text = self.text_range(chunk_start, end)?;
                    return Ok(Cow::Borrowed(text));
                }
                b'\\' => {
                    let output = output.get_or_insert_with(String::new);
                    self.append_chunk(output, chunk_start, self.position)?;
                    self.position += 1;
                    self.parse_escape(output)?;
                    chunk_start = self.position;
                }
                0x00..=0x1f => return Err(self.failure(ErrorKind::Syntax)),
                _ => self.position += 1,
            }
        }
    }

    fn append_chunk(
        &self,
        output: &mut String,
        start: usize,
        end: usize,
    ) -> Result<(), JsonFailure> {
        let chunk = self.text_range(start, end)?;
        output.push_str(chunk);
        Ok(())
    }

    fn parse_escape(&mut self, output: &mut String) -> Result<(), JsonFailure> {
        match self.bump() {
            Some(b'"') => output.push('"'),
            Some(b'\\') => output.push('\\'),
            Some(b'/') => output.push('/'),
            Some(b'b') => output.push('\u{0008}'),
            Some(b'f') => output.push('\u{000c}'),
            Some(b'n') => output.push('\n'),
            Some(b'r') => output.push('\r'),
            Some(b't') => output.push('\t'),
            Some(b'u') => {
                let first = self.parse_hex4()?;
                let scalar = if (0xd800..=0xdbff).contains(&first) {
                    if self.bump() != Some(b'\\') || self.bump() != Some(b'u') {
                        return Err(self.failure(ErrorKind::Syntax));
                    }
                    let second = self.parse_hex4()?;
                    if !(0xdc00..=0xdfff).contains(&second) {
                        return Err(self.failure(ErrorKind::Syntax));
                    }
                    0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00)
                } else if (0xdc00..=0xdfff).contains(&first) {
                    return Err(self.failure(ErrorKind::Syntax));
                } else {
                    u32::from(first)
                };
                let character =
                    char::from_u32(scalar).ok_or_else(|| self.failure(ErrorKind::Syntax))?;
                output.push(character);
            }
            _ => return Err(self.failure(ErrorKind::Syntax)),
        }
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonFailure> {
        let mut value = 0u16;
        for _ in 0..4 {
            let digit = match self.bump() {
                Some(b'0'..=b'9') => self.input[self.position - 1] - b'0',
                Some(b'a'..=b'f') => self.input[self.position - 1] - b'a' + 10,
                Some(b'A'..=b'F') => self.input[self.position - 1] - b'A' + 10,
                _ => return Err(self.failure(ErrorKind::Syntax)),
            };
            value = (value << 4) | u16::from(digit);
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Cow<'a, str>, JsonFailure> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.position += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(self.failure(ErrorKind::Syntax));
                }
            }
            Some(b'1'..=b'9') => {
                self.position += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            _ => return Err(self.failure(ErrorKind::Syntax)),
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.failure(ErrorKind::Syntax));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.failure(ErrorKind::Syntax));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }
        let token = self.text_range(start, self.position)?;
        Ok(Cow::Borrowed(token))
    }

    fn parse_array(&mut self, node_index: u32, depth: usize) -> Result<u32, JsonFailure> {
        if depth >= JSON_MAX_DEPTH {
            return Err(self.failure(ErrorKind::Limit));
        }
        self.position += 1;
        self.skip_whitespace();
        let mut elements = Vec::new();
        if self.peek() == Some(b']') {
            self.position += 1;
            let parent = self.document.nodes[node_index as usize].parent;
            self.document.nodes[node_index as usize] = FlatNode {
                tag: JSON_NODE_ARRAY,
                parent,
                ..FlatNode::default()
            };
            return Ok(node_index);
        }
        let mut element_index = 0usize;
        loop {
            let saved = self.path.len();
            push_index(&mut self.path, element_index);
            let value = self.parse_value(node_index, depth + 1)?;
            self.path.truncate(saved);
            elements.push(value);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.position += 1;
                    self.skip_whitespace();
                    element_index = element_index
                        .checked_add(1)
                        .ok_or_else(|| self.failure(ErrorKind::Limit))?;
                }
                Some(b']') => {
                    self.position += 1;
                    break;
                }
                _ => return Err(self.failure(ErrorKind::Syntax)),
            }
        }
        let ref_start =
            u32::try_from(self.document.refs.len()).map_err(|_| self.failure(ErrorKind::Limit))?;
        self.document.refs.extend_from_slice(&elements);
        let parent = self.document.nodes[node_index as usize].parent;
        self.document.nodes[node_index as usize] = FlatNode {
            tag: JSON_NODE_ARRAY,
            parent,
            ref_start,
            ref_count: u32::try_from(elements.len()).map_err(|_| self.failure(ErrorKind::Limit))?,
            ..FlatNode::default()
        };
        Ok(node_index)
    }

    fn parse_object(&mut self, node_index: u32, depth: usize) -> Result<u32, JsonFailure> {
        if depth >= JSON_MAX_DEPTH {
            return Err(self.failure(ErrorKind::Limit));
        }
        self.position += 1;
        self.skip_whitespace();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.position += 1;
            let parent = self.document.nodes[node_index as usize].parent;
            self.document.nodes[node_index as usize] = FlatNode {
                tag: JSON_NODE_OBJECT,
                parent,
                ..FlatNode::default()
            };
            return Ok(node_index);
        }
        // Reuse a completed nested object's table when parsing siblings. The
        // standard HashSet hasher randomizes key placement, so untrusted JSON
        // cannot choose a deterministic collision pattern.
        let mut keys = self.duplicate_key_pool.pop().unwrap_or_default();
        keys.clear();
        loop {
            if self.peek() != Some(b'"') {
                return Err(self.failure(ErrorKind::Syntax));
            }
            let key = self.parse_string()?;
            let path_start = self.path.len();
            push_key(&mut self.path, key.as_bytes());
            if !keys.insert(key.clone()) {
                return Err(self.failure(ErrorKind::DuplicateKey));
            }
            self.skip_whitespace();
            if self.bump() != Some(b':') {
                let failure = self.failure(ErrorKind::Syntax);
                self.path.truncate(path_start);
                return Err(failure);
            }
            self.skip_whitespace();
            let key_start = u32::try_from(self.document.data.len())
                .map_err(|_| self.failure(ErrorKind::Limit))?;
            self.document.data.extend_from_slice(key.as_bytes());
            let key_len = u32::try_from(key.len()).map_err(|_| self.failure(ErrorKind::Limit))?;
            let value = self.parse_value(node_index, depth + 1)?;
            self.path.truncate(path_start);
            entries.push((key_start, key_len, value));
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.position += 1;
                    self.skip_whitespace();
                }
                Some(b'}') => {
                    self.position += 1;
                    break;
                }
                _ => return Err(self.failure(ErrorKind::Syntax)),
            }
        }
        let ref_start =
            u32::try_from(self.document.refs.len()).map_err(|_| self.failure(ErrorKind::Limit))?;
        for (key_start, key_len, value) in entries.iter().copied() {
            self.document.refs.push(key_start);
            self.document.refs.push(key_len);
            self.document.refs.push(value);
        }
        let parent = self.document.nodes[node_index as usize].parent;
        self.document.nodes[node_index as usize] = FlatNode {
            tag: JSON_NODE_OBJECT,
            parent,
            ref_start,
            ref_count: u32::try_from(entries.len().saturating_mul(3))
                .map_err(|_| self.failure(ErrorKind::Limit))?,
            ..FlatNode::default()
        };
        self.duplicate_key_pool.push(keys);
        Ok(node_index)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FlatNode {
    tag: u32,
    parent: u32,
    data_start: u32,
    data_len: u32,
    ref_start: u32,
    ref_count: u32,
}

#[derive(Debug)]
struct DocumentBuilder {
    nodes: Vec<FlatNode>,
    data: Vec<u8>,
    refs: Vec<u32>,
}

impl DocumentBuilder {
    fn with_input_capacity(input_bytes: usize) -> Self {
        let (node_capacity, data_capacity, ref_capacity) = initial_capacities(input_bytes);
        Self {
            nodes: Vec::with_capacity(node_capacity),
            data: Vec::with_capacity(data_capacity),
            refs: Vec::with_capacity(ref_capacity),
        }
    }

    fn push_node(&mut self, parent: u32) -> u32 {
        let index = self.nodes.len() as u32;
        self.nodes.push(FlatNode {
            parent,
            ..FlatNode::default()
        });
        index
    }

    fn finish(mut self) -> Result<usize, JsonFailure> {
        let (payload_size, data_storage_len) =
            document_sizes(self.nodes.len(), self.data.len(), self.refs.len())?;
        self.data.resize(data_storage_len, 0);
        let payload = alloc_raw(
            &JSON_DESCRIPTOR as *const ObjectDescriptor as usize,
            payload_size,
        );
        // SAFETY: `alloc_raw` returned `payload_size` writable bytes. The size
        // check covers the header, every node, padded data and all references;
        // each loop index is bounded by the vector length included in that
        // calculation. The Rust-owned source buffers cannot overlap payload.
        unsafe {
            ptr::write_unaligned(payload as *mut u32, self.nodes.len() as u32);
            ptr::write_unaligned((payload + 4) as *mut u32, data_storage_len as u32);
            ptr::write_unaligned((payload + 8) as *mut u32, self.refs.len() as u32);
            ptr::write_unaligned((payload + 12) as *mut u32, 0);
            let nodes_start = payload + JSON_HEADER_SIZE;
            for (index, node) in self.nodes.iter().enumerate() {
                let start = nodes_start + index * JSON_NODE_SIZE;
                ptr::write_unaligned(start as *mut u32, node.tag);
                ptr::write_unaligned((start + 4) as *mut u32, node.parent);
                ptr::write_unaligned((start + 8) as *mut u32, node.data_start);
                ptr::write_unaligned((start + 12) as *mut u32, node.data_len);
                ptr::write_unaligned((start + 16) as *mut u32, node.ref_start);
                ptr::write_unaligned((start + 20) as *mut u32, node.ref_count);
            }
            let data_start = nodes_start + self.nodes.len() * JSON_NODE_SIZE;
            if !self.data.is_empty() {
                ptr::copy_nonoverlapping(
                    self.data.as_ptr(),
                    data_start as *mut u8,
                    self.data.len(),
                );
            }
            let refs_start = data_start + data_storage_len;
            for (index, value) in self.refs.iter().enumerate() {
                ptr::write_unaligned((refs_start + index * 4) as *mut u32, *value);
            }
        }
        Ok(payload)
    }
}

fn initial_capacities(input_bytes: usize) -> (usize, usize, usize) {
    (
        (input_bytes / 8).clamp(8, JSON_INITIAL_NODE_CAPACITY_MAX),
        input_bytes.min(JSON_INITIAL_DATA_CAPACITY_MAX),
        (input_bytes / 4).clamp(4, JSON_INITIAL_REF_CAPACITY_MAX),
    )
}

fn append_data(data: &mut Vec<u8>, node: &mut FlatNode, bytes: &[u8]) -> Result<(), JsonFailure> {
    node.data_start =
        u32::try_from(data.len()).map_err(|_| JsonFailure::new(ErrorKind::Limit, ""))?;
    node.data_len =
        u32::try_from(bytes.len()).map_err(|_| JsonFailure::new(ErrorKind::Limit, ""))?;
    data.extend_from_slice(bytes);
    Ok(())
}

fn document_sizes(
    node_count: usize,
    data_len: usize,
    ref_count: usize,
) -> Result<(usize, usize), JsonFailure> {
    if node_count > JSON_MAX_NODES {
        return Err(JsonFailure::new(ErrorKind::Limit, ""));
    }
    let data_storage_len = data_len
        .checked_add(3)
        .map(|value| value & !3)
        .ok_or_else(|| JsonFailure::new(ErrorKind::Limit, ""))?;
    let payload_size = JSON_HEADER_SIZE
        .checked_add(
            node_count
                .checked_mul(JSON_NODE_SIZE)
                .ok_or_else(|| JsonFailure::new(ErrorKind::Limit, ""))?,
        )
        .and_then(|size| size.checked_add(data_storage_len))
        .and_then(|size| size.checked_add(ref_count.checked_mul(std::mem::size_of::<u32>())?))
        .ok_or_else(|| JsonFailure::new(ErrorKind::Limit, ""))?;
    if payload_size > GC_MAX_ALLOCATION {
        return Err(JsonFailure::new(ErrorKind::Limit, ""));
    }
    Ok((payload_size, data_storage_len))
}

#[derive(Clone, Copy)]
struct JsonDocument {
    payload: usize,
    node_count: u32,
    data_len: u32,
    ref_count: u32,
    data_start: usize,
    refs_start: usize,
}

impl JsonDocument {
    fn open(pointer: usize) -> Self {
        if pointer == 0 {
            runtime_failure("scatto runtime: null JSON document\n");
        }
        let (_, header) = object_header(pointer);
        if header.kind != OBJECT_KIND_JSON {
            runtime_failure("scatto runtime: JSON document has the wrong object kind\n");
        }
        let payload_size = object_payload_size(pointer);
        if payload_size < JSON_HEADER_SIZE {
            runtime_failure("scatto runtime: truncated JSON document\n");
        }
        let raw_node_count = unsafe { ptr::read_unaligned(pointer as *const u32) };
        let raw_data_len = unsafe { ptr::read_unaligned((pointer + 4) as *const u32) };
        let raw_ref_count = unsafe { ptr::read_unaligned((pointer + 8) as *const u32) };
        if raw_node_count == 0 || raw_node_count as usize > JSON_MAX_NODES {
            runtime_failure("scatto runtime: invalid JSON node count\n");
        }
        let node_count = usize::try_from(raw_node_count)
            .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON node count overflow\n"));
        let data_len = usize::try_from(raw_data_len)
            .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON data length overflow\n"));
        let ref_count = usize::try_from(raw_ref_count)
            .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON ref count overflow\n"));
        let nodes_bytes = node_count
            .checked_mul(JSON_NODE_SIZE)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON node table overflow\n"));
        let data_start = pointer
            .checked_add(JSON_HEADER_SIZE)
            .and_then(|start| start.checked_add(nodes_bytes))
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON data offset overflow\n"));
        let refs_start = data_start
            .checked_add(data_len)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON refs offset overflow\n"));
        let refs_bytes = ref_count
            .checked_mul(std::mem::size_of::<u32>())
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON refs size overflow\n"));
        let expected = refs_start
            .checked_add(refs_bytes)
            .and_then(|end| end.checked_sub(pointer))
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON document size overflow\n"));
        if expected != payload_size {
            runtime_failure("scatto runtime: JSON document size mismatch\n");
        }
        Self {
            payload: pointer,
            node_count: raw_node_count,
            data_len: raw_data_len,
            ref_count: raw_ref_count,
            data_start,
            refs_start,
        }
    }

    fn node(&self, index: u32) -> FlatNode {
        if index >= self.node_count {
            runtime_failure("scatto runtime: JSON node index out of range\n");
        }
        let start = self.payload + JSON_HEADER_SIZE + index as usize * JSON_NODE_SIZE;
        unsafe {
            FlatNode {
                tag: ptr::read_unaligned(start as *const u32),
                parent: ptr::read_unaligned((start + 4) as *const u32),
                data_start: ptr::read_unaligned((start + 8) as *const u32),
                data_len: ptr::read_unaligned((start + 12) as *const u32),
                ref_start: ptr::read_unaligned((start + 16) as *const u32),
                ref_count: ptr::read_unaligned((start + 20) as *const u32),
            }
        }
    }

    fn data(&self, node: FlatNode) -> &'static [u8] {
        let start = node.data_start as usize;
        let end = start
            .checked_add(node.data_len as usize)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON data range overflow\n"));
        if end > self.data_len as usize {
            runtime_failure("scatto runtime: JSON data range outside document\n");
        }
        unsafe {
            std::slice::from_raw_parts(
                (self.data_start + start) as *const u8,
                node.data_len as usize,
            )
        }
    }

    fn refs(&self, node: FlatNode) -> &'static [u32] {
        let start = node.ref_start as usize;
        let end = start
            .checked_add(node.ref_count as usize)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON refs range overflow\n"));
        if end > self.ref_count as usize {
            runtime_failure("scatto runtime: JSON refs range outside document\n");
        }
        unsafe {
            std::slice::from_raw_parts(
                (self.refs_start + start * std::mem::size_of::<u32>()) as *const u32,
                node.ref_count as usize,
            )
        }
    }

    fn array_child(&self, node: FlatNode, index: usize) -> Option<u32> {
        let refs = self.refs(node);
        let child = *refs.get(index)?;
        if child >= self.node_count {
            runtime_failure("scatto runtime: JSON child index out of range\n");
        }
        Some(child)
    }

    fn object_entry(&self, node: FlatNode, index: usize) -> Option<(&'static [u8], u32)> {
        if !node.ref_count.is_multiple_of(3) {
            runtime_failure("scatto runtime: malformed JSON object entry table\n");
        }
        let refs = self.refs(node);
        let start = index.checked_mul(3)?;
        let key_start = *refs.get(start)? as usize;
        let key_len = *refs.get(start + 1)? as usize;
        let value = *refs.get(start + 2)?;
        if value >= self.node_count {
            runtime_failure("scatto runtime: JSON object value index out of range\n");
        }
        let end = key_start
            .checked_add(key_len)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON key range overflow\n"));
        if end > self.data_len as usize {
            runtime_failure("scatto runtime: JSON key outside data pool\n");
        }
        let key = unsafe {
            std::slice::from_raw_parts((self.data_start + key_start) as *const u8, key_len)
        };
        Some((key, value))
    }

    fn object_len(&self, node: FlatNode) -> usize {
        if !node.ref_count.is_multiple_of(3) {
            runtime_failure("scatto runtime: malformed JSON object entry table\n");
        }
        node.ref_count as usize / 3
    }

    fn path(&self, index: u32) -> Result<String, JsonFailure> {
        let mut segments = Vec::new();
        let mut current = index;
        let mut steps = 0usize;
        while current != 0 {
            steps += 1;
            if steps > JSON_MAX_DEPTH {
                return Err(JsonFailure::new(ErrorKind::Limit, ""));
            }
            let node = self.node(current);
            if node.parent == JSON_NO_PARENT {
                runtime_failure("scatto runtime: JSON parent chain has no root\n");
            }
            let parent = self.node(node.parent);
            match parent.tag {
                JSON_NODE_ARRAY => {
                    let position = self
                        .refs(parent)
                        .iter()
                        .position(|child| *child == current)
                        .unwrap_or_else(|| {
                            runtime_failure("scatto runtime: JSON child absent from parent array\n")
                        });
                    segments.push(format!("/{position}"));
                }
                JSON_NODE_OBJECT => {
                    let mut found = None;
                    for entry in 0..self.object_len(parent) {
                        let (key, child) = self.object_entry(parent, entry).unwrap_or_else(|| {
                            runtime_failure("scatto runtime: JSON object entry missing\n")
                        });
                        if child == current {
                            found = Some(key);
                            break;
                        }
                    }
                    let key = found.unwrap_or_else(|| {
                        runtime_failure("scatto runtime: JSON child absent from parent object\n")
                    });
                    let mut segment = String::from("/");
                    push_escaped(&mut segment, key);
                    segments.push(segment);
                }
                _ => runtime_failure("scatto runtime: JSON parent is not a container\n"),
            }
            current = node.parent;
        }
        segments.reverse();
        let mut path = String::new();
        for segment in segments {
            if path.len().saturating_add(segment.len()) > JSON_MAX_PATH_BYTES {
                return Err(JsonFailure::new(ErrorKind::Limit, ""));
            }
            path.push_str(&segment);
        }
        Ok(path)
    }
}

fn push_escaped(output: &mut String, bytes: &[u8]) {
    let text = str::from_utf8(bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON key is not valid UTF-8\n"));
    for character in text.chars() {
        match character {
            '~' => output.push_str("~0"),
            '/' => output.push_str("~1"),
            _ => output.push(character),
        }
    }
}

fn push_key(path: &mut String, key: &[u8]) {
    path.push('/');
    push_escaped(path, key);
}

fn push_index(path: &mut String, index: usize) {
    path.push('/');
    path.push_str(itoa::Buffer::new().format(index));
}

fn write_json_value_result(output: *mut u8, document: usize, index: u32) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    unsafe {
        ptr::write_bytes(output, 0, JSON_RESULT_SIZE);
        ptr::write_unaligned(
            output.add(JSON_RESULT_TAG_OFFSET) as *mut u32,
            JSON_RESULT_OK,
        );
        ptr::write_unaligned(
            output.add(JSON_RESULT_PAYLOAD_OFFSET) as *mut usize,
            document,
        );
        ptr::write_unaligned(
            output.add(JSON_RESULT_PAYLOAD_OFFSET + 8) as *mut u32,
            index,
        );
    }
}

fn write_pointer_result(output: *mut u8, value: usize) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    // SAFETY: callers supply the writable 24-byte JSON Result slot. Both
    // String and Array success payloads contain one managed pointer.
    unsafe {
        ptr::write_bytes(output, 0, JSON_RESULT_SIZE);
        ptr::write_unaligned(
            output.add(JSON_RESULT_TAG_OFFSET) as *mut u32,
            JSON_RESULT_OK,
        );
        ptr::write_unaligned(output.add(JSON_RESULT_PAYLOAD_OFFSET) as *mut usize, value);
    }
}

fn write_int_result(output: *mut u8, value: i64) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    unsafe {
        ptr::write_bytes(output, 0, JSON_RESULT_SIZE);
        ptr::write_unaligned(
            output.add(JSON_RESULT_TAG_OFFSET) as *mut u32,
            JSON_RESULT_OK,
        );
        ptr::write_unaligned(output.add(JSON_RESULT_PAYLOAD_OFFSET) as *mut i64, value);
    }
}

fn write_bool_result(output: *mut u8, value: bool) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    // SAFETY: this helper is called only with the writable 24-byte result slot
    // guaranteed by the public JSON decoder's FFI contract.
    unsafe {
        ptr::write_bytes(output, 0, JSON_RESULT_SIZE);
        ptr::write_unaligned(
            output.add(JSON_RESULT_TAG_OFFSET) as *mut u32,
            JSON_RESULT_OK,
        );
        ptr::write_unaligned(output.add(JSON_RESULT_PAYLOAD_OFFSET), u8::from(value));
    }
}

fn write_float_result(output: *mut u8, value: f64) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    // SAFETY: this helper is called only with the writable 24-byte result slot
    // guaranteed by the public JSON decoder's FFI contract.
    unsafe {
        ptr::write_bytes(output, 0, JSON_RESULT_SIZE);
        ptr::write_unaligned(
            output.add(JSON_RESULT_TAG_OFFSET) as *mut u32,
            JSON_RESULT_OK,
        );
        ptr::write_unaligned(output.add(JSON_RESULT_PAYLOAD_OFFSET) as *mut f64, value);
    }
}

fn write_error_result(output: *mut u8, failure: JsonFailure) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    let (kind, path) = if failure.path.len() > JSON_MAX_PATH_BYTES {
        (ErrorKind::Limit, String::new())
    } else {
        (failure.kind, failure.path)
    };
    let path = alloc_text(OBJECT_KIND_STRING, path.as_bytes());
    unsafe {
        ptr::write_bytes(output, 0, JSON_RESULT_SIZE);
        ptr::write_unaligned(
            output.add(JSON_RESULT_TAG_OFFSET) as *mut u32,
            JSON_RESULT_ERR,
        );
        ptr::write_unaligned(
            output.add(JSON_RESULT_PAYLOAD_OFFSET) as *mut u32,
            kind.tag(),
        );
        ptr::write_unaligned(
            output.add(JSON_RESULT_PAYLOAD_OFFSET + 8) as *mut usize,
            path,
        );
    }
}

unsafe fn read_value(pointer: *const u8) -> (JsonDocument, u32) {
    if pointer.is_null() {
        runtime_failure("scatto runtime: null JSON value\n");
    }
    let document = unsafe { ptr::read_unaligned(pointer as *const usize) };
    let index = unsafe { ptr::read_unaligned(pointer.add(8) as *const u32) };
    let document = JsonDocument::open(document);
    document.node(index);
    (document, index)
}

/// Constructs a typed JSON value or a modified immutable JSON value.
///
/// # Safety
///
/// The pointer arguments must match `operation`: managed strings for string
/// operands and live 16-byte JSON `Value` slots for value operands. `output`
/// must point to 24 writable bytes for `Result<Value, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_build(
    operation: u32,
    first: u64,
    second: u64,
    third: u64,
    output: *mut u8,
) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    // SAFETY: this ABI boundary receives compiler-generated calls whose pointer
    // operands are kept rooted and live for the duration of the call.
    match unsafe { build::construct(operation, first, second, third) } {
        Ok(document) => match document.finish() {
            Ok(document) => write_json_value_result(output, document, 0),
            Err(failure) => write_error_result(output, failure),
        },
        Err(failure) => write_error_result(output, failure),
    }
}

/// Parses one bounded JSON document into managed `Value`.
///
/// # Safety
///
/// `input` must reference a live managed `String`; `output` must point to at
/// least 24 writable bytes for `Result<Value, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_parse(input: *const u8, output: *mut u8) {
    if output.is_null() {
        runtime_failure("scatto runtime: null JSON result storage\n");
    }
    match parse_document(input) {
        Ok(document) => write_json_value_result(output, document, 0),
        Err(failure) => write_error_result(output, failure),
    }
}

fn parse_document(input: *const u8) -> Result<usize, JsonFailure> {
    parse_typed_document(input, false)
}

fn parse_service_document(input: *const u8) -> Result<usize, JsonFailure> {
    parse_typed_document(input, true)
}

fn parse_typed_document(input: *const u8, service_contract: bool) -> Result<usize, JsonFailure> {
    if input.is_null() {
        runtime_failure("scatto runtime: null JSON input\n");
    }
    let input = validate_text_object(input as usize, OBJECT_KIND_STRING);
    let max_input = if service_contract {
        json_service::DEFAULT_BYTES
    } else {
        GC_MAX_ALLOCATION
    };
    if input.len() > max_input {
        return Err(JsonFailure::new(ErrorKind::Limit, ""));
    }
    let text = str::from_utf8(input)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON input is not valid UTF-8\n"));
    let parser = if service_contract {
        Parser::new_service(text)
    } else {
        Parser::new_validated(text)
    };
    parser.parse().and_then(DocumentBuilder::finish)
}

/// Serializes a managed JSON `Value` into compact managed `String`.
///
/// # Safety
///
/// `value` must reference a live 16-byte `Value` aggregate; `output` must
/// point to at least 24 writable bytes for `Result<String, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_stringify(value: *const u8, output: *mut u8) {
    let (document, index) = unsafe { read_value(value) };
    let mut serialized = Vec::new();
    match write_node(&document, index, &mut serialized, 0) {
        Ok(()) => {
            let text = alloc_text(OBJECT_KIND_STRING, &serialized);
            write_pointer_result(output, text);
        }
        Err(failure) => write_error_result(output, failure),
    }
}

/// Returns one object member by exact decoded key.
///
/// # Safety
///
/// `value` must reference a live `Value`, `name` a live managed `String`, and
/// `output` at least 24 writable bytes for `Result<Value, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_field(value: *const u8, name: *const u8, output: *mut u8) {
    let (document, index) = unsafe { read_value(value) };
    if name.is_null() {
        runtime_failure("scatto runtime: null JSON field name\n");
    }
    let name = validate_text_object(name as usize, OBJECT_KIND_STRING);
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_OBJECT {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    for entry in 0..document.object_len(node) {
        let (key, child) = document
            .object_entry(node, entry)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON object entry missing\n"));
        if key == name {
            write_json_value_result(output, document.payload, child);
            return;
        }
    }
    let mut missing = path;
    push_key(&mut missing, name);
    write_error_result(output, JsonFailure::new(ErrorKind::MissingField, missing));
}

/// Checks whether an object has an exact decoded member name.
///
/// # Safety
///
/// `value` must reference a live `Value`, `name` a live managed `String`, and
/// `output` at least 24 writable bytes for `Result<Bool, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_has_field(
    value: *const u8,
    name: *const u8,
    output: *mut u8,
) {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, index) = unsafe { read_value(value) };
    if name.is_null() {
        runtime_failure("scatto runtime: null JSON field name\n");
    }
    let name = validate_text_object(name as usize, OBJECT_KIND_STRING);
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_OBJECT {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let present = (0..document.object_len(node)).any(|entry| {
        let (key, _) = document
            .object_entry(node, entry)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON object entry missing\n"));
        key == name
    });
    write_bool_result(output, present);
}

/// Returns the number of items in a JSON array node.
///
/// # Safety
///
/// `value` must reference a live `Value`; `output` must point to at least 24
/// writable bytes for `Result<Int, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_array_len(value: *const u8, output: *mut u8) {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_ARRAY {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let length = document.refs(node).len();
    let length = i64::try_from(length)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON array length overflow\n"));
    write_int_result(output, length);
}

/// Returns the number of members in a JSON object node.
///
/// # Safety
///
/// `value` must reference a live `Value`; `output` must point to at least 24
/// writable bytes for `Result<Int, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_object_len(value: *const u8, output: *mut u8) {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    if node.tag != JSON_NODE_OBJECT {
        let path = match document.path(index) {
            Ok(path) => path,
            Err(failure) => {
                write_error_result(output, failure);
                return;
            }
        };
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let length = document.object_len(node);
    let length = i64::try_from(length)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON object length overflow\n"));
    write_int_result(output, length);
}

/// Copies decoded member names in document order into a managed String array.
///
/// # Safety
///
/// `value` must reference a live, rooted `Value` for the whole call.
/// `descriptor` must be the static compiler descriptor for `Array<String>`.
/// `output` must point to a writable 24-byte `Result<Array<String>, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_object_keys(
    value: *const u8,
    descriptor: usize,
    output: *mut u8,
) {
    // SAFETY: the caller keeps the Value slot and its document rooted during
    // all allocations, including those that consume a borrowed key slice.
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    if node.tag != JSON_NODE_OBJECT {
        let failure = match document.path(index) {
            Ok(path) => JsonFailure::new(ErrorKind::WrongType, path),
            Err(failure) => failure,
        };
        write_error_result(output, failure);
        return;
    }

    let descriptor = validate_object_descriptor(descriptor);
    let (data_offset, element_size, element_align, stride) = array_layout(descriptor);
    let blob = descriptor.root_blob;
    let (_, _, child_offset) = validate_root_descriptor_header(blob, ROOT_KIND_ARRAY);
    // array_layout has checked the child range before we read its kind.
    if read_descriptor_u16(blob + child_offset, 6) != ROOT_KIND_POINTER
        || element_size != size_of::<usize>()
        || element_align != align_of::<usize>()
        || stride != size_of::<usize>()
    {
        runtime_failure("scatto runtime: JSON object keys require a String array descriptor\n");
    }

    let count = document.object_len(node);
    let _ = document.refs(node);
    let array = allocate_array(descriptor, count);
    let mut array_root = array;
    let mut entry = RootEntry {
        address: ptr::addr_of_mut!(array_root) as usize,
        descriptor: &POINTER_ROOT_DESCRIPTOR as *const _ as usize,
    };
    // SAFETY: the entry and pointer slot stay live until the matching pop.
    // allocate_array zeroed all pointer slots before publication.
    unsafe { scatto_rt_roots_push(&mut entry, 1) };
    for index in 0..count {
        let (key, _) = document
            .object_entry(node, index)
            .unwrap_or_else(|| runtime_failure("scatto runtime: JSON object entry missing\n"));
        let key = alloc_text(OBJECT_KIND_STRING, key);
        let address = array + data_offset + index * stride;
        // SAFETY: the rooted array has count initialized pointer slots at
        // these offsets. No allocation occurs between creating and storing
        // this key.
        unsafe { ptr::write_unaligned(address as *mut usize, key) };
    }
    write_pointer_result(output, array);
    scatto_rt_roots_pop();
}

/// Returns a shared managed view of one JSON array item.
///
/// # Safety
///
/// Value must reference a live JSON Value, index readable Int storage, and
/// output writable storage for Result<Value, JsonError>.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_array_get(
    value: *const u8,
    index: *const u8,
    output: *mut u8,
) {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, value_index) = unsafe { read_value(value) };
    if index.is_null() {
        runtime_failure("scatto runtime: null JSON array index\n");
    }
    // SAFETY: after the null check, the FFI caller guarantees that `index`
    // points to an initialized Scatto Int slot readable for this call.
    let index = unsafe { ptr::read_unaligned(index as *const i64) };
    let node = document.node(value_index);
    let path = match document.path(value_index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_ARRAY {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let child = usize::try_from(index)
        .ok()
        .and_then(|index| document.array_child(node, index));
    if let Some(child) = child {
        write_json_value_result(output, document.payload, child);
        return;
    }
    let mut missing = path;
    missing.push('/');
    missing.push_str(&index.to_string());
    write_error_result(output, JsonFailure::new(ErrorKind::MissingField, missing));
}

/// Copies a JSON string value into managed `String`.
///
/// # Safety
///
/// `value` must reference a live `Value`; `output` must point to at least 24
/// writable bytes for `Result<String, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_as_string(value: *const u8, output: *mut u8) {
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_STRING {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let text = alloc_text(OBJECT_KIND_STRING, document.data(node));
    write_pointer_result(output, text);
}

/// Copies an exact JSON integer into `Int`.
///
/// # Safety
///
/// `value` must reference a live `Value`; `output` must point to at least 24
/// writable bytes for `Result<Int, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_as_int(value: *const u8, output: *mut u8) {
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_NUMBER {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let token = document.data(node);
    if token.iter().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
        write_error_result(output, JsonFailure::new(ErrorKind::Range, path));
        return;
    }
    let token = str::from_utf8(token)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON number is not ASCII\n"));
    match token.parse::<i64>() {
        Ok(value) => write_int_result(output, value),
        Err(_) => write_error_result(output, JsonFailure::new(ErrorKind::Range, path)),
    }
}

/// Decodes a JSON Bool node without coercion.
///
/// # Safety
///
/// `value` must reference a live, rooted `Value`; `output` must point to at
/// least 24 writable bytes for `Result<Bool, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_as_bool(value: *const u8, output: *mut u8) {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_BOOL {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    write_bool_result(output, node.data_start == 1);
}

/// Decodes a finite JSON Number token as an IEEE-754 binary64 Float.
///
/// # Safety
///
/// `value` must reference a live, rooted `Value`; `output` must point to at
/// least 24 writable bytes for `Result<Float, JsonError>`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_as_float(value: *const u8, output: *mut u8) {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, index) = unsafe { read_value(value) };
    let node = document.node(index);
    let path = match document.path(index) {
        Ok(path) => path,
        Err(failure) => {
            write_error_result(output, failure);
            return;
        }
    };
    if node.tag != JSON_NODE_NUMBER {
        write_error_result(output, JsonFailure::new(ErrorKind::WrongType, path));
        return;
    }
    let token = str::from_utf8(document.data(node))
        .unwrap_or_else(|_| runtime_failure("scatto runtime: JSON number is not ASCII\n"));
    match token.parse::<f64>() {
        Ok(value) if value.is_finite() => write_float_result(output, value),
        _ => write_error_result(output, JsonFailure::new(ErrorKind::Range, path)),
    }
}

/// Tests whether the selected JSON node is null.
///
/// # Safety
///
/// `value` must reference a live, rooted `Value`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_json_is_null(value: *const u8) -> u8 {
    // SAFETY: the generated caller passes a live, rooted `Value` storage slot
    // as required by this function's FFI contract.
    let (document, index) = unsafe { read_value(value) };
    u8::from(document.node(index).tag == JSON_NODE_NULL)
}

fn write_node(
    document: &JsonDocument,
    index: u32,
    output: &mut Vec<u8>,
    depth: usize,
) -> Result<(), JsonFailure> {
    if depth > JSON_MAX_DEPTH {
        return Err(JsonFailure::new(ErrorKind::Limit, document.path(index)?));
    }
    let node = document.node(index);
    match node.tag {
        JSON_NODE_NULL => push_bytes(output, b"null", document, index)?,
        JSON_NODE_BOOL => {
            let value: &[u8] = if node.data_start == 0 {
                b"false"
            } else {
                b"true"
            };
            push_bytes(output, value, document, index)?;
        }
        JSON_NODE_NUMBER => push_bytes(output, document.data(node), document, index)?,
        JSON_NODE_STRING => {
            push_bytes(output, b"\"", document, index)?;
            write_escaped(output, document.data(node), document, index)?;
            push_bytes(output, b"\"", document, index)?;
        }
        JSON_NODE_ARRAY => {
            push_bytes(output, b"[", document, index)?;
            for child_index in 0..node.ref_count as usize {
                if child_index != 0 {
                    push_bytes(output, b",", document, index)?;
                }
                let child = document.array_child(node, child_index).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: JSON array child missing\n")
                });
                write_node(document, child, output, depth + 1)?;
            }
            push_bytes(output, b"]", document, index)?;
        }
        JSON_NODE_OBJECT => {
            push_bytes(output, b"{", document, index)?;
            for entry in 0..document.object_len(node) {
                if entry != 0 {
                    push_bytes(output, b",", document, index)?;
                }
                let (key, child) = document.object_entry(node, entry).unwrap_or_else(|| {
                    runtime_failure("scatto runtime: JSON object entry missing\n")
                });
                push_bytes(output, b"\"", document, index)?;
                write_escaped(output, key, document, index)?;
                push_bytes(output, b"\":", document, index)?;
                write_node(document, child, output, depth + 1)?;
            }
            push_bytes(output, b"}", document, index)?;
        }
        _ => runtime_failure("scatto runtime: unknown JSON node tag\n"),
    }
    Ok(())
}

fn push_bytes(
    output: &mut Vec<u8>,
    bytes: &[u8],
    document: &JsonDocument,
    index: u32,
) -> Result<(), JsonFailure> {
    if output.len().saturating_add(bytes.len()) > GC_MAX_ALLOCATION {
        return Err(JsonFailure::new(ErrorKind::Limit, document.path(index)?));
    }
    output.extend_from_slice(bytes);
    Ok(())
}

fn write_escaped(
    output: &mut Vec<u8>,
    bytes: &[u8],
    document: &JsonDocument,
    index: u32,
) -> Result<(), JsonFailure> {
    emit_escaped(bytes, |chunk| push_bytes(output, chunk, document, index))
}

fn emit_escaped(
    bytes: &[u8],
    mut emit: impl FnMut(&[u8]) -> Result<(), JsonFailure>,
) -> Result<(), JsonFailure> {
    let mut chunk_start = 0;
    for (position, &byte) in bytes.iter().enumerate() {
        if !matches!(byte, b'"' | b'\\' | 0x00..=0x1f) {
            continue;
        }
        emit(&bytes[chunk_start..position])?;
        let escape: &[u8] = match byte {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\t' => b"\\t",
            0x08 => b"\\b",
            0x0c => b"\\f",
            0x00..=0x1f => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let mut escaped = *b"\\u0000";
                escaped[4] = HEX[(byte >> 4) as usize];
                escaped[5] = HEX[(byte & 0x0f) as usize];
                emit(&escaped)?;
                chunk_start = position + 1;
                continue;
            }
            _ => unreachable!("escape predicate only admits JSON escape bytes"),
        };
        emit(escape)?;
        chunk_start = position + 1;
    }
    emit(&bytes[chunk_start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_contract_parser_checks_ignored_subtrees_and_all_wire_depths() {
        let nested = |count, leaf| {
            let open = "[".repeat(count);
            let close = "]".repeat(count);
            format!("{open}{leaf}{close}")
        };
        assert!(
            Parser::new_service(&nested(json_service::MAX_DEPTH, "[]"))
                .parse()
                .is_ok()
        );
        let too_deep = nested(json_service::MAX_DEPTH + 1, "0");
        let error = Parser::new_service(&too_deep).parse().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert_eq!(error.path, "/0".repeat(json_service::MAX_DEPTH + 1));

        let ignored = r#"{"future":{"nested":1e9999}}"#;
        let error = Parser::new_service(ignored).parse().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Range);
        assert_eq!(error.path, "/future/nested");
        assert!(Parser::new_validated(ignored).parse().is_ok());

        let duplicate = r#"{"future":{"x":0,"\u0078":1}}"#;
        let error = Parser::new_service(duplicate).parse().unwrap_err();
        assert_eq!(error.kind, ErrorKind::DuplicateKey);
        assert_eq!(error.path, "/future/x");
    }

    #[test]
    fn stringify_escapes_control_bytes_without_changing_unicode_or_output() {
        let document = JsonDocument {
            payload: 0,
            node_count: 0,
            data_len: 0,
            ref_count: 0,
            data_start: 0,
            refs_start: 0,
        };
        let input = "plain \"quoted\" \\\n\r\t\u{0008}\u{000c}\u{0000}\u{001f} café 😀".as_bytes();
        let mut output = Vec::new();
        write_escaped(&mut output, input, &document, 0).unwrap();
        assert_eq!(
            output,
            "plain \\\"quoted\\\" \\\\\\n\\r\\t\\b\\f\\u0000\\u001f café 😀".as_bytes()
        );
    }

    #[test]
    #[ignore = "manual A/B microbenchmark for JSON string escaping"]
    fn benchmark_json_string_escaping_ab() {
        use std::hint::black_box;
        use std::time::Instant;

        fn reference_escape(
            output: &mut Vec<u8>,
            input: &[u8],
            document: &JsonDocument,
            index: u32,
        ) -> Result<(), JsonFailure> {
            for &byte in input {
                match byte {
                    b'"' => push_bytes(output, b"\\\"", document, index)?,
                    b'\\' => push_bytes(output, b"\\\\", document, index)?,
                    b'\n' => push_bytes(output, b"\\n", document, index)?,
                    b'\r' => push_bytes(output, b"\\r", document, index)?,
                    b'\t' => push_bytes(output, b"\\t", document, index)?,
                    0x08 => push_bytes(output, b"\\b", document, index)?,
                    0x0c => push_bytes(output, b"\\f", document, index)?,
                    0x00..=0x1f => {
                        let escape = format!("\\u{:04x}", byte);
                        push_bytes(output, escape.as_bytes(), document, index)?;
                    }
                    _ => push_bytes(output, &[byte], document, index)?,
                }
            }
            Ok(())
        }

        fn reference_write_node(
            document: &JsonDocument,
            index: u32,
            output: &mut Vec<u8>,
            depth: usize,
        ) -> Result<(), JsonFailure> {
            if depth > JSON_MAX_DEPTH {
                return Err(JsonFailure::new(ErrorKind::Limit, document.path(index)?));
            }
            let node = document.node(index);
            match node.tag {
                JSON_NODE_NULL => push_bytes(output, b"null", document, index)?,
                JSON_NODE_BOOL => {
                    let value: &[u8] = if node.data_start == 0 {
                        b"false"
                    } else {
                        b"true"
                    };
                    push_bytes(output, value, document, index)?;
                }
                JSON_NODE_NUMBER => push_bytes(output, document.data(node), document, index)?,
                JSON_NODE_STRING => {
                    push_bytes(output, b"\"", document, index)?;
                    reference_escape(output, document.data(node), document, index)?;
                    push_bytes(output, b"\"", document, index)?;
                }
                JSON_NODE_ARRAY => {
                    push_bytes(output, b"[", document, index)?;
                    for child_index in 0..node.ref_count as usize {
                        if child_index != 0 {
                            push_bytes(output, b",", document, index)?;
                        }
                        let child = document.array_child(node, child_index).unwrap_or_else(|| {
                            runtime_failure("scatto runtime: JSON array child missing\n")
                        });
                        reference_write_node(document, child, output, depth + 1)?;
                    }
                    push_bytes(output, b"]", document, index)?;
                }
                JSON_NODE_OBJECT => {
                    push_bytes(output, b"{", document, index)?;
                    for entry in 0..document.object_len(node) {
                        if entry != 0 {
                            push_bytes(output, b",", document, index)?;
                        }
                        let (key, child) =
                            document.object_entry(node, entry).unwrap_or_else(|| {
                                runtime_failure("scatto runtime: JSON object entry missing\n")
                            });
                        push_bytes(output, b"\"", document, index)?;
                        reference_escape(output, key, document, index)?;
                        push_bytes(output, b"\":", document, index)?;
                        reference_write_node(document, child, output, depth + 1)?;
                    }
                    push_bytes(output, b"}", document, index)?;
                }
                _ => runtime_failure("scatto runtime: unknown JSON node tag\n"),
            }
            Ok(())
        }

        fn benchmark_document() -> (Vec<u8>, JsonDocument) {
            let input = r#"{"method":"POST","path":"/api/v1/items?cursor=eyJpZCI6MTIz","status":201,"duration_ms":18.375,"headers":{"content-type":"application/json; charset=utf-8","user-agent":"Scatto/0.1 (macOS; arm64)"},"tags":["compiler","runtime","性能"],"summary":"Città di Reykjavík — 東京 😀; e\u0301; said \"ok\"\\ready","detail":"first line\nsecond line\t\u0001"}"#.as_bytes();
            let mut builder = Parser::new(input).parse().unwrap();
            let node_count = builder.nodes.len();
            let ref_count = builder.refs.len();
            let (payload_size, data_storage_len) =
                document_sizes(node_count, builder.data.len(), ref_count).unwrap();
            builder.data.resize(data_storage_len, 0);

            let mut payload = vec![0; payload_size];
            let base = payload.as_mut_ptr() as usize;
            // SAFETY: the payload length came from document_sizes; all node,
            // data and reference ranges fit in it, and source vectors are owned
            // separately from the destination buffer.
            unsafe {
                ptr::write_unaligned(base as *mut u32, node_count as u32);
                ptr::write_unaligned((base + 4) as *mut u32, data_storage_len as u32);
                ptr::write_unaligned((base + 8) as *mut u32, ref_count as u32);
                ptr::write_unaligned((base + 12) as *mut u32, 0);
                let nodes_start = base + JSON_HEADER_SIZE;
                for (offset, node) in builder.nodes.iter().enumerate() {
                    let start = nodes_start + offset * JSON_NODE_SIZE;
                    ptr::write_unaligned(start as *mut u32, node.tag);
                    ptr::write_unaligned((start + 4) as *mut u32, node.parent);
                    ptr::write_unaligned((start + 8) as *mut u32, node.data_start);
                    ptr::write_unaligned((start + 12) as *mut u32, node.data_len);
                    ptr::write_unaligned((start + 16) as *mut u32, node.ref_start);
                    ptr::write_unaligned((start + 20) as *mut u32, node.ref_count);
                }
                let data_start = nodes_start + node_count * JSON_NODE_SIZE;
                if !builder.data.is_empty() {
                    ptr::copy_nonoverlapping(
                        builder.data.as_ptr(),
                        data_start as *mut u8,
                        builder.data.len(),
                    );
                }
                let refs_start = data_start + data_storage_len;
                for (offset, item) in builder.refs.iter().enumerate() {
                    ptr::write_unaligned((refs_start + offset * 4) as *mut u32, *item);
                }
            }
            let nodes_start = base + JSON_HEADER_SIZE;
            let data_start = nodes_start + node_count * JSON_NODE_SIZE;
            let refs_start = data_start + data_storage_len;
            let document = JsonDocument {
                payload: base,
                node_count: node_count as u32,
                data_len: data_storage_len as u32,
                ref_count: ref_count as u32,
                data_start,
                refs_start,
            };
            (payload, document)
        }

        let document = JsonDocument {
            payload: 0,
            node_count: 0,
            data_len: 0,
            ref_count: 0,
            data_start: 0,
            refs_start: 0,
        };
        let cases: [(&str, &[u8]); 4] = [
            (
                "short header-like value",
                b"application/json; charset=utf-8",
            ),
            (
                "mostly ASCII JSON report field",
                b"request_id=ab12; method=POST; path=/api/v1/items; status=201; duration_ms=18; retry=false; cache=miss; user_agent=Scatto/0.1",
            ),
            (
                "multilingual text field",
                "Città di Reykjavík — 東京 😀; e\u{301}; naïve café".as_bytes(),
            ),
            (
                "control-heavy escaped field",
                b"line one\nline two\r\t\0\x01\x08\x0c\x1f and quote \" slash \\",
            ),
        ];
        let iterations = 20_000;
        let rounds = 9;
        for (name, input) in cases {
            let mut expected = Vec::new();
            reference_escape(&mut expected, input, &document, 0).unwrap();
            let mut current = Vec::new();
            write_escaped(&mut current, input, &document, 0).unwrap();
            assert_eq!(current, expected, "{name}");

            let mut reference_samples = Vec::with_capacity(rounds);
            let mut optimized_samples = Vec::with_capacity(rounds);
            for round in 0..rounds {
                let run_reference = || {
                    let start = Instant::now();
                    for _ in 0..iterations {
                        let mut output = Vec::new();
                        reference_escape(&mut output, black_box(input), &document, 0).unwrap();
                        black_box(output);
                    }
                    start.elapsed()
                };
                let run_optimized = || {
                    let start = Instant::now();
                    for _ in 0..iterations {
                        let mut output = Vec::new();
                        write_escaped(&mut output, black_box(input), &document, 0).unwrap();
                        black_box(output);
                    }
                    start.elapsed()
                };
                if round % 2 == 0 {
                    reference_samples.push(run_reference());
                    optimized_samples.push(run_optimized());
                } else {
                    optimized_samples.push(run_optimized());
                    reference_samples.push(run_reference());
                }
            }
            reference_samples.sort_unstable();
            optimized_samples.sort_unstable();
            let reference = reference_samples[rounds / 2];
            let optimized = optimized_samples[rounds / 2];
            eprintln!(
                "{name}: ref={reference:?} optimized={optimized:?} speedup={:.3}x",
                reference.as_secs_f64() / optimized.as_secs_f64()
            );
        }

        let (backing, document) = benchmark_document();
        black_box(backing.as_ptr());
        let mut reference_output = Vec::new();
        reference_write_node(&document, 0, &mut reference_output, 0).unwrap();
        let mut optimized_output = Vec::new();
        write_node(&document, 0, &mut optimized_output, 0).unwrap();
        assert_eq!(optimized_output, reference_output);

        let iterations = 5_000;
        let mut reference_samples = Vec::with_capacity(rounds);
        let mut optimized_samples = Vec::with_capacity(rounds);
        for round in 0..rounds {
            let run_reference = || {
                let start = Instant::now();
                for _ in 0..iterations {
                    let mut output = Vec::new();
                    reference_write_node(&document, 0, &mut output, 0).unwrap();
                    black_box(output);
                }
                start.elapsed()
            };
            let run_optimized = || {
                let start = Instant::now();
                for _ in 0..iterations {
                    let mut output = Vec::new();
                    write_node(&document, 0, &mut output, 0).unwrap();
                    black_box(output);
                }
                start.elapsed()
            };
            if round % 2 == 0 {
                reference_samples.push(run_reference());
                optimized_samples.push(run_optimized());
            } else {
                optimized_samples.push(run_optimized());
                reference_samples.push(run_reference());
            }
        }
        reference_samples.sort_unstable();
        optimized_samples.sort_unstable();
        let reference = reference_samples[rounds / 2];
        let optimized = optimized_samples[rounds / 2];
        eprintln!(
            "complete realistic stringify: ref={reference:?} optimized={optimized:?} speedup={:.3}x output_bytes={}",
            reference.as_secs_f64() / optimized.as_secs_f64(),
            optimized_output.len()
        );
    }

    fn next_random(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn parser_reports_the_most_specific_bounded_error_path() {
        for (input, kind, path) in [
            (
                br#"{"a/b~c":1,"a/b~c":2}"#.as_slice(),
                ErrorKind::DuplicateKey,
                "/a~1b~0c",
            ),
            (br#"[0,]"#.as_slice(), ErrorKind::Syntax, "/1"),
            (br#""\uD800""#.as_slice(), ErrorKind::Syntax, ""),
            (br#""unterminated"#.as_slice(), ErrorKind::Syntax, ""),
            (&[b'"', 0xff, b'"'], ErrorKind::Syntax, ""),
            (
                &[
                    b'{', b'"', b'b', b'a', b'd', b'"', b':', b'"', 0xff, b'"', b'}',
                ],
                ErrorKind::Syntax,
                "/bad",
            ),
        ] {
            let failure = Parser::new(input).parse().expect_err("invalid JSON");
            assert_eq!(failure.kind, kind, "input: {:?}", input);
            assert_eq!(failure.path, path, "input: {:?}", input);
        }
    }

    #[test]
    fn validated_parser_matches_checked_parser_at_utf8_and_escape_boundaries() {
        let input = r#"{"plain":"東京😀é","escaped":"left\u0061\uD83D\uDE00right","mixed":"café\u0020東京","number":-1.25e+2,"nested":["à",{"key":"值"}]}"#;
        let checked = Parser::new(input.as_bytes())
            .parse()
            .expect("checked parse");
        let validated_text = str::from_utf8(input.as_bytes()).expect("valid UTF-8 input");
        let validated = Parser::new_validated(validated_text)
            .parse()
            .expect("validated parse");

        assert_eq!(checked.nodes, validated.nodes);
        assert_eq!(checked.data, validated.data);
        assert_eq!(checked.refs, validated.refs);
    }

    #[test]
    fn parser_rejects_decoded_duplicate_keys_in_large_objects() {
        let mut input = String::from("{");
        for index in 0..1_024 {
            if index > 0 {
                input.push(',');
            }
            input.push('"');
            input.push_str(&index.to_string());
            input.push_str("\":0");
        }
        input.push('}');

        Parser::new(input.as_bytes())
            .parse()
            .expect("large object with unique keys");

        input.pop();
        input.push_str(r#", "duplicate": 1, "\u0064uplicate": 2}"#);
        let failure = Parser::new(input.as_bytes())
            .parse()
            .expect_err("escaped key decodes to an existing key");
        assert_eq!(failure.kind, ErrorKind::DuplicateKey);
        assert_eq!(failure.path, "/duplicate");
    }

    #[test]
    fn parser_and_document_limits_fail_closed_before_scaling() {
        let mut nodes = Parser::new(b"0");
        nodes
            .document
            .nodes
            .resize(JSON_MAX_NODES, FlatNode::default());
        assert_eq!(
            nodes.parse_value(JSON_NO_PARENT, 0).unwrap_err().kind,
            ErrorKind::Limit
        );

        let mut deep = vec![b'['; JSON_MAX_DEPTH + 1];
        deep.push(b'0');
        deep.extend(std::iter::repeat_n(b']', JSON_MAX_DEPTH + 1));
        assert_eq!(
            Parser::new(&deep).parse().unwrap_err().kind,
            ErrorKind::Limit
        );

        assert_eq!(
            document_sizes(JSON_MAX_NODES + 1, 0, 0).unwrap_err().kind,
            ErrorKind::Limit
        );
        assert_eq!(
            document_sizes(1, GC_MAX_ALLOCATION, 0).unwrap_err().kind,
            ErrorKind::Limit
        );
        assert_eq!(
            document_sizes(1, 0, usize::MAX).unwrap_err().kind,
            ErrorKind::Limit
        );
        assert!(document_sizes(1, 1, 0).is_ok());
    }

    #[test]
    fn initial_capacities_stay_bounded_for_maximum_input() {
        assert_eq!(
            initial_capacities(GC_MAX_ALLOCATION),
            (
                JSON_INITIAL_NODE_CAPACITY_MAX,
                JSON_INITIAL_DATA_CAPACITY_MAX,
                JSON_INITIAL_REF_CAPACITY_MAX,
            )
        );
    }

    #[test]
    fn parser_borrows_plain_scalars_and_owns_escaped_strings() {
        let mut plain = Parser::new(br#""value""#);
        assert!(matches!(
            plain.parse_string().expect("plain string"),
            Cow::Borrowed("value")
        ));
        let mut number = Parser::new(b"123");
        assert!(matches!(
            number.parse_number().expect("number"),
            Cow::Borrowed("123")
        ));
        let mut escaped = Parser::new(br#""a\nb""#);
        assert!(matches!(
            escaped.parse_string().expect("escaped string"),
            Cow::Owned(value) if value == "a\nb"
        ));
    }

    #[test]
    fn object_entries_stay_contiguous_with_nested_containers() {
        let document = Parser::new(br#"{"a":[1,2],"b":{"c":3}}"#)
            .parse()
            .expect("valid JSON");
        let root = document.nodes[0];
        assert_eq!(root.tag, JSON_NODE_OBJECT);
        assert_eq!(root.ref_count, 6);
        let entries = &document.refs
            [root.ref_start as usize..root.ref_start as usize + root.ref_count as usize];
        assert_eq!(&entries[..3], &[0, 1, 1]);
        assert_eq!(&entries[3..], &[3, 1, 4]);
        assert_eq!(document.nodes[1].tag, JSON_NODE_ARRAY);
        assert_eq!(document.nodes[4].tag, JSON_NODE_OBJECT);
        assert_eq!(&document.data[0..1], b"a");
        assert_eq!(&document.data[3..4], b"b");
    }

    #[test]
    fn parser_fuzz_smoke_never_panics_on_bounded_arbitrary_bytes() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..4096 {
            let length = (next_random(&mut state) as usize) & 0xff;
            let bytes = (0..length)
                .map(|_| (next_random(&mut state) >> 24) as u8)
                .collect::<Vec<_>>();
            let _ = Parser::new(&bytes).parse();
        }
    }
}
