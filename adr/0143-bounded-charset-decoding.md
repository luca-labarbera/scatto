# ADR 0143: Bounded charset decoding

Status: accepted for X3.14 under D181, as part of the owner's direction to
continue implementation. This first slice covers UTF-8, Windows-1252 and UTF-16.

## Context and decision

Web inputs arrive as bytes. Scatto's existing `std.text.from_utf8` checks UTF-8
without BOM handling or charset selection. Add a pure operation:

```text
std.text.decode(input: Bytes, charset: String) -> Result<String, CharsetError>
```

- A leading UTF-8, UTF-16LE or UTF-16BE BOM selects the decoder and is removed.
  It takes precedence over the supplied label.
- Without a BOM, the label is ASCII case insensitive and surrounding ASCII
  whitespace is ignored. The accepted labels are an empty string, `utf-8`,
  `utf8`, `windows-1252`, `cp1252`, `utf-16`, `utf-16le` and `utf-16be`.
  Empty selects UTF-8. `utf-16` selects little endian.
- Windows-1252 uses the [WHATWG index](https://encoding.spec.whatwg.org/index-windows-1252.txt),
  including its C1 control mappings.
  UTF-8 and UTF-16 reject malformed sequences, including lone surrogates and
  odd byte counts in UTF-16. Decoding never substitutes replacement characters.
- `CharsetError` is a closed enum with `UnknownEncoding`, `InvalidSequence`
  and `Limit`. The input and UTF-8 output are each limited to 16 MiB. An input
  above the cap yields `Limit` before charset selection.
- The caller supplies the label. HTTP header parsing and HTML charset sniffing
  are separate from this decoder.

## Alternatives and consequences

Keep the existing `TextError` enum intact so existing exhaustive matches remain
valid. The charset set is explicit to avoid heuristics and platform differences.
Use Rust's UTF validators and the published Windows-1252 index. Other encodings
can be added by extending the supported label set under a later decision.

## Integration, migration and verification

ABI 0.42.0 adds `scatto_rt_text_decode(Bytes*, String*, output)` after D180.
The decoder uses the existing managed String result layout and adds no adapter
dependency. Existing `from_utf8` behavior and source signatures are unchanged.
The source API is listed in the stdlib and library reference, and the symbol
is in the runtime and P7 inventories.

Verify the ABI and bounded decoder, including BOM precedence, unknown label,
malformed UTF-8 and UTF-16, and Windows-1252. Verify a native `.sctt` caller,
including decoded output and typed errors under GC stress.
