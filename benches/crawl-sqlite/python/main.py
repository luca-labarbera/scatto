#!/usr/bin/env python3
"""Sequential HTTP link crawler that persists each page to SQLite."""

import http.client
import json
import sqlite3
import ssl
import sys
import time
from urllib.parse import urlsplit

BATCH_SIZE = 16


def persist_batch(connection: sqlite3.Connection, insert: sqlite3.Cursor, batch: list[tuple[int, str]]) -> None:
    connection.execute("BEGIN")
    try:
        for page_id, value in batch:
            insert.execute(
                "INSERT INTO pages(id, value) VALUES (?, ?)", (page_id, value)
            )
        connection.commit()
    except BaseException:
        connection.rollback()
        raise


def main(database_path: str, seed_url: str, ca_path: str, profile: str) -> None:
    if profile not in {"close", "keep-alive"}:
        raise ValueError("HTTP profile must be close or keep-alive")
    context = ssl.create_default_context(cafile=ca_path)
    sqlite_open_started = time.perf_counter()
    connection = sqlite3.connect(database_path, timeout=10, isolation_level=None)
    connection.execute("CREATE TABLE pages (id INTEGER PRIMARY KEY, value TEXT NOT NULL)")
    insert = connection.cursor()
    sqlite_open_ms = (time.perf_counter() - sqlite_open_started) * 1000

    url = seed_url
    count = checksum = 0
    fetch_ms = json_decode_ms = sqlite_insert_ms = 0.0
    http_connection = None
    http_origin = None
    http_idle_since = None
    batch: list[tuple[int, str]] = []
    try:
        while url:
            parsed = urlsplit(url)
            if parsed.scheme != "https" or not parsed.hostname:
                raise RuntimeError("crawler only supports HTTPS URLs")
            origin = (parsed.hostname, parsed.port or 443)
            expired = (
                profile == "keep-alive"
                and http_idle_since is not None
                and time.monotonic() - http_idle_since >= 15
            )
            if http_connection is None or http_origin != origin or profile == "close" or expired:
                if http_connection is not None:
                    http_connection.close()
                http_connection = http.client.HTTPSConnection(
                    origin[0], origin[1], context=context, timeout=10
                )
                http_origin = origin
                http_idle_since = None

            target = parsed.path or "/"
            if parsed.query:
                target += "?" + parsed.query
            headers = {"Connection": "close" if profile == "close" else "keep-alive"}
            fetch_started = time.perf_counter()
            http_connection.request("GET", target, headers=headers)
            response = http_connection.getresponse()
            if response.status != 200:
                response.close()
                raise RuntimeError(f"HTTP status {response.status}")
            body = response.read(1_052_673)
            response.close()
            fetch_ms += (time.perf_counter() - fetch_started) * 1000
            if profile == "close":
                http_connection.close()
                http_connection = None
                http_origin = None
            else:
                http_idle_since = time.monotonic()
            if len(body) > 1_052_672:
                raise RuntimeError("response body exceeds 1052672 bytes")

            decode_started = time.perf_counter()
            item = json.loads(body)
            page_id = int(item["id"])
            value = str(item["value"])
            url = str(item["next"])
            json_decode_ms += (time.perf_counter() - decode_started) * 1000
            if page_id < 1 or not value:
                raise RuntimeError("invalid page payload")

            batch.append((page_id, value))
            count += 1
            checksum += page_id
            if len(batch) == BATCH_SIZE:
                insert_started = time.perf_counter()
                persist_batch(connection, insert, batch)
                sqlite_insert_ms += (time.perf_counter() - insert_started) * 1000
                batch.clear()
            if count > 10_000:
                raise RuntimeError("crawl page limit exceeded")

        if batch:
            insert_started = time.perf_counter()
            persist_batch(connection, insert, batch)
            sqlite_insert_ms += (time.perf_counter() - insert_started) * 1000

        verify_started = time.perf_counter()
        stored_count, stored_sum, sqlite_version = connection.execute(
            "SELECT count(*), coalesce(sum(id), 0), sqlite_version() FROM pages"
        ).fetchone()
        if (stored_count, stored_sum) != (count, checksum):
            raise RuntimeError("SQLite verification mismatch")
        sqlite_verify_ms = (time.perf_counter() - verify_started) * 1000
        print(stored_count)
        print(stored_sum)
        print(sqlite_version)
        print(f"{fetch_ms:.3f}")
        print(f"{json_decode_ms:.3f}")
        print(f"{sqlite_open_ms:.3f}")
        print(f"{sqlite_insert_ms:.3f}")
        print(f"{sqlite_verify_ms:.3f}")
    finally:
        if http_connection is not None:
            http_connection.close()
        connection.close()


if __name__ == "__main__":
    if len(sys.argv) != 5:
        raise SystemExit("usage: crawler DATABASE SEED_URL CA_PEM HTTP_PROFILE")
    main(*sys.argv[1:])
