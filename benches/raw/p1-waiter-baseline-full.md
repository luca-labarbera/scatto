# Scatto benchmark report

- Revision: `93953ed3240097245193ad4b435326f8d91ef1f2-dirty`
- Timestamp: `2026-11-28T13:23:58Z`
- Profile: `full`
- os: `27.3`
- arch: `arm64`
- cpu: `Apple M4 Pro`
- power_mode: `AC`
- runner_id: `local-development`
- compiler ABI: `0.14.0`
- compiler path: `/Volumes/SSD/Codex/scatto/scatto-baseline-waiter/target/release/scatto`
- compiler bytes: `9604400`
- compiler version: `{"abi":"0.14.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}`
- Note: `revision` is the harness checkout, not the compiler under test.

| Case | Status | Samples | Median ms | p95 ms | Peak RSS MiB | Binary bytes | Warnings |
|---|---|---:|---:|---:|---:|---:|---|
| `w0-check` | ok | 20 | 6.570 | 14.277 | 3.8 | null |  |
| `w0-run` | ok | 20 | 6.475 | 6.587 | 1.6 | 409120 | compiler build is excluded from the timed run |
| `w1-10k-check` | ok | 20 | 24.426 | 25.329 | 24.0 | null |  |
| `w1-10k-build` | ok | 20 | 105.131 | 116.667 | 45.4 | 409120 | RSS is the wrapped compiler process peak; linker child peak is not summed |

Generated directly from the versioned raw JSON report; missing values remain `null`.
