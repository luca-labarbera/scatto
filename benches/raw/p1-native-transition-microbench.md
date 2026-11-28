# P1 native transition microbenchmark

Date: 2026-11-28

## Environment

- Host: `Darwin arm64`, Apple M4 Pro, 12 logical CPUs.
- Toolchain: `rustc 1.97.1` (`8bab26f4f`, Homebrew), LLVM `22.1.8`.
- Cargo: `1.97.1` (`c980f4866`, Homebrew).
- Repository base before the implementation commit:
  `7d1d393bdaf497745da90336c1551ac5ea06315b`.
- Test executable SHA-256:
  `fa87e6e7639fe4054efd5d7ded7ebe6c6076bcec347f37e7a249ce8a31b47dee`.
- Profile: Cargo `release`.
- Clock: one warmup set of three samples discarded, then 20 measured samples.
- Unit: one `NativeBoundary::enter()` plus its drop, including owner check,
  TLS state publication, epoch observation and managed-access rejection setup.
- Each sample performs 100,000 complete transitions.

## Command

```sh
cargo test -p scatto-runtime --release --lib \
  p1_native_transition_microbenchmark -- --ignored --nocapture
```

## Raw output

```text
samples=20 transitions_per_sample=100000 ns_per_transition=6.205 transitions_per_second=161149447
```

## Interpretation

The transition pair is a few nanoseconds on this host. The adapters using it
already perform filesystem or entropy work, so the guard is not the dominant
cost. This is not a scheduler-park measurement, a GC rendezvous result or a
multicore speedup claim.
