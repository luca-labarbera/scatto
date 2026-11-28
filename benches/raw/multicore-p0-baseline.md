# Scatto benchmark report

- Revision: `e4649405d5b3dc04278b26cc9b1d3c0368d250b9-dirty`
- Timestamp: `2026-11-28T10:15:02Z`
- Profile: `quick`
- os: `27.3`
- arch: `arm64`
- cpu: `Apple M4 Pro`
- power_mode: `AC`
- runner_id: `local-development`

| Case | Status | Samples | Median ms | p95 ms | Peak RSS MiB | Binary bytes | Warnings |
|---|---|---:|---:|---:|---:|---:|---|
| `w0-check` | ok | 5 | 6.430 | 6.881 | 3.8 | null |  |
| `w0-run` | ok | 5 | 6.425 | 6.473 | 1.6 | 409120 | compiler build is excluded from the timed run |
| `w1-10k-check` | ok | 5 | 23.559 | 24.254 | 24.5 | null |  |
| `w1-10k-build` | ok | 5 | 99.604 | 117.669 | 45.5 | 409120 | RSS is the wrapped compiler process peak; linker child peak is not summed |

Generated directly from the versioned raw JSON report; missing values remain `null`.
