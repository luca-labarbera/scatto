//! Compact, immutable DOM snapshots for runtimes that cannot retain Rust's DOM.
//!
//! The snapshot owns decoded node data, not the source document. Its little-endian
//! records are validated before a view is exposed, and all subsequent reads stay
//! within the borrowed blob.

use ego_tree::iter::Edge;
use html5ever::ns;
use scraper::{Html, Node};

use crate::{HtmlError, parse, selector};

const MAGIC: &[u8; 8] = b"SHTML001";
const HEADER_SIZE: usize = 32;
const NODE_SIZE: usize = 36;
const ATTR_SIZE: usize = 16;
const KIND_DOCUMENT: u8 = 0;
const KIND_ELEMENT: u8 = 1;
const KIND_TEXT: u8 = 2;
const FLAG_HTML: u8 = 1;
const NO_PARENT: u32 = u32::MAX;

/// Maximum encoded DOM size accepted by the runtime boundary.
pub const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;

/// Parses HTML5 once and serializes its useful DOM into one bounded flat blob.
pub fn parse(source: &str) -> Result<Vec<u8>, HtmlError> {
    let snapshot = prepare(source)?;
    let mut bytes = vec![0; snapshot.encoded_len()];
    snapshot.write(&mut bytes);
    Ok(bytes)
}

/// Owns the bounded HTML tree and the exact size of its encoded layout.
pub struct Prepared {
    html: Html,
    nodes: usize,
    attrs: usize,
    attr_offset: usize,
    string_offset: usize,
    size: usize,
}

/// Parses once and measures the encoding before allocating the final snapshot.
pub fn prepare(source: &str) -> Result<Prepared, HtmlError> {
    let html = parse::parse(source)?;
    let mut nodes = 0usize;
    let mut attrs = 0usize;
    let mut strings = 0usize;
    for edge in snapshot_edges(&html) {
        let Edge::Open(node) = edge else {
            continue;
        };
        nodes += 1;
        match node.value() {
            Node::Element(element) => {
                strings = add_size(strings, element.name.local.len())?;
                for (name, value) in &element.attrs {
                    if name.ns == ns!() {
                        attrs = add_size(attrs, 1)?;
                        strings = add_size(strings, name.local.len())?;
                        strings = add_size(strings, value.len())?;
                    }
                }
            }
            Node::Text(text) => strings = add_size(strings, text.len())?,
            _ => {}
        }
    }

    let attr_offset = nodes
        .checked_mul(NODE_SIZE)
        .and_then(|bytes| HEADER_SIZE.checked_add(bytes))
        .ok_or(HtmlError::SnapshotLimit)?;
    let string_offset = attrs
        .checked_mul(ATTR_SIZE)
        .and_then(|bytes| attr_offset.checked_add(bytes))
        .ok_or(HtmlError::SnapshotLimit)?;
    let size = add_size(string_offset, strings)?;
    if nodes == 0 || size > MAX_SNAPSHOT_BYTES {
        return Err(HtmlError::SnapshotLimit);
    }
    Ok(Prepared {
        html,
        nodes,
        attrs,
        attr_offset,
        string_offset,
        size,
    })
}

impl Prepared {
    pub fn encoded_len(&self) -> usize {
        self.size
    }

    /// Writes the established snapshot format directly to an exact-size slice.
    /// The caller can keep the result in managed storage without a second copy.
    pub fn write(&self, bytes: &mut [u8]) {
        assert_eq!(
            bytes.len(),
            self.size,
            "incorrect HTML snapshot buffer size"
        );
        bytes[..8].copy_from_slice(MAGIC);
        for (index, value) in [
            self.nodes,
            self.attrs,
            HEADER_SIZE,
            self.attr_offset,
            self.string_offset,
            self.size,
        ]
        .into_iter()
        .enumerate()
        {
            write_u32(bytes, 8 + index * 4, value);
        }

        // The parser bounds DOM depth, including template contents. The longest
        // visible path fits in the fixed stack even if every node is an element.
        let mut parents = [0usize; parse::MAX_DEPTH + 1];
        let mut depth = 0usize;
        let mut index = 0usize;
        let mut attr_index = 0usize;
        let mut strings = self.string_offset;
        for edge in snapshot_edges(&self.html) {
            match edge {
                Edge::Open(node) => {
                    let record = HEADER_SIZE + index * NODE_SIZE;
                    let parent = if depth == 0 {
                        NO_PARENT as usize
                    } else {
                        parents[depth - 1]
                    };
                    // Each record is initialized even when the caller supplied
                    // a previously used buffer.
                    bytes[record..record + NODE_SIZE].fill(0);
                    write_u32(bytes, record + 4, parent);
                    write_u32(bytes, record + 8, index + 1);
                    match node.value() {
                        Node::Document => bytes[record] = KIND_DOCUMENT,
                        Node::Element(element) => {
                            bytes[record] = KIND_ELEMENT;
                            bytes[record + 1] = if element.name.ns == ns!(html) {
                                FLAG_HTML
                            } else {
                                0
                            };
                            self.write_string(
                                bytes,
                                &mut strings,
                                record + 12,
                                element.name.local.as_ref(),
                            );
                            let start = attr_index;
                            for (name, value) in &element.attrs {
                                if name.ns != ns!() {
                                    continue;
                                }
                                let attr = self.attr_offset + attr_index * ATTR_SIZE;
                                self.write_string(bytes, &mut strings, attr, name.local.as_ref());
                                self.write_string(bytes, &mut strings, attr + 8, value.as_ref());
                                attr_index += 1;
                            }
                            write_u32(bytes, record + 28, start);
                            write_u32(bytes, record + 32, attr_index - start);
                        }
                        Node::Text(text) => {
                            bytes[record] = KIND_TEXT;
                            self.write_string(bytes, &mut strings, record + 20, text);
                        }
                        _ => unreachable!("snapshot edge excludes this node kind"),
                    }
                    if matches!(node.value(), Node::Document | Node::Element(_)) {
                        parents[depth] = index;
                        depth += 1;
                    }
                    index += 1;
                }
                Edge::Close(node) => {
                    if matches!(node.value(), Node::Document | Node::Element(_)) {
                        depth -= 1;
                        write_u32(bytes, HEADER_SIZE + parents[depth] * NODE_SIZE + 8, index);
                    }
                }
            }
        }
        debug_assert_eq!(
            (index, attr_index, strings, depth),
            (self.nodes, self.attrs, self.size, 0)
        );
    }

    fn write_string(&self, bytes: &mut [u8], next: &mut usize, offset: usize, text: &str) {
        let end = *next + text.len();
        write_u32(bytes, offset, *next - self.string_offset);
        write_u32(bytes, offset + 4, text.len());
        bytes[*next..end].copy_from_slice(text.as_bytes());
        *next = end;
    }
}

fn snapshot_edges(html: &Html) -> impl Iterator<Item = Edge<'_, Node>> {
    let mut inert_depth = 0usize;
    html.tree.root().traverse().filter(move |edge| {
        let node = match *edge {
            Edge::Open(node) => {
                if matches!(node.value(), Node::Fragment) {
                    inert_depth += 1;
                    return false;
                }
                node
            }
            Edge::Close(node) => {
                if matches!(node.value(), Node::Fragment) {
                    inert_depth -= 1;
                    return false;
                }
                node
            }
        };
        inert_depth == 0
            && matches!(
                node.value(),
                Node::Document | Node::Element(_) | Node::Text(_)
            )
    })
}

fn add_size(a: usize, b: usize) -> Result<usize, HtmlError> {
    a.checked_add(b)
        .filter(|&value| value <= MAX_SNAPSHOT_BYTES)
        .ok_or(HtmlError::SnapshotLimit)
}

fn write_u32(bytes: &mut [u8], offset: usize, value: usize) {
    // All values are bounded by the validated snapshot size, except the
    // reserved u32::MAX parent sentinel.
    let encoded = u32::try_from(value).expect("bounded HTML snapshot field");
    bytes[offset..offset + 4].copy_from_slice(&encoded.to_le_bytes());
}

/// Borrowed view over a snapshot whose header geometry is valid.
#[derive(Clone, Copy, Debug)]
pub struct DocumentView<'a> {
    bytes: &'a [u8],
    nodes: usize,
    attrs: usize,
    node_offset: usize,
    attr_offset: usize,
    string_offset: usize,
}

impl<'a> DocumentView<'a> {
    /// Checks the bounded header geometry in constant time, then borrows the blob.
    pub fn from_bytes(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() < HEADER_SIZE || bytes.len() > MAX_SNAPSHOT_BYTES || bytes.get(..8)? != MAGIC
        {
            return None;
        }
        let nodes = read_u32(bytes, 8)? as usize;
        let attrs = read_u32(bytes, 12)? as usize;
        let node_offset = read_u32(bytes, 16)? as usize;
        let attr_offset = read_u32(bytes, 20)? as usize;
        let string_offset = read_u32(bytes, 24)? as usize;
        let total = read_u32(bytes, 28)? as usize;
        let expected_attr = node_offset.checked_add(nodes.checked_mul(NODE_SIZE)?)?;
        let expected_string = attr_offset.checked_add(attrs.checked_mul(ATTR_SIZE)?)?;
        if node_offset != HEADER_SIZE
            || attr_offset != expected_attr
            || string_offset != expected_string
            || total != bytes.len()
            || string_offset > total
            || nodes == 0
        {
            return None;
        }
        Some(Self {
            bytes,
            nodes,
            attrs,
            node_offset,
            attr_offset,
            string_offset,
        })
    }

    /// Selects HTML elements in document order using the shared bounded evaluator.
    pub fn select(&self, source: &str) -> Result<Vec<u32>, HtmlError> {
        let selector = selector::Selector::parse(source)?;
        if !self.validate() {
            return Err(HtmlError::InvalidNode);
        }
        let mut frames = Vec::with_capacity(self.nodes);
        let mut result = Vec::new();
        for index in 0..self.nodes {
            let record = self.node_opt(index).ok_or(HtmlError::InvalidNode)?;
            let parent = if record.parent == NO_PARENT {
                selector::Frame::default()
            } else {
                *frames
                    .get(record.parent as usize)
                    .ok_or(HtmlError::InvalidNode)?
            };
            let element =
                (record.kind == KIND_ELEMENT).then_some(SnapshotElement { view: *self, index });
            let frame = selector.frame(
                element
                    .as_ref()
                    .map(|element| element as &dyn selector::MatchElement),
                parent,
            );
            if element.is_some() && selector.matched(frame) {
                if result.len() == 1_024 {
                    return Err(HtmlError::MatchLimit);
                }
                result.push(index as u32);
            }
            frames.push(frame);
        }
        Ok(result)
    }

    /// Concatenates descendant text in document order, with the same bound as `Element::text`.
    pub fn text(&self, node: u32) -> Result<String, HtmlError> {
        let Some(record) = self.node_opt(node as usize) else {
            return Err(HtmlError::InvalidNode);
        };
        if record.kind != KIND_ELEMENT
            || record.end as usize <= node as usize
            || record.end as usize > self.nodes
            || (record.attr_start as usize)
                .checked_add(record.attr_count as usize)
                .is_none_or(|end| end > self.attrs)
            || !self.valid_string(record.name.0 as usize, record.name.1 as usize)
        {
            return Err(HtmlError::InvalidNode);
        }
        let mut result = String::new();
        for index in node as usize + 1..record.end as usize {
            let Some(descendant) = self.node_opt(index) else {
                return Err(HtmlError::InvalidNode);
            };
            if descendant.kind > KIND_TEXT
                || descendant.flags & !FLAG_HTML != 0
                || (descendant.parent as usize) < node as usize
                || descendant.parent as usize >= index
                || descendant.end as usize <= index
                || descendant.end as usize > record.end as usize
            {
                return Err(HtmlError::InvalidNode);
            }
            if descendant.kind == KIND_TEXT {
                let Some(text) =
                    self.string(descendant.text.0 as usize, descendant.text.1 as usize)
                else {
                    return Err(HtmlError::InvalidNode);
                };
                if text.len() > 65_536 - result.len() {
                    return Err(HtmlError::TextLimit);
                }
                result.push_str(text);
            }
        }
        Ok(result)
    }

    /// Returns an unnamespaced attribute for an HTML element.
    pub fn attribute(&self, node: u32, name: &str) -> Option<&'a str> {
        let record = self.node_opt(node as usize)?;
        if record.kind != KIND_ELEMENT || record.flags & FLAG_HTML == 0 {
            return None;
        }
        let attr_end = (record.attr_start as usize).checked_add(record.attr_count as usize)?;
        for index in record.attr_start as usize..attr_end {
            let attr = self.attr_opt(index)?;
            let attr_name = self.string(attr.name.0 as usize, attr.name.1 as usize)?;
            let attr_value = self.string(attr.value.0 as usize, attr.value.1 as usize)?;
            if attr_name.eq_ignore_ascii_case(name) {
                return Some(attr_value);
            }
        }
        None
    }

    /// Reports whether the index refers to an HTML-namespace element.
    pub fn contains_element(&self, node: u32) -> bool {
        let Some(record) = self.node_opt(node as usize) else {
            return false;
        };
        record.kind == KIND_ELEMENT && record.flags & FLAG_HTML != 0
    }

    fn validate(&self) -> bool {
        // D182 bounds DOM depth, so validation needs only a small fixed stack.
        let mut ends = [0usize; 130];
        let mut ids = [0u32; 130];
        let mut depth = 0usize;
        for index in 0..self.nodes {
            let Some(record) = self.node_opt(index) else {
                return false;
            };
            while depth != 0 && ends[depth - 1] <= index {
                depth -= 1;
            }
            let expected_parent = depth
                .checked_sub(1)
                .map(|parent| ids[parent])
                .unwrap_or(NO_PARENT);
            let parent_end = depth
                .checked_sub(1)
                .map_or(self.nodes, |parent| ends[parent]);
            if record.kind > KIND_TEXT
                || record.flags & !FLAG_HTML != 0
                || record.end as usize <= index
                || record.end as usize > parent_end
                || record.parent != expected_parent
                || (index == 0
                    && (record.kind != KIND_DOCUMENT || record.end as usize != self.nodes))
                || (record.kind == KIND_DOCUMENT && index != 0)
            {
                return false;
            }
            if record.kind == KIND_ELEMENT {
                if !self.valid_string(record.name.0 as usize, record.name.1 as usize)
                    || (record.attr_start as usize)
                        .checked_add(record.attr_count as usize)
                        .is_none_or(|end| end > self.attrs)
                {
                    return false;
                }
            } else if record.name != (0, 0) || record.attr_start != 0 || record.attr_count != 0 {
                return false;
            }
            if record.kind == KIND_TEXT {
                if !self.valid_string(record.text.0 as usize, record.text.1 as usize) {
                    return false;
                }
                if record.end as usize != index + 1 {
                    return false;
                }
            } else if record.text != (0, 0) {
                return false;
            }
            if matches!(record.kind, KIND_DOCUMENT | KIND_ELEMENT) {
                if depth == ends.len() {
                    return false;
                }
                ends[depth] = record.end as usize;
                ids[depth] = index as u32;
                depth += 1;
            }
        }
        while depth != 0 && ends[depth - 1] <= self.nodes {
            depth -= 1;
        }
        if depth != 0 {
            return false;
        }
        for index in 0..self.attrs {
            let Some(attr) = self.attr_opt(index) else {
                return false;
            };
            if !self.valid_string(attr.name.0 as usize, attr.name.1 as usize)
                || !self.valid_string(attr.value.0 as usize, attr.value.1 as usize)
            {
                return false;
            }
        }
        true
    }

    fn valid_string(&self, offset: usize, length: usize) -> bool {
        self.string_bytes(offset, length)
            .is_some_and(|bytes| std::str::from_utf8(bytes).is_ok())
    }

    fn string_bytes(&self, offset: usize, length: usize) -> Option<&'a [u8]> {
        let start = self.string_offset.checked_add(offset)?;
        let end = start.checked_add(length)?;
        if end > self.bytes.len() {
            return None;
        }
        self.bytes.get(start..end)
    }

    fn string(&self, offset: usize, length: usize) -> Option<&'a str> {
        std::str::from_utf8(self.string_bytes(offset, length)?).ok()
    }

    fn node_opt(&self, index: usize) -> Option<NodeView> {
        let offset = self
            .node_offset
            .checked_add(index.checked_mul(NODE_SIZE)?)?;
        if index >= self.nodes {
            return None;
        }
        Some(NodeView {
            kind: *self.bytes.get(offset)?,
            flags: *self.bytes.get(offset + 1)?,
            parent: read_u32(self.bytes, offset + 4)?,
            end: read_u32(self.bytes, offset + 8)?,
            name: (
                read_u32(self.bytes, offset + 12)?,
                read_u32(self.bytes, offset + 16)?,
            ),
            text: (
                read_u32(self.bytes, offset + 20)?,
                read_u32(self.bytes, offset + 24)?,
            ),
            attr_start: read_u32(self.bytes, offset + 28)?,
            attr_count: read_u32(self.bytes, offset + 32)?,
        })
    }

    fn attr_opt(&self, index: usize) -> Option<AttrView> {
        if index >= self.attrs {
            return None;
        }
        let offset = self
            .attr_offset
            .checked_add(index.checked_mul(ATTR_SIZE)?)?;
        Some(AttrView {
            name: (
                read_u32(self.bytes, offset)?,
                read_u32(self.bytes, offset + 4)?,
            ),
            value: (
                read_u32(self.bytes, offset + 8)?,
                read_u32(self.bytes, offset + 12)?,
            ),
        })
    }
}

#[derive(Clone, Copy)]
struct NodeView {
    kind: u8,
    flags: u8,
    parent: u32,
    end: u32,
    name: (u32, u32),
    text: (u32, u32),
    attr_start: u32,
    attr_count: u32,
}

#[derive(Clone, Copy)]
struct AttrView {
    name: (u32, u32),
    value: (u32, u32),
}

#[derive(Clone, Copy)]
struct SnapshotElement<'a> {
    view: DocumentView<'a>,
    index: usize,
}

impl selector::MatchElement for SnapshotElement<'_> {
    fn name(&self) -> &str {
        let Some(record) = self.view.node_opt(self.index) else {
            return "";
        };
        self.view
            .string(record.name.0 as usize, record.name.1 as usize)
            .unwrap_or("")
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.view.attribute(self.index as u32, name)
    }

    fn is_html(&self) -> bool {
        self.view
            .node_opt(self.index)
            .is_some_and(|node| node.flags & FLAG_HTML != 0)
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}
