#!/usr/bin/env python3
"""Write the ABI/target/hash sidecar consumed by scatto-release package."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
ABI_SOURCE = ROOT / "crates" / "scatto-abi" / "src" / "sqlite.rs"
ARCHIVE_NAME = "libscatto_sqlite_adapter.a"
TARGETS = {"aarch64-apple-darwin", "x86_64-unknown-linux-gnu"}
ABI_PATTERN = re.compile(rb"pub const SQLITE_ADAPTER_ABI_VERSION: u64 = ([0-9]+);")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--target", required=True, choices=sorted(TARGETS))
    args = parser.parse_args()

    archive = args.archive.resolve(strict=True)
    if archive.name != ARCHIVE_NAME or not archive.is_file():
        parser.error(f"--archive must be a regular {ARCHIVE_NAME} file")

    abi_source = ABI_SOURCE.read_bytes()
    matches = ABI_PATTERN.findall(abi_source)
    if len(matches) != 1:
        parser.error(f"expected exactly one SQLite adapter ABI declaration in {ABI_SOURCE}")
    sqlite_abi = int(matches[0])
    metadata = {
        "schema": 1,
        "target": args.target,
        "sqlite_abi": sqlite_abi,
        "archive_sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
    }
    destination = Path(f"{archive}.metadata.json")
    encoded = (json.dumps(metadata, indent=2, sort_keys=True) + "\n").encode("utf-8")
    descriptor, temporary_name = tempfile.mkstemp(
        prefix=f".{destination.name}.", suffix=".tmp", dir=destination.parent
    )
    try:
        with os.fdopen(descriptor, "wb") as output:
            output.write(encoded)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary_name, destination)
    finally:
        try:
            os.unlink(temporary_name)
        except FileNotFoundError:
            pass
    print(destination)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
