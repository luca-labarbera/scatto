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

#[derive(Default)]
struct NodeRecord {
    kind: u8,
    flags: u8,
    parent: u32,
    end: u32,
    name: (u32, u32),
    text: (u32, u32),
    attr_start: u32,
    attr_count: u32,
}

#[derive(Default)]
struct AttrRecord {
    name: (u32, u32),
    value: (u32, u32),
}

/// Parses HTML5 once and serializes its useful DOM into one bounded flat blob.
pub fn parse(source: &str) -> Result<Vec<u8>, HtmlError> {
    let html = parse::parse(source)?;
    encode(&html)
}

fn encode(html: &Html) -> Result<Vec<u8>, HtmlError> {
    let mut nodes = Vec::<NodeRecord>::new();
    let mut attrs = Vec::<AttrRecord>::new();
    let mut strings = Vec::<u8>::new();
    let mut stack = Vec::<u32>::new();
    let mut inert_depth = 0usize;

    for edge in html.tree.root().traverse() {
        match edge {
            Edge::Open(node) => {
                if matches!(node.value(), Node::Fragment) {
                    inert_depth += 1;
                    continue;
                }
                if inert_depth != 0 {
                    continue;
                }

                let mut record = NodeRecord {
                    parent: stack.last().copied().unwrap_or(NO_PARENT),
                    ..NodeRecord::default()
                };
                match node.value() {
                    Node::Document => record.kind = KIND_DOCUMENT,
                    Node::Element(element) => {
                        record.kind = KIND_ELEMENT;
                        if element.name.ns == ns!(html) {
                            record.flags |= FLAG_HTML;
                        }
                        record.name = put_string(&mut strings, element.name.local.as_ref())?;
                        record.attr_start =
                            u32::try_from(attrs.len()).map_err(|_| HtmlError::SnapshotLimit)?;
                        for (name, value) in &element.attrs {
                            if name.ns != ns!() {
                                continue;
                            }
                            let attr_name = put_string(&mut strings, name.local.as_ref())?;
                            let attr_value = put_string(&mut strings, value.as_ref())?;
                            attrs.push(AttrRecord {
                                name: attr_name,
                                value: attr_value,
                            });
                            check_size(nodes.len() + 1, attrs.len(), strings.len())?;
                        }
                        record.attr_count = u32::try_from(attrs.len())
                            .map_err(|_| HtmlError::SnapshotLimit)?
                            - record.attr_start;
                    }
                    Node::Text(text) => {
                        record.kind = KIND_TEXT;
                        record.text = put_string(&mut strings, text)?;
                    }
                    _ => continue,
                }

                let index = u32::try_from(nodes.len()).map_err(|_| HtmlError::SnapshotLimit)?;
                record.end = index.checked_add(1).ok_or(HtmlError::SnapshotLimit)?;
                nodes.push(record);
                if matches!(node.value(), Node::Document | Node::Element(_)) {
                    stack.push(index);
                }
                check_size(nodes.len(), attrs.len(), strings.len())?;
            }
            Edge::Close(node) => {
                if matches!(node.value(), Node::Fragment) {
                    inert_depth -= 1;
                    continue;
                }
                if inert_depth != 0 {
                    continue;
                }
                if matches!(node.value(), Node::Document | Node::Element(_))
                    && let Some(index) = stack.pop()
                {
                    nodes[index as usize].end =
                        u32::try_from(nodes.len()).map_err(|_| HtmlError::SnapshotLimit)?;
                }
            }
        }
    }

    if !stack.is_empty() || nodes.is_empty() {
        return Err(HtmlError::SnapshotLimit);
    }
    let node_offset = HEADER_SIZE;
    let attr_offset = node_offset
        .checked_add(
            nodes
                .len()
                .checked_mul(NODE_SIZE)
                .ok_or(HtmlError::SnapshotLimit)?,
        )
        .ok_or(HtmlError::SnapshotLimit)?;
    let string_offset = attr_offset
        .checked_add(
            attrs
                .len()
                .checked_mul(ATTR_SIZE)
                .ok_or(HtmlError::SnapshotLimit)?,
        )
        .ok_or(HtmlError::SnapshotLimit)?;
    let total = string_offset
        .checked_add(strings.len())
        .ok_or(HtmlError::SnapshotLimit)?;
    if total > MAX_SNAPSHOT_BYTES || total > u32::MAX as usize {
        return Err(HtmlError::SnapshotLimit);
    }

    let mut output = Vec::with_capacity(total);
    output.extend_from_slice(MAGIC);
    put_u32(&mut output, nodes.len())?;
    put_u32(&mut output, attrs.len())?;
    put_u32(&mut output, node_offset)?;
    put_u32(&mut output, attr_offset)?;
    put_u32(&mut output, string_offset)?;
    put_u32(&mut output, total)?;
    for node in &nodes {
        output.push(node.kind);
        output.push(node.flags);
        output.extend_from_slice(&[0, 0]);
        put_u32(&mut output, node.parent as usize)?;
        put_u32(&mut output, node.end as usize)?;
        put_u32(&mut output, node.name.0 as usize)?;
        put_u32(&mut output, node.name.1 as usize)?;
        put_u32(&mut output, node.text.0 as usize)?;
        put_u32(&mut output, node.text.1 as usize)?;
        put_u32(&mut output, node.attr_start as usize)?;
        put_u32(&mut output, node.attr_count as usize)?;
    }
    for attr in &attrs {
        put_u32(&mut output, attr.name.0 as usize)?;
        put_u32(&mut output, attr.name.1 as usize)?;
        put_u32(&mut output, attr.value.0 as usize)?;
        put_u32(&mut output, attr.value.1 as usize)?;
    }
    output.extend_from_slice(&strings);
    debug_assert_eq!(output.len(), total);
    Ok(output)
}

fn check_size(nodes: usize, attrs: usize, strings: usize) -> Result<(), HtmlError> {
    let size = HEADER_SIZE
        .checked_add(
            nodes
                .checked_mul(NODE_SIZE)
                .ok_or(HtmlError::SnapshotLimit)?,
        )
        .and_then(|size| size.checked_add(attrs.checked_mul(ATTR_SIZE)?))
        .and_then(|size| size.checked_add(strings))
        .ok_or(HtmlError::SnapshotLimit)?;
    if size > MAX_SNAPSHOT_BYTES {
        return Err(HtmlError::SnapshotLimit);
    }
    Ok(())
}

fn put_string(strings: &mut Vec<u8>, value: &str) -> Result<(u32, u32), HtmlError> {
    let offset = u32::try_from(strings.len()).map_err(|_| HtmlError::SnapshotLimit)?;
    let length = u32::try_from(value.len()).map_err(|_| HtmlError::SnapshotLimit)?;
    strings
        .try_reserve(value.len())
        .map_err(|_| HtmlError::SnapshotLimit)?;
    strings.extend_from_slice(value.as_bytes());
    Ok((offset, length))
}

fn put_u32(output: &mut Vec<u8>, value: usize) -> Result<(), HtmlError> {
    let value = u32::try_from(value).map_err(|_| HtmlError::SnapshotLimit)?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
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
