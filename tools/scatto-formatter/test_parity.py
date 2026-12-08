import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from run_pipeline import connect_writer, format_source


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
SCATTO = os.environ.get("SCATTO_BIN", "scatto")
TOKEN_EXPORTER = REPO / "target/debug/examples/fmt_tokens"


def run(command, cwd, input_data=None):
    result = subprocess.run(command, cwd=cwd, input=input_data, capture_output=True)
    if result.returncode:
        raise RuntimeError(result.stderr.decode("utf-8", errors="replace"))
    return result.stdout


def token_stream(source_bytes, *frames, compact=False):
    def prefix(length):
        return f"{length:8d}".encode()

    encoded = [json.dumps(frame, separators=(",", ":")).encode() for frame in frames]
    return (
        prefix(source_bytes)
        + b"".join(prefix(len(frame) * 2 + (not compact)) + frame for frame in encoded)
        + prefix(0)
    )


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
        tokens = self.workspace / "tokens"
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
        return run([TOKEN_EXPORTER, "--apply", self.source], ROOT, raw_plan)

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
            "wide token frame": b"fn main()->Unit {\n" + b" " * 300 + b"//" + b"x" * 500 + b" " * 40 + b"\n}\n",
            "prototype": (ROOT / "src/main.sctt").read_bytes(),
            "large": b"".join(
                f"fn f_{i}(x:Int)->Int{{\n\t// preserve this comment\nlet y=x+ -1\nreturn ( y*2 )\n}}\n".encode()
                for i in range(10_000)
            ),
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
        # Two adjacent two-byte identifiers do not fit in the declared source.
        snapshot = token_stream(3, [2, 15], [2, 15])
        self.assertTrue(self.render_snapshot(snapshot).endswith(b"invalid token range\n"))
        odd = token_stream(3, [2])
        self.assertIn(b"invalid token count in frame", self.render_snapshot(odd))
        invalid_compact = token_stream(3, [1 << 30], compact=True)
        self.assertIn(b"invalid packed token", self.render_snapshot(invalid_compact))

    def test_incomplete_streams_are_rejected(self):
        snapshot = token_stream(1, [1, 15])
        self.assertTrue(self.render_snapshot(snapshot[:-2]).endswith(b"invalid token stream terminator\n"))
        self.assertTrue(self.render_snapshot(snapshot[:-9]).endswith(b"truncated token frame\n"))
        self.assertTrue(self.render_snapshot(snapshot + b"x").endswith(b"invalid token stream terminator\n"))

        self.source.write_bytes(b"source")
        for plan, message in (
            (b"[[[1,0]]]\ntrue\n", "format edit changes source tokens"),
            (b"[[[201326592,1]]]\n", "missing or oversized edit frame"),
            (b" " * (64 * 1024 + 1) + b"\n", "missing or oversized edit frame"),
        ):
            with self.subTest(plan=plan), self.assertRaisesRegex(RuntimeError, message):
                run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan)

        self.source.write_text("è")
        with self.assertRaisesRegex(RuntimeError, "invalid format edit range"):
            run([TOKEN_EXPORTER, "--apply", self.source], ROOT, b"[[[33554432,1]]]\ntrue\n")

    def test_pipeline_matches_rust_and_withholds_failed_output(self):
        run([SCATTO, "build"], ROOT)
        renderer = ROOT / "dist" / "program"
        source = b"fn main()->Unit {\r\n" + "\t// caffè  \r\n".encode() * 1100 + b"}"
        self.source.write_bytes(source)
        run([SCATTO, "fmt"], self.workspace)
        expected = self.source.read_bytes()
        self.source.write_bytes(source)

        output = io.BytesIO()

        def change_original(fifo, reader):
            self.source.write_text("fn broken( {\n")
            return connect_writer(fifo, reader)

        with patch("run_pipeline.connect_writer", side_effect=change_original):
            format_source(self.source, TOKEN_EXPORTER, renderer, output)
        self.assertEqual(output.getvalue(), expected)

        failed_output = io.BytesIO()
        with self.assertRaisesRegex(RuntimeError, "E0002"):
            format_source(self.source, TOKEN_EXPORTER, renderer, failed_output)
        self.assertEqual(failed_output.getvalue(), b"")


if __name__ == "__main__":
    unittest.main()
