# Scatto benchmark report

- Revision: `542a82b8a306bfb9afba395278c5a6d81cce2ca0`
- Timestamp: `2026-11-28T11:14:29Z`
- Profile: `quick`
- os: `27.3`
- arch: `arm64`
- cpu: `Apple M4 Pro`
- power_mode: `AC`
- runner_id: `local-development`

| Case | Status | Samples | Median ms | p95 ms | Peak RSS MiB | Binary bytes | Warnings |
|---|---|---:|---:|---:|---:|---:|---|
| `w0-check` | ok | 5 | 6.567 | 13.958 | 3.8 | null |  |
| `w0-run` | ok | 5 | 6.652 | 13.052 | 1.6 | 409120 | compiler build is excluded from the timed run |
| `w1-10k-check` | ok | 5 | 25.057 | 25.341 | 23.9 | null |  |
| `w1-10k-build` | ok | 5 | 101.275 | 102.894 | 45.6 | 409120 | RSS is the wrapped compiler process peak; linker child peak is not summed |

Generated directly from the versioned raw JSON report; missing values remain `null`.
