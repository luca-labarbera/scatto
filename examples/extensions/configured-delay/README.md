# Read a TOML setting and wait

The program reads a name and a delay from TOML, waits on the monotonic timer
and prints the configured name. The settings are embedded. In an application
that reads a file, load the text with an explicit filesystem grant before
calling the same TOML parser.

From this directory, run:

```sh
scatto run
```

Expected output:

```text
configured-delay-ok
```

To explore the error branches, remove `delay_ms` from the settings or set it
to a negative integer.
