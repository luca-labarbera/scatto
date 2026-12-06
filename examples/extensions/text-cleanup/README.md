# Normalize a log line and extract its request ID

This local example collapses repeated ASCII spaces, extracts the first
`REQ-<digits>` identifier, and shows how invalid regex syntax is returned as a
typed error. The input is embedded in the program, so it needs no filesystem
or network permission.

From this directory, run:

```sh
scatto run
```

Expected output:

```text
INFO REQ-42 GET /users 200
REQ-42
invalid pattern
text-cleanup-ok
```
