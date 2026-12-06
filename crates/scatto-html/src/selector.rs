use std::borrow::Cow;

use html5ever::ns;
use scraper::ElementRef;

use crate::HtmlError;

const MAX_SELECTOR_BYTES: usize = 512;
const MAX_STEPS: usize = 8;
const MAX_TERMS_PER_STEP: usize = 8;

pub(crate) struct Selector<'s>(Vec<Step<'s>>);

#[derive(Clone, Copy)]
enum Relation {
    Root,
    Descendant,
    Child,
}

struct Step<'s> {
    relation: Relation,
    terms: Vec<Term<'s>>,
}

enum Term<'s> {
    Any,
    Tag(&'s str),
    Id(&'s str),
    Class(&'s str),
    Attribute(Cow<'s, str>, Option<&'s str>),
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Frame {
    here: u8,
    ancestors: u8,
}

pub(crate) trait MatchElement {
    fn name(&self) -> &str;
    fn attribute(&self, name: &str) -> Option<&str>;
    fn is_html(&self) -> bool;
}

impl MatchElement for ElementRef<'_> {
    fn name(&self) -> &str {
        self.value().name()
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        attribute(*self, name)
    }

    fn is_html(&self) -> bool {
        self.value().name.ns == ns!(html)
    }
}

impl<'s> Selector<'s> {
    pub(crate) fn parse(source: &'s str) -> Result<Self, HtmlError> {
        if source.len() > MAX_SELECTOR_BYTES {
            return Err(HtmlError::SelectorLimit);
        }
        let mut parser = Parser { source, offset: 0 };
        parser.space();
        let mut steps = Vec::new();
        let mut relation = Relation::Root;
        loop {
            if steps.len() == MAX_STEPS {
                return Err(HtmlError::SelectorLimit);
            }
            steps.push(Step {
                relation,
                terms: parser.compound()?,
            });
            let whitespace = parser.space();
            relation = match parser.peek() {
                None => return Ok(Self(steps)),
                Some(b'>') => {
                    parser.offset += 1;
                    parser.space();
                    Relation::Child
                }
                Some(_) if whitespace => Relation::Descendant,
                _ => return Err(parser.invalid()),
            };
        }
    }

    pub(crate) fn frame(&self, element: Option<&dyn MatchElement>, parent: Frame) -> Frame {
        let ancestors = parent.here | parent.ancestors;
        let mut frame = Frame { here: 0, ancestors };
        let Some(element) = element.filter(|element| element.is_html()) else {
            return frame;
        };

        // Each bit records one matched prefix. A descendant can use any
        // ancestor's prefix, so matching never backtracks into the DOM.
        for (index, step) in self.0.iter().enumerate() {
            let bit = 1 << index;
            let prefix = match step.relation {
                Relation::Root => true,
                Relation::Child => parent.here & (bit >> 1) != 0,
                Relation::Descendant => ancestors & (bit >> 1) != 0,
            };
            if prefix && step.terms.iter().all(|term| term.matches(element)) {
                frame.here |= bit;
            }
        }
        frame
    }

    pub(crate) fn matched(&self, frame: Frame) -> bool {
        frame.here & (1 << (self.0.len() - 1)) != 0
    }
}

impl Term<'_> {
    fn matches(&self, element: &dyn MatchElement) -> bool {
        match self {
            Self::Any => true,
            Self::Tag(name) => element.name().eq_ignore_ascii_case(name),
            Self::Id(name) => element.attribute("id") == Some(*name),
            Self::Class(name) => element.attribute("class").is_some_and(|classes| {
                classes.split_ascii_whitespace().any(|class| class == *name)
            }),
            Self::Attribute(name, expected) => element
                .attribute(name)
                .is_some_and(|value| expected.is_none_or(|v| v == value)),
        }
    }
}

pub(crate) fn attribute<'doc>(element: ElementRef<'doc>, name: &str) -> Option<&'doc str> {
    let value = element.value();
    let is_html = value.name.ns == ns!(html);
    if !is_html || !name.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return element.attr(name);
    }
    element.attr(&name.to_ascii_lowercase())
}

struct Parser<'s> {
    source: &'s str,
    offset: usize,
}

impl<'s> Parser<'s> {
    fn compound(&mut self) -> Result<Vec<Term<'s>>, HtmlError> {
        let mut terms = Vec::new();
        match self.peek() {
            Some(b'*') => {
                self.offset += 1;
                terms.push(Term::Any);
            }
            Some(byte) if name_start(byte) => terms.push(Term::Tag(self.name()?)),
            _ => {}
        }
        while let Some(term) = match self.peek() {
            Some(b'#') => {
                self.offset += 1;
                Some(Term::Id(self.name()?))
            }
            Some(b'.') => {
                self.offset += 1;
                Some(Term::Class(self.name()?))
            }
            Some(b'[') => Some(self.attribute()?),
            _ => None,
        } {
            if terms.len() == MAX_TERMS_PER_STEP {
                return Err(HtmlError::SelectorLimit);
            }
            terms.push(term);
        }
        if terms.is_empty() {
            return Err(self.invalid());
        }
        Ok(terms)
    }

    fn attribute(&mut self) -> Result<Term<'s>, HtmlError> {
        self.offset += 1;
        self.space();
        let name = self.name()?;
        self.space();
        let expected = if self.peek() == Some(b'=') {
            self.offset += 1;
            self.space();
            let value = match self.peek() {
                Some(quote @ (b'\'' | b'"')) => self.quoted(quote)?,
                _ => self.name()?,
            };
            self.space();
            Some(value)
        } else {
            None
        };
        if self.peek() != Some(b']') {
            return Err(self.invalid());
        }
        self.offset += 1;
        // Selectors only match HTML elements. Normalize the name once, so a
        // mixed-case selector never allocates a name per DOM node.
        let name = if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
            Cow::Owned(name.to_ascii_lowercase())
        } else {
            Cow::Borrowed(name)
        };
        Ok(Term::Attribute(name, expected))
    }

    fn quoted(&mut self, quote: u8) -> Result<&'s str, HtmlError> {
        self.offset += 1;
        let start = self.offset;
        loop {
            match self.peek() {
                Some(byte) if byte == quote => {
                    let end = self.offset;
                    self.offset += 1;
                    return Ok(&self.source[start..end]);
                }
                Some(b'\\' | b'\n' | b'\r' | b'\x0c' | 0) | None => return Err(self.invalid()),
                Some(_) => self.offset += 1,
            }
        }
    }

    fn name(&mut self) -> Result<&'s str, HtmlError> {
        let start = self.offset;
        if self.peek() == Some(b'-') {
            self.offset += 1;
        }
        if !self.peek().is_some_and(name_start) {
            return Err(self.invalid());
        }
        self.offset += 1;
        while self
            .peek()
            .is_some_and(|byte| name_start(byte) || byte.is_ascii_digit())
        {
            self.offset += 1;
        }
        Ok(&self.source[start..self.offset])
    }

    fn space(&mut self) -> bool {
        let start = self.offset;
        while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.offset += 1;
        }
        self.offset != start
    }

    fn peek(&self) -> Option<u8> {
        self.source.as_bytes().get(self.offset).copied()
    }

    fn invalid(&self) -> HtmlError {
        HtmlError::InvalidSelector {
            offset: self.offset,
        }
    }
}

fn name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'_')
}
