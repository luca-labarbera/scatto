# Scatto formatter

The packaged CLI chooses the native Scatto renderer for projects with at
least 512 KiB of normalized source across `src/` and `tests/`. Smaller
projects use the built-in Rust formatter to avoid process startup.

```sh
scatto fmt --check
scatto fmt --engine scatto
scatto fmt --engine rust --check
```

The CLI starts one renderer per project and uses the same source snapshots,
diagnostics, file permissions and atomic replacement code for both engines.
It waits for all edit batches, the project terminator and a successful exit
before writing. If a file exceeds the 64 MiB edit output limit, the CLI
discards the plan and replays the original snapshots through Rust.
The 16 MiB source loader limit still applies on subsequent invocations.

For a source build, place the renderer beside the CLI.

```sh
./scripts/cargo build --locked --release -p scatto-cli -p scatto-runtime
(cd tools/scatto-formatter && ../../target/release/scatto build --release --locked --offline)
cp tools/scatto-formatter/dist/program target/release/scatto-fmt
```

The default uses Rust when the renderer is absent. Explicit Scatto selection
requires a regular `scatto-fmt` executable beside the running CLI.

## Standalone transport and tests

The Rust parser checks syntax and exports packed relative token
descriptors against the CRLF-normalized source. Each descriptor keeps a token's
width, the size and layout of the preceding gap, its category and the length of
its trimmable suffix. The token path runs the same grammar checks without
building a syntax tree. The exporter can group four short tokens in one
number, with the first token in the low bits. Other compact tokens use one
number each. If a token requires wide fields, the exporter expands the
compact prefix in place and writes two numbers per token.

The Scatto program checks the decoded count and ranges, carries layout state
across length-prefixed JSON frames, and groups up to five short relative edits
in one word. It can also encode a bounded run of identical edits in one word.
Larger edits keep their full ranges and whitespace counts.
The Rust helper's `--apply` mode decodes those edits a line at a time. The parity
tests compare the output with `scatto fmt`, including a second pass for
idempotence.

From the repository root, using Scatto 0.3.0:

```sh
./scripts/cargo build --locked -p scatto-cli -p scatto-runtime
./scripts/cargo build --locked -p scatto-build --example fmt_tokens
SCATTO_BIN="$PWD/target/debug/scatto" python3 -B tools/scatto-formatter/test_parity.py
python3 -B tools/scatto-formatter/test_project.py
```

For an optimized run, build both stages in release and invoke the pipe driver
from the repository root:

```sh
./scripts/cargo build --locked --release -p scatto-build --example fmt_tokens
(cd tools/scatto-formatter && scatto build --release)
python3 -B tools/scatto-formatter/run_pipeline.py /path/to/source.sctt
```

One Rust worker reads the source once and uses the same immutable text for
export and apply. Those stages overlap the Scatto renderer through a private
FIFO and a pipe. The driver publishes only after both processes succeed.
The driver buffers at most 4 MiB of staged output in memory, then spills to
disk. Sources up to 2 MiB use this buffer. Between 2 and 4 MiB the worker
buffers the result only when it matches the original bytes. Changed results
in that range and all larger sources stage directly on disk.

Set `SCATTO_BIN` to an absolute compiler path to override `scatto` on your PATH.
The helper location follows Cargo's `CARGO_TARGET_DIR` when set.
Input follows the source loader's 16 MiB file limit and the parser's syntax
limits. Token frames hold at most 1,536 tokens and 64 KiB each. The renderer
accumulates 16 edit words in a tuple before appending it to an immutable
array. Each output line holds at most 16 such batches. Unused leading slots
are zero-length edits, and each wide range stays with its layout word.
The apply helper checks UTF-8 boundaries and ranges in order for every
edit, including each member of a repeated run. It allows removal of
whitespace only and caps formatted output at 64 MiB. Consume its output
only after successful exit, which requires the edit stream's completion
marker. The CLI starts exporting tokens as the renderer launches. The
renderer emits `ready` after opening the FIFO, then reads the file count and
each document. A document terminator of one marks a source ending in LF and
lets the renderer omit an edit when that LF is already in the right place.
A terminator of zero carries no information about the last byte. The CLI
can use the original snapshot when a document's plan contains only its
completion marker and newline normalization left the bytes intact. The
renderer emits `done` after the last document.

## Reproducing the comparison

Build both release pairs as above using the same compiler and runtime.
Save each pair of binaries in a separate directory. From the repository
root, supply the baseline Git revision and both pairs to the benchmark.

```sh
python3 -B tools/scatto-formatter/benchmark.py --base-revision 409ba93 \
  --base before/fmt_tokens before/program --updated after/fmt_tokens after/program
```

The runner uses `scatto fmt` on PATH as the reference and checks every
output byte for byte. It writes JSON to stdout. Elapsed and CPU samples
include the workers and the already-loaded launcher. The separate peak RSS
samples use `/usr/bin/time` on macOS or GNU time on Linux. The revision
selects the formatter source used for the mixed workload.
