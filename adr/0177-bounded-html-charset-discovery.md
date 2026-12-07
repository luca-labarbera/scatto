# ADR 0177: Bounded HTML charset discovery

Status: implemented under D213 as an additive X3.14 library operation.

## Context

Some HTML responses omit the charset parameter from Content-Type and declare
it in the document head. A caller that reads response bytes needs that
declaration before passing a decoded String to `std.html.parse`.

## Decision

```text
std.text.decode_html(input: Bytes, content_types: Array<String>) -> Result<String, CharsetError>
```

- Validate the header snapshot as in ADR 0174. With valid metadata, precedence
  is a supported BOM, a transport charset, then the first usable declaration
  found in the initial HTML head. Use strict UTF-8 if no declaration applies.
- Scan at most the first 1,024 original bytes. Mask non-ASCII bytes for
  discovery and reuse Scatto's inert HTML parser. Inspect only direct HTML
  head metadata. Comments, script and title text, templates and body nodes
  do not contribute declarations.
- Accept `<meta charset=...>` and the legacy
  `<meta http-equiv="content-type" content="text/html; charset=...">` form.
  Ignore empty or malformed meta values. An unsupported label in a
  syntactically valid declaration returns `UnknownEncoding`.
- Use the ADR 0143 encodings. The HTML operation also maps `iso-8859-1`,
  `latin1`, `ascii` and `us-ascii` to Windows-1252 in transport and meta
  declarations. A UTF-16 label from a meta element selects UTF-8. A BOM or
  supported transport label may still select UTF-16.
- Preserve the 4,096-byte header limit, 16 MiB byte and decoded-text limits,
  `InvalidSequence` for malformed encoding, and the absence of replacement
  characters in the result.

The bounded window and precedence follow the relevant parts of the
[HTML encoding sniffing section](https://html.spec.whatwg.org/multipage/parsing.html#determining-the-character-encoding)
and label handling uses the [WHATWG label table](https://encoding.spec.whatwg.org/#names-and-labels).
The Scatto profile uses the parsed head, the documented label subset and
strict UTF-8 fallback. It has no XML or statistical heuristics, locale default
or reparse after the prescan.

## Alternatives and consequences

Searching for literal `<meta` byte sequences lets comments and raw-text
content impersonate declarations. Reusing the bounded parser handles
these elements together with attribute quoting and HTML recovery. A separate
entry point keeps the existing behavior for generic HTTP/text callers.

## Integration, migration and verification

ABI 0.56.0 adds `scatto_rt_text_decode_html(Bytes*, Array<String>*, out)` with
the same rooted operands and String result slot as `scatto_rt_text_decode_http`.
No new dependency, permission or adapter is required.

Verify precedence, legacy metadata, the byte boundary, inert decoys, charset
errors and exact source diagnostic spans. Run a loopback HTTPS fixture
through Scatto decode, HTML parse, selector and text extraction under GC
stress in both native code generation profiles.
