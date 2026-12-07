# ADR 0176: Bound retained HTTPS and managed memory and restore Unicode regex search

Status: implemented on the Datastampa performance branch.

## Context

After login, a profile between Datastampa polls found about 0.8 MiB
allocated in the managed heap and a matching pair of 128 KiB read
buffers for TCP and TLS on the remaining HTTPS connection. Disabling
the optional one-pass regex engine in [ADR 0175](0175-regex-without-one-pass-dfa.md)
also increased the measured cost of a Unicode word boundary in an
anchored search.

## Decision

- Enable one-pass compilation when the parsed regex contains a Unicode
  word boundary. The syntax, validation, NFA size and search limits
  still apply. The engine can accelerate anchored searches if the
  hybrid DFA needs a fallback on non-ASCII text.
- Use a 16 KiB TCP input buffer for direct Rustls connections. The
  upstream TCP connector registers shutdown as before and the Rustls
  connector receives the original configuration. The HTTPS parser
  keeps its full input buffer and the proxy path uses the upstream
  default connector.
- When the sequential root task is about to wait at least one second
  for a timer, collect once if the managed heap has grown by at least
  512 KiB since the last sweep. The existing precise collector runs
  outside the task-table lock. The executor checks timers, runnable
  tasks and reactor completions again before parking. At the same
  point, retain the two most recent regex engines on that worker.
  Evicted engines can be rebuilt from the validated pattern source.

## Alternatives and consequences

Sizing both transport layers to the same small buffer would reduce
the framing space available to the HTTPS parser. The TCP-only change
saves up to 112 KiB of input capacity on each direct connection. A
collection at every wait would spend CPU on short timers and stable
heaps. The growth and delay conditions restrict the new trigger to
long timed waits with accumulated managed allocations.

## Verification

Compare anchored matching and literal replacement against Rust regex.
Measure the same anchored Unicode fixture before and after the
change. Exercise a TLS response prelude larger than the TCP read
buffer, certificate and hostname verification, cookie and redirect
policy, body limits and stream cancellation. Verify that long-wait
collection reclaims dead objects and keeps rooted values live.
Compare the two Scatto Release readers and Rust in parallel against
Datastampa with matching article IDs and HTML lengths.

## Migration and specifications

The public Scatto API and runtime and adapter ABIs are unchanged.
The selective regex policy amends [ADR 0175](0175-regex-without-one-pass-dfa.md).
The HTTPS and collector contracts remain in [ADR 0066](0066-m4.3-http-transport-foundation.md)
and the [runtime ABI](../docs/04-runtime-abi.md).
