# Research and design references

Research consulted 2026-11-27. Links are primary technical documentation where available. These projects inspire design; Scatto does not inherit their implementation or performance automatically. No benchmark was executed for Scatto. Dependency versions and licenses must be verified before pinning.

| Reference | Relevant observation | Scatto consequence |
|---|---|---|
| [Go compiler README](https://go.dev/src/cmd/compile/README) | Compiler exports metadata for downstream units in addition to object code | Separate semantic interfaces and object code; module DAG |
| [Salsa](https://salsa-rs.github.io/salsa/overview.html) and [rust-analyzer architecture](https://rust-analyzer.github.io/book/contributing/guide.html) | Incremental demand-driven queries underpin semantic editor tooling | One query engine shared by compiler and agent; do not assume Salsa automatically provides persistent artifact cache |
| [Cranelift](https://bytecodealliance.org/projects), [object module](https://docs.rs/cranelift-module/latest/cranelift_module/), [stack map API](https://docs.rs/cranelift-codegen/latest/src/cranelift_codegen/ir/user_stack_maps.rs.html) | Native code generation and object modules; stack maps require frontend cooperation | Native AOT; precise shadow stack first; compiler/runtime/linker still needed |
| [Gleam language tour](https://tour.gleam.run/table-of-contents/) | Small typed language, custom data types and pattern matching | Familiar algebraic types; choose native rather than Gleam's execution targets |
| [Koka manual](https://koka-lang.github.io/koka/doc/manual.html), [Perceus paper](https://www.microsoft.com/en-us/research/publication/perceus-garbage-free-reference-counting-with-reuse-2/) | Effect typing and compiler-assisted reference counting | Finite effects first; Perceus-inspired memory optimization is not initial requirement |
| [Austral specification](https://austral-lang.org/spec/spec.html) | Distinguishes unrestricted values from linear resources | Affine resources in a restricted subset, no full ownership system |
| [MoonBit documentation](https://docs.moonbitlang.com/en/stable/) and [updates](https://www.moonbitlang.com/updates) | Agent-centric typed toolchain with multiple backends | Direct comparison candidate; evaluate agent workflow, not marketing claims |
| [Roc](https://www.roc-lang.org/) | Functional language and platform separation | Explicit effects/value semantics worth studying; not choosing purely functional syntax |
| [OCaml](https://ocaml.org/docs) | Typed module system and compilation interfaces | Use interface-level boundary; no global inference |
| [Odin](https://odin-lang.org/) and [V](https://vlang.io/) | Simplicity and compilation speed as design goals | Small grammar and bounded compilation work; not adopt manual memory management |
| [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) | Incremental CST parsing and structural queries | Inventory adapters; never substitute for semantic checker |
| [Go types](https://pkg.go.dev/go/types), [Go parser](https://pkg.go.dev/go/parser) | Typed source analysis and AST | First rewrite importer |
| [Rust analyzer syntax](https://docs.rs/ra_ap_syntax/latest/ra_ap_syntax/) | Rust CST infrastructure | Rust migration inventory; needs semantic facts for ownership/macro cases |
| [TypeScript compiler API](https://github.com/microsoft/TypeScript/wiki/Using-the-Compiler-API) | Program/TypeChecker interfaces | TS importer candidate, confirm pinned version |
| [Python AST](https://docs.python.org/3/library/ast.html), [Roslyn](https://github.com/dotnet/roslyn) | Source analysis facilities | Later Python/C# adapters; dynamic semantics remain blockers |
| [wreq](https://github.com/0x676e67/wreq), [wreq docs](https://docs.rs/wreq/latest/wreq/) | Configurable HTTP transport and protocol behavior | Optional advanced networking package, audited interoperability profiles; not part of compiler |
| [hyper](https://github.com/hyperium/hyper), [reqwest](https://github.com/seanmonstar/reqwest) | Mature Rust HTTP infrastructure | Candidate std HTTP native wrappers; benchmark footprint and TLS portability |

## Questions for implementation research

Cranelift object generation and relocations on actual target; system linker/SDK dependency, minimum distributable size; GC root layout and nonmoving heap costs; object granularity vs linking; Salsa version and cancellation; native adapter static linking and dependency licenses; package resolver simplicity and archive verification; actual source importer compatibility and permission model. Each question becomes an explicit spike and ADR, not a reason to introduce an untested abstraction. References not sufficient to guarantee performance or correctness; conformance and real measurements required.
