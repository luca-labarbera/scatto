# Scatto benchmark report

- Revision: `287e01240fe14981f4feef9b40fae13df63b6dd6-dirty`
- Timestamp: `2026-11-28T13:05:50Z`
- Profile: `quick`
- os: `27.3`
- arch: `arm64`
- cpu: `Apple M4 Pro`
- power_mode: `AC`
- runner_id: `local-development`
- compiler ABI: `0.14.0`
- compiler path: `/Volumes/SSD/Codex/scatto/scatto-spec/target/release/scatto`
- compiler bytes: `9604400`
- compiler version: `{"abi":"0.14.0","compiler":"0.1.0","edition":"2026","schema":1,"std":"0.1.0","target":"aarch64-apple-darwin"}`
- Note: `revision` is the harness checkout, not the compiler under test.

| Case | Status | Samples | Median ms | p95 ms | Peak RSS MiB | Binary bytes | Warnings |
|---|---|---:|---:|---:|---:|---:|---|
| `w0-check` | ok | 5 | 6.504 | 11.607 | 3.8 | null |  |
| `w0-run` | ok | 5 | 5.729 | 6.507 | 1.6 | 409120 | compiler build is excluded from the timed run |
| `w1-10k-check` | ok | 5 | 24.345 | 25.135 | 24.1 | null |  |
| `w1-10k-build` | ok | 5 | 106.836 | 109.698 | 45.0 | 409120 | RSS is the wrapped compiler process peak; linker child peak is not summed |

Generated directly from the versioned raw JSON report; missing values remain `null`.
