# Call a Go worker from Scatto

Run these commands here with a Scatto build containing X3.3 and a local Go
toolchain. The Go worker uses only the standard library.

```sh
scatto bind bridge plan --idl bridge.idl.json
scatto bind bridge generate --idl bridge.idl.json --lang scatto --output src
scatto bind bridge generate --idl bridge.idl.json --lang go --output go
scatto bind bridge check --idl bridge.idl.json --lang scatto --output src
scatto bind bridge check --idl bridge.idl.json --lang go --output go
CGO_ENABLED=0 GOPROXY=off go build -o worker go/bridge.go go/main.go
scatto build --locked --offline
scatto run --allow process
```

Expected output

```text
ready
9007199254740993
caffè
i32-ok
9007199254740993
option-none
```

The [interface](bridge.idl.json) defines three methods. The [Scatto caller](src/main.sctt)
passes records to the generated functions. The [Go implementation](go/main.go)
implements the generated `BridgeHandler`. The echo uses both a decimal-string
I64 and a JSON-number I32, including the minimum signed I32. The `inspect`
method round-trips a nested enum and nullable fields. Scatto's process policy
authorizes the exact path `./worker` for this invocation.

When the interface changes, generate into a new directory and review the diff
before replacing the generated files. Rebuild both sides together. The
handshake checks the SHA-256 of the original interface bytes, including
whitespace. A worker can report an application failure by returning a
`*BridgeError` with an allowed code. The client preserves the remote error
object in the third element of the error tuple.
