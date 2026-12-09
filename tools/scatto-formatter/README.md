# Formatter prototype

The Rust parser checks syntax and exports packed relative token
descriptors against the CRLF-normalized source. Each descriptor keeps a token's
width, the size and layout of the preceding gap, its category and the length of
its trimmable suffix. The token path runs the same grammar checks without
building a syntax tree. The exporter can group three short tokens in one
number. Other compact tokens use one number each. Frames with wide fields use
two numbers per token. The Scatto program checks the decoded count and ranges,
carries layout state across length-prefixed JSON frames, and groups up to four
short relative edits in one number. Larger edits keep their full ranges and
whitespace counts.
The Rust helper's `--apply` mode decodes those edits a line at a time. The parity
tests compare the output with `scatto fmt`, including a second pass for
idempotence.

From the repository root, using Scatto 0.3.0:

```sh
./scripts/cargo build --locked -p scatto-build --example fmt_tokens
python3 -B tools/scatto-formatter/test_parity.py
```

For an optimized run, build both stages in release and invoke the pipe driver
from the repository root:

```sh
./scripts/cargo build --locked --release -p scatto-build --example fmt_tokens
(cd tools/scatto-formatter && scatto build --release)
python3 -B tools/scatto-formatter/run_pipeline.py /path/to/source.sctt
```

The driver gives export and apply the same private source snapshot. It overlaps
the stages with a private FIFO and a pipe, and copies the staged result to
stdout only after all three processes succeed.
For sources up to 2 MiB, the driver buffers staged output in memory and spills
to disk above 4 MiB. Larger sources stage directly on disk.

Set `SCATTO_BIN` to an absolute compiler path to override `scatto` on your PATH.
The helper location follows Cargo's `CARGO_TARGET_DIR` when set.
Input follows the source loader's 16 MiB file limit and the parser's syntax
limits. Token frames hold at most 1,024 tokens and 64 KiB each. Edit batches
flush at 32 encoded words. The apply helper checks each edit's UTF-8 boundaries
and range in order, allows removal of whitespace only, and caps formatted
output at 64 MiB.
Consume its output only after successful exit, which requires the edit
stream's completion marker. The production formatter uses its in-process
Rust implementation.
