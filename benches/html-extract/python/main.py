#!/usr/bin/env python3
"""Parse and extract the benchmark page 20 times, emitting the final result."""

import sys
import time
from pathlib import Path

from bs4 import BeautifulSoup


def main(path: str) -> None:
    source = Path(path).read_text(encoding="utf-8")
    output: list[str] = []
    started = time.perf_counter_ns()
    for _ in range(20):
        document = BeautifulSoup(source, "html.parser")
        nodes = document.select("article.is-latest-news h3 a[href]")
        output = []
        for node in nodes:
            output.extend((node.get("href", "missing-href"), node.get_text("", strip=False)))
    elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000
    print(len(output) // 2)
    print("\n".join(output))
    print(f"{elapsed_ms:.6f}")


if __name__ == "__main__":
    main(sys.argv[1])
