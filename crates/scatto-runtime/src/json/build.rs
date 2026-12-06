#[cfg(test)]
use std::ptr;
use std::str;

use scatto_abi::json as abi;

use super::{
    DocumentBuilder, ErrorKind, FlatNode, JSON_MAX_DEPTH, JSON_NO_PARENT, JSON_NODE_ARRAY,
    JSON_NODE_BOOL, JSON_NODE_NULL, JSON_NODE_NUMBER, JSON_NODE_OBJECT, JSON_NODE_STRING,
    JsonDocument, JsonFailure, OBJECT_KIND_STRING, runtime_failure, validate_text_object,
};

#[derive(Clone, Copy)]
struct View {
    document: JsonDocument,
    index: u32,
}

#[derive(Clone, Copy)]
enum RootEdit<'a> {
    ArrayAppend(View),
    ObjectSet { key: &'a [u8], value: View },
}

struct Builder {
    document: DocumentBuilder,
}

impl Builder {
    fn new() -> Self {
        Self {
            document: DocumentBuilder::with_input_capacity(0),
        }
    }

    fn push_node(&mut self, parent: u32, tag: u32) -> Result<u32, JsonFailure> {
        let next_len = self
            .document
            .nodes
            .len()
            .checked_add(1)
            .ok_or_else(limit_failure)?;
        super::document_sizes(next_len, self.document.data.len(), self.document.refs.len())?;
        let index = u32::try_from(self.document.nodes.len()).map_err(|_| limit_failure())?;
        self.document
            .nodes
            .try_reserve(1)
            .map_err(|_| limit_failure())?;
        self.document.nodes.push(FlatNode {
            tag,
            parent,
            ..FlatNode::default()
        });
        Ok(index)
    }

    fn append_bytes(&mut self, bytes: &[u8]) -> Result<(u32, u32), JsonFailure> {
        let start = u32::try_from(self.document.data.len()).map_err(|_| limit_failure())?;
        let length = u32::try_from(bytes.len()).map_err(|_| limit_failure())?;
        let next_len = self
            .document
            .data
            .len()
            .checked_add(bytes.len())
            .ok_or_else(limit_failure)?;
        super::document_sizes(
            self.document.nodes.len(),
            next_len,
            self.document.refs.len(),
        )?;
        self.document
            .data
            .try_reserve(bytes.len())
            .map_err(|_| limit_failure())?;
        self.document.data.extend_from_slice(bytes);
        Ok((start, length))
    }

    fn reserve_refs(&mut self, count: usize) -> Result<usize, JsonFailure> {
        let start = self.document.refs.len();
        let next_len = start.checked_add(count).ok_or_else(limit_failure)?;
        u32::try_from(start).map_err(|_| limit_failure())?;
        u32::try_from(count).map_err(|_| limit_failure())?;
        super::document_sizes(
            self.document.nodes.len(),
            self.document.data.len(),
            next_len,
        )?;
        self.document
            .refs
            .try_reserve(count)
            .map_err(|_| limit_failure())?;
        self.document.refs.resize(next_len, 0);
        Ok(start)
    }

    fn root_scalar(
        &mut self,
        tag: u32,
        bytes: Option<&[u8]>,
        bool_value: bool,
    ) -> Result<(), JsonFailure> {
        let index = self.push_node(JSON_NO_PARENT, tag)?;
        if let Some(bytes) = bytes {
            let (start, length) = self.append_bytes(bytes)?;
            self.document.nodes[index as usize].data_start = start;
            self.document.nodes[index as usize].data_len = length;
        } else if tag == JSON_NODE_BOOL && bool_value {
            self.document.nodes[index as usize].data_start = 1;
        }
        Ok(())
    }

    fn root_container(&mut self, tag: u32) -> Result<(), JsonFailure> {
        self.push_node(JSON_NO_PARENT, tag)?;
        Ok(())
    }

    fn root_float(&mut self, value: f64) -> Result<(), JsonFailure> {
        if !value.is_finite() {
            return Err(JsonFailure::new(ErrorKind::Range, ""));
        }
        let token = format!("{value:?}");
        self.root_scalar(JSON_NODE_NUMBER, Some(token.as_bytes()), false)
    }

    fn clone_root(
        mut self,
        source: View,
        edit: Option<RootEdit<'_>>,
    ) -> Result<DocumentBuilder, JsonFailure> {
        self.clone_node(source, JSON_NO_PARENT, 0, edit)?;
        Ok(self.document)
    }

    fn clone_node(
        &mut self,
        source: View,
        parent: u32,
        depth: usize,
        edit: Option<RootEdit<'_>>,
    ) -> Result<u32, JsonFailure> {
        let source_node = source.document.node(source.index);
        if !matches!(
            source_node.tag,
            JSON_NODE_NULL
                | JSON_NODE_BOOL
                | JSON_NODE_NUMBER
                | JSON_NODE_STRING
                | JSON_NODE_ARRAY
                | JSON_NODE_OBJECT
        ) {
            runtime_failure("scatto runtime: unknown JSON node tag while building\n");
        }
        if matches!(source_node.tag, JSON_NODE_ARRAY | JSON_NODE_OBJECT) && depth >= JSON_MAX_DEPTH
        {
            let path = source.document.path(source.index)?;
            return Err(JsonFailure::new(ErrorKind::Limit, path));
        }

        let destination = self.push_node(parent, source_node.tag)?;
        match source_node.tag {
            JSON_NODE_NULL => {}
            JSON_NODE_BOOL => {
                self.document.nodes[destination as usize].data_start = source_node.data_start;
            }
            JSON_NODE_NUMBER | JSON_NODE_STRING => {
                let (data_start, data_len) =
                    self.append_bytes(source.document.data(source_node))?;
                let target = &mut self.document.nodes[destination as usize];
                target.data_start = data_start;
                target.data_len = data_len;
            }
            JSON_NODE_ARRAY => self.clone_array(source, source_node, destination, depth, edit)?,
            JSON_NODE_OBJECT => self.clone_object(source, source_node, destination, depth, edit)?,
            _ => unreachable!("JSON node tag checked above"),
        }
        Ok(destination)
    }

    fn clone_array(
        &mut self,
        source: View,
        source_node: FlatNode,
        destination: u32,
        depth: usize,
        edit: Option<RootEdit<'_>>,
    ) -> Result<(), JsonFailure> {
        let source_count = source_node.ref_count as usize;
        let appended = match edit {
            Some(RootEdit::ArrayAppend(_)) => 1,
            Some(RootEdit::ObjectSet { .. }) => {
                return Err(wrong_type(source.document, source.index));
            }
            None => 0,
        };
        let ref_count = source_count
            .checked_add(appended)
            .ok_or_else(limit_failure)?;
        let ref_start = self.reserve_refs(ref_count)?;
        {
            let target = &mut self.document.nodes[destination as usize];
            target.ref_start = u32::try_from(ref_start).map_err(|_| limit_failure())?;
            target.ref_count = u32::try_from(ref_count).map_err(|_| limit_failure())?;
        }
        for offset in 0..source_count {
            let child = source
                .document
                .array_child(source_node, offset)
                .unwrap_or_else(|| runtime_failure("scatto runtime: JSON array child missing\n"));
            self.ensure_parent(source.document, child, source.index);
            let cloned = self.clone_node(
                View {
                    document: source.document,
                    index: child,
                },
                destination,
                depth + 1,
                None,
            )?;
            self.document.refs[ref_start + offset] = cloned;
        }
        if let Some(RootEdit::ArrayAppend(value)) = edit {
            let cloned = self.clone_node(value, destination, depth + 1, None)?;
            self.document.refs[ref_start + source_count] = cloned;
        }
        Ok(())
    }

    fn clone_object(
        &mut self,
        source: View,
        source_node: FlatNode,
        destination: u32,
        depth: usize,
        edit: Option<RootEdit<'_>>,
    ) -> Result<(), JsonFailure> {
        let source_ref_count = source_node.ref_count as usize;
        if !source_ref_count.is_multiple_of(3) {
            runtime_failure("scatto runtime: malformed JSON object entry table\n");
        }
        let source_count = source_ref_count / 3;
        let mut replacement = None;
        let mut new_member = None;
        match edit {
            Some(RootEdit::ObjectSet { key, value }) => {
                let key_text = str::from_utf8(key).unwrap_or_else(|_| {
                    runtime_failure("scatto runtime: invalid JSON key UTF-8\n")
                });
                for entry in 0..source_count {
                    let (current_key, _) = source
                        .document
                        .object_entry(source_node, entry)
                        .unwrap_or_else(|| {
                            runtime_failure("scatto runtime: JSON object entry missing\n")
                        });
                    if current_key == key {
                        replacement = Some((entry, value));
                        break;
                    }
                }
                if replacement.is_none() {
                    new_member = Some((key_text.as_bytes(), value));
                }
            }
            Some(RootEdit::ArrayAppend(_)) => {
                return Err(wrong_type(source.document, source.index));
            }
            None => {}
        }
        let extra_refs = if new_member.is_some() { 3 } else { 0 };
        let ref_count = source_ref_count
            .checked_add(extra_refs)
            .ok_or_else(limit_failure)?;
        let ref_start = self.reserve_refs(ref_count)?;
        {
            let target = &mut self.document.nodes[destination as usize];
            target.ref_start = u32::try_from(ref_start).map_err(|_| limit_failure())?;
            target.ref_count = u32::try_from(ref_count).map_err(|_| limit_failure())?;
        }
        for entry in 0..source_count {
            let (key, child) = source
                .document
                .object_entry(source_node, entry)
                .unwrap_or_else(|| runtime_failure("scatto runtime: JSON object entry missing\n"));
            if str::from_utf8(key).is_err() {
                runtime_failure("scatto runtime: invalid JSON object key UTF-8\n");
            }
            self.ensure_parent(source.document, child, source.index);
            let (key_start, key_len) = self.append_bytes(key)?;
            let base = ref_start + entry * 3;
            self.document.refs[base] = key_start;
            self.document.refs[base + 1] = key_len;
            let child_view = match replacement {
                Some((replace_entry, value)) if replace_entry == entry => value,
                _ => View {
                    document: source.document,
                    index: child,
                },
            };
            let cloned = self.clone_node(child_view, destination, depth + 1, None)?;
            self.document.refs[base + 2] = cloned;
        }
        if let Some((key, value)) = new_member {
            let (key_start, key_len) = self.append_bytes(key)?;
            let base = ref_start + source_ref_count;
            self.document.refs[base] = key_start;
            self.document.refs[base + 1] = key_len;
            let cloned = self.clone_node(value, destination, depth + 1, None)?;
            self.document.refs[base + 2] = cloned;
        }
        Ok(())
    }

    fn ensure_parent(&self, document: JsonDocument, child: u32, expected: u32) {
        if document.node(child).parent != expected {
            runtime_failure("scatto runtime: malformed JSON parent link\n");
        }
    }
}

fn wrong_type(document: JsonDocument, index: u32) -> JsonFailure {
    match document.path(index) {
        Ok(path) => JsonFailure::new(ErrorKind::WrongType, path),
        Err(failure) => failure,
    }
}

fn limit_failure() -> JsonFailure {
    JsonFailure::new(ErrorKind::Limit, "")
}

/// Builds the document described by a compiler-generated JSON constructor call.
///
/// # Safety
///
/// Pointer operands must match `operation`, reference live managed objects or
/// 16-byte JSON `Value` slots, and remain rooted until this function returns.
pub(super) unsafe fn construct(
    operation: u32,
    first: u64,
    second: u64,
    third: u64,
) -> Result<DocumentBuilder, JsonFailure> {
    match operation {
        abi::JSON_BUILD_NULL => scalar_document(JSON_NODE_NULL, None, false),
        abi::JSON_BUILD_BOOL => {
            if first > 1 {
                runtime_failure("scatto runtime: invalid JSON bool constructor argument\n");
            }
            scalar_document(JSON_NODE_BOOL, None, first != 0)
        }
        abi::JSON_BUILD_INT => {
            let token = (first as i64).to_string();
            scalar_document(JSON_NODE_NUMBER, Some(token.as_bytes()), false)
        }
        abi::JSON_BUILD_FLOAT => {
            let value = f64::from_bits(first);
            let mut builder = Builder::new();
            builder.root_float(value)?;
            Ok(builder.document)
        }
        abi::JSON_BUILD_STRING => {
            let pointer = first as usize;
            if pointer == 0 {
                runtime_failure("scatto runtime: null JSON string constructor input\n");
            }
            let bytes = validate_text_object(pointer, OBJECT_KIND_STRING);
            if str::from_utf8(bytes).is_err() {
                runtime_failure("scatto runtime: invalid JSON string constructor UTF-8\n");
            }
            scalar_document(JSON_NODE_STRING, Some(bytes), false)
        }
        abi::JSON_BUILD_ARRAY => container_document(JSON_NODE_ARRAY),
        abi::JSON_BUILD_OBJECT => container_document(JSON_NODE_OBJECT),
        abi::JSON_BUILD_ARRAY_APPEND => {
            if third != 0 {
                runtime_failure("scatto runtime: invalid JSON append operand\n");
            }
            // SAFETY: the ABI requires both operands to point to live, rooted
            // 16-byte JSON `Value` slots for the duration of this call.
            let (document, index) = unsafe { super::read_value(first as *const u8) };
            // SAFETY: the ABI requires both operands to point to live, rooted
            // 16-byte JSON `Value` slots for the duration of this call.
            let (value_document, value_index) = unsafe { super::read_value(second as *const u8) };
            let source = View { document, index };
            if document.node(index).tag != JSON_NODE_ARRAY {
                return Err(wrong_type(document, index));
            }
            return Builder::new().clone_root(
                source,
                Some(RootEdit::ArrayAppend(View {
                    document: value_document,
                    index: value_index,
                })),
            );
        }
        abi::JSON_BUILD_OBJECT_SET => {
            // SAFETY: the ABI requires the first and third operands to point
            // to live, rooted 16-byte JSON `Value` slots for this call.
            let (document, index) = unsafe { super::read_value(first as *const u8) };
            // SAFETY: `second` must be a live, rooted managed String pointer
            // throughout this call, as specified by the ABI contract.
            let key_pointer = second as usize;
            if key_pointer == 0 {
                runtime_failure("scatto runtime: null JSON object key\n");
            }
            let key = validate_text_object(key_pointer, OBJECT_KIND_STRING);
            // SAFETY: the ABI requires the first and third operands to point
            // to live, rooted 16-byte JSON `Value` slots for this call.
            let (value_document, value_index) = unsafe { super::read_value(third as *const u8) };
            if document.node(index).tag != JSON_NODE_OBJECT {
                return Err(wrong_type(document, index));
            }
            return Builder::new().clone_root(
                View { document, index },
                Some(RootEdit::ObjectSet {
                    key,
                    value: View {
                        document: value_document,
                        index: value_index,
                    },
                }),
            );
        }
        _ => runtime_failure("scatto runtime: unknown JSON builder operation\n"),
    }
}

fn scalar_document(
    tag: u32,
    bytes: Option<&[u8]>,
    bool_value: bool,
) -> Result<DocumentBuilder, JsonFailure> {
    let mut builder = Builder::new();
    builder.root_scalar(tag, bytes, bool_value)?;
    Ok(builder.document)
}

fn container_document(tag: u32) -> Result<DocumentBuilder, JsonFailure> {
    let mut builder = Builder::new();
    builder.root_container(tag)?;
    Ok(builder.document)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_source(builder: DocumentBuilder) -> (Vec<u8>, View) {
        let node_count = builder.nodes.len();
        let (payload_size, data_len) =
            super::super::document_sizes(node_count, builder.data.len(), builder.refs.len())
                .unwrap();
        let mut data = builder.data;
        data.resize(data_len, 0);
        let mut payload = vec![0; payload_size];
        let base = payload.as_mut_ptr() as usize;
        // SAFETY: payload_size and all vector ranges were checked by
        // document_sizes; the source vectors are separately owned.
        unsafe {
            ptr::write_unaligned(base as *mut u32, node_count as u32);
            ptr::write_unaligned((base + 4) as *mut u32, data_len as u32);
            ptr::write_unaligned((base + 8) as *mut u32, builder.refs.len() as u32);
            ptr::write_unaligned((base + 12) as *mut u32, 0);
            let nodes_start = base + super::super::JSON_HEADER_SIZE;
            for (index, node) in builder.nodes.iter().enumerate() {
                let start = nodes_start + index * super::super::JSON_NODE_SIZE;
                ptr::write_unaligned(start as *mut u32, node.tag);
                ptr::write_unaligned((start + 4) as *mut u32, node.parent);
                ptr::write_unaligned((start + 8) as *mut u32, node.data_start);
                ptr::write_unaligned((start + 12) as *mut u32, node.data_len);
                ptr::write_unaligned((start + 16) as *mut u32, node.ref_start);
                ptr::write_unaligned((start + 20) as *mut u32, node.ref_count);
            }
            let data_start = nodes_start + node_count * super::super::JSON_NODE_SIZE;
            ptr::copy_nonoverlapping(data.as_ptr(), data_start as *mut u8, data.len());
            let refs_start = data_start + data_len;
            for (index, value) in builder.refs.iter().enumerate() {
                ptr::write_unaligned((refs_start + index * 4) as *mut u32, *value);
            }
        }
        let nodes_start = base + super::super::JSON_HEADER_SIZE;
        let data_start = nodes_start + node_count * super::super::JSON_NODE_SIZE;
        let document = JsonDocument {
            payload: base,
            node_count: node_count as u32,
            data_len: data_len as u32,
            ref_count: builder.refs.len() as u32,
            data_start,
            refs_start: data_start + data_len,
        };
        (payload, View { document, index: 0 })
    }

    fn parse_view(input: &[u8]) -> (Vec<u8>, View) {
        encode_source(super::super::Parser::new(input).parse().unwrap())
    }

    fn node_data(builder: &DocumentBuilder, node: FlatNode) -> &[u8] {
        let start = node.data_start as usize;
        let end = start + node.data_len as usize;
        &builder.data[start..end]
    }

    fn object_key(builder: &DocumentBuilder, node: FlatNode, entry: usize) -> &[u8] {
        let base = node.ref_start as usize + entry * 3;
        let start = builder.refs[base] as usize;
        let end = start + builder.refs[base + 1] as usize;
        &builder.data[start..end]
    }

    #[test]
    fn constructors_preserve_scalar_type_tokens_and_reject_non_finite_float() {
        let mut int = Builder::new();
        let token = i64::MIN.to_string();
        int.root_scalar(JSON_NODE_NUMBER, Some(token.as_bytes()), false)
            .unwrap();
        assert_eq!(
            node_data(&int.document, int.document.nodes[0]),
            b"-9223372036854775808"
        );

        let mut negative_zero = Builder::new();
        negative_zero
            .root_scalar(
                JSON_NODE_NUMBER,
                Some(format!("{:?}", -0.0_f64).as_bytes()),
                false,
            )
            .unwrap();
        assert_eq!(
            node_data(&negative_zero.document, negative_zero.document.nodes[0]),
            b"-0.0"
        );

        for value in [f64::MAX, f64::MIN_POSITIVE, f64::from_bits(1)] {
            let token = format!("{value:?}");
            assert!(super::super::Parser::new(token.as_bytes()).parse().is_ok());
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut builder = Builder::new();
            assert_eq!(
                builder.root_float(value).unwrap_err().kind,
                ErrorKind::Range
            );
        }

        let mut empty_string = Builder::new();
        empty_string
            .root_scalar(JSON_NODE_STRING, Some(b""), false)
            .unwrap();
        assert_eq!(empty_string.document.nodes[0].data_len, 0);
    }

    #[test]
    fn repeated_array_aliases_clone_nested_subviews_and_rebuild_parent_links() {
        let (_backing, mut source) = parse_view(br#"{"ignored":0,"nested":[1,{"v":[2]}]}"#);
        let source_node = source.document.node(source.index);
        let nested = (0..source.document.object_len(source_node))
            .find_map(|entry| {
                let (key, child) = source.document.object_entry(source_node, entry).unwrap();
                (key == b"nested").then_some(child)
            })
            .unwrap();
        source.index = nested;
        let source_view = source;
        let first = Builder::new()
            .clone_root(source_view, Some(RootEdit::ArrayAppend(source_view)))
            .unwrap();
        let (_first_backing, first_view) = encode_source(first);
        let built = Builder::new()
            .clone_root(first_view, Some(RootEdit::ArrayAppend(source_view)))
            .unwrap();
        let root = built.nodes[0];
        assert_eq!(root.tag, JSON_NODE_ARRAY);
        assert_eq!(root.ref_count, 4);
        let first = built.refs[root.ref_start as usize];
        let second = built.refs[root.ref_start as usize + 1];
        assert_eq!(built.nodes[first as usize].tag, JSON_NODE_NUMBER);
        assert_eq!(node_data(&built, built.nodes[first as usize]), b"1");
        assert_eq!(built.nodes[second as usize].tag, JSON_NODE_OBJECT);
        let first_alias = built.refs[root.ref_start as usize + 2];
        let second_alias = built.refs[root.ref_start as usize + 3];
        assert_ne!(first_alias, second_alias);
        for alias in [first_alias, second_alias] {
            let array = built.nodes[alias as usize];
            assert_eq!(array.tag, JSON_NODE_ARRAY);
            assert_eq!(array.parent, 0);
            let object = built.refs[array.ref_start as usize + 1];
            assert_eq!(built.nodes[object as usize].tag, JSON_NODE_OBJECT);
            assert_eq!(built.nodes[object as usize].parent, alias);
            assert_eq!(object_key(&built, built.nodes[object as usize], 0), b"v");
            let nested_array = built.refs[built.nodes[object as usize].ref_start as usize + 2];
            assert_eq!(built.nodes[nested_array as usize].tag, JSON_NODE_ARRAY);
            assert_eq!(built.nodes[nested_array as usize].parent, object);
        }
        assert_eq!(
            source_view.document.node(source_view.index).tag,
            JSON_NODE_ARRAY
        );
    }

    #[test]
    fn object_set_replaces_without_reordering_and_appends_new_keys() {
        let (_source_backing, source) =
            parse_view(br#"{"first":1,"replace":{"old":true},"last":3}"#);
        let (_value_backing, value) = parse_view(br#"[4,{"nested":"ok"}]"#);
        let key = b"replace";
        let replaced = Builder::new()
            .clone_root(source, Some(RootEdit::ObjectSet { key, value }))
            .unwrap();
        assert_eq!(replaced.nodes.len(), 7, "replaced subtree is not cloned");
        let object = replaced.nodes[0];
        assert_eq!(object.ref_count, 9);
        assert_eq!(object_key(&replaced, object, 0), b"first");
        assert_eq!(object_key(&replaced, object, 1), b"replace");
        assert_eq!(object_key(&replaced, object, 2), b"last");
        let replaced_value = replaced.refs[object.ref_start as usize + 5];
        assert_eq!(replaced.nodes[replaced_value as usize].tag, JSON_NODE_ARRAY);

        let new_key = b"slash/~ key";
        let appended = Builder::new()
            .clone_root(
                source,
                Some(RootEdit::ObjectSet {
                    key: new_key,
                    value,
                }),
            )
            .unwrap();
        let object = appended.nodes[0];
        assert_eq!(object.ref_count, 12);
        assert_eq!(object_key(&appended, object, 3), new_key);
        let new_value = appended.refs[object.ref_start as usize + 11];
        assert_eq!(appended.nodes[new_value as usize].tag, JSON_NODE_ARRAY);

        let source_node = source.document.node(source.index);
        let (source_key, source_child) = source.document.object_entry(source_node, 1).unwrap();
        assert_eq!(source_key, b"replace");
        assert_eq!(source.document.node(source_child).tag, JSON_NODE_OBJECT);
    }

    #[test]
    fn object_set_matches_decoded_keys_and_accepts_empty_keys() {
        let (_source_backing, source) = parse_view(br#"{"a\/b":1}"#);
        let mut replacement = Builder::new();
        replacement
            .root_scalar(JSON_NODE_NUMBER, Some(b"2"), false)
            .unwrap();
        let (_replacement_backing, value) = encode_source(replacement.document);
        let updated = Builder::new()
            .clone_root(source, Some(RootEdit::ObjectSet { key: b"a/b", value }))
            .unwrap();
        let object = updated.nodes[0];
        assert_eq!(object.ref_count, 3);
        assert_eq!(object_key(&updated, object, 0), b"a/b");
        let child = updated.refs[object.ref_start as usize + 2];
        assert_eq!(node_data(&updated, updated.nodes[child as usize]), b"2");

        let mut empty_replacement = Builder::new();
        empty_replacement
            .root_scalar(JSON_NODE_NULL, None, false)
            .unwrap();
        let (_empty_replacement_backing, empty_value) = encode_source(empty_replacement.document);
        let with_empty = Builder::new()
            .clone_root(
                source,
                Some(RootEdit::ObjectSet {
                    key: b"",
                    value: empty_value,
                }),
            )
            .unwrap();
        assert_eq!(object_key(&with_empty, with_empty.nodes[0], 1), b"");
    }

    #[test]
    fn wrong_type_for_selected_subview_keeps_its_source_path() {
        let (_backing, root) = parse_view(br#"{"nested":[false]}"#);
        let root_node = root.document.node(root.index);
        let (_, nested_index) = root.document.object_entry(root_node, 0).unwrap();
        let nested = root.document.node(nested_index);
        let scalar = root.document.array_child(nested, 0).unwrap();
        let failure = wrong_type(root.document, scalar);
        assert_eq!(failure.kind, ErrorKind::WrongType);
        assert_eq!(failure.path, "/nested/0");
    }

    #[test]
    fn array_append_enforces_depth_and_ref_limits_before_growth() {
        let mut deep = vec![b'['; JSON_MAX_DEPTH];
        deep.push(b'0');
        deep.extend(std::iter::repeat_n(b']', JSON_MAX_DEPTH));
        let (_source_backing, source) = parse_view(&deep);
        let failure = Builder::new()
            .clone_root(source, Some(RootEdit::ArrayAppend(source)))
            .unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Limit);

        let mut builder = Builder::new();
        assert_eq!(builder.document.refs.len(), 0);
        assert_eq!(
            builder.reserve_refs(usize::MAX).unwrap_err().kind,
            ErrorKind::Limit
        );
        assert_eq!(builder.document.refs.len(), 0);
    }
}
