import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
SCATTO = os.environ.get("SCATTO_BIN", "scatto")
TOKEN_EXPORTER = REPO / "target/debug/examples/fmt_tokens"


def run(command, cwd):
    result = subprocess.run(command, cwd=cwd, capture_output=True)
    if result.returncode:
        raise RuntimeError(result.stderr.decode("utf-8", errors="replace"))
    return result.stdout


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

    def render(self):
        tokens = self.workspace / "tokens.json"
        tokens.write_bytes(run([TOKEN_EXPORTER, self.source], ROOT))
        raw_plan = run(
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
        plan = json.loads(raw_plan)
        output = "".join(plan["fragments"]).encode("utf-8")
        trim = plan["trim_bytes"]
        self.assertTrue(0 <= trim <= len(output))
        output = output[: len(output) - trim]
        if plan["final_newline"]:
            output += b"\n"
        return output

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


if __name__ == "__main__":
    unittest.main()
