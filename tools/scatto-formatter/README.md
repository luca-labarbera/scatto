# Formatter prototype

The existing Rust parser exports the lossless token stream after normalizing
CRLF and checking syntax. The Scatto program applies spacing, indentation,
blank-line and trailing-space rules to that stream. Its JSON result contains
output fragments, the final byte trim and the final-line-break decision.
The test driver assembles the fragments and compares the bytes with
`scatto fmt`, including a second pass for idempotence.

From the repository root, using Scatto 0.3.0:

```sh
./scripts/cargo build --locked -p scatto-build --example fmt_tokens
python3 tools/scatto-formatter/test_parity.py
```

Set `SCATTO_BIN` to an absolute compiler path to override `scatto` on your PATH.
The experimental transport accepts token snapshots up to 4 MiB. Both the token
snapshot and the output plan use JSON for the parity experiment. The production
formatter still uses the in-process Rust implementation.
