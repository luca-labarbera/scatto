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
