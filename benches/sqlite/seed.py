#!/usr/bin/env python3
"""Build the deterministic SQLite database shared by all benchmark runners."""

import argparse
import sqlite3


ROWS = 10_000


def amount_for(row_id: int) -> int:
    return (row_id * 37 + 11) % 10_007


def kind_for(row_id: int) -> int:
    return row_id % 17


def note_for(row_id: int) -> str:
    return f"record-{row_id:05d}"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    db = sqlite3.connect(args.output)
    db.execute("PRAGMA journal_mode=DELETE")
    db.execute("PRAGMA synchronous=FULL")
    db.execute("CREATE TABLE bench_rows (id INTEGER PRIMARY KEY, kind INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL)")
    db.executemany(
        "INSERT INTO bench_rows(id, kind, amount, note) VALUES (?, ?, ?, ?)",
        ((i, kind_for(i), amount_for(i), note_for(i)) for i in range(1, ROWS + 1)),
    )
    db.commit()
    db.close()


if __name__ == "__main__":
    main()
