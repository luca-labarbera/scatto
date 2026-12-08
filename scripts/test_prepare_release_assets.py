import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from prepare_release_assets import SUPPORTED_TARGETS, prepare_release_assets


def write_package(root: Path, target: str) -> None:
    package = root / f"scatto-{target}"
    package.mkdir()
    archives = []
    for kind in ("toolchain", "target-kit"):
        filename = f"scatto-{kind}-{target}.tar.gz"
        data = f"{kind}:{target}".encode()
        digest = hashlib.sha256(data).hexdigest()
        (package / filename).write_bytes(data)
        (package / f"{filename}.sha256").write_text(f"{digest}  {filename}\n")
        archives.append(
            {
                "kind": kind,
                "file": filename,
                "target": target,
                "sha256": digest,
                "bytes": len(data),
            }
        )

    sbom = b'{"spdxVersion":"SPDX-2.3"}\n'
    notices = b"Some notice entries are unresolved.\n"
    (package / "SBOM.spdx.json").write_bytes(sbom)
    (package / "THIRD_PARTY_NOTICES.md").write_bytes(notices)
    manifest = {
        "version": "0.1.0",
        "source_commit": "a" * 40,
        "compiler": {"target": target, "abi": "0.59.0"},
        "archives": archives,
        "sbom": {
            "file": "SBOM.spdx.json",
            "sha256": hashlib.sha256(sbom).hexdigest(),
            "license_noassertion": ["Unknown-License"],
        },
        "notices": {
            "file": "THIRD_PARTY_NOTICES.md",
            "sha256": hashlib.sha256(notices).hexdigest(),
            "packages": 1,
            "resolved": 0,
            "unresolved": [{"package": "fixture@1.0.0"}],
            "complete": False,
        },
    }
    (package / "release-manifest.json").write_text(json.dumps(manifest))


class PrepareReleaseAssetsTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.artifacts = self.root / "downloaded"
        self.artifacts.mkdir()
        for target in sorted(SUPPORTED_TARGETS):
            write_package(self.artifacts, target)
        self.output = self.root / "publish"

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def test_stages_both_targets_and_keeps_incomplete_notice_state_visible(self) -> None:
        assets = prepare_release_assets(self.artifacts, self.output, "v0.1.0")

        self.assertEqual(len(assets), 14)
        self.assertTrue((self.output / "assets/SBOM-aarch64-apple-darwin.spdx.json").is_file())
        self.assertTrue((self.output / "assets/THIRD_PARTY_NOTICES-x86_64-unknown-linux-gnu.md").is_file())
        notes = (self.output / "RELEASE_NOTES.md").read_text()
        self.assertIn("unsigned release", notes)
        self.assertIn("complete=False", notes)
        self.assertIn("NOASSERTION", notes)

    def test_rejects_tag_version_mismatch(self) -> None:
        with self.assertRaisesRegex(ValueError, "does not match package version"):
            prepare_release_assets(self.artifacts, self.output, "v0.2.0")

    def test_020_notes_describe_the_http_adapter(self) -> None:
        for manifest_path in self.artifacts.glob("*/release-manifest.json"):
            manifest = json.loads(manifest_path.read_text())
            manifest["version"] = "0.2.0"
            manifest_path.write_text(json.dumps(manifest))
        prepare_release_assets(self.artifacts, self.output, "v0.2.0")
        notes = (self.output / "RELEASE_NOTES.md").read_text()
        self.assertIn("Precompiled production HTTP adapter", notes)
        self.assertIn("NOASSERTION", notes)

    def test_030_notes_describe_features_and_keep_the_notices_attached(self) -> None:
        for manifest_path in self.artifacts.glob("*/release-manifest.json"):
            manifest = json.loads(manifest_path.read_text())
            manifest["version"] = "0.3.0"
            manifest_path.write_text(json.dumps(manifest))
        assets = prepare_release_assets(self.artifacts, self.output, "v0.3.0")
        notes = (self.output / "RELEASE_NOTES.md").read_text()
        self.assertIn("`json.encode<T>`", notes)
        self.assertIn("gzip and zlib", notes)
        self.assertIn("outbox", notes)
        self.assertNotIn("NOASSERTION", notes)
        notices = [asset for asset in assets if asset.name.startswith("THIRD_PARTY_NOTICES-")]
        self.assertEqual(len(notices), 2)

    def test_rejects_modified_archive_digest(self) -> None:
        package = next(self.artifacts.glob("scatto-*"))
        archive = next(package.glob("scatto-toolchain-*.tar.gz"))
        archive.write_bytes(b"corrupt")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            prepare_release_assets(self.artifacts, self.output, "v0.1.0")


if __name__ == "__main__":
    unittest.main()
