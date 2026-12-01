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
compares against the previous loop verbatim: each byte goes through
`push_bytes`, including its `GC_MAX_ALLOCATION` check and error-path lookup;
control bytes also use the old `format!("\\u{:04x}", byte)` path. The test
checks byte-for-byte output equality and reports the median of nine alternating
reference/optimized pairs. Field cases run 20,000 iterations per pair and cover
a short header-like value, an ASCII report field, multilingual text with
combining and supplementary characters, and a control-heavy escaped field.

It also runs the full `write_node` traversal over one 352-byte nested JSON
document (method/path/status/duration, nested headers, tags, multilingual text,
quotes, backslashes, and controls). The document is built once, then the old
writer and current writer are compared byte-for-byte and benchmarked for 5,000
iterations per pair. This includes JSON structure traversal and all string/key
escaping, but excludes parsing, managed allocation, and the public FFI wrapper.

Host: Apple M4 Pro, arm64. Command:

```sh
CARGO_TARGET_DIR=/Volumes/SSD/Codex/build-cache/scatto-json-opt \
  cargo test -p scatto-runtime --release \
  json::tests::benchmark_json_string_escaping_ab -- --ignored --exact --nocapture
```

| Input and iterations per sample | Reference median | Optimized median | Speedup |
|---|---:|---:|---:|
| Short header-like value, 20,000 iterations | 2.038 ms | 0.638 ms | 3.192x |
| ASCII report field, 20,000 iterations | 6.031 ms | 1.367 ms | 4.411x |
| Multilingual field, 20,000 iterations | 3.277 ms | 0.814 ms | 4.025x |
| Control-heavy field, 20,000 iterations | 6.378 ms | 3.199 ms | 1.994x |
| Nested 352-byte JSON document, 5,000 stringifications | 3.532 ms | 2.289 ms | 1.543x |

The document measurement is the complete serializer traversal, not full
parse/stringify request throughput. It isolates serialization and should not
be read as a whole runtime speedup. Run an application-level JSON workload
before making broader performance claims.

## Correctness

- Regression test covers quotes, backslashes, named escapes, all escape path
  classes, control-byte hex formatting, UTF-8 text, combining marks, and emoji.
- Existing bounded parser fuzz smoke, parser error-path, and document-limit
  tests remain applicable; JSON size checks were not relaxed.
