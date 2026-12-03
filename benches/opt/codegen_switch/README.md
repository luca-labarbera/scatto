# Internal codegen switch A/B

`run.py` compares two Release builds of the same Scatto project while changing
exactly one internal optimization switch. It fixes the other current optimizer
switches, uses separate `SCATTO_HOME` roots, validates output for every warmup
and timed run, alternates variant order, and records executable/compiler hashes,
raw paired timings, bootstrap intervals, peak RSS and retired instructions.
Process startup is included in wall time.

Build the Release compiler/runtime on the SSD before running:

```sh
./scripts/cargo build --locked --offline --release -p scatto-cli -p scatto-runtime
```

## Direct short-circuit branches

```sh
python3 benches/opt/codegen_switch/run.py \
  --project benches/opt/codegen_switch/scatto/digit89 \
  --source benches/opt/codegen_switch/scatto/digit89/src/main.sctt \
  --name digit89_short_circuit_condition \
  --switch SCATTO_OPT_CONDITION \
  --expected-stdout $'856929\n' \
  --off-commit "$(git rev-parse HEAD)" \
  --on-commit "$(git rev-parse HEAD)" \
  --output benches/raw/condition-branch-digit89-paired-ab.json
```

## Scalar-local SSA

```sh
python3 benches/opt/codegen_switch/run.py \
  --project benches/opt/realistic/scatto/stats_workload \
  --source benches/opt/realistic/scatto/stats_workload/src/main.sctt \
  --name stats_workload_scalar_local_ssa \
  --switch SCATTO_OPT_LOCAL_SSA \
  --expected-stdout $'124866028\n83788\n24993\n' \
  --off-commit "$(git rev-parse HEAD)" \
  --on-commit "$(git rev-parse HEAD)" \
  --output benches/raw/local-ssa-stats-workload-paired-ab.json
```

## O5 bounded loop range proofs

The dedicated arithmetic workload has five proof-eligible operations and one
checksum accumulation per guarded loop iteration. The runner compares Release
builds of the same compiler and fixes every other optimizer switch.

```sh
python3 benches/opt/codegen_switch/run.py \
  --scatto target/release/scatto \
  --project benches/opt/codegen_switch/scatto/o5_range \
  --source benches/opt/codegen_switch/scatto/o5_range/src/main.sctt \
  --name guarded_integer_arithmetic_o5_range \
  --switch SCATTO_OPT_RANGE \
  --expected-stdout $'1000009000000\n' \
  --off-commit 0eba74f \
  --on-commit 0eba74f \
  --rounds 21 --executions 3 --warmups 3 --resource-samples 5 \
  --output benches/raw/o5-range-guarded-arithmetic-paired-ab-2026-12-03.json
```

On macOS arm64, the dedicated loop measured 3.897 ms with proofs disabled and
3.182 ms enabled. The median paired speedup was 1.238x with a 95% bootstrap
interval of [1.188, 1.307]. The median of five retired-instruction samples fell
from 45.23M to 28.18M. Exact output matched in every sample.

Three existing workloads gave smaller or inconclusive time results. The
paired speedups and 95% intervals were 1.020x [0.995, 1.056] for
`stats_workload`, 0.996x [0.986, 1.015] for `sort_workload`, and 1.091x
[0.985, 1.160] for `map_events`. All four reports retain the paired samples,
compiler and executable hashes, host details, RSS, and instruction counters in
`benches/raw/o5-range-*-paired-ab-2026-12-03.json`. Process startup is included
in the timing. These measurements describe the listed workloads on this host.

The recorded 2026-12-02 results and exact commands are summarized in
`../../../STATUS.md`; the raw files include their 21 paired rounds and measured host.
These are per-workload results, not general Scatto speed claims.

Recorded on macOS 27.3 arm64 (Apple M4 Pro): direct condition branches improve
Digit Squares by 5.1% (95% interval [1.045, 1.053]) with 16.0M fewer retired
instructions; scalar-local SSA improves the paired `stats_workload` median by
1.6% (95% interval [1.004, 1.074]) with 1.9M fewer retired instructions.
Exact stdout matched for every timed run.
