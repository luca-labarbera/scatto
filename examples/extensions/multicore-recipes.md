# Multicore design recipes — NOT executable fixtures yet

Do not ship these as working documentation until corresponding grammar, APIs and doctests pass. Source syntax below is illustrative only; actual function-reference and options syntax resolved in P5 ADR. Existing language syntax uses named functions, explicit returns and effects; no invented `parallel {}` or `.parallel_map()` extension methods.

## CPU map

```rust
// Proposed shape, not current compiler syntax.
import std.parallel

fn process(n: Int) -> Int {
    return n * 2
}

// A named pure mapper; explicit worker and chunk options.
// Conceptual call: await parallel.map(items, process, options)
// Result preserves input order; task error and application error distinct.
```

Fixture: 100,000 deterministic integers within checked arithmetic range. Compare array contents/checksum with sequential implementation, N=1/2/4. Use a compute-heavy mapper for scaling tests, not multiplication alone. Prove simultaneous worker execution in runtime integration fixture independently.

## Bounded I/O pipeline

Producer fetches permitted URLs, sends immutable results through bounded channel, consumer parses results and writes with declared effects. Scope owns all tasks. On receiver close or parent cancellation, pending send wakes and cleans up. No lost affine HTTP Response; consume body or close on all paths. Compare output multiset plus per-producer FIFO; global completion order intentionally variable.

## Go orchestrator

Go parent starts Scatto worker process with explicit per-process worker limit, sends typed request IDs over approved IPC, allows bounded in-flight jobs. Scatto jobs use managed parallel map for CPU portions; no need to serialize immutable values between its internal workers. Cancellation acknowledgment after cleanup, hard kill only by explicit process policy. Existing X3 protocol remains source of truth.

## Negative examples (fixture requirements)

- Send a DB transaction through a channel: compile error.
- Pass a mapper with Network effect to pure parallel map: compile error.
- Copy a Task or affine Sender without explicit duplication: compile error.
- Suspend with nonmigratable native resource live: compile error until approved proxy.
- N=1 nested parallel computation: must make progress, no waiting on blocked sole worker.
- Sandbox-denied filesystem access from child task: same denial as parent.
