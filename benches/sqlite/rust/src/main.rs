use rusqlite::{Connection, OpenFlags, params};
use std::env;

const READS: i64 = 2_000;
const WRITES: i64 = 128;
const POINT_READ_SQL: &str = "SELECT amount FROM bench_rows WHERE id = ?1 AND kind = ?2";
const SCALAR_POINT_READ_SQL: &str = "SELECT amount FROM bench_rows WHERE id = ? AND kind = ?";

fn amount(id: i64) -> i64 {
    (id * 37 + 11) % 10_007
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let timed = arguments.iter().any(|arg| arg == "--timed");
    let scalar_read = arguments.iter().any(|arg| arg == "--scalar-read");
    let cached = arguments.iter().any(|arg| arg == "--cached");
    let path = arguments
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .ok_or("expected database path")?;
    let db = if scalar_read {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?
    } else {
        Connection::open(path)?
    };
    if cached {
        db.set_prepared_statement_cache_capacity(1);
    }
    let (sqlite_version, sqlite_source_id): (String, String) =
        db.query_row("SELECT sqlite_version(), sqlite_source_id()", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut read_checksum = 0i64;
    let point_read_sql = if scalar_read {
        SCALAR_POINT_READ_SQL
    } else {
        POINT_READ_SQL
    };
    for i in 0..READS {
        let id = (i * 7_919) % 10_000 + 1;
        let value: i64 = if cached {
            let mut statement = db.prepare_cached(point_read_sql)?;
            statement.query_row(params![id, id % 17], |r| r.get(0))?
        } else {
            db.query_row(point_read_sql, params![id, id % 17], |r| r.get(0))?
        };
        read_checksum += value;
    }
    if scalar_read {
        println!(
            "{{\"sqlite_version\":\"{sqlite_version}\",\"sqlite_source_id\":\"{sqlite_source_id}\",\"compile_options\":[],\"read_checksum\":{read_checksum}}}"
        );
        return Ok(());
    }
    for i in 0..WRITES {
        let id = 10_001 + i;
        db.execute(
            "INSERT INTO bench_rows(id, kind, amount, note) VALUES (?1, ?2, ?3, ?4)",
            params![id, id % 17, amount(id), "inserted"],
        )?;
    }
    db.execute(
        "UPDATE bench_rows SET amount = amount + ?1, note = note || ?2 WHERE id BETWEEN ?3 AND ?4",
        params![7, "-u", 1, WRITES],
    )?;
    let (row_count, total): (i64, i64) =
        db.query_row("SELECT count(*), sum(amount) FROM bench_rows", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let (probe_amount, probe_note): (i64, String) = db.query_row(
        "SELECT amount, note FROM bench_rows WHERE id = ?1",
        [1],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut compile_options = Vec::new();
    if !timed {
        let mut option_index = 0;
        loop {
            let option: String = db.query_row(
                "SELECT coalesce(sqlite_compileoption_get(?), '')",
                [option_index],
                |row| row.get(0),
            )?;
            if option.is_empty() {
                break;
            }
            compile_options.push(option);
            option_index += 1;
        }
    }
    compile_options.sort();
    let compile_options = compile_options
        .iter()
        .map(|value| format!("\"{value}\""))
        .collect::<Vec<_>>()
        .join(",");
    println!(
        "{{\"sqlite_version\":\"{sqlite_version}\",\"sqlite_source_id\":\"{sqlite_source_id}\",\"compile_options\":[{compile_options}],\"read_checksum\":{read_checksum},\"row_count\":{row_count},\"sum\":{total},\"probe_amount\":{probe_amount},\"probe_note\":\"{probe_note}\"}}"
    );
    Ok(())
}
