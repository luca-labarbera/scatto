# Formatter prototype

The existing Rust parser checks syntax and exports packed relative token
descriptors against the CRLF-normalized source. Each descriptor keeps a token's
width, the size and layout of the preceding gap, its category and the length of
its trimmable suffix. The Scatto program carries the formatter state across
length-prefixed JSON frames and emits bounded batches of byte-range edits.
The Rust helper's `--apply` mode reads those edits a line at a time. The parity
tests compare the output with `scatto fmt`, including a second pass for
idempotence.

From the repository root, using Scatto 0.3.0:

```sh
./scripts/cargo build --locked -p scatto-build --example fmt_tokens
python3 tools/scatto-formatter/test_parity.py
```

Set `SCATTO_BIN` to an absolute compiler path to override `scatto` on your PATH.
Input follows the source loader's 16 MiB file limit and the parser's syntax
limits. Token frames hold at most 512 tokens and 64 KiB each. Edit batches hold
at most 64 edits. The apply helper checks order, UTF-8 boundaries and ranges,
allows removal of whitespace only, and caps formatted output at 64 MiB.
Consume its output only after successful exit, which requires the edit
stream's completion marker. The production formatter uses its in-process
Rust implementation.
