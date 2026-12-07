# ADR 0174: HTTP Content-Type charset decoding

Status: implemented under D210 as an additive X3.14 library operation.

## Context

ADR 0143 decodes bytes with a known label. The HTTP client already exposes
all values of a named response header and consumes the affine response when
reading its body. A separate pure function can take the copied header values
and bytes, including values saved from a response stream.

## Decision

```text
std.text.decode_http(input: Bytes, content_types: Array<String>) -> Result<String, CharsetError>
```

Pass `http.response_header_values(response, "content-type")` before consuming
the response with `await http.body_bytes(response, max_bytes)`.

- An empty array or a valid field without a charset uses UTF-8 by default.
  Exactly one field can supply a charset.
- Parse the media type and its parameters using
  [RFC 9110 sections 5.6.4, 5.6.6 and 8.3](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.3).
  Parameter names and charset labels are ASCII case insensitive. Quoted values
  and quoted pairs are supported. Other parameters are syntactically checked
  and ignored for decoding.
- A malformed field, a combined list, a repeated field, a repeated charset
  parameter (even if equal), or a charset value outside the token grammar
  yields `InvalidSequence`.
- With valid metadata, supported BOMs take precedence, as in ADR 0143. A
  well-formed unsupported label with no BOM yields `UnknownEncoding`.
  Malformed input bytes yield `InvalidSequence`.
- Bound the single field to 4,096 bytes and cap both input and decoded output
  at 16 MiB. Exceeding a size bound yields `Limit`. Oversized input is checked
  before parsing the field.

## Alternatives and consequences

An implicit decoder in `http.body_text` would change the existing UTF-8
contract and tie charset conversion to a live response. Picking one
declaration from multiple values depends on ordering and can make clients
interpret the same body differently. The explicit function accepts the full
header-value snapshot and keeps the original body and label-based APIs.
HTML meta charset discovery is a separate X3.14 task.

## Integration, migration and verification

Runtime ABI 0.55.0 adds `scatto_rt_text_decode_http(Bytes*, Array<String>*, out)`.
The generated caller roots both managed arguments and supplies the existing
16-byte String result slot. There are no adapter changes or dependencies.
Record the entry in both the ABI and P7 symbol inventories.

Run parser/decoder tests for quoted parameters, invalid or ambiguous fields,
BOM and size limits. Check type and arity diagnostics with source spans and run
the native loopback HTTPS fixture under GC stress on macOS and Linux x86_64.
See the [library reference](../docs/17-library-api.md) and
[runtime ABI](../docs/04-runtime-abi.md).
