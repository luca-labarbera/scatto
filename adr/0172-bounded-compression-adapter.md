# ADR 0172 — Bounded gzip and zlib adapter

Status: X3.20 first compression family under D208. Runtime ABI 0.53.0;
compression adapter ABI 1.

## Decision

Expose pure `std.compress.gzip_compress`, `gzip_decompress`, `zlib_compress`
and `zlib_decompress`. Each takes `(Bytes, Int)` and returns
`Result<Bytes, CompressError>`. The integer limits output. The runtime validates
the managed input, checks the byte caps, copies input before entering the
native adapter, and checks the resulting size before allocating managed Bytes.

The static adapter uses the pinned `flate2` Rust backend. It verifies the
compressed stream and checksums, and consumes exactly one gzip member or zlib
stream. Trailing bytes and concatenated members return `InvalidData`. Over-limit
inputs and outputs, and an invalid caller limit, return `Limit`. No filesystem or
network permission is needed. The adapter links when the checked program uses
compression; the base runtime remains usable without the adapter. The
operations are synchronous and bounded by the input and output limits.

## Distribution and verification

Package `libscatto_compress_adapter.a` in the toolchain and target kit. Validate
that every archive member is relocatable for the compiler target and that the
ABI marker and call symbols are global definitions. The extracted toolchain
smoke links the adapter from the bundle and runs a round trip through both
formats. Runtime and adapter tests exercise output limits and malformed streams.
Source conformance exercises GC stress and a missing adapter. Rebuild the
compiler and runtime together for ABI 0.53.0. The archive follows the current
pre-1.0 release and SBOM policy.

See the [library API](../docs/17-library-api.md#gzip-and-zlib-compression).
