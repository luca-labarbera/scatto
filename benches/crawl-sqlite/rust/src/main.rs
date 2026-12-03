use std::{env, fs, time::Instant};

use rusqlite::{Connection, params};
use scatto_net::{Client, PoolOptions, RequestOptions, body_text};

const BATCH_SIZE: usize = 16;

fn persist_batch(db: &mut Connection, batch: &[(i64, String)]) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    {
        let mut insert = tx.prepare_cached("INSERT INTO pages(id, value) VALUES (?1, ?2)")?;
        for (id, value) in batch {
            insert.execute(params![id, value])?;
        }
    }
    tx.commit()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let database_path = args.next().ok_or("missing SQLite path")?;
    let seed_url = args.next().ok_or("missing seed URL")?;
    let ca_path = args.next().ok_or("missing CA path")?;
    let profile = args.next().ok_or("missing HTTP profile")?;
    let keep_alive = match profile.as_str() {
        "close" => false,
        "keep-alive" => true,
        _ => return Err("HTTP profile must be close or keep-alive".into()),
    };
    let pool = PoolOptions {
        max_idle_connections: usize::from(keep_alive),
        max_idle_connections_per_host: usize::from(keep_alive),
        max_idle_age_ms: 15_000,
    };
    let client = Client::test_ca_with_pool(&fs::read(ca_path)?, pool)?;
    let sqlite_open_started = Instant::now();
    let mut db = Connection::open(&database_path)?;
    db.execute(
        "CREATE TABLE pages (id INTEGER PRIMARY KEY, value TEXT NOT NULL)",
        [],
    )?;
    let sqlite_open_ms = sqlite_open_started.elapsed().as_secs_f64() * 1000.0;
    let mut sqlite_insert_ms = 0.0;
    let mut url = seed_url;
    let mut count = 0i64;
    let mut checksum = 0i64;
    let mut fetch_ms = 0.0;
    let mut json_decode_ms = 0.0;
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    while !url.is_empty() {
        let fetch_started = Instant::now();
        let response = client.get(
            &url,
            RequestOptions {
                timeout_ms: 10_000,
                max_redirects: 0,
                max_body_bytes: 1_052_672,
                headers: Vec::new(),
            },
        )?;
        let body = body_text(&response)?;
        fetch_ms += fetch_started.elapsed().as_secs_f64() * 1000.0;
        let decode_started = Instant::now();
        let page: serde_json::Value = serde_json::from_str(&body)?;
        let id = page["id"].as_i64().ok_or("missing page id")?;
        let value = page["value"].as_str().ok_or("missing page value")?;
        url = page["next"].as_str().ok_or("missing next link")?.to_owned();
        json_decode_ms += decode_started.elapsed().as_secs_f64() * 1000.0;
        batch.push((id, value.to_owned()));
        count += 1;
        checksum += id;
        if batch.len() == BATCH_SIZE {
            let insert_started = Instant::now();
            persist_batch(&mut db, &batch)?;
            sqlite_insert_ms += insert_started.elapsed().as_secs_f64() * 1000.0;
            batch.clear();
        }
        if count > 10_000 {
            return Err("crawl page limit exceeded".into());
        }
    }
    if !batch.is_empty() {
        let insert_started = Instant::now();
        persist_batch(&mut db, &batch)?;
        sqlite_insert_ms += insert_started.elapsed().as_secs_f64() * 1000.0;
    }
    let verify_started = Instant::now();
    let (stored_count, stored_sum, sqlite_version): (i64, i64, String) = db.query_row(
        "SELECT count(*), coalesce(sum(id), 0), sqlite_version() FROM pages",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if (stored_count, stored_sum) != (count, checksum) {
        return Err("SQLite verification mismatch".into());
    }
    let sqlite_verify_ms = verify_started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "{stored_count}\n{stored_sum}\n{sqlite_version}\n{fetch_ms:.3}\n{json_decode_ms:.3}\n{sqlite_open_ms:.3}\n{sqlite_insert_ms:.3}\n{sqlite_verify_ms:.3}"
    );
    Ok(())
}
