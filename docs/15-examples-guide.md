# Example fixtures and stage requirements

Most files in `examples/` are design fixtures, not tested executable code. The
eventual implementation must promote them to conformance fixtures only when
stage gates pass. Do not copy future features into `scatto new` for an earlier
stage.

| Example | Minimum phase | Purpose |
|---|---|---|
| `getting-started/checked-arithmetic.sctt` | M2.5 | Executable `std.num` checked-addition and `Result` match example used by `docs/26-getting-started.md` and CI |
| `hello.sctt` | M1 | Console effect and integer result |
| `result.sctt` | M2 | Tagged errors, exact propagation, exhaustive match |
| `refinement.sctt` | M5.1 | Integer refined type with `try_from` validation (ADR 0088) |
| `http.sctt` | M4.3a | Executable async `std.http.get`/`body_text` shape with propagated `HttpError`; error-variant matching remains staged |
| `hole.sctt` | M5 | Negative fixture, E5001 |

Each example uses explicit return types, comma-delimited fields and variants, newline statements, prelude Option/Result. Public symbols explicit. `http.sctt` compiles against the M4.3a surface; because `HttpError` variants are not pattern-matchable yet, the process entry reports only success/failure while the helper propagates the closed error with `?`. If source and docs disagree, resolve through ADR rather than making compiler permissive. Negative examples must stay negative. No example requires live production network access; HTTP integration fixtures use localhost with explicit permission in test environment.
