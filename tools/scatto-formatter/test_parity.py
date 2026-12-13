import io
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from run_pipeline import TARGET_DIR, format_source


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
SCATTO = os.environ.get("SCATTO_BIN", "scatto")
TOKEN_EXPORTER = TARGET_DIR / "debug/examples/fmt_tokens"
REFERENCE = [SCATTO, "fmt"]
if b"--engine" in subprocess.check_output([SCATTO, "fmt", "--help"]):
    REFERENCE.extend(["--engine", "rust"])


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
                run(REFERENCE, self.workspace)
                expected = self.source.read_bytes()
                self.assertEqual(actual, expected)
                self.assertEqual(self.render(), expected)

    def test_canonical_ending_uses_only_the_completion_marker(self):
        canonical = b"fn main() -> Unit {\n}\n"
        for ending in (b"", b" ", b"\n", b"\n\n"):
            with self.subTest(ending=ending):
                self.source.write_bytes(canonical[:-1] + ending)
                snapshot = run([TOKEN_EXPORTER, self.source], ROOT)
                markers = self.render_snapshot(snapshot)
                if ending == b"\n":
                    self.assertEqual(markers, b"true\n")
                else:
                    self.assertNotEqual(markers, b"true\n")
                self.assertEqual(
                    run([TOKEN_EXPORTER, "--apply", self.source], ROOT, markers),
                    canonical,
                )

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
        invalid_group = token_stream(3, [1 << 61], compact=True)
        self.assertIn(b"invalid packed token", self.render_snapshot(invalid_group))
        one = 15
        group = (1 << 60) | (one << 45) | (one << 30) | (one << 15) | one
        full = token_stream(1536, [group] * 384, compact=True)
        self.assertTrue(self.render_snapshot(full).endswith(b"true\n"))
        overfull = token_stream(1540, [group] * 385, compact=True)
        self.assertIn(b"invalid token count in frame", self.render_snapshot(overfull))

    def test_incomplete_streams_are_rejected(self):
        snapshot = token_stream(1, [1, 15])
        self.assertTrue(self.render_snapshot(snapshot[:-2]).endswith(b"invalid token stream terminator\n"))
        self.assertTrue(self.render_snapshot(snapshot[:-9]).endswith(b"truncated token frame\n"))
        self.assertTrue(self.render_snapshot(snapshot + b"x").endswith(b"invalid token stream terminator\n"))

        malformed_frame = "[é]".encode()
        snapshot = b"       1" + f"{len(malformed_frame) * 2:8d}".encode() + malformed_frame + b"       0"
        self.assertIn(b"invalid token frame", self.render_snapshot(snapshot))

        self.source.write_bytes(b"source")
        for plan, message in (
            (b"[[256]]\ntrue\n", "format edit changes source tokens"),
            (b"[[393217]]\n", "missing or oversized edit frame"),
            (b"[[-1]]\ntrue\n", "truncated wide format edit"),
            (b"[[16777216]]\ntrue\n", "invalid packed format edit"),
            (b" " * (64 * 1024 + 1) + b"\n", "missing or oversized edit frame"),
        ):
            with self.subTest(plan=plan), self.assertRaisesRegex(RuntimeError, message):
                run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan)

        self.source.write_text("è")
        with self.assertRaisesRegex(RuntimeError, "invalid format edit range"):
            run([TOKEN_EXPORTER, "--apply", self.source], ROOT, b"[[65537]]\ntrue\n")

    def test_wide_edits_preserve_large_ranges_and_layouts(self):
        source = b"x" * 300 + b"\t" * 400 + b"y"
        self.source.write_bytes(source)
        range_word = -1 - (300 * (1 << 25) + 400)
        layout = 8500 * 4 + 2
        plan = f"[[{range_word},{layout}]]\ntrue\n".encode()
        self.assertEqual(
            run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan),
            b"x" * 300 + b"\n\n" + b" " * 8500 + b"y",
        )

    def test_padding_checks_the_entire_gap(self):
        for size in (16, 4096, 4097):
            gap = b"\n" + b" " * size
            plan = f"[[{-1 - len(gap)},17]]\ntrue\n".encode()
            with self.subTest(size=size):
                self.source.write_bytes(gap + b"tail")
                self.assertEqual(run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan), b"\n    tail")
                self.source.write_bytes(gap[:-1] + b"xtail")
                with self.assertRaisesRegex(RuntimeError, "format edit changes source tokens"):
                    run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan)

    def test_grouped_edits_keep_order_and_validate_each_range(self):
        self.source.write_bytes(b"a\tb c\nd e f")

        def plan(edits):
            word = 1
            for gap, width, layout_code in edits:
                word = (word << 12) | (gap << 5) | (width << 3) | layout_code
            if len(edits) == 2:
                word += 1 << 24
            return f"[[{word}]]\ntrue\n".encode()

        edits = [(1, 1, 1), (1, 1, 2), (1, 1, 3), (1, 1, 0), (1, 1, 7)]
        expected = (
            b"a b\nc\nd e f",
            b"a b\nc\n\nd e f",
            b"a b\nc\n\nde f",
            b"a b\nc\n\nde\n\n        f",
        )
        for count, formatted in enumerate(expected, 2):
            with self.subTest(count=count):
                result = run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan(edits[:count]))
                self.assertEqual(result, formatted)

        with self.assertRaisesRegex(RuntimeError, "format edit changes source tokens"):
            run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan([(1, 1, 1), (1, 2, 2)]))

    def test_repeated_edits_keep_order_and_validate_each_range(self):
        def repeated(count, edit):
            return (1 << 40) | (count << 24) | edit

        def plan(*batches):
            return json.dumps(batches, separators=(",", ":")).encode() + b"\ntrue\n"

        self.source.write_bytes(b"a b c d")
        indent = (1 << 16) | (1 << 8) | 17
        output = run([TOKEN_EXPORTER, "--apply", self.source], ROOT, plan([repeated(3, indent)]))
        self.assertEqual(output, b"a\n    b\n    c\n    d")

        self.source.write_bytes(b"a bxc")
        for edits, message in (
            (plan([repeated(2, indent)]), "format edit changes source tokens"),
            (plan([repeated(1, indent)]), "invalid format edit run"),
            (plan([repeated(1537, 0)]), "too many repeated format edits"),
            (plan([repeated(768, 0)], [repeated(769, 0)]), "too many repeated format edits"),
        ):
            with self.subTest(edits=edits), self.assertRaisesRegex(RuntimeError, message):
                run([TOKEN_EXPORTER, "--apply", self.source], ROOT, edits)

    def test_renderer_keeps_wide_pairs_together_at_batch_boundaries(self):
        # Alternating widths keep the preceding edits in distinct words. The
        # first wide range arrives with one slot left, the second on a full batch.
        ordinary = [b"    // a\n", b"    // longer\n"] * 8
        wide = b" " * 300 + b"// wide\n"
        source = b"".join(ordinary[:15]) + wide + b"".join(ordinary[:14]) + wide
        source += (b"    // repeat\n" * 5 + b"  // short\n" + wide) * 100
        self.source.write_bytes(source)
        expected = b"".join(line.lstrip(b" ") for line in source.splitlines(keepends=True))
        self.assertEqual(self.render(), expected)

    def test_pipeline_shares_one_source_snapshot(self):
        run([SCATTO, "build"], ROOT)
        renderer = ROOT / "dist" / "program"
        source = b"fn main()->Unit {\r\n" + "\t// caffè  \r\n".encode() * 1100 + b"}"
        self.source.write_bytes(source)
        run(REFERENCE, self.workspace)
        expected = self.source.read_bytes()
        self.source.write_bytes(source)

        output = io.BytesIO()

        # Draining the FIFO proves the Rust worker has already read and validated the original.
        wrapper = self.workspace / "mutating-renderer"
        wrapper.write_text(
            "#!/bin/sh\nset -eu\n"
            '/bin/cat "$1" > "$1.saved"\n'
            f"printf 'fn broken( {{\\n' > {shlex.quote(str(self.source))}\n"
            f'exec {shlex.quote(str(renderer))} "$1.saved"\n'
        )
        wrapper.chmod(0o700)
        format_source(self.source, TOKEN_EXPORTER, wrapper, output)
        self.assertEqual(output.getvalue(), expected)

        failed_output = io.BytesIO()
        with self.assertRaisesRegex(RuntimeError, "E0002"):
            format_source(self.source, TOKEN_EXPORTER, renderer, failed_output)
        self.assertEqual(failed_output.getvalue(), b"")

        # The same cap selects file-backed staging or forces a spill after expansion.
        self.assertGreater(len(expected), len(source))
        for limit in (0, len(source)):
            with self.subTest(limit=limit), patch("run_pipeline.MAX_BUFFERED_OUTPUT_BYTES", limit):
                self.source.write_bytes(source)
                staged_output = io.BytesIO()
                format_source(self.source, TOKEN_EXPORTER, renderer, staged_output)
                self.assertEqual(staged_output.getvalue(), expected)

    def test_pipeline_withholds_output_if_renderer_exits_unsuccessfully(self):
        self.source.write_bytes(b"fn main() -> Unit {}\n")
        renderer = self.workspace / "failing-renderer"
        for script in ('exit 7', '/bin/cat "$1" > /dev/null\nprintf "true\\n"\nexit 7'):
            with self.subTest(script=script):
                renderer.write_text(f"#!/bin/sh\n{script}\n")
                renderer.chmod(0o700)
                result = subprocess.run(
                    [
                        sys.executable, "-B", ROOT / "run_pipeline.py", self.source,
                        "--exporter", TOKEN_EXPORTER, "--renderer", renderer,
                    ],
                    cwd=ROOT, capture_output=True, timeout=5,
                )
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")

    def test_extended_buffer_only_stages_unchanged_output_in_memory(self):
        run([SCATTO, "build"], ROOT)
        renderer = ROOT / "dist" / "program"
        canonical = b"fn example(x: Int) -> Int {\n    return x\n}\n"
        for source in (canonical, canonical.rstrip() + b" \n", canonical.replace(b"\n", b"\r\n")):
            with (
                self.subTest(source=source),
                patch("run_pipeline.MAX_BUFFERED_SOURCE_BYTES", 0),
                patch("run_pipeline.shutil.copyfileobj", wraps=shutil.copyfileobj) as copied,
            ):
                self.source.write_bytes(source)
                output = io.BytesIO()
                format_source(self.source, TOKEN_EXPORTER, renderer, output)
                self.assertEqual(output.getvalue(), canonical)
                self.assertEqual(copied.call_count, int(source != canonical))

    def test_pipeline_discards_buffered_output_on_failure(self):
        prefix = b"//" + b"x" * 9000 + b"\n"
        self.source.write_bytes(prefix + b"fn main() -> Unit {}\n")
        # A valid edit writes the prefix before apply sees the missing terminator.
        edit = -1 - (len(prefix) * (1 << 25))
        renderer = self.workspace / "incomplete-renderer"
        renderer.write_text(
            "#!/bin/sh\n"
            '/bin/cat "$1" > /dev/null\n'
            f"printf '%s\\n' '[[{edit},4]]'\n"
        )
        renderer.chmod(0o700)

        for limit in (0, len(prefix) * 2):
            with self.subTest(limit=limit), patch("run_pipeline.MAX_BUFFERED_SOURCE_BYTES", limit):
                output = io.BytesIO()
                with self.assertRaisesRegex(RuntimeError, "missing or oversized edit frame"):
                    format_source(self.source, TOKEN_EXPORTER, renderer, output)
                self.assertEqual(output.getvalue(), b"")


if __name__ == "__main__":
    unittest.main()
