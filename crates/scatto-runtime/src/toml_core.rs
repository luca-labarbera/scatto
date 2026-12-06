//! Bounded immutable TOML snapshots used by the typed configuration runtime.
//!
//! The parser owns all source-dependent data only for the duration of `parse`.
//! The returned little-endian snapshot contains a deterministic table index and
//! borrowed string bytes; lookups never parse TOML again or access the host.

use std::borrow::Cow;
use std::str;

#[path = "toml_schema.rs"]
mod schema;
pub(super) use schema::{SchemaError, apply_schema};

const MAGIC: &[u8; 8] = b"STOMLT01";
const VERSION: u32 = 1;
const HEADER_SIZE: usize = 40;
const NODE_SIZE: usize = 32;
const EDGE_SIZE: usize = 4;

const TAG_TABLE: u32 = 1;
const TAG_STRING: u32 = 2;
const TAG_INT: u32 = 3;
const TAG_BOOL: u32 = 4;
const TAG_OTHER: u32 = 5;
const NO_NODE: u32 = u32::MAX;

const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_SCHEMA_BYTES: usize = MAX_INPUT_BYTES;
pub(super) const MAX_PATH_BYTES: usize = 4_096;
const MAX_TABLE_ENTRIES: usize = 32_768;
// The root table counts as depth one.
const MAX_TABLE_DEPTH: usize = 32;

/// Maximum encoded snapshot size accepted by the TOML runtime boundary.
pub(super) const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    Syntax(usize),
    Limit,
    InvalidPath,
    InvalidSnapshot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Value<'a> {
    String(&'a str),
    Int(i64),
    Bool(bool),
    Other,
}

#[derive(Clone, Copy, Default)]
struct NodeRecord {
    tag: u32,
    key_offset: u32,
    key_length: u32,
    child_start: u32,
    child_count: u32,
    data_offset: u32,
    scalar: u64,
}

/// Parses strict TOML into a bounded deterministic snapshot.
pub(super) fn parse(source: &str) -> Result<Vec<u8>, Error> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(Error::Limit);
    }

    let table = source.parse::<toml::Table>().map_err(|error| {
        Error::Syntax(error.span().map_or(0, |span| span.start.min(source.len())))
    })?;

    let mut builder = SnapshotBuilder::new();
    let root = builder.write_value(&toml::Value::Table(table), None, 1)?;
    if root != 0 {
        return Err(Error::InvalidSnapshot);
    }
    builder.finish()
}

/// Looks up an exact RFC 6901-style path in an existing snapshot.
pub(super) fn lookup<'a>(snapshot: &'a [u8], path: &str) -> Result<Option<Value<'a>>, Error> {
    validate_path(path)?;
    let view = SnapshotView::new(snapshot)?;
    let mut node = view.node(0)?;
    if node.tag != TAG_TABLE {
        return Err(Error::InvalidSnapshot);
    }
    let mut table_depth = 1usize;

    if path.is_empty() {
        return view.value(node, table_depth).map(Some);
    }

    let bytes = path.as_bytes();
    let mut cursor = 1usize;
    loop {
        if node.tag != TAG_TABLE {
            return Ok(None);
        }

        let segment_end = bytes[cursor..]
            .iter()
            .position(|byte| *byte == b'/')
            .map_or(bytes.len(), |relative| cursor + relative);
        let encoded_segment = &bytes[cursor..segment_end];
        let segment = decode_pointer_segment(encoded_segment)?;
        let Some(child_index) = view.find_child(node, segment.as_ref())? else {
            return Ok(None);
        };
        node = view.node(child_index)?;
        if node.tag == TAG_TABLE {
            table_depth = table_depth.checked_add(1).ok_or(Error::InvalidSnapshot)?;
            if table_depth > MAX_TABLE_DEPTH {
                return Err(Error::InvalidSnapshot);
            }
        }

        if segment_end == bytes.len() {
            return view.value(node, table_depth).map(Some);
        }
        cursor = segment_end + 1;
    }
}

fn validate_path(path: &str) -> Result<(), Error> {
    if path.len() > MAX_PATH_BYTES {
        return Err(Error::Limit);
    }
    if path.is_empty() {
        return Ok(());
    }
    let bytes = path.as_bytes();
    if bytes[0] != b'/' {
        return Err(Error::InvalidPath);
    }

    let mut index = 1usize;
    while index < bytes.len() {
        if bytes[index] == b'~' {
            match bytes.get(index + 1) {
                Some(b'0' | b'1') => index += 2,
                _ => return Err(Error::InvalidPath),
            }
        } else {
            index += 1;
        }
    }
    Ok(())
}

struct SnapshotBuilder {
    nodes: Vec<NodeRecord>,
    edges: Vec<u32>,
    strings: Vec<u8>,
    table_entries: usize,
}

impl SnapshotBuilder {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            strings: Vec::new(),
            table_entries: 0,
        }
    }

    fn write_value(
        &mut self,
        value: &toml::Value,
        key: Option<&str>,
        table_depth: usize,
    ) -> Result<u32, Error> {
        let (key_offset, key_length) = match key {
            Some(key) => self.write_bytes(key.as_bytes())?,
            None => (0, 0),
        };

        let mut record = NodeRecord {
            key_offset,
            key_length,
            ..NodeRecord::default()
        };

        match value {
            toml::Value::Table(table) => {
                if table_depth > MAX_TABLE_DEPTH {
                    return Err(Error::Limit);
                }
                self.table_entries = self
                    .table_entries
                    .checked_add(table.len())
                    .filter(|count| *count <= MAX_TABLE_ENTRIES)
                    .ok_or(Error::Limit)?;

                let mut entries = Vec::new();
                entries
                    .try_reserve_exact(table.len())
                    .map_err(|_| Error::Limit)?;
                entries.extend(table.iter());
                entries.sort_unstable_by(|(left, _), (right, _)| {
                    left.as_bytes().cmp(right.as_bytes())
                });

                let child_start = self.edges.len();
                let child_end = child_start
                    .checked_add(entries.len())
                    .filter(|end| *end <= MAX_TABLE_ENTRIES)
                    .ok_or(Error::Limit)?;
                self.edges
                    .try_reserve_exact(entries.len())
                    .map_err(|_| Error::Limit)?;
                self.edges.resize(child_end, NO_NODE);
                record.tag = TAG_TABLE;
                record.child_start = u32::try_from(child_start).map_err(|_| Error::Limit)?;
                record.child_count = u32::try_from(entries.len()).map_err(|_| Error::Limit)?;
                let index = self.push_node(record)?;

                for (offset, (child_key, child_value)) in entries.into_iter().enumerate() {
                    let child_depth = if matches!(child_value, toml::Value::Table(_)) {
                        table_depth.checked_add(1).ok_or(Error::Limit)?
                    } else {
                        table_depth
                    };
                    let child =
                        self.write_value(child_value, Some(child_key.as_str()), child_depth)?;
                    let edge = child_start.checked_add(offset).ok_or(Error::Limit)?;
                    *self.edges.get_mut(edge).ok_or(Error::InvalidSnapshot)? = child;
                }
                self.check_size()?;
                Ok(index)
            }
            toml::Value::String(value) => {
                let (offset, length) = self.write_bytes(value.as_bytes())?;
                record.tag = TAG_STRING;
                record.data_offset = offset;
                record.scalar = u64::from(length);
                self.push_node(record)
            }
            toml::Value::Integer(value) => {
                record.tag = TAG_INT;
                record.scalar = *value as u64;
                self.push_node(record)
            }
            toml::Value::Boolean(value) => {
                record.tag = TAG_BOOL;
                record.scalar = if *value { 1 } else { 0 };
                self.push_node(record)
            }
            toml::Value::Float(_) | toml::Value::Datetime(_) | toml::Value::Array(_) => {
                record.tag = TAG_OTHER;
                self.push_node(record)
            }
        }
    }

    fn push_node(&mut self, node: NodeRecord) -> Result<u32, Error> {
        if self.nodes.len() > MAX_TABLE_ENTRIES {
            return Err(Error::Limit);
        }
        self.nodes.try_reserve(1).map_err(|_| Error::Limit)?;
        let index = u32::try_from(self.nodes.len()).map_err(|_| Error::Limit)?;
        self.nodes.push(node);
        self.check_size()?;
        Ok(index)
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(u32, u32), Error> {
        let offset = u32::try_from(self.strings.len()).map_err(|_| Error::Limit)?;
        let length = u32::try_from(bytes.len()).map_err(|_| Error::Limit)?;
        self.strings
            .try_reserve(bytes.len())
            .map_err(|_| Error::Limit)?;
        self.strings.extend_from_slice(bytes);
        self.check_size()?;
        Ok((offset, length))
    }

    fn current_size(&self) -> Result<usize, Error> {
        HEADER_SIZE
            .checked_add(
                self.nodes
                    .len()
                    .checked_mul(NODE_SIZE)
                    .ok_or(Error::Limit)?,
            )
            .and_then(|size| size.checked_add(self.edges.len().checked_mul(EDGE_SIZE)?))
            .and_then(|size| size.checked_add(self.strings.len()))
            .ok_or(Error::Limit)
    }

    fn check_size(&self) -> Result<(), Error> {
        if self.current_size()? > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        Ok(())
    }

    fn finish(self) -> Result<Vec<u8>, Error> {
        let total = self.current_size()?;
        if total > MAX_SNAPSHOT_BYTES
            || self.nodes.is_empty()
            || self.nodes.len() > MAX_TABLE_ENTRIES + 1
            || self.edges.len() > MAX_TABLE_ENTRIES
        {
            return Err(Error::Limit);
        }

        let nodes_offset = HEADER_SIZE;
        let edges_offset = nodes_offset
            .checked_add(
                self.nodes
                    .len()
                    .checked_mul(NODE_SIZE)
                    .ok_or(Error::Limit)?,
            )
            .ok_or(Error::Limit)?;
        let strings_offset = edges_offset
            .checked_add(
                self.edges
                    .len()
                    .checked_mul(EDGE_SIZE)
                    .ok_or(Error::Limit)?,
            )
            .ok_or(Error::Limit)?;

        let mut output = Vec::new();
        output.try_reserve_exact(total).map_err(|_| Error::Limit)?;
        output.extend_from_slice(MAGIC);
        output.extend_from_slice(&VERSION.to_le_bytes());
        push_u32(&mut output, total)?;
        push_u32(&mut output, nodes_offset)?;
        push_u32(&mut output, self.nodes.len())?;
        push_u32(&mut output, edges_offset)?;
        push_u32(&mut output, self.edges.len())?;
        push_u32(&mut output, strings_offset)?;
        push_u32(&mut output, self.strings.len())?;

        for node in self.nodes {
            push_u32(&mut output, node.tag as usize)?;
            push_u32(&mut output, node.key_offset as usize)?;
            push_u32(&mut output, node.key_length as usize)?;
            push_u32(&mut output, node.child_start as usize)?;
            push_u32(&mut output, node.child_count as usize)?;
            push_u32(&mut output, node.data_offset as usize)?;
            output.extend_from_slice(&node.scalar.to_le_bytes());
        }
        for edge in self.edges {
            output.extend_from_slice(&edge.to_le_bytes());
        }
        output.extend_from_slice(&self.strings);
        if output.len() != total {
            return Err(Error::InvalidSnapshot);
        }
        Ok(output)
    }
}

fn push_u32(output: &mut Vec<u8>, value: usize) -> Result<(), Error> {
    let value = u32::try_from(value).map_err(|_| Error::Limit)?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

/// A checked geometry view over a parser-produced immutable snapshot.
///
/// The header and each record/offset used by a lookup are validated. Unrelated
/// records are not rescanned on every lookup; callers only receive snapshots
/// produced by `parse`, and this view fails closed if a visited record is bad.
struct SnapshotView<'a> {
    bytes: &'a [u8],
    node_count: usize,
    nodes_offset: usize,
    edge_count: usize,
    edges_offset: usize,
    strings_offset: usize,
    strings_length: usize,
}

impl<'a> SnapshotView<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < HEADER_SIZE
            || bytes.len() > MAX_SNAPSHOT_BYTES
            || bytes.get(..MAGIC.len()) != Some(MAGIC.as_slice())
        {
            return Err(Error::InvalidSnapshot);
        }

        let version = read_u32(bytes, 8)?;
        let total = read_u32(bytes, 12)?;
        let nodes_offset = read_u32(bytes, 16)?;
        let node_count = read_u32(bytes, 20)?;
        let edges_offset = read_u32(bytes, 24)?;
        let edge_count = read_u32(bytes, 28)?;
        let strings_offset = read_u32(bytes, 32)?;
        let strings_length = read_u32(bytes, 36)?;

        let nodes_offset = usize::try_from(nodes_offset).map_err(|_| Error::InvalidSnapshot)?;
        let node_count = usize::try_from(node_count).map_err(|_| Error::InvalidSnapshot)?;
        let edges_offset = usize::try_from(edges_offset).map_err(|_| Error::InvalidSnapshot)?;
        let edge_count = usize::try_from(edge_count).map_err(|_| Error::InvalidSnapshot)?;
        let strings_offset = usize::try_from(strings_offset).map_err(|_| Error::InvalidSnapshot)?;
        let strings_length = usize::try_from(strings_length).map_err(|_| Error::InvalidSnapshot)?;

        let expected_edges = nodes_offset
            .checked_add(
                node_count
                    .checked_mul(NODE_SIZE)
                    .ok_or(Error::InvalidSnapshot)?,
            )
            .ok_or(Error::InvalidSnapshot)?;
        let expected_strings = edges_offset
            .checked_add(
                edge_count
                    .checked_mul(EDGE_SIZE)
                    .ok_or(Error::InvalidSnapshot)?,
            )
            .ok_or(Error::InvalidSnapshot)?;
        let expected_total = strings_offset
            .checked_add(strings_length)
            .ok_or(Error::InvalidSnapshot)?;
        let expected_nodes = edge_count.checked_add(1).ok_or(Error::InvalidSnapshot)?;

        if version != VERSION
            || usize::try_from(total).ok() != Some(bytes.len())
            || nodes_offset != HEADER_SIZE
            || node_count == 0
            || node_count > MAX_TABLE_ENTRIES + 1
            || node_count != expected_nodes
            || edges_offset != expected_edges
            || edge_count > MAX_TABLE_ENTRIES
            || strings_offset != expected_strings
            || expected_total != bytes.len()
        {
            return Err(Error::InvalidSnapshot);
        }

        Ok(Self {
            bytes,
            node_count,
            nodes_offset,
            edge_count,
            edges_offset,
            strings_offset,
            strings_length,
        })
    }

    fn node(&self, index: usize) -> Result<NodeRecord, Error> {
        if index >= self.node_count {
            return Err(Error::InvalidSnapshot);
        }
        let start = self
            .nodes_offset
            .checked_add(index.checked_mul(NODE_SIZE).ok_or(Error::InvalidSnapshot)?)
            .ok_or(Error::InvalidSnapshot)?;
        let record = self
            .bytes
            .get(start..start.checked_add(NODE_SIZE).ok_or(Error::InvalidSnapshot)?)
            .ok_or(Error::InvalidSnapshot)?;
        let node = NodeRecord {
            tag: read_u32(record, 0)?,
            key_offset: read_u32(record, 4)?,
            key_length: read_u32(record, 8)?,
            child_start: read_u32(record, 12)?,
            child_count: read_u32(record, 16)?,
            data_offset: read_u32(record, 20)?,
            scalar: read_u64(record, 24)?,
        };
        self.validate_node(index, node)?;
        Ok(node)
    }

    fn validate_node(&self, index: usize, node: NodeRecord) -> Result<(), Error> {
        let key_offset = usize::try_from(node.key_offset).map_err(|_| Error::InvalidSnapshot)?;
        let key_length = usize::try_from(node.key_length).map_err(|_| Error::InvalidSnapshot)?;
        self.string_bytes(key_offset, key_length)?;
        if index == 0 && (node.key_offset != 0 || node.key_length != 0) {
            return Err(Error::InvalidSnapshot);
        }

        let child_start = usize::try_from(node.child_start).map_err(|_| Error::InvalidSnapshot)?;
        let child_count = usize::try_from(node.child_count).map_err(|_| Error::InvalidSnapshot)?;
        let child_end = child_start
            .checked_add(child_count)
            .ok_or(Error::InvalidSnapshot)?;
        match node.tag {
            TAG_TABLE => {
                if child_end > self.edge_count || node.data_offset != 0 || node.scalar != 0 {
                    return Err(Error::InvalidSnapshot);
                }
            }
            TAG_STRING => {
                if child_count != 0 {
                    return Err(Error::InvalidSnapshot);
                }
                let data_offset =
                    usize::try_from(node.data_offset).map_err(|_| Error::InvalidSnapshot)?;
                let data_length =
                    usize::try_from(node.scalar).map_err(|_| Error::InvalidSnapshot)?;
                self.string_bytes(data_offset, data_length)?;
            }
            TAG_INT => {
                if child_count != 0 || node.data_offset != 0 {
                    return Err(Error::InvalidSnapshot);
                }
            }
            TAG_BOOL => {
                if child_count != 0 || node.data_offset != 0 || node.scalar > 1 {
                    return Err(Error::InvalidSnapshot);
                }
            }
            TAG_OTHER => {
                if child_count != 0 || node.data_offset != 0 || node.scalar != 0 {
                    return Err(Error::InvalidSnapshot);
                }
            }
            _ => return Err(Error::InvalidSnapshot),
        }
        Ok(())
    }

    fn value(&self, node: NodeRecord, table_depth: usize) -> Result<Value<'a>, Error> {
        match node.tag {
            TAG_TABLE => {
                if table_depth == 0 || table_depth > MAX_TABLE_DEPTH {
                    return Err(Error::InvalidSnapshot);
                }
                Ok(Value::Other)
            }
            TAG_STRING => {
                let offset =
                    usize::try_from(node.data_offset).map_err(|_| Error::InvalidSnapshot)?;
                let length = usize::try_from(node.scalar).map_err(|_| Error::InvalidSnapshot)?;
                let bytes = self.string_bytes(offset, length)?;
                let value = str::from_utf8(bytes).map_err(|_| Error::InvalidSnapshot)?;
                Ok(Value::String(value))
            }
            TAG_INT => Ok(Value::Int(i64::from_le_bytes(node.scalar.to_le_bytes()))),
            TAG_BOOL => Ok(Value::Bool(node.scalar == 1)),
            TAG_OTHER => Ok(Value::Other),
            _ => Err(Error::InvalidSnapshot),
        }
    }

    fn find_child(&self, parent: NodeRecord, segment: &[u8]) -> Result<Option<usize>, Error> {
        if parent.tag != TAG_TABLE {
            return Err(Error::InvalidSnapshot);
        }
        let start = usize::try_from(parent.child_start).map_err(|_| Error::InvalidSnapshot)?;
        let count = usize::try_from(parent.child_count).map_err(|_| Error::InvalidSnapshot)?;
        let end = start.checked_add(count).ok_or(Error::InvalidSnapshot)?;
        if end > self.edge_count {
            return Err(Error::InvalidSnapshot);
        }

        // Encoded child records are sorted by exact UTF-8 key bytes, allowing
        // logarithmic lookup without scanning or reparsing a whole table.
        let mut low = start;
        let mut high = end;
        while low < high {
            let edge_index = low + (high - low) / 2;
            let edge_offset = self
                .edges_offset
                .checked_add(
                    edge_index
                        .checked_mul(EDGE_SIZE)
                        .ok_or(Error::InvalidSnapshot)?,
                )
                .ok_or(Error::InvalidSnapshot)?;
            let child_index = usize::try_from(read_u32(self.bytes, edge_offset)?)
                .map_err(|_| Error::InvalidSnapshot)?;
            if child_index == 0 || child_index >= self.node_count {
                return Err(Error::InvalidSnapshot);
            }
            let child = self.node(child_index)?;
            let key_offset =
                usize::try_from(child.key_offset).map_err(|_| Error::InvalidSnapshot)?;
            let key_length =
                usize::try_from(child.key_length).map_err(|_| Error::InvalidSnapshot)?;
            let key = self.string_bytes(key_offset, key_length)?;
            str::from_utf8(key).map_err(|_| Error::InvalidSnapshot)?;
            match key.cmp(segment) {
                std::cmp::Ordering::Less => low = edge_index + 1,
                std::cmp::Ordering::Greater => high = edge_index,
                std::cmp::Ordering::Equal => return Ok(Some(child_index)),
            }
        }
        Ok(None)
    }

    fn string_bytes(&self, offset: usize, length: usize) -> Result<&'a [u8], Error> {
        let end = offset.checked_add(length).ok_or(Error::InvalidSnapshot)?;
        if end > self.strings_length {
            return Err(Error::InvalidSnapshot);
        }
        let start = self
            .strings_offset
            .checked_add(offset)
            .ok_or(Error::InvalidSnapshot)?;
        self.bytes
            .get(start..start.checked_add(length).ok_or(Error::InvalidSnapshot)?)
            .ok_or(Error::InvalidSnapshot)
    }
}

fn decode_pointer_segment(encoded: &[u8]) -> Result<Cow<'_, [u8]>, Error> {
    if !encoded.contains(&b'~') {
        return Ok(Cow::Borrowed(encoded));
    }

    let mut decoded = Vec::new();
    decoded
        .try_reserve_exact(encoded.len())
        .map_err(|_| Error::Limit)?;
    let mut encoded_index = 0usize;
    while encoded_index < encoded.len() {
        let byte = if encoded[encoded_index] == b'~' {
            encoded_index += 1;
            let decoded = match encoded.get(encoded_index) {
                Some(b'0') => b'~',
                Some(b'1') => b'/',
                _ => return Err(Error::InvalidPath),
            };
            encoded_index += 1;
            decoded
        } else {
            let byte = encoded[encoded_index];
            encoded_index += 1;
            byte
        };
        decoded.push(byte);
    }
    Ok(Cow::Owned(decoded))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let end = offset.checked_add(4).ok_or(Error::InvalidSnapshot)?;
    let value = bytes.get(offset..end).ok_or(Error::InvalidSnapshot)?;
    Ok(u32::from_le_bytes(
        value.try_into().map_err(|_| Error::InvalidSnapshot)?,
    ))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, Error> {
    let end = offset.checked_add(8).ok_or(Error::InvalidSnapshot)?;
    let value = bytes.get(offset..end).ok_or(Error::InvalidSnapshot)?;
    Ok(u64::from_le_bytes(
        value.try_into().map_err(|_| Error::InvalidSnapshot)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_strict_toml_and_returns_borrowed_typed_values() {
        let snapshot = parse(
            "title = \"Scatto\"\nenabled = true\ncount = -42\nratio = 1.5\nwhen = 1979-05-27T07:32:00Z\nitems = [1, 2]\n[server]\nport = 8080\n",
        )
        .unwrap();

        assert_eq!(lookup(&snapshot, ""), Ok(Some(Value::Other)));
        assert_eq!(
            lookup(&snapshot, "/title"),
            Ok(Some(Value::String("Scatto")))
        );
        assert_eq!(lookup(&snapshot, "/enabled"), Ok(Some(Value::Bool(true))));
        assert_eq!(lookup(&snapshot, "/count"), Ok(Some(Value::Int(-42))));
        assert_eq!(lookup(&snapshot, "/ratio"), Ok(Some(Value::Other)));
        assert_eq!(lookup(&snapshot, "/when"), Ok(Some(Value::Other)));
        assert_eq!(lookup(&snapshot, "/items"), Ok(Some(Value::Other)));
        assert_eq!(lookup(&snapshot, "/items/0"), Ok(None));
        assert_eq!(
            lookup(&snapshot, "/server/port"),
            Ok(Some(Value::Int(8080)))
        );
        assert_eq!(lookup(&snapshot, "/title/missing"), Ok(None));
        assert_eq!(lookup(&snapshot, "/unknown"), Ok(None));
    }

    #[test]
    fn pointer_segments_decode_only_rfc6901_escapes_and_preserve_empty_keys() {
        let snapshot = parse("\"/a~b\" = \"escaped\"\n\"\" = \"empty\"\n").unwrap();
        assert_eq!(
            lookup(&snapshot, "/~1a~0b"),
            Ok(Some(Value::String("escaped")))
        );
        assert_eq!(lookup(&snapshot, "/"), Ok(Some(Value::String("empty"))));
        assert_eq!(lookup(&snapshot, "/~2"), Err(Error::InvalidPath));
        assert_eq!(lookup(&snapshot, "/~"), Err(Error::InvalidPath));
        assert_eq!(lookup(&snapshot, "title"), Err(Error::InvalidPath));
        assert_eq!(lookup(&snapshot, "/absent/~2"), Err(Error::InvalidPath));
    }

    #[test]
    fn bounds_input_path_entry_count_and_table_depth() {
        assert_eq!(parse(&"x".repeat(MAX_INPUT_BYTES + 1)), Err(Error::Limit));
        let snapshot = parse("value = true\n").unwrap();
        assert_eq!(
            lookup(&snapshot, &format!("/{}", "x".repeat(MAX_PATH_BYTES))),
            Err(Error::Limit)
        );

        let mut entries = String::new();
        for index in 0..=MAX_TABLE_ENTRIES {
            entries.push_str(&format!("k{index:05} = true\n"));
        }
        assert_eq!(parse(&entries), Err(Error::Limit));

        fn nested_tables(count: usize) -> String {
            let mut source = String::new();
            let mut path = String::new();
            for index in 0..count {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(&format!("t{index}"));
                source.push('[');
                source.push_str(&path);
                source.push_str("]\n");
            }
            source
        }

        assert!(parse(&nested_tables(MAX_TABLE_DEPTH - 1)).is_ok());
        assert_eq!(parse(&nested_tables(MAX_TABLE_DEPTH)), Err(Error::Limit));
    }

    #[test]
    fn maps_syntax_errors_to_offsets_without_parser_messages() {
        let error = parse("title = \"broken\n").unwrap_err();
        assert!(matches!(error, Error::Syntax(offset) if offset <= "title = \"broken\n".len()));
    }

    #[test]
    fn snapshots_are_deterministic_and_malformed_geometry_fails_closed() {
        let first = parse("z = 1\na = 2\n[server]\nport = 80\n").unwrap();
        let second = parse("a = 2\nz = 1\n[server]\nport = 80\n").unwrap();
        assert_eq!(first, second);

        assert_eq!(
            lookup(&first[..first.len() - 1], "/a"),
            Err(Error::InvalidSnapshot)
        );
        assert_eq!(lookup(&[], ""), Err(Error::InvalidSnapshot));

        let mut malformed_bool = parse("enabled = true\n").unwrap();
        let root_edge_offset = read_u32(&malformed_bool, 24).unwrap() as usize;
        let child = read_u32(&malformed_bool, root_edge_offset).unwrap() as usize;
        let node_offset = read_u32(&malformed_bool, 16).unwrap() as usize;
        let child_start = node_offset + child * NODE_SIZE;
        malformed_bool[child_start + 24..child_start + 32].copy_from_slice(&2_u64.to_le_bytes());
        assert_eq!(
            lookup(&malformed_bool, "/enabled"),
            Err(Error::InvalidSnapshot)
        );

        let mut malformed_offset = parse("name = \"value\"\n").unwrap();
        let root_edge_offset = read_u32(&malformed_offset, 24).unwrap() as usize;
        let child = read_u32(&malformed_offset, root_edge_offset).unwrap() as usize;
        let node_offset = read_u32(&malformed_offset, 16).unwrap() as usize;
        let child_start = node_offset + child * NODE_SIZE;
        malformed_offset[child_start + 20..child_start + 24]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            lookup(&malformed_offset, "/name"),
            Err(Error::InvalidSnapshot)
        );
    }
}
