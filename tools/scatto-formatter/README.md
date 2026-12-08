# Formatter prototype

The existing Rust parser checks syntax and exports compact token descriptors
against the CRLF-normalized source. The snapshot contains byte ranges, token
categories and whitespace metadata. The Scatto program turns the descriptors
into batches of byte-range edits for spacing, indentation, blank lines and the
final newline. Batching bounds copying while appending to immutable arrays.
The test driver applies the edits to the original source bytes and
compares the result with `scatto fmt`, including a second pass for idempotence.

From the repository root, using Scatto 0.3.0:

```sh
./scripts/cargo build --locked -p scatto-build --example fmt_tokens
python3 tools/scatto-formatter/test_parity.py
```

Set `SCATTO_BIN` to an absolute compiler path to override `scatto` on your PATH.
The experiment accepts normalized sources and JSON snapshots up to 4 MiB.
The test driver checks edit boundaries, preserves token bytes, and caps
formatted output at 64 MiB. The production formatter still uses the in-process
Rust implementation.
