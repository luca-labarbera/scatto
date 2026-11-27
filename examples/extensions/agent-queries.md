# Agent workflow examples (DESIGN, not implemented evidence)

```sh
scatto cli search "run only tests affected by my changes"
scatto docs search "return errors without exceptions"
scatto api search "read sqlite rows safely" --available-only --json
scatto search "come faccio una richiesta HTTP con timeout" --lang it
scatto ask "how do I connect a Go worker to this project?"
scatto schema check
scatto doctor --json
scatto audit --strict --json
scatto bench run --suite compiler --profile quick --json
```

Expected behavior depends on installed versions. No search command runs code, changes files, contacts a model or installs a dependency. If no verified recipe exists, state that fact. `bench run` explicitly executes trusted workloads; `audit --strict` may fail due to unavailable advisory coverage. Never infer actual support from this example.
