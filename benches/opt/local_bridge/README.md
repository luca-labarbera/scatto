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

## First baseline — 2026-12-13

Both runs used source `8b1a5da`, the debug Scatto runtime built with Rust
1.97.1, Go 1.26.1, and an Apple M4 Pro. Linux x86_64 ran in OrbStack with
networking disabled. Each platform ran one first observation, two warmup
batches and eight measured batches per case. Each batch did three bridge
calls and 1,500 checked codec iterations. The deadline was 30 seconds for
each call. Earlier exploratory runs hit deadlines at 2 or 5 seconds. The
recorded batches completed without errors.

| Metric | macOS arm64 median / p95 | Linux x86_64 emulated median / p95 |
| --- | ---: | ---: |
| Scatto executable launch | 3.84 / 40.65 ms | 17.24 / 17.91 ms |
| Go executable launch | 3.76 / 20.08 ms | 17.76 / 18.97 ms |
| Scatto payload codec with verification | 81 / 106 µs | 166 / 171 µs |
| Go payload codec with verification | 12 / 21 µs | 42 / 46 µs |
| Scatto → Go call | 913 / 1,720 ms | 215 / 251 ms |
| Go → Scatto call | 581 / 1,520 ms | 261 / 1,150 ms |

Raw samples with artifact hashes, sizes and load averages are available
for [macOS](../../raw/local-bridge-macos-arm64-2026-12-13.json) and
[Linux](../../raw/local-bridge-linux-x86_64-2026-12-13.json). The runs
partially overlapped on a busy Mac. The native run started with a one-minute
load average of 14.7. Eight samples make the nearest-rank p95 the slowest
batch, so the tail values are descriptive. A quiet-host release build and
native Linux hardware are still needed for a release baseline. The large
round-trip times include per-call staging, I/O and process lifecycle work.
