# Managed `Array.push` A/B benchmark

This workload appends 4,096 `String` values to a fresh local array through one
loop site. It checks the final array length and reads the last managed string.
The paired runner checks exact stdout (`4096\n7\n`) before and during timing.

Build isolated Release binaries from the same compiler commit. Keep the two
`SCATTO_HOME` directories separate so compiler artifacts cannot cross the A/B
boundary:

```sh
ROOT="$PWD"
WORK="$ROOT/benches/opt/array_push_managed"
SCATTO="$ROOT/target/release/scatto"
mkdir -p "$WORK/.build/off" "$WORK/.build/on"

(cd "$WORK" && SCATTO_HOME="$WORK/.build/home-off" \
  SCATTO_OPT_ARRAY_UNIQUE=0 SCATTO_OPT_INLINE=1 SCATTO_OPT_MAP_UNIQUE=1 \
  SCATTO_OPT_RANGE=1 SCATTO_OPT_TRUSTED_ACCESS=1 \
  SCATTO_OPT_TRUSTED_MAP_ACCESS=0 SCATTO_OPT_LOCAL_SSA=1 \
  SCATTO_OPT_CONDITION=1 "$SCATTO" build --release)
cp "$WORK/dist/program" "$WORK/.build/off/program"
(cd "$WORK" && SCATTO_HOME="$WORK/.build/home-on" \
  SCATTO_OPT_ARRAY_UNIQUE=1 SCATTO_OPT_INLINE=1 SCATTO_OPT_MAP_UNIQUE=1 \
  SCATTO_OPT_RANGE=1 SCATTO_OPT_TRUSTED_ACCESS=1 \
  SCATTO_OPT_TRUSTED_MAP_ACCESS=0 SCATTO_OPT_LOCAL_SSA=1 \
  SCATTO_OPT_CONDITION=1 "$SCATTO" build --release)
cp "$WORK/dist/program" "$WORK/.build/on/program"

python3 "$ROOT/benches/opt/array_push/run.py" \
  --off "$WORK/.build/off/program" \
  --on "$WORK/.build/on/program" \
  --compiler "$SCATTO" \
  --off-commit "$(git rev-parse HEAD)" \
  --on-commit "$(git rev-parse HEAD)" \
  --off-switch 'SCATTO_OPT_ARRAY_UNIQUE=0; others at defaults' \
  --on-switch 'SCATTO_OPT_ARRAY_UNIQUE=1; others at defaults' \
  --source "$WORK/src/main.sctt" \
  --workload-name managed_string_push_loop_4096 \
  --pushes 4096 \
  --expected-stdout $'4096\n7\n' \
  --output "$ROOT/benches/raw/array-push-managed-paired-ab-2026-12-02.json"
```

The binary hashes and raw paired process times are provenance for this
workload only. No cross-language or general Array speed claim is inferred.

## Recorded result

On macOS 27.3 arm64 (Apple M4 Pro), the working-tree compiler measured 8.482
ms for immutable push and 3.183 ms for the proof-gated managed-element path
over 21 paired rounds, with 3 warmups and process startup included. The paired
median speedup was 2.743x (95% bootstrap interval [2.497, 2.769]). Retired
instructions fell from 84.6M to 22.4M and peak RSS from 36.4 MiB to 2.3 MiB.
Exact outputs matched in every sample. The raw report is
[`benches/raw/array-push-managed-paired-ab-2026-12-02.json`](../../raw/array-push-managed-paired-ab-2026-12-02.json).
