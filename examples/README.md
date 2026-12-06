# Examples

Most files in this directory are illustrative targets, not tested with an
existing Scatto compiler. See `../docs/15-examples-guide.md`.

The exception is `getting-started/checked-arithmetic.sctt`, which is compiled
and run by the CLI integration test and therefore by CI. The generated
`scatto new` project supplies the first executable example in
`../docs/26-getting-started.md`.

The local [text-cleanup recipe](extensions/text-cleanup/README.md) runs with
the implemented `std.regex` API and needs no file or network permissions.

`hello` prints 42; `result` prints 42; `refinement` prints 8080; `http` is a
future API example requiring explicitly authorized network and should use a
local mock in conformance; `hole` must fail with E5001. Adapt stage-specific
design fixtures through the documented ADR process only.

[Read TOML settings and wait](extensions/configured-delay/README.md) runs locally and shows typed configuration with a cancellable timer.
