# P1 async frame activation: full B0/B1 A/B

Recorded 2026-11-28 on the reference host. This compares the compiler at
`fe4ee75` (ABI `0.13.0`, no full-frame payload) with the working-tree compiler
that activates ABI `0.14.0` full-frame emission. It is not a release claim and
not a multicore speedup result.

Environment:

| Field | Value |
|---|---|
| Host | macOS 27.3, Apple M4 Pro, 24 GiB |
| Power | AC |
| Target | `aarch64-apple-darwin` |
| Rust | 1.97.1 (`8bab26f4f`, 2026-07-14) |
| Linker | Apple clang 21.0.0 through system `cc` |
| Profile | full: 3 warmups, 20 samples per case |
| Repetitions | two A/B pairs, baseline and candidate order reversed |
| Combined samples | 40 per case per compiler |

Binary under test:

| Role | ABI | SHA-256 |
|---|---|---|
| Prior (`fe4ee75`) | `0.13.0` | `046fcca7b9994716329d49ae46ed2a5b57bab3e12c4713dde170c27ca252222d` |
| Current (`d380c9c`) | `0.14.0` | `d064326bcdd9c0db70bc291799cd9ae62b7a5b6d7e2039c81d3ccd6cda55374e` |

The `revision` field inside each JSON file records the git checkout the
benchmark harness was built from, not the compiler under test. Round 1 ran from
a pre-commit tree and therefore labels both sides `fe4ee75-dirty`; round 2 ran
after `d380c9c` and labels both sides `d380c9c-dirty`. The compiler identity in
both rounds is the ABI and hash pair above.

Both binaries were run against identical generated workloads. The combined
statistics pool the two full runs per compiler and use nearest-rank p95.

Round 1 (committed with `d380c9c`):

| Case | Prior median | Current median | Delta | Current p95 |
|---|---:|---:|---:|---:|
| W0 check | 7.640021 ms | 7.586792 ms | -0.70% | 7.825083 ms |
| W0 native run | 7.507146 ms | 7.607208 ms | +1.33% | 7.829625 ms |
| W1 10k check | 25.900501 ms | 26.788646 ms | +3.43% | 29.550917 ms |
| W1 10k cold build | 100.100729 ms | 100.695854 ms | +0.59% | 104.267875 ms |

Round 2 (independent confirmation after the commit):

| Case | Prior median | Current median | Delta | Current p95 |
|---|---:|---:|---:|---:|
| W0 check | 7.528583 ms | 7.540542 ms | +0.16% | 7.774625 ms |
| W0 native run | 7.703979 ms | 7.709459 ms | +0.07% | 7.815292 ms |
| W1 10k check | 26.083021 ms | 23.273291 ms | -10.77% | 28.361458 ms |
| W1 10k cold build | 97.768479 ms | 100.149271 ms | +2.44% | 108.176750 ms |

All combined medians remain within the provisional 10% single-worker
regression gate. Individual full-run deltas ranged from -13.28% to +6.41% in
the first order and from +0.57% to +5.78% in the reversed order; the pooled
medians are reported because the host showed order-sensitive small-case
variance.

Interpretation limits:

- The cold-build case, which is the compile-speed metric, stays within +2.5% in
  both rounds.
- The check case swings from +3.43% to -10.77% between rounds. Both values
  satisfy the one-sided regression gate, but a 14-point swing means this case
  is dominated by host and order noise and must not drive fine-grained
  decisions. Future regressions should be judged on the build case plus more
  repetitions.
- These numbers cover frame allocation and zeroing only. They do not measure
  resumable dispatch, parking or multicore scaling.

Raw evidence:

- `p1-frame-activation-prior-full.json`
- `p1-frame-activation-full.json`
- `p1-frame-activation-full-repeat.json`
- `p1-frame-activation-prior-full-repeat.json`
- `p1-frame-activation-prior-full-r2.json`
- `p1-frame-activation-full-r2.json`
- `p1-frame-activation-full-repeat-r2.json`
- `p1-frame-activation-prior-full-repeat-r2.json`
