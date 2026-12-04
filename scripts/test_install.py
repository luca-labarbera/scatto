#!/usr/bin/env python3
"""Offline integration tests for scripts/install.sh."""

from __future__ import annotations

import hashlib
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "scripts/install.sh"
TARGET = "aarch64-apple-darwin"
VERSION = "0.1.0"
ARCHIVE_NAME = f"scatto-{VERSION}-{TARGET}.tar.gz"
ARCHIVE_ROOT = f"scatto-{VERSION}-{TARGET}"


def make_archive(path: Path, *, traversal: bool = False, symlink: bool = False) -> bytes:
    compiler = b"#!/bin/sh\nprintf 'compiler-ok\\n'\n"
    with tarfile.open(path, "w:gz") as archive:
        for name, body, mode in [
            (f"{ARCHIVE_ROOT}/bin/scatto", compiler, 0o755),
            (f"{ARCHIVE_ROOT}/bin/libscatto_runtime.a", b"runtime", 0o644),
            (f"{ARCHIVE_ROOT}/README.md", b"fixture", 0o644),
        ]:
            import io

            info = tarfile.TarInfo(name)
            info.size = len(body)
            info.mode = mode
            archive.addfile(info, io.BytesIO(body))
        if traversal:
            import io

            info = tarfile.TarInfo("../escape")
            info.size = 4
            archive.addfile(info, io.BytesIO(b"nope"))
        if symlink:
            info = tarfile.TarInfo(f"{ARCHIVE_ROOT}/bin/link")
            info.type = tarfile.SYMTYPE
            info.linkname = "../../../../tmp/installer-escape"
            archive.addfile(info)
    return hashlib.sha256(path.read_bytes()).hexdigest().encode()


class InstallerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.fixtures = self.root / "fixtures"
        self.fixtures.mkdir()
        self.fake_bin = self.root / "fake-bin"
        self.fake_bin.mkdir()
        self.home = self.root / "home"
        self.home.mkdir()
        self.prefix = self.home / ".local"

        uname = self.fake_bin / "uname"
        uname.write_text(
            "#!/bin/sh\n"
            "case \"$1\" in\n"
            "  -s) printf 'Darwin\\n' ;;\n"
            "  -m) printf 'arm64\\n' ;;\n"
            "  *) exit 2 ;;\n"
            "esac\n",
            encoding="utf-8",
        )
        uname.chmod(0o755)

        curl = self.fake_bin / "curl"
        curl.write_text(
            "#!/bin/sh\n"
            "out=\nurl=\n"
            "while [ $# -gt 0 ]; do\n"
            "  if [ \"$1\" = '-o' ]; then out=$2; shift 2; else url=$1; shift; fi\n"
            "done\n"
            "[ -n \"$out\" ] && [ -n \"$url\" ] || exit 2\n"
            "asset=${url##*/}\n"
            "cp \"$SCATTO_INSTALL_TEST_FIXTURES/$asset\" \"$out\"\n",
            encoding="utf-8",
        )
        curl.chmod(0o755)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def install(self, archive: Path, checksum: bytes) -> subprocess.CompletedProcess[str]:
        archive_name = ARCHIVE_NAME
        (self.fixtures / archive_name).write_bytes(archive.read_bytes())
        (self.fixtures / f"{archive_name}.sha256").write_bytes(checksum + b"  " + archive_name.encode() + b"\n")
        env = os.environ.copy()
        env.update(
            {
                "HOME": str(self.home),
                "PATH": f"{self.fake_bin}:/usr/bin:/bin",
                "SCATTO_INSTALL_DIR": str(self.prefix),
                "SCATTO_RELEASE_BASE_URL": "https://example.invalid/scatto/releases/download/v0.1.0",
                "SCATTO_INSTALL_TEST_FIXTURES": str(self.fixtures),
            }
        )
        env.pop("SCATTO_VERSION", None)
        return subprocess.run(
            ["sh", str(INSTALLER)],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )

    def test_installs_checksum_verified_toolchain_and_is_repeatable(self) -> None:
        archive = self.root / ARCHIVE_NAME
        digest = make_archive(archive)

        first = self.install(archive, digest)
        self.assertEqual(first.returncode, 0, first.stderr)
        launcher = self.prefix / "bin/scatto"
        self.assertTrue(launcher.is_file())
        self.assertEqual(subprocess.check_output([str(launcher)], text=True), "compiler-ok\n")
        installed_root = self.prefix / "lib/scatto" / VERSION / ARCHIVE_ROOT
        self.assertTrue((installed_root / "bin/libscatto_runtime.a").is_file())

        second = self.install(archive, digest)
        self.assertEqual(second.returncode, 0, second.stderr)

    def test_rejects_bad_checksum_without_installing(self) -> None:
        archive = self.root / ARCHIVE_NAME
        digest = make_archive(archive)
        result = self.install(archive, b"0" * 64)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA-256 mismatch", result.stderr)
        self.assertFalse((self.prefix / "bin/scatto").exists())

    def test_rejects_archive_path_traversal_before_extraction(self) -> None:
        archive = self.root / ARCHIVE_NAME
        digest = make_archive(archive, traversal=True)
        result = self.install(archive, digest)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("path outside", result.stderr)
        self.assertFalse((self.home / "escape").exists())
        self.assertFalse((self.prefix / "bin/scatto").exists())

    def test_rejects_archive_links_before_extraction(self) -> None:
        archive = self.root / ARCHIVE_NAME
        digest = make_archive(archive, symlink=True)
        result = self.install(archive, digest)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("non-file entry", result.stderr)
        self.assertFalse((self.prefix / "bin/scatto").exists())


if __name__ == "__main__":
    unittest.main()
