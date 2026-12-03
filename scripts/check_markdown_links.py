#!/usr/bin/env python3
"""Check that repository-local Markdown links point to existing files."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
LINK = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
EXCLUDED = {".git", ".cache", "target", "dist"}


def markdown_files() -> list[Path]:
    return [
        path
        for path in ROOT.rglob("*.md")
        if not any(part in EXCLUDED or part.startswith("target-") for part in path.relative_to(ROOT).parts)
        and ".scatto" not in path.relative_to(ROOT).parts
    ]


def check(path: Path) -> list[str]:
    errors: list[str] = []
    in_fence = False
    for line_number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if line.lstrip().startswith("```") or line.lstrip().startswith("~~~"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        for match in LINK.finditer(line):
            target = match.group(1).split(maxsplit=1)[0].strip("<>")
            if not target or target.startswith("#") or re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*:", target):
                continue
            destination = unquote(target.split("#", 1)[0].split("?", 1)[0])
            if destination and not (path.parent / destination).resolve().exists():
                errors.append(f"{path.relative_to(ROOT)}:{line_number}: missing {target}")
    return errors


def main() -> int:
    files = markdown_files()
    errors = [error for path in files for error in check(path)]
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Checked repository-local Markdown links in {len(files)} files.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
