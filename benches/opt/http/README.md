# Local HTTPS comparison

This harness compares one HTTPS GET in Scatto, Rust (`scatto-net`) and Go
(`net/http`) against an ephemeral TLS server bound only to `127.0.0.1`. Each
client checks HTTP 200, reads a bounded body, validates UTF-8 and prints its
character count; exact stdout is checked before sampling. The ASCII fixture
makes the expected count equal to its byte length.

Requires Rust/Cargo, Go, Python 3, a C linker and `/usr/bin/time`. The Scatto
compiler, runtime and network adapter must come from this checkout; the
adapter must be built with `test-support`. Current requirements are runtime
ABI `0.31.0` and network-adapter ABI `5`.

```sh
./scripts/cargo build --release --locked \
  -p scatto-cli --bin scatto -p scatto-runtime -p scatto-net-adapter \
  --features scatto-net-adapter/test-support
./scripts/cargo fetch --manifest-path benches/opt/http/rust/Cargo.toml --locked
SCATTO_BIN="$PWD/target/release/scatto" \
python3 benches/opt/http/run.py \
  --rounds 21 --executions 3 --warmups 3 --resource-rounds 5 \
  --output benches/raw/http-cross-language.json
```

`SCATTO_BIN` selects the compiler executable; `SCATTO_RUNTIME_ARCHIVE` and
`SCATTO_NET_ADAPTER_ARCHIVE` can select matching native archives. An explicit
`--scatto PATH` overrides `SCATTO_BIN`.

Use `--body-bytes 4096 --rounds 1 --executions 1 --warmups 0
--resource-rounds 1` for a bounded smoke run. The default profile measures
process startup, TLS setup, transfer and body handling, not isolated HTTP
throughput. Rust intentionally uses Scatto's native transport, so this
comparison does not measure transport-library differences. Build timings are
reported separately: Scatto clears its project cache, Rust clears its Cargo
target directory, and Go clears its build cache before the cold build; each
then immediately rebuilds warm. Cargo uses the committed lockfiles and may
download those pinned dependencies before or during compilation; client HTTP
traffic itself is loopback-only. The `.build` directory is retained; `--keep`
retains the generated certificate and server scratch directory as well.

Every report records the host, toolchains, ABI, artifact hashes and samples.
Smoke runs are functional checks only. Compare performance only from full
profiles run on the same host, toolchains and power/cache conditions; no
historical result in this repository is a current performance claim.
