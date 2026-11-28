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

Both binaries were run against identical generated workloads. The combined
statistics pool the two full runs per compiler and use nearest-rank p95.

| Case | Prior median | Current median | Delta | Current p95 |
|---|---:|---:|---:|---:|
| W0 check | 7.640021 ms | 7.586792 ms | -0.70% | 7.825083 ms |
| W0 native run | 7.507146 ms | 7.607208 ms | +1.33% | 7.829625 ms |
| W1 10k check | 25.900501 ms | 26.788646 ms | +3.43% | 29.550917 ms |
| W1 10k cold build | 100.100729 ms | 100.695854 ms | +0.59% | 104.267875 ms |

All combined medians remain within the provisional 10% single-worker
regression gate. Individual full-run deltas ranged from -13.28% to +6.41% in
the first order and from +0.57% to +5.78% in the reversed order; the pooled
medians are reported because the host showed order-sensitive small-case
variance.

Raw evidence:

- `p1-frame-activation-prior-full.json`
- `p1-frame-activation-full.json`
- `p1-frame-activation-full-repeat.json`
- `p1-frame-activation-prior-full-repeat.json`
