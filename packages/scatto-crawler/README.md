# Scatto crawler retry and rate limiting

`scatto_crawler` is a source library for sequential HTTPS GET requests. It
returns the HTTP status and a bounded body for a successful request. Import it
as `scatto_crawler.lib` from the `scatto-labs/scatto-crawler` dependency. For pagination,
SQLite checkpoints and keyed writes, use the
[durable store](../scatto-crawler-store/README.md).

```scatto
import scatto_crawler.lib as crawler
import std.io

async fn main() -> Unit effects [Clock, Console, Network, Task] {
    let options = crawler.fetch_defaults()
    let initial = crawler.rate_empty()
    let first = await crawler.fetch(initial, "https://example.com/", options)
    let second = await crawler.fetch(first.state, "https://example.com/robots.txt", options)
    io.print_int(first.attempts)
    io.print_int(second.attempts)
    let _ = match second.result {
        Ok(reply) => io.print_int(reply.status),
        Err(_) => io.print("request failed"),
    }
}
```

The caller's manifest needs `[permissions]` with
`network = ["https://example.com:443"]`. Run with `scatto run --allow network`.
The rate limiter is request pacing. Choose permitted destinations in the caller.
Use the returned `state` for the next request, including after an error. Reusing
an older state or starting independent fetches from the same state creates
independent limits. When a surrounding task cancels a fetch there is no report
or updated state to pass on. For the lower-level `rate_wait` and `rate_record`
functions, obtain the key with `host_key(url)`.

- The default interval is 250 ms between attempt starts to the same hostname
  or IPv4 address. Changing ports stays in the same bucket. Different names
  stay independent even if they resolve to the same address. At 128 hosts,
  already tracked hosts can continue and new ones return `Rate(Limit)`.
- The default request timeout is 10 s and the body cap is 1 MiB. Configure a
  timeout from 1 to 60,000 ms, a body limit from 1 byte to 8 MiB and a minimum
  interval from 0 to 60,000 ms via `FetchOptions`.
- The default retry policy is up to three attempts with exponential backoff
  starting at 100 ms, up to 25 ms seeded jitter and a 2 s delay cap.
  Configure one to six total attempts via `RetryPolicy`. Set a different
  `seed` for independent clients when their retries should spread out.
- Only 408, 429, 500, 502, 503 and 504 and the transport errors `Connect` and
  `Timeout` are eligible. A valid `Retry-After` delta in seconds can extend
  the delay up to the cap. A date, duplicate, malformed or excessive value
  returns `Deferred(status)` where another attempt would otherwise run.
- URLs use lowercase ASCII `https://`, lowercase canonical DNS or decimal
  IPv4, and an optional port from 1 to 65,535. Ports have no leading zero.
  The URL is at most 8,192 bytes. Paths and queries support percent escapes.
  IPv6, Unicode, userinfo, fragments and redirect following are outside the
  current package interface.

## Install from a local checkout

Create a local registry from the root of the Scatto repository.

```sh
registry="$PWD/target/crawler-registry"
archive=archives/scatto-crawler-0.1.0.tar.gz
mkdir -p "$registry/archives"
COPYFILE_DISABLE=1 tar -czf "$registry/$archive" \
  -C packages/scatto-crawler scatto.toml src/lib.sctt
sha=$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$registry/$archive")
cat > "$registry/index.toml" <<EOF
schema = 1
[[package]]
name = "scatto-labs/scatto-crawler"
version = "0.1.0"
archive = "$archive"
sha256 = "$sha"
EOF
export SCATTO_REGISTRY="$registry"
```

From the application directory, run `scatto add scatto-labs/scatto-crawler@0.1.0`,
`scatto fetch` and `scatto check --locked --offline`. Use a toolchain with runtime
ABI 0.48.0 or later and its matching network adapter. Run `scatto test` from
`packages/scatto-crawler` to execute the pure policy fixtures.
