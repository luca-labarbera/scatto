# Durable Scatto crawler

`scatto_crawler_store` adds bounded pagination, SQLite checkpoints and
idempotent local writes to [`scatto_crawler`](../scatto-crawler/README.md).
Both are source packages. Use them with a Scatto toolchain that includes the
optional network and SQLite adapters.

## Resume across runs

Pass the same database path, job key and starting URL each time. The server
must return a UTF-8 JSON object with a `next` field. Use `null` at the end or an
absolute HTTPS URL on the same origin. The package commits the raw body and
next cursor together. A failed GET or invalid page leaves the previous
checkpoint ready to resume.

```scatto
import scatto_crawler.lib as crawler
import scatto_crawler_store.lib as store
import std.io

async fn main() -> Unit effects [Clock, Console, Database, FileRead, FileWrite, Network, Task] {
    let run = await store.crawl("./data/crawl.sqlite", "news", "https://example.com/feed", crawler.rate_empty(), store.crawl_defaults())
    let _ = match run.result {
        Ok(_) => io.print("batch saved"),
        Err(_) => io.print("crawl paused with an error"),
    }
}
```

Request the capabilities in the application manifest. Create the `data`
directory before running.

```toml
[permissions]
network = ["https://example.com:443"]
filesystem_read = ["./data"]
filesystem_write = ["./data"]
```

Run `scatto run --allow network --allow filesystem_read --allow filesystem_write`.
The low-level SQLite API requires both filesystem grants even for a read-only
connection. Choose permitted destinations in the caller.

- The defaults are 16 pages per invocation, 100 per job and 1 MiB per body.
  The hard cap is 256 pages per job. A successful result with `next = Some(...)`
  has more pages. With `next = None`, the job is complete. `PageLimit` preserves
  the next URL if the caller wants to resume with a higher bound.
- `read_checkpoint(path, job)` reads the cursor. `read_page(path, job, index)`
  reads a saved body and its URL and successor. Page indices start at zero.
  An absent database, job or page returns `None`.
- Repeated links and a change of origin fail before a page and its cursor
  commit. A job's start URL is matched by its exact spelling. Within the
  job's origin, repeated links compare their request targets. An omitted
  path and `/` share one target, explicit `:443` and the implied HTTPS port
  share one origin, and remaining path/query bytes are compared exactly.
- Keep threading the returned rate state during a process. It is in-memory.
  Two processes can fetch the same page. One wins the checkpoint update and
  the other receives a conflict or a SQLite error, then can read the current
  checkpoint before trying again.

## Replay local writes

Call `put_once(path, stream, key, payload)` to insert one `Bytes` value of up
to 1 MiB. Use the same stream and key for every attempt of an application
operation. The first call returns `Applied`, identical bytes return
`AlreadyApplied`, and different bytes return `Conflict` with the original
value preserved. `read_write(path, stream, key)` retrieves that value.

Job, stream and write keys are case-sensitive tokens of 1–128 ASCII letters,
digits, dots, underscores or hyphens. The insert itself is the durable local
write. Processing a page and calling an external service is a separate
operation. The application owns the lifetime of the database and should keep
the package's versioned tables intact.

## Install offline

From the Scatto repository root, add both source archives to the same local
registry. If the registry already contains these versions, use a fresh path.

```sh
registry="$PWD/target/crawler-store-registry"
mkdir -p "$registry/archives"
export COPYFILE_DISABLE=1
for package in scatto-crawler scatto-crawler-store; do
  tar -czf "$registry/archives/$package-0.1.0.tar.gz" \
    -C "packages/$package" scatto.toml src/lib.sctt
done
python3 - "$registry" <<'PY'
import hashlib
import sys
from pathlib import Path

root = Path(sys.argv[1])
packages = ['scatto-crawler', 'scatto-crawler-store']
index = ['schema = 1']
for package in packages:
    archive = f'archives/{package}-0.1.0.tar.gz'
    digest = hashlib.sha256((root / archive).read_bytes()).hexdigest()
    index.extend(['', '[[package]]', f'name = "scatto-labs/{package}"',
                  'version = "0.1.0"', f'archive = "{archive}"', f'sha256 = "{digest}"'])
index.append('dependencies = [{ name = "scatto-labs/scatto-crawler", version = "0.1.0" }]')
(root / 'index.toml').write_text('\n'.join(index) + '\n')
PY
export SCATTO_REGISTRY="$registry"
```

From the application directory, run `scatto add scatto-labs/scatto-crawler-store@0.1.0`,
`scatto fetch` and `scatto check --locked --offline`. The lock brings in the
base crawler package transitively.
