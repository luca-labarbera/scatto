# Scatto agent workflow guide v1

Use local Scatto commands in this order. Source edits remain manual.

## 1. Search task

```sh
scatto cli search "TASK" --json --limit 10
```

## 2. Inspect signature

```sh
scatto schema COMMAND --json
scatto inspect MODULE.SYMBOL --json
```

## 3. Edit manually

Apply source changes with your editor. No Scatto command in this step edits files.

## 4. Check JSON

```sh
scatto check --json
```

## 5. Explain diagnostic

```sh
scatto explain CODE
```

## 6. Preview safe fix

```sh
scatto fix --safe --dry-run --json
```

Review proposed edits before applying them manually.

## 7. Affected tests

```sh
scatto test --affected --changed PATH --plan
scatto test --affected --changed PATH
```

## 8. Full tests

```sh
scatto test
```

## 9. Inventory a Go migration source (optional)

```sh
scatto rewrite scan ./legacy --from go --out ./migration
scatto rewrite plan ./migration --json
scatto rewrite convert ./migration --module example.com/legacy --source ./legacy --out ./converted --mode deterministic
```

This requires the separately installed `scatto-go-importer`. It writes a
bounded syntax inventory, partial typed IR and conservative rewrite previews
to the explicit output directory. `rewrite plan` reads those artifacts and
prints a dependency-first conversion order. These commands do not execute or
modify the source project. `rewrite convert` writes only to a new directory;
its report lists any skipped symbols and keeps equivalence unverified.
