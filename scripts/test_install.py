#!/usr/bin/env python3
"""Offline integration tests for scripts/install.sh."""

from __future__ import annotations

import hashlib
import io
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "scripts/install.sh"
TARGET = "aarch64-apple-darwin"
LINUX_TARGET = "x86_64-unknown-linux-gnu"
VERSION = "0.2.0"
RELEASES = "https://github.com/luca-labarbera/scatto/releases"


def make_archive(
    path: Path, version: str, *, traversal: bool = False, symlink: bool = False
) -> bytes:
    root = path.name.removesuffix(".tar.gz")
    compiler = f"#!/bin/sh\nprintf '%s\\n' '{version}' \"$@\"\n".encode()
    with tarfile.open(path, "w:gz") as archive:
        for name, body, mode in [
            (f"{root}/bin/scatto", compiler, 0o755),
            (f"{root}/bin/libscatto_runtime.a", version.encode(), 0o644),
            (f"{root}/README.md", b"fixture", 0o644),
        ]:
            info = tarfile.TarInfo(name)
            info.size = len(body)
            info.mode = mode
            archive.addfile(info, io.BytesIO(body))
        if traversal:
            info = tarfile.TarInfo("../escape")
            info.size = 4
            archive.addfile(info, io.BytesIO(b"nope"))
        if symlink:
            info = tarfile.TarInfo(f"{root}/bin/link")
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
        self.prefix = self.home / "custom prefix"
        self.launcher = self.prefix / "bin/scatto"
        self.requests = self.root / "requests"
        self.latest = f"{RELEASES}/tag/v{VERSION}"

        uname = self.fake_bin / "uname"
        uname.write_text(
            "#!/bin/sh\n"
            "case \"$1\" in\n"
            "  -s) printf '%s\\n' \"${SCATTO_TEST_OS:-Darwin}\" ;;\n"
            "  -m) printf '%s\\n' \"${SCATTO_TEST_ARCH:-arm64}\" ;;\n"
            "  *) exit 2 ;;\n"
            "esac\n",
            encoding="utf-8",
        )
        uname.chmod(0o755)
        getconf = self.fake_bin / "getconf"
        getconf.write_text(
            "#!/bin/sh\n[ \"$1\" = GNU_LIBC_VERSION ] && printf 'glibc 2.39\\n'\n",
            encoding="utf-8",
        )
        getconf.chmod(0o755)

        curl = self.fake_bin / "curl"
        curl.write_text(
            "#!/bin/sh\n"
            "out=\nurl=\n"
            "while [ $# -gt 0 ]; do\n"
            "  if [ \"$1\" = '-o' ]; then out=$2; shift 2; else url=$1; shift; fi\n"
            "done\n"
            "[ -n \"$out\" ] && [ -n \"$url\" ] || exit 2\n"
            "printf '%s\\n' \"$url\" >>\"$SCATTO_INSTALL_TEST_REQUESTS\"\n"
            f"if [ \"$url\" = '{RELEASES}/latest' ]; then\n"
            "  if [ \"${SCATTO_INSTALL_TEST_LATEST_TIMEOUT:-0}\" = 1 ]; then\n"
            "    attempt=$(awk -v url=\"$url\" '$0 == url {count++} END {print count + 0}' \"$SCATTO_INSTALL_TEST_REQUESTS\")\n"
            "    if [ \"$attempt\" -eq 1 ]; then printf '%s' \"$url\"; exit 28; fi\n"
            "  fi\n"
            "  printf '%s' \"$SCATTO_INSTALL_TEST_LATEST\"; exit 0\n"
            "fi\n"
            "asset=${url##*/}\n"
            "cp \"$SCATTO_INSTALL_TEST_FIXTURES/$asset\" \"$out\"\n",
            encoding="utf-8",
        )
        curl.chmod(0o755)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def publish(
        self, version: str = VERSION, *, target: str = TARGET,
        bad_checksum: bool = False, **archive_options: bool
    ) -> Path:
        archive_name = f"scatto-{version}-{target}.tar.gz"
        archive = self.fixtures / archive_name
        checksum = make_archive(archive, version, **archive_options)
        if bad_checksum:
            checksum = b"0" * 64
        (self.fixtures / f"{archive_name}.sha256").write_bytes(
            checksum + b"  " + archive_name.encode() + b"\n"
        )
        return archive

    def run_command(
        self, args: list[str], *, script: str | None = None, **overrides: str
    ) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        for key in ("SCATTO_VERSION", "SCATTO_RELEASE_BASE_URL"):
            env.pop(key, None)
        env.update(
            {
                "HOME": str(self.home),
                "PATH": f"{self.fake_bin}:/usr/bin:/bin",
                "SCATTO_INSTALL_DIR": str(self.prefix),
                "SCATTO_INSTALL_TEST_FIXTURES": str(self.fixtures),
                "SCATTO_INSTALL_TEST_REQUESTS": str(self.requests),
                "SCATTO_INSTALL_TEST_LATEST": self.latest,
            }
        )
        env.update(overrides)
        return subprocess.run(
            args,
            input=script,
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )

    def install(self, **overrides: str) -> subprocess.CompletedProcess[str]:
        return self.run_command(["sh"], script=INSTALLER.read_text(), **overrides)

    def active_version(self) -> str:
        return subprocess.check_output([str(self.launcher)], text=True).strip()

    def test_installs_checksum_verified_toolchain_and_is_repeatable(self) -> None:
        archive = self.publish()

        first = self.install()
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertTrue(self.launcher.is_file())
        self.assertEqual(self.active_version(), VERSION)
        self.assertEqual(
            subprocess.check_output([str(self.launcher), "arg with spaces"], text=True),
            f"{VERSION}\narg with spaces\n",
        )
        installed_root = self.prefix / "lib/scatto" / VERSION / archive.name.removesuffix(".tar.gz")
        self.assertTrue((installed_root / "bin/libscatto_runtime.a").is_file())

        archive.unlink()
        second = self.install()
        self.assertEqual(second.returncode, 0, second.stderr)

    def test_rejects_bad_checksum_without_installing(self) -> None:
        self.publish(bad_checksum=True)
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA-256 mismatch", result.stderr)
        self.assertFalse((self.prefix / "bin/scatto").exists())

    def test_rejects_archive_path_traversal_before_extraction(self) -> None:
        self.publish(traversal=True)
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("path outside", result.stderr)
        self.assertFalse((self.home / "escape").exists())
        self.assertFalse((self.prefix / "bin/scatto").exists())

    def test_rejects_archive_links_before_extraction(self) -> None:
        self.publish(symlink=True)
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("non-file entry", result.stderr)
        self.assertFalse((self.prefix / "bin/scatto").exists())

    def test_updates_pinned_install_in_place_without_downloading_when_current(self) -> None:
        old_version = "0.9.9"
        new_version = "0.10.0"
        self.publish(old_version)
        self.publish(new_version)
        result = self.install(SCATTO_VERSION=old_version)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.active_version(), old_version)
        self.assertNotIn("/latest", self.requests.read_text())

        self.latest = f"{RELEASES}/tag/v{new_version}"
        result = self.run_command(
            [str(self.launcher), "update"],
            SCATTO_INSTALL_DIR=str(self.root / "other prefix"),
            SCATTO_VERSION=old_version,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.active_version(), new_version)
        self.assertTrue((self.prefix / "lib/scatto" / old_version).is_dir())
        self.assertTrue((self.prefix / "lib/scatto" / new_version).is_dir())
        self.assertFalse((self.root / "other prefix").exists())

        for latest in (new_version, old_version):
            self.latest = f"{RELEASES}/tag/v{latest}"
            self.requests.write_text("")
            result = self.run_command([str(self.launcher), "update"])
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("already up to date", result.stdout)
            self.assertEqual(self.requests.read_text(), f"{RELEASES}/latest\n")
            self.assertEqual(self.active_version(), new_version)

    def test_failed_update_keeps_previous_launcher_and_can_retry(self) -> None:
        self.publish()
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        previous_launcher = self.launcher.read_bytes()

        new_version = "0.2.1"
        self.latest = f"{RELEASES}/tag/v{new_version}"
        self.publish(new_version, bad_checksum=True)
        result = self.run_command([str(self.launcher), "update"])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA-256 mismatch", result.stderr)
        self.assertEqual(self.launcher.read_bytes(), previous_launcher)
        self.assertEqual(self.active_version(), VERSION)

        self.publish(new_version)
        result = self.run_command([str(self.launcher), "update"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.active_version(), new_version)

    def test_update_retries_latest_lookup_after_a_timeout(self) -> None:
        self.publish()
        self.assertEqual(self.install(SCATTO_VERSION=VERSION).returncode, 0)
        new_version = "0.3.0"
        archive = self.publish(new_version)
        self.latest = f"{RELEASES}/tag/v{new_version}"
        self.requests.write_text("")

        result = self.run_command(
            [str(self.launcher), "update"], SCATTO_INSTALL_TEST_LATEST_TIMEOUT="1"
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.active_version(), new_version)
        asset_url = f"{RELEASES}/download/v{new_version}/{archive.name}"
        self.assertEqual(
            self.requests.read_text().splitlines(),
            [f"{RELEASES}/latest", f"{RELEASES}/latest", f"{asset_url}.sha256", asset_url],
        )

    def test_rejects_unexpected_release_redirect(self) -> None:
        self.latest = "https://example.invalid/scatto/releases/tag/v0.2.0"
        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unexpected latest release URL", result.stderr)
        self.assertFalse(self.launcher.exists())

    def test_linux_update_keeps_original_target(self) -> None:
        self.publish(target=LINUX_TARGET)
        result = self.install(SCATTO_TEST_OS="Linux", SCATTO_TEST_ARCH="x86_64")
        self.assertEqual(result.returncode, 0, result.stderr)

        new_version = "0.2.1"
        archive = self.publish(new_version, target=LINUX_TARGET)
        self.latest = f"{RELEASES}/tag/v{new_version}"
        result = self.run_command([str(self.launcher), "update"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.active_version(), new_version)
        self.assertIn(f"{RELEASES}/download/v{new_version}/{archive.name}\n", self.requests.read_text())

    def test_concurrent_update_does_not_change_active_toolchain(self) -> None:
        self.publish()
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        lock = self.prefix / "lib/scatto/.install.lock"
        lock.mkdir()
        self.requests.write_text("")

        result = self.run_command([str(self.launcher), "update"])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("another install or update may be running", result.stderr)
        self.assertTrue(lock.is_dir())
        self.assertEqual(self.requests.read_text(), "")
        self.assertEqual(self.active_version(), VERSION)

    def test_installer_preserves_unmanaged_entry_point(self) -> None:
        self.launcher.parent.mkdir(parents=True)
        unmanaged = "#!/bin/sh\nexit 0\n# Managed by the Scatto installer\n"
        self.launcher.write_text(unmanaged)

        result = self.install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("refusing to replace existing file", result.stderr)
        self.assertEqual(self.launcher.read_text(), unmanaged)
        self.assertFalse(self.requests.exists())


if __name__ == "__main__":
    unittest.main()
