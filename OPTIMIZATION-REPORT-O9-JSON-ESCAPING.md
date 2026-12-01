# OPT-09 JSON string escaping slice

## Change

`scatto_rt_json_stringify` now copies runs of unescaped UTF-8 bytes in one
checked append, instead of appending each byte separately. Control-byte escapes
are emitted into a six-byte stack buffer instead of allocating a temporary
`String` with `format!`. The existing output limit check still applies to each
append; escaping and Unicode behavior are unchanged. No ABI or runtime object
layout changes.

## A/B measurement

The ignored release test `json::tests::benchmark_json_string_escaping_ab`
compares the prior per-byte implementation against `write_escaped`. It checks
byte-for-byte output equality and reports the median of nine alternating
reference/optimized pairs, each running 20,000 iterations. Cases cover a short
header-like value, an ASCII report field, multilingual text with combining and
supplementary characters, and a control-heavy escaped field.

Host: Apple M4 Pro, arm64. Command:

```sh
CARGO_TARGET_DIR=/Volumes/SSD/Codex/build-cache/scatto-json-opt \
  cargo test -p scatto-runtime --release \
  json::tests::benchmark_json_string_escaping_ab -- --ignored --exact --nocapture
```

| Input | Reference median | Optimized median | Speedup |
|---|---:|---:|---:|
| Short header-like value | 2.109 ms | 0.750 ms | 2.811x |
| ASCII report field | 5.968 ms | 1.518 ms | 3.931x |
| Multilingual text field | 3.126 ms | 0.865 ms | 3.614x |
| Control-heavy escaped field | 6.210 ms | 3.001 ms | 2.069x |

These are field-escaping measurements, not full parse/stringify request
throughput. They isolate the changed loop and should not be read as a whole
runtime speedup. Run the existing application-level JSON workload before
making broader performance claims.

## Correctness

- Regression test covers quotes, backslashes, named escapes, all escape path
  classes, control-byte hex formatting, UTF-8 text, combining marks, and emoji.
- Existing bounded parser fuzz smoke, parser error-path, and document-limit
  tests remain applicable; JSON size checks were not relaxed.
