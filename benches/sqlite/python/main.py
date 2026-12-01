import json
import sqlite3
import sys
from pathlib import Path

READS = 2_000
WRITES = 128


def amount(row_id):
    return (row_id * 37 + 11) % 10_007


def main(path, include_compile_options=True, scalar_read=False, cached=False):
    database = f"file:{Path(path).as_posix()}?mode=ro" if scalar_read else path
    db = sqlite3.connect(
        database,
        uri=scalar_read,
        isolation_level=None,
        cached_statements=1 if cached else 0,
    )
    version, source_id = db.execute("SELECT sqlite_version(), sqlite_source_id()").fetchone()
    compile_options = []
    if include_compile_options:
        option_index = 0
        while True:
            option = db.execute(
                "SELECT coalesce(sqlite_compileoption_get(?), '')", (option_index,)
            ).fetchone()[0]
            if not option:
                break
            compile_options.append(option)
            option_index += 1
    compile_options.sort()
    read_checksum = 0
    for i in range(READS):
        row_id = (i * 7_919) % 10_000 + 1
        read_checksum += db.execute(
            "SELECT amount FROM bench_rows WHERE id = ? AND kind = ?",
            (row_id, row_id % 17),
        ).fetchone()[0]
    if scalar_read:
        print(json.dumps({
            "sqlite_version": version,
            "sqlite_source_id": source_id,
            "compile_options": compile_options,
            "read_checksum": read_checksum,
        }, separators=(",", ":")))
        db.close()
        return
    for i in range(WRITES):
        row_id = 10_001 + i
        db.execute(
            "INSERT INTO bench_rows(id, kind, amount, note) VALUES (?, ?, ?, ?)",
            (row_id, row_id % 17, amount(row_id), "inserted"),
        )
    db.execute(
        "UPDATE bench_rows SET amount = amount + ?, note = note || ? WHERE id BETWEEN ? AND ?",
        (7, "-u", 1, WRITES),
    )
    row_count, total = db.execute("SELECT count(*), sum(amount) FROM bench_rows").fetchone()
    probe_amount, probe_note = db.execute(
        "SELECT amount, note FROM bench_rows WHERE id = ?", (1,)
    ).fetchone()
    print(json.dumps({
        "sqlite_version": version,
        "sqlite_source_id": source_id,
        "compile_options": compile_options,
        "read_checksum": read_checksum,
        "row_count": row_count,
        "sum": total,
        "probe_amount": probe_amount,
        "probe_note": probe_note,
    }, separators=(",", ":")))
    db.close()


if __name__ == "__main__":
    arguments = sys.argv[1:]
    timed = "--timed" in arguments
    scalar_read = "--scalar-read" in arguments
    cached = "--cached" in arguments
    path = next(argument for argument in arguments if not argument.startswith("--"))
    main(path, include_compile_options=not timed, scalar_read=scalar_read, cached=cached)
