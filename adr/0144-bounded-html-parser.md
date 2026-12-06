# ADR 0144: Bounded HTML parsing and extraction

Status: accepted for the X3.15 parser and selector core under D182.

## Context and decision

The crawler needs to extract article links and text from already decoded web
pages, including pages with omitted tags and HTML character references. The
first slice adds the internal Rust crate `scatto-html`. It uses
[html5ever](https://docs.rs/crate/html5ever/0.40.1) for HTML tokenization and
tree construction and the [scraper tree sink](https://docs.rs/crate/scraper/0.29.0)
for owning the DOM. An element handle borrows its document and cannot outlive
it. A subsequent slice will give this core a managed Scatto boundary.

The parser accepts a UTF-8 string and recovers malformed markup using the tree
builder's HTML rules. The document is inert. Script text remains text, no
script executes, and parsing does not fetch resources. Character decoding
belongs to X3.14. The parser accepts up to 1 MiB of input and checks the actual
arena size after each token, stopping before processing another token if the
arena exceeds 16,384 nodes. One repair token can allocate several nodes.
The finished DOM may have at most 128 edges from its root to any node.

## Selector and extraction contract

A selector has up to eight compounds, with at most eight terms in each
compound and a total length of 512 UTF-8 bytes. The implemented grammar is:

```text
selector = compound { (whitespace | child-combinator) compound }
compound = [ tag | "*" ] { "#" name | "." name | "[" name [ "=" value ] "]" }
child-combinator = [ whitespace ] ">" [ whitespace ]
value = name | single-quoted-string | double-quoted-string
```

At least one term is required in each compound. Names are ASCII identifiers
without CSS escapes. Quoted attribute values allow UTF-8, excluding escapes,
newlines and NUL. ASCII whitespace is allowed inside attribute brackets.
Unsupported syntax, including selector groups, sibling combinators,
namespaces, pseudo-classes and other attribute operators, returns an error
with the first rejected byte offset.

Matching applies to HTML elements in document order. Tag and attribute names
are ASCII case insensitive. IDs, class tokens and attribute values match
exactly. A missing attribute is distinct from an empty attribute. Results
exclude inert template contents. The engine tracks which selector prefixes
matched the parent or an ancestor, so it avoids combinator backtracking.
Selection returns at most 1,024 elements and errors if there are more.
Text extraction concatenates descendant text exactly as stored by the
parser, excluding template contents. It does not insert separators or apply
layout rules. A text result above 64 KiB returns an error.

## Alternatives and consequences

A tokenizer alone would not reconstruct omitted nodes such as table bodies
or apply standard HTML error recovery. An unrestricted CSS surface would
require additional semantics and work limits. The documented subset supports
the article and link queries in the local fixture. No Scatto syntax, runtime
ABI or published package changes in this slice.

## Verification and migration

The regression fixture is a synthetic agency listing. It covers omitted tags,
entities, nested text, raw script text and inert templates without depending on
a live site. Additional regressions cover selector byte offsets, child versus
descendant relations and every declared size limit. An actual saved agency
page and a native `.sctt` fixture belong to the remaining X3.15 integration.
There is no API migration for Scatto programs.
