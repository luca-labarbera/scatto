#![forbid(unsafe_code)]

//! Bounded HTML parsing and extraction for the Scatto HTML adapter.

mod charset;
mod parse;
mod selector;
pub mod snapshot;

pub use charset::{CharsetDeclaration, charset_declarations};

use std::fmt;

use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Node};

const MAX_MATCHES: usize = 1_024;
const MAX_TEXT_BYTES: usize = 65_536;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HtmlError {
    InputLimit,
    NodeLimit,
    DepthLimit,
    SelectorLimit,
    InvalidSelector { offset: usize },
    MatchLimit,
    TextLimit,
    SnapshotLimit,
    InvalidNode,
}

impl fmt::Display for HtmlError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputLimit => out.write_str("HTML input exceeds the byte limit"),
            Self::NodeLimit => out.write_str("HTML document exceeds the node limit"),
            Self::DepthLimit => out.write_str("HTML document exceeds the depth limit"),
            Self::SelectorLimit => {
                out.write_str("HTML selector exceeds the size or complexity limit")
            }
            Self::InvalidSelector { offset } => {
                write!(out, "invalid or unsupported HTML selector at byte {offset}")
            }
            Self::MatchLimit => out.write_str("HTML selector exceeds the match limit"),
            Self::TextLimit => out.write_str("HTML element text exceeds the byte limit"),
            Self::SnapshotLimit => out.write_str("HTML snapshot exceeds the byte limit"),
            Self::InvalidNode => out.write_str("HTML snapshot node is invalid"),
        }
    }
}

impl std::error::Error for HtmlError {}

/// Owns the DOM. Elements borrow it and cannot outlive it.
#[derive(Debug)]
pub struct Document(Html);

impl Document {
    /// Parses decoded UTF-8 input into an inert HTML document.
    pub fn parse(source: &str) -> Result<Self, HtmlError> {
        parse::parse(source).map(Self)
    }

    /// Returns matches in document order. An error discards all partial matches.
    pub fn select(&self, selector: &str) -> Result<Vec<Element<'_>>, HtmlError> {
        let selector = selector::Selector::parse(selector)?;
        let mut frames = vec![selector::Frame::default()];
        let mut result = Vec::new();
        let mut template_depth = 0;
        for edge in self.0.tree.root().traverse() {
            match edge {
                Edge::Open(node) => {
                    if matches!(node.value(), Node::Fragment) {
                        template_depth += 1;
                    }
                    let element = ElementRef::wrap(node).filter(|_| template_depth == 0);
                    let parent = frames.last().copied().unwrap_or_default();
                    let frame = selector.frame(
                        element
                            .as_ref()
                            .map(|element| element as &dyn selector::MatchElement),
                        parent,
                    );
                    if let Some(element) = element
                        && selector.matched(frame)
                    {
                        if result.len() == MAX_MATCHES {
                            return Err(HtmlError::MatchLimit);
                        }
                        result.push(Element(element));
                    }
                    frames.push(frame);
                }
                Edge::Close(node) => {
                    frames.pop();
                    if matches!(node.value(), Node::Fragment) {
                        template_depth -= 1;
                    }
                }
            }
        }
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Element<'doc>(ElementRef<'doc>);

impl<'doc> Element<'doc> {
    pub fn name(&self) -> &'doc str {
        self.0.value().name()
    }

    /// Finds an unnamespaced attribute. In HTML, names are ASCII case insensitive.
    pub fn attr(&self, name: &str) -> Option<&'doc str> {
        selector::attribute(self.0, name)
    }

    /// Concatenates descendant text in document order, skipping inert template contents.
    /// No whitespace is added or collapsed.
    pub fn text(&self) -> Result<String, HtmlError> {
        let mut result = String::new();
        let mut template_depth = 0;
        for edge in self.0.traverse() {
            match edge {
                Edge::Open(node) => match node.value() {
                    Node::Fragment => template_depth += 1,
                    Node::Text(text) if template_depth == 0 => {
                        if text.len() > MAX_TEXT_BYTES - result.len() {
                            return Err(HtmlError::TextLimit);
                        }
                        result.push_str(text);
                    }
                    _ => {}
                },
                Edge::Close(node) if matches!(node.value(), Node::Fragment) => {
                    template_depth -= 1;
                }
                Edge::Close(_) => {}
            }
        }
        Ok(result)
    }
}
