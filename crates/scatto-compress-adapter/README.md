# Scatto compression adapter

This optional static adapter provides gzip and zlib compression using the
workspace-pinned flate2 crate with its pure-Rust rust_backend feature.
libscatto_runtime.a does not depend on this crate. The linker includes
libscatto_compress_adapter.a only for programs that use std.compress.

Input and output each have a limit of 64 MiB minus eight bytes. The caller
chooses an output limit between one byte and that maximum. Both encoding and
decoding stop when output would exceed the chosen limit and return `Limit`.
Each call uses local codec state and returns a fresh managed buffer.

Gzip decoding accepts exactly one complete member. Concatenated members and
any trailing bytes are rejected. Zlib decoding accepts exactly one complete
stream; trailing bytes are rejected. Truncated headers, bodies, checksums and
trailers return the invalid-data status. These rules make full-input validation
deterministic and avoid silently ignoring appended content.

The adapter ABI marker is scatto_compress_adapter_abi_v1, version 1. Its
bounded buffer call is scatto_compress_v1; operation codes and status codes
are specified in scatto_abi::compress.
