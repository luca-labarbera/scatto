# Validate TOML and apply defaults

This example checks a parsed TOML document against a strict schema. It keeps
the explicit `false` value for `/feature/enabled` even though the schema's
default is `true`. A missing nested setting is filled with `250`, creating the
`service` and `network` tables in the returned document.

The source still contains `false` and has no timeout setting.

From this directory, run:

```sh
scatto run
```

Expected output:

```text
normalized:
false
250
source:
false
timeout absent
```

Unknown settings are rejected by default. Change `unknown` to `"allow"` to
retain extra keys. Each `[[fields]]` rule uses an RFC 6901 path and an exact
scalar kind.
