#!/usr/bin/env python3
"""Validate and stage target packages for an unsigned GitHub Release."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from pathlib import Path
from typing import Any


SUPPORTED_TARGETS = {
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
}


def _read_json(path: Path, root: Path) -> dict[str, Any]:
    if path.is_symlink() or not path.is_file() or not path.resolve().is_relative_to(root):
        raise ValueError(f"expected a regular file inside package artifact: {path}")
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as error:
        raise ValueError(f"cannot read package manifest {path}: {error}") from error
    if not isinstance(value, dict):
        raise ValueError(f"package manifest must be a JSON object: {path}")
    return value


def _regular_file(path: Path, root: Path) -> bytes:
    if path.is_symlink() or not path.is_file() or not path.resolve().is_relative_to(root):
        raise ValueError(f"expected a regular package file: {path}")
    try:
        return path.read_bytes()
    except OSError as error:
        raise ValueError(f"cannot read package file {path}: {error}") from error


def _check_digest(path: Path, root: Path, expected_digest: str, expected_bytes: int | None = None) -> bytes:
    data = _regular_file(path, root)
    digest = hashlib.sha256(data).hexdigest()
    if digest != expected_digest:
        raise ValueError(f"SHA-256 mismatch for {path.name}")
    if expected_bytes is not None and len(data) != expected_bytes:
        raise ValueError(f"byte length mismatch for {path.name}")
    return data


def _copy_asset(data: bytes, destination: Path, names: set[str]) -> None:
    if destination.name in names:
        raise ValueError(f"duplicate release asset name: {destination.name}")
    names.add(destination.name)
    destination.write_bytes(data)


def prepare_release_assets(artifact_root: Path, output_root: Path, tag: str) -> list[Path]:
    match = re.fullmatch(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag)
    if not match:
        raise ValueError("release tag must have the form vMAJOR.MINOR.PATCH")
    version = tag[1:]
    if not artifact_root.is_dir():
        raise ValueError(f"artifact directory does not exist: {artifact_root}")

    package_dirs = []
    for candidate in sorted(artifact_root.iterdir()):
        if (
            not candidate.is_symlink()
            and candidate.is_dir()
            and (candidate / "release-manifest.json").is_file()
        ):
            package_dirs.append(candidate)
    if len(package_dirs) != len(SUPPORTED_TARGETS):
        raise ValueError(
            f"expected {len(SUPPORTED_TARGETS)} target package artifacts, found {len(package_dirs)}"
        )

    output_root.mkdir(parents=True, exist_ok=False)
    assets_root = output_root / "assets"
    assets_root.mkdir()
    names: set[str] = set()
    targets: set[str] = set()
    source_commits: set[str] = set()
    sbom_summaries: list[str] = []
    notice_summaries: list[str] = []
    published_assets: list[Path] = []

    for package_dir in package_dirs:
        root = package_dir.resolve()
        manifest_path = package_dir / "release-manifest.json"
        manifest = _read_json(manifest_path, root)
        if manifest.get("version") != version:
            raise ValueError(
                f"tag {tag} does not match package version {manifest.get('version')!r}"
            )
        compiler = manifest.get("compiler")
        if not isinstance(compiler, dict):
            raise ValueError(f"missing compiler metadata in {manifest_path}")
        target = compiler.get("target")
        if target not in SUPPORTED_TARGETS or target in targets:
            raise ValueError(f"unexpected or duplicate release target: {target!r}")
        targets.add(target)
        source_commit = manifest.get("source_commit")
        if not isinstance(source_commit, str) or not re.fullmatch(r"[0-9a-f]{40}", source_commit):
            raise ValueError(f"invalid source commit in {manifest_path}")
        source_commits.add(source_commit)

        archives = manifest.get("archives")
        if not isinstance(archives, list):
            raise ValueError(f"missing archive inventory in {manifest_path}")
        archive_kinds: set[str] = set()
        for record in archives:
            if not isinstance(record, dict):
                raise ValueError(f"invalid archive record in {manifest_path}")
            kind = record.get("kind")
            filename = record.get("file")
            if kind not in {"toolchain", "target-kit"} or kind in archive_kinds:
                raise ValueError(f"unexpected or duplicate archive kind in {manifest_path}")
            if record.get("target") != target:
                raise ValueError(f"archive target mismatch in {manifest_path}")
            if not isinstance(filename, str) or Path(filename).name != filename:
                raise ValueError(f"invalid archive filename in {manifest_path}")
            archive_kinds.add(kind)
            digest = record.get("sha256")
            byte_count = record.get("bytes")
            if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise ValueError(f"invalid archive digest in {manifest_path}")
            if not isinstance(byte_count, int) or byte_count < 0:
                raise ValueError(f"invalid archive size in {manifest_path}")
            archive_path = package_dir / filename
            data = _check_digest(archive_path, root, digest, byte_count)
            _copy_asset(data, assets_root / filename, names)
            published_assets.append(assets_root / filename)

            sidecar_path = package_dir / f"{filename}.sha256"
            sidecar = _regular_file(sidecar_path, root)
            if sidecar.decode("ascii", errors="replace").split()[:1] != [digest]:
                raise ValueError(f"SHA-256 sidecar mismatch for {filename}")
            sidecar_name = f"{filename}.sha256"
            _copy_asset(sidecar, assets_root / sidecar_name, names)
            published_assets.append(assets_root / sidecar_name)

        if archive_kinds != {"toolchain", "target-kit"}:
            raise ValueError(f"incomplete archive set in {manifest_path}")

        for key, prefix, suffix in (
            ("sbom", "SBOM-", ".spdx.json"),
            ("notices", "THIRD_PARTY_NOTICES-", ".md"),
        ):
            record = manifest.get(key)
            if not isinstance(record, dict):
                raise ValueError(f"missing {key} metadata in {manifest_path}")
            filename = record.get("file")
            digest = record.get("sha256")
            if not isinstance(filename, str) or Path(filename).name != filename:
                raise ValueError(f"invalid {key} filename in {manifest_path}")
            if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise ValueError(f"invalid {key} digest in {manifest_path}")
            data = _check_digest(package_dir / filename, root, digest)
            asset_name = f"{prefix}{target}{suffix}"
            _copy_asset(data, assets_root / asset_name, names)
            published_assets.append(assets_root / asset_name)
            if key == "sbom":
                unresolved = record.get("license_noassertion")
                if not isinstance(unresolved, list):
                    raise ValueError(f"invalid SPDX inventory in {manifest_path}")
                sbom_summaries.append(
                    f"- {target}: {len(unresolved)} NOASSERTION license declarations"
                )
            else:
                unresolved = record.get("unresolved")
                complete = record.get("complete")
                if not isinstance(unresolved, list) or not isinstance(complete, bool):
                    raise ValueError(f"invalid notice inventory in {manifest_path}")
                notice_summaries.append(
                    f"- {target}: complete={complete}, "
                    f"{len(unresolved)} unresolved of {record.get('packages')} packages"
                )

        manifest_asset = f"release-manifest-{target}.json"
        manifest_bytes = _regular_file(manifest_path, root)
        _copy_asset(manifest_bytes, assets_root / manifest_asset, names)
        published_assets.append(assets_root / manifest_asset)

    if targets != SUPPORTED_TARGETS:
        raise ValueError(f"release target set is incomplete: {sorted(targets)}")
    if len(source_commits) != 1:
        raise ValueError("target packages do not share one source commit")

    if version == "0.3.0":
        (output_root / "RELEASE_NOTES.md").write_text(
            "## What's new\n\n"
            "- Read and write typed JSON with `json.decode<T>` and `json.encode<T>`.\n"
            "- Compress and decompress data with gzip and zlib in `std.compress`.\n"
            "- Store outgoing messages and checkpoints in SQLite with the new offline outbox package.\n"
            "- Build HTTPS requests with bodies and reuse sessions with cookies.\n"
            "- Validate TOML configuration with defaults and use cancellable timers.\n"
            "- Update installer-managed copies of Scatto with `scatto update`.\n",
            encoding="utf-8",
        )
        return published_assets

    notes = [
        f"Scatto {version} unsigned release.",
        "No Sigstore signature or provenance attestation is attached.",
        "Per-target SPDX SBOMs, third-party notices and release manifests are attached.",
        "NOASSERTION and unresolved notice entries remain explicit; no license or completeness conclusion is inferred.",
        "",
        *([
            "Highlights since 0.1.0:",
            "- Precompiled production HTTP adapter included for both supported targets; no Rust installation required for Scatto users.",
            "- Bounded HTML parsing and extraction, regex APIs, and web charset decoding.",
            "- New JSON and Map operations, plus native adapter pinning and offline export.",
            "- HTTP remains experimental; the runtime uses one managed worker.",
            "",
        ] if version == "0.2.0" else []),
        "SPDX declarations marked NOASSERTION:",
        *sbom_summaries,
        "",
        "Notice inventory:",
        *notice_summaries,
        "",
        f"Source commit: `{next(iter(source_commits))}`",
    ]
    (output_root / "RELEASE_NOTES.md").write_text("\n".join(notes) + "\n", encoding="utf-8")
    return published_assets


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--tag", required=True)
    args = parser.parse_args()
    try:
        assets = prepare_release_assets(args.artifacts, args.output, args.tag)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(f"prepared {len(assets)} release assets in {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
