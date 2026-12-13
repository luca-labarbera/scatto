# Go host and native Scatto worker

Run this from a writable copy of `examples/extensions/scatto-worker` beside
`go-worker`. Use Go 1.26 and a Scatto toolchain built with this binding support.
The shared interface describes `ping`, `echo` and `inspect`, with a `Disabled`
application error for `echo`. The integration tests call `inspect` with
nullable fields and nested enums. Go calls the compiled Scatto executable with its approved
SHA-256 and receives typed results.

```sh
export GOPROXY=off GOTOOLCHAIN=local GOWORK=off CGO_ENABLED=0
idl=../go-worker/bridge.idl.json
scatto bind bridge generate --idl "$idl" --lang scatto-worker --output src
scatto bind bridge generate --idl "$idl" --lang go-host --output go
scatto bind bridge check --idl "$idl" --lang scatto-worker --output src
scatto bind bridge check --idl "$idl" --lang go-host --output go
scatto build --offline
go build -o host go/bridge.go go/main.go
```

For this local example, take the SHA-256 of the binary you just built and
pass it to the host. For a deployed worker, supply its independently
approved digest from your deployment metadata.

```sh
approved=$(shasum -a 256 dist/program | cut -d ' ' -f1)
./host "$PWD/dist/program" "$approved"
```

The output is `true`, `9007199254740993`, `caffè` and `-2147483648`, one per
line. The host stages the trusted binary and one request in a private
temporary directory. The worker has read access to that one file through
`std.fs` and emits one response. [ADR 0212](../../../adr/0212-generated-go-host-and-scatto-worker.md)
specifies limits, lifecycle and the local permissions model.
