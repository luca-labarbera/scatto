"""Integration tests against a private copy of the bundled CLI and renderer."""

import hashlib
import os
from pathlib import Path
import shlex
import shutil
import stat
import subprocess
import tempfile
import unittest

from run_pipeline import ROOT, TARGET_DIR


class ProjectFormatting(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        compiler = Path(os.environ.get("SCATTO_BIN", TARGET_DIR / "debug/scatto")).resolve()
        subprocess.run([compiler, "build", "--release", "--offline", "--locked"], cwd=ROOT, check=True)
        directory = tempfile.TemporaryDirectory(dir=TARGET_DIR)
        cls.addClassCleanup(directory.cleanup)
        cls.bin = Path(directory.name)
        cls.cli = cls.bin / "scatto"
        shutil.copy2(compiler, cls.cli)
        cls.native = cls.bin / "renderer"
        shutil.copy2(ROOT / "dist/program", cls.native)
        cls.renderer = cls.bin / "scatto-fmt"

    def setUp(self):
        directory = tempfile.TemporaryDirectory(dir=TARGET_DIR)
        self.addCleanup(directory.cleanup)
        self.project = Path(directory.name)
        (self.project / "src").mkdir()
        (self.project / "tests").mkdir()
        (self.project / "scatto.toml").write_text(
            '[package]\nname="parity"\nversion="0.1.0"\nedition="2026"\nkind="bin"\n'
        )
        self.main = self.project / "src/main.sctt"
        self.main.write_bytes(b"fn main()->Unit{\r\n}\r\n")
        self.main.chmod(0o640)
        self.renderer.unlink(missing_ok=True)
        shutil.copy2(self.native, self.renderer)

    def fmt(self, *args):
        process = subprocess.run(
            [self.cli, "fmt", *args], cwd=self.project, capture_output=True, timeout=30
        )
        return process.returncode, process.stdout, process.stderr

    def wrapper(self, body):
        self.renderer.write_text("#!/bin/sh\nset -eu\n" + body)
        self.renderer.chmod(0o700)

    def test_project_matches_rust_with_one_renderer(self):
        calls = self.project / "invocations"
        self.wrapper(
            f'echo started >> {shlex.quote(str(calls))}\n'
            f'exec {shlex.quote(str(self.native))} "$@"\n'
        )
        paths = [self.main]
        for i in range(31):
            path = self.project / ("tests" if i % 2 else "src") / f"part{i}.sctt"
            path.write_bytes(b"" if i == 0 else ("// caffè Ω\r\nfn f()->Int{\nreturn -1\n}\n" * 20).encode())
            paths.append(path)
        paths[2].write_bytes(b"fn f()->Unit{\r\r\n// mixed\r\r\n}\r\r\n")
        paths[3].write_bytes(b"fn f() -> Unit {\r\n}\r\n")
        original = [p.read_bytes() for p in paths]
        expected = self.fmt("--engine", "rust", "--check")
        self.assertEqual(expected[0], 1)
        self.assertEqual(self.fmt("--check", "--engine", "scatto"), expected)
        self.assertEqual(calls.read_text().splitlines(), ["started"])
        self.assertEqual([p.read_bytes() for p in paths], original)
        self.assertEqual(self.fmt("--engine", "rust"), (0, b"", b""))
        formatted = [p.read_bytes() for p in paths]
        for path, data in zip(paths, original):
            path.write_bytes(data)
        self.assertEqual(self.fmt("--engine", "scatto"), (0, b"", b""))
        self.assertEqual([p.read_bytes() for p in paths], formatted)
        self.assertEqual(stat.S_IMODE(self.main.stat().st_mode), 0o640)
        self.assertEqual(self.fmt("--engine", "scatto", "--check"), (0, b"", b""))

    def test_renderer_can_open_after_a_short_token_stream_is_written(self):
        self.wrapper(f'/bin/sleep 0.05\nexec {shlex.quote(str(self.native))} "$@"\n')
        expected = self.fmt("--engine", "rust", "--check")
        self.assertEqual(expected, (1, b"src/main.sctt\n", b""))
        self.assertEqual(self.fmt("--engine", "scatto", "--check"), expected)

    def test_diagnostics_and_symlinks_abort_every_write(self):
        original = self.main.read_bytes()
        bad = self.project / "tests/broken.sctt"
        bad.write_text("fn broken( {\n")
        other = self.project / "src/other.sctt"
        other.write_text("fn bad( {\n")
        expected = self.fmt("--engine", "rust")
        self.assertIn(b"E0002", expected[2])
        self.assertIn(b"tests/broken.sctt:bytes", expected[2])
        self.assertIn(b"src/other.sctt:bytes", expected[2])
        self.assertEqual(self.fmt("--engine", "scatto"), expected)
        bad.unlink()
        other.unlink()
        bad.symlink_to(self.main)
        expected = self.fmt("--engine", "rust")
        self.assertEqual(expected[0], 2)
        self.assertEqual(self.fmt("--engine", "scatto"), expected)
        self.assertEqual(self.main.read_bytes(), original)

    def test_expansion_beyond_wire_limit_replays_the_same_sources(self):
        # The in-process formatter can produce more than the transport cap.
        # Compare hashes to keep the test process independent of output size.
        data = b"fn main()->Unit{\n" + b"if true{\n" * 80 + b"//x\n" * 210000 + b"}\n" * 81
        hashes = []
        for engine in ("rust", "scatto"):
            self.main.write_bytes(data)
            self.assertEqual(self.fmt("--engine", engine, "--check"), (1, b"src/main.sctt\n", b""))
            self.assertEqual(self.main.read_bytes(), data)
            self.assertEqual(self.fmt("--engine", engine), (0, b"", b""))
            self.assertGreater(self.main.stat().st_size, 64 * 1024 * 1024)
            digest = hashlib.sha256()
            with self.main.open("rb") as formatted:
                for chunk in iter(lambda: formatted.read(65536), b""):
                    digest.update(chunk)
            hashes.append(digest.digest())
        self.assertEqual(*hashes)

    def test_auto_selection_and_failure_are_atomic(self):
        self.wrapper('exit 7\n')
        self.assertEqual(self.fmt("--check"), self.fmt("--check", "--engine", "rust"))
        self.main.write_bytes(b"fn main()->Unit{\n" + b"// abcdefgh\n" * 50000 + b"}\n")
        original = self.main.read_bytes()
        self.assertEqual(self.fmt()[0], 70)
        for response in ("invalid", "ready\\ntrue", "ready\\ntrue\\ndone\\nextra"):
            self.wrapper(f'(exec 3< "$1"; printf "{response}\\n"; /bin/cat <&3 > /dev/null)\n')
            self.assertEqual(self.fmt()[0], 70)
            self.assertEqual(self.main.read_bytes(), original)
        self.renderer.unlink()
        self.assertEqual(self.fmt("--engine", "scatto")[0], 70)
        self.assertEqual(self.fmt("--check"), self.fmt("--check", "--engine", "rust"))


if __name__ == "__main__":
    unittest.main()
