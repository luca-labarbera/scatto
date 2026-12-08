import json
from itertools import chain
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
SCATTO = os.environ.get("SCATTO_BIN", "scatto")
TOKEN_EXPORTER = REPO / "target/debug/examples/fmt_tokens"
MAX_FORMAT_BYTES = 64 * 1024 * 1024


def run(command, cwd):
    result = subprocess.run(command, cwd=cwd, capture_output=True)
    if result.returncode:
        raise RuntimeError(result.stderr.decode("utf-8", errors="replace"))
    return result.stdout


def apply_edits(source, edits):
    source = source.replace(b"\r\n", b"\n")
    output = bytearray()
    cursor = 0
    for start, end, lines, spaces in edits:
        if not (cursor <= start <= end <= len(source) and 0 <= lines <= 2 and spaces >= 0):
            raise ValueError(f"invalid format edit {start, end, lines, spaces}")
        if source[start:end].strip(b" \t\n"):
            raise ValueError(f"format edit changes source tokens at {start}:{end}")
        if len(output) + start - cursor + lines + spaces > MAX_FORMAT_BYTES:
            raise ValueError("format output exceeds 64 MiB")
        output.extend(source[cursor:start])
        output.extend(b"\n" * lines)
        output.extend(b" " * spaces)
        cursor = end
    if len(output) + len(source) - cursor > MAX_FORMAT_BYTES:
        raise ValueError("format output exceeds 64 MiB")
    output.extend(source[cursor:])
    return bytes(output)


class FormatterParityTests(unittest.TestCase):
    def setUp(self):
        inputs = ROOT / ".scatto" / "inputs"
        inputs.mkdir(parents=True, exist_ok=True)
        directory = tempfile.TemporaryDirectory(dir=inputs)
        self.addCleanup(directory.cleanup)
        self.workspace = Path(directory.name)
        self.source = self.workspace / "src/main.sctt"
        self.source.parent.mkdir()
        (self.workspace / "scatto.toml").write_text(
            '[package]\nname = "fixture"\nversion = "0.1.0"\nedition = "2026"\nkind = "bin"\n'
        )

    def render_snapshot(self, snapshot):
        tokens = self.workspace / "tokens.json"
        tokens.write_bytes(snapshot)
        return run(
            [
                SCATTO,
                "run",
                "--allow",
                "env",
                "--allow",
                "filesystem_read",
                "--",
                tokens.relative_to(ROOT),
            ],
            ROOT,
        )

    def render(self):
        snapshot = run([TOKEN_EXPORTER, self.source], ROOT)
        raw_plan = self.render_snapshot(snapshot)
        return apply_edits(self.source.read_bytes(), chain.from_iterable(json.loads(raw_plan)))

    def test_rust_parity_and_idempotence(self):
        golden = REPO / "fixtures/fmt/surface.sctt"
        fixtures = {
            "golden": golden.read_bytes(),
            "whitespace": b" \n\n\t\n",
            "comments": (
                "/// docs è  \r\nfn main()->Unit{// fine Ω  \r\n"
                "/* inline é */ let x=-1\r\n!false\r\n}\r\n// ciao 🌍  "
            ).encode(),
            "delimiters": (
                b"\nfn main()->Unit effects [Console]{\n\n\n"
                b" io.print_int(\n1- -2\n)\n}\n\n"
            ),
            "typed hole": b"fn main()->Int{\nreturn   ??calculate\n}\n",
            "mixed gaps": b" \t\nfn main ( ) -> Unit { \n \t\n\n\tlet x\t=\t( -1 ) ; \t\n}\t  ",
            "many lines": b"fn main()->Unit {\n" + b"\t// example\n" * 1000 + b"}",
            "prototype": (ROOT / "src/main.sctt").read_bytes(),
        }
        for name, source in fixtures.items():
            with self.subTest(name=name):
                self.source.write_bytes(source)
                actual = self.render()
                run([SCATTO, "fmt"], self.workspace)
                expected = self.source.read_bytes()
                self.assertEqual(actual, expected)
                self.assertEqual(self.render(), expected)

    def test_invalid_source_stays_at_the_parser(self):
        self.source.write_text("fn main( {\n")
        result = subprocess.run([TOKEN_EXPORTER, self.source], cwd=ROOT, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"E0002[", result.stderr)

    def test_invalid_token_offsets_are_rejected(self):
        snapshot = b'{"source_bytes":3,"tokens":[[15,0,2,0,0],[15,1,3,0,0]]}'
        self.assertEqual(self.render_snapshot(snapshot), b"invalid token range\n")
        with self.assertRaisesRegex(ValueError, "format edit changes source tokens"):
            apply_edits(b"source", [(0, 1, 0, 0)])


if __name__ == "__main__":
    unittest.main()
