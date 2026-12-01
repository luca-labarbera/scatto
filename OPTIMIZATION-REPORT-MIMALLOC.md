# Mimalloc compiler allocator: historical evidence

Status: ported into this worktree; benchmark evidence below is historical and
has **not** been remeasured on current `main` (`519a5d2`). Treat it as a reason
to retain the optimization for review, not as a current-main performance claim.

## Provenance and method

The source is the `opt/backend` branch. The allocator implementation was
introduced by `7d44f6799c46f98df491eae63f928e046e0498c9` on 2026-11-29; the
benchmark report was later recorded in that branch. Raw reports identify the
baseline checkout as `e317178e7d523758a7f38ddb58e33f3466413342-dirty`. Candidate
reports use the same recorded revision with the local mimalloc change applied
in the dirty worktree. The code change under review here is a selective port;
the recorded numbers are not a comparison against this worktree's current base.

Measurements used the release `scatto` compiler on macOS 27.3, Apple M4 Pro
(arm64, 24 GiB), with rustc 1.97.1 (`8bab26f4f`, Homebrew) and Apple clang
21.0.0. The full profile ran three interleaved reports per side. W0, W1-10k,
and W2 had 20 samples per report; W1-100k had 3. Reported RSS is the wrapped
compiler process peak. Successful samples also checked expected output.

## Results

Primary result, aggregated across the three reports per side:

| Workload | Baseline median | Mimalloc median | Wall change | RSS change |
|---|---:|---:|---:|---:|
| W1 100k check | 174.591 ms / 208,486,400 B | 150.703 ms / 146,325,504 B | -13.68% | -29.82% |

Each side therefore contains 9 W1-100k samples. The small W0 check was nearly
unchanged in wall time (6.461 ms vs 6.446 ms) and used 0.7 MiB more peak RSS
(3,989,504 B vs 4,702,208 B).

A separate 20-sample `--version` startup check measured 6.377 ms / 2,572,288 B
baseline and 6.433 ms / 3,244,032 B with mimalloc: about +0.9% wall and
+0.64 MiB peak RSS. This shows the fixed cost on short-lived compiler calls.

An additional paired `full` run recorded W1-100k at 176.997 ms /
208,338,944 B baseline and 161.865 ms / 146,374,656 B with mimalloc
(-8.55% wall, -29.74% RSS; 3 samples per side). This is separate evidence and
is not combined with the three-report aggregate above.

Fresh release builds from empty target directories took 58.73 s baseline and
59.02 s with mimalloc (+0.49%). The compiler binary grew from 9,815,632 B to
9,927,760 B (+114,128 B, about +1.16%). Binary sizes are also present in the
raw JSON compiler metadata. Build-duration figures are retained in the
historical `opt/backend/OPTIMIZATION-REPORT-MEMORY.md`; that source branch did
not include a separate machine-readable build-timing artifact.

## Evidence included

Only files needed for this allocator comparison were copied from
`opt/backend/benches/raw/`:

- `memory-mimalloc-base-{1,2,3}.json` and `memory-mimalloc-cand-{1,2,3}.json`:
  primary interleaved comparison reports.
- `memory-mimalloc-startup-{base,cand}.json`: separate 20-sample startup check.
- `memory-mimalloc-base-final.json`, `memory-mimalloc-cand-final.json`, and
  `memory-mimalloc-compare.json`: additional paired run and its comparison.

No W4, runtime, frontend, or rejected-experiment benchmark files are included.
