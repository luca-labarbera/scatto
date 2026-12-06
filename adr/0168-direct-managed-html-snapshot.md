# ADR 0168: Write HTML snapshots directly into managed storage

Status: implemented on 2026-12-06.

## Context

The HTML encoder allocated temporary node, attribute and string vectors
while the repaired DOM was alive. It packed those vectors into another
buffer. The runtime then copied that buffer into the managed document.
The transient allocations contribute to the peak during the Datastampa
login page parse.

## Decision

Keep the bounded HTML5 parser and the existing snapshot format. Measure
the exact size of the repaired tree's snapshot before allocating output.
Write records and strings directly to the final buffer. Keep only the
bounded path of open ancestors on the stack to write subtree ends.

The runtime allocates and initializes one managed payload. The writer
uses only native Rust data, performs no managed allocations or safepoints
and publishes the handle after initialization. The input, node, depth and
encoded size limits, inert content, selector and extraction checks, and
the GC document link remain unchanged.

## Alternatives and consequences

Writing into a staging vector still leaves a managed copy. Feeding the
HTML input in smaller chunks did not improve the allocation peak in the
isolated fixture. The chosen encoder trades an additional bounded tree
walk for lower temporary allocation. The public API, runtime ABI and
snapshot encoding do not change.

## Verification

Compare the written bytes to the old format for repaired markup with
inert content and namespaced attributes. Check the snapshot size limit on
valid bounded HTML, and keep the malformed snapshot and native GC stress
tests. Use the same Datastampa Release protocol to measure process RSS.
