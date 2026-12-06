# ADR 0145: Managed HTML documents and nodes

Status: accepted for X3.15 by the owner's direction to integrate `std.html`.
This extends D182 and adds runtime ABI 0.43.0.

## Context and decision

Scatto programs need to parse already decoded HTML, run several selectors on
the same document, and keep selected nodes across scopes. The library exposes
four pure functions from `std.html`:

```text
parse(String) -> Result<HtmlDocument, HtmlError>
select(HtmlDocument, String) -> Result<Array<HtmlNode>, HtmlError>
text(HtmlNode) -> Result<String, HtmlError>
attribute(HtmlNode, String) -> Option<String>
```

`HtmlDocument` and `HtmlNode` are opaque managed values. Parsing builds the
bounded HTML5 DOM once and packs it into an immutable managed snapshot.
Each selected node retains its document and identifies an element in the
snapshot. The collector traces that reference. A node remains usable after
the original document binding goes out of scope. The interface exposes no
native pointer, mutable DOM, or borrowed text. An existing empty attribute
returns `Some("")`, while an absent one returns `None`.

The limits and matching semantics in ADR 0144 apply. A representation that
exceeds the additional 4 MiB snapshot cap returns `HtmlError.SnapshotLimit`.
`HtmlError` also has `InputLimit`, `NodeLimit`, `DepthLimit`, `SelectorLimit`,
`InvalidSelector(Int)`, `MatchLimit` and `TextLimit`. The selector error
payload is a zero-based UTF-8 byte offset.

## Alternatives and consequences

An external Rust DOM retained by a pointer would require finalization and
accounting for off-heap memory. Retaining source text and parsing on every
lookup would multiply work and lose stable node identity. The managed
snapshot uses the existing collector and supports repeated selections without
reparsing. Building it temporarily needs both the parser tree and the packed
snapshot. Text and attribute reads return fresh managed strings.

## Verification and migration

The native fixture checks HTML recovery, two selected nodes surviving
collection after leaving the parsing scope, document order, exact attributes,
absent versus empty attributes, and the typed selector error. The
`html-extract` example reads a real saved page through `std.fs` and
`std.text`. Consumers need a compiler and runtime with matching ABI 0.43.0.

Impacted references are the standard library, library API, runtime ABI,
roadmap and the runtime and P7 symbol inventories.
