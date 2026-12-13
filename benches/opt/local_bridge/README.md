# X3.3 local bridge measurements

The harness builds all four bindings from the [compound conformance IDL](../../../crates/scatto-cli/tests/fixtures/bridge-compound/bridge.idl.json).
Each caller sends the same checked echo payload with a string-keyed map,
an array containing a nested record and a null, a tagged enum with a
record payload, UTF-8 text, exact I32 and I64, and empty collections. Each
round trip checks the entire typed reply. Both profiles use approved native
binaries, production bridge limits and a finite deadline. Go uses only local
standard-library packages, with module downloads disabled. The build steps
are outside the measured batches.

- **Startup** measures wall time to launch a separate `ready` executable,
  read its stdout and observe its exit. It provides context for process
  startup on each target.
- **Codec** measures in-process encode, decode and verification of one
  payload. Scatto uses pure ServiceContract codecs. Go uses the generated
  typed codec and `encoding/json`. The isolated batches leave out transport
  envelopes, staging and process startup.
- **Round trip** measures generated client invocation through reply
  validation. Each call starts a worker and uses the full transport for its
  direction. The Scatto caller reports its inner runtime interval while
  running through `scatto run --allow process`. The raw `wall_ns` for the
  Scatto batch additionally includes launcher and cache overhead.

First observations are retained separately. The runner rotates the order
between batches, warms each case, and reports the median and nearest-rank
p95 over the remaining batches. Scatto's monotonic timer is in milliseconds,
so the measurement averages multiple operations. Each native profile has a
distinct transport and executable. Use the samples as a baseline for each
profile. The runner records binary sizes and hashes. Process-tree RSS is
unmeasured and recorded as `null`.

## Reproduce

Use Python 3.11 or newer, Go 1.26, and matching Scatto and native runtime
artifacts. Run from the repository root with a scratch directory on the SSD.

```sh
./scripts/cargo build --locked --offline -p scatto-cli -p scatto-runtime
mkdir -p target/tmp
python3 benches/opt/local_bridge/run.py \
  --scatto target/debug/scatto --runtime target/debug/libscatto_runtime.a \
  --runtime-profile debug --scratch target/tmp --revision "$(git rev-parse HEAD)" \
  --cpu 'Apple M4 Pro' --target-context native --output target/tmp/bridge.json
```
