# Call a local framed worker

Build the example's trusted C worker on the same host as Scatto. Run from
this directory with an X3.12 toolchain.

```sh
cc -std=c11 -Wall -Wextra -Werror worker.c -o worker
scatto run --allow process
```

Expected output

```text
9007199254740994
```

Scatto sends a typed record with `9007199254740993`. The worker verifies
the ServiceContract encoding of that I64 as a decimal string and replies
with the next integer. Both sides use the SHA-256 of the checked-in
[`bridge.idl.json`](bridge.idl.json) bytes for the handshake. The C program
exercises this fixed exchange with the host compiler and libc alone.

The manifest requests the project-local `./worker` executable. The operator
grants `process` for this invocation. See the [API](../../../docs/17-library-api.md#stdprocess-x312)
and [protocol](../../../adr/0205-local-framed-process-bridge.md).
