# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Prepare pinned input crates and the configured native release helper."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import stat
import subprocess
import sys
import tarfile
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import cast

from .vault_helper import prepare_native_vault

ROOT = Path(__file__).resolve().parents[4]
SPEC = ROOT / "tools/data/input-deps"
MAX_ARCHIVE = 16 << 20
MAX_CONTENT = 32 << 20
MAX_ENTRIES = 8192
MAX_MEMBERS = 4096
PACKAGE_NAME = re.compile(r"[a-z][a-z0-9_-]*-[0-9]+\.[0-9]+\.[0-9]+")
SHA256 = re.compile(r"[0-9a-f]{64}")


@dataclass(frozen=True)
class Pin:
    """Exact archive, patch and prepared content digests."""

    archive: str
    patch: str
    tree: str


def digest(data: bytes) -> str:
    """Return the data's lowercase SHA-256 digest."""
    return hashlib.sha256(data).hexdigest()


def tree_digest(root: Path) -> str:
    """Hash relative names, executable bits and contents; reject links/special files."""
    if root.is_symlink() or not root.is_dir():
        msg = f"Not a source directory: {root}"
        raise ValueError(msg)
    result = hashlib.sha256()
    total = 0
    entries: list[Path] = []
    for path in root.rglob("*"):
        entries.append(path)
        if len(entries) > MAX_ENTRIES:
            msg = f"Too many prepared source entries: {root}"
            raise ValueError(msg)
    for path in sorted(entries, key=lambda p: p.relative_to(root).as_posix()):
        info = path.lstat()
        mode = info.st_mode
        if stat.S_ISDIR(mode):
            continue
        if not stat.S_ISREG(mode) or info.st_nlink != 1:
            msg = f"Unexpected link or special file: {path}"
            raise ValueError(msg)
        total += info.st_size
        if total > MAX_CONTENT:
            msg = f"Oversized prepared source tree: {root}"
            raise ValueError(msg)
        name = path.relative_to(root).as_posix().encode()
        result.update(name + b"\0" + bytes([bool(mode & 0o111)]))
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            opened = os.fstat(stream.fileno())
            if (
                not os.path.samestat(info, opened)
                or opened.st_size != info.st_size
                or opened.st_mode != mode
                or opened.st_nlink != 1
            ):
                msg = f"Changed prepared source: {path}"
                raise ValueError(msg)
            content = stream.read(info.st_size + 1)
            if len(content) != info.st_size:
                msg = f"Changed prepared source: {path}"
                raise ValueError(msg)
            result.update(hashlib.sha256(content).digest())
    return result.hexdigest()


def unpack(data: bytes, directory: Path, package: str) -> None:
    """Extract regular files into a fresh private tree; do not apply archive metadata."""
    seen: set[str] = set()
    total = 0
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for entry in archive:
            parts = entry.name.split("/")
            if (
                not parts
                or parts[0] != package
                or entry.name in seen
                or any(p in ("", ".", "..") or "\\" in p for p in parts)
                or not (entry.isdir() or entry.isreg())
                or entry.issparse()
            ):
                msg = f"Invalid member in {package}: {entry.name!r}"
                raise ValueError(msg)
            seen.add(entry.name)
            total += entry.size
            if len(seen) > MAX_MEMBERS or total > MAX_CONTENT:
                msg = f"Oversized crate contents: {package}"
                raise ValueError(msg)
            path = directory.joinpath(*parts)
            if entry.isdir():
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                src = archive.extractfile(entry)
                if src is None:
                    msg = f"Missing archive member data in {package}: {entry.name!r}"
                    raise ValueError(msg)
                with src, path.open("xb") as out:
                    out.write(src.read())
                path.chmod(0o755 if entry.mode & 0o111 else 0o644)


def archive_for(package: str, expected: str, archive_dir: str | Path | None) -> bytes:
    """Read and verify the pinned crate from the explicit or Cargo archive cache."""
    filename = package + ".crate"
    if archive_dir:
        candidates = [Path(archive_dir) / filename]
    else:
        home = Path(os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")))
        candidates = sorted((home / "registry/cache").glob("*/" + filename))
    for path in candidates:
        if path.is_file():
            with path.open("rb") as stream:
                data = stream.read(MAX_ARCHIVE + 1)
            if len(data) > MAX_ARCHIVE or digest(data) != expected:
                msg = f"Archive does not match pinned SHA-256: {path}"
                raise ValueError(msg)
            return data
    msg = (
        f"Missing {filename}: supply its original .crate in "
        "RADIANCE_INPUT_ARCHIVES or populate Cargo's cache (see tools/README.md)."
    )
    raise ValueError(msg)


def _pin(value: object) -> Pin:
    """Narrow one untrusted manifest record to a validated, typed pin."""
    msg = "Invalid input dependency pin"
    if not isinstance(value, dict):
        raise ValueError(msg)  # noqa: TRY004 - Invalid manifest data, not caller type.
    record = cast("dict[object, object]", value)
    if set(record) != {"archive", "patch", "tree"}:
        raise ValueError(msg)
    archive, patch, tree = record["archive"], record["patch"], record["tree"]
    if not (
        isinstance(archive, str)
        and isinstance(patch, str)
        and isinstance(tree, str)
        and SHA256.fullmatch(archive)
        and SHA256.fullmatch(patch)
        and SHA256.fullmatch(tree)
    ):
        raise ValueError(msg)
    return Pin(archive, patch, tree)


def load_pins(raw: bytes) -> dict[str, Pin]:
    """Parse the checked-in manifest without assuming JSON shapes."""
    decoded: object = json.loads(raw)
    if not isinstance(decoded, dict) or not decoded:
        msg = "Missing input dependency pins"
        raise ValueError(msg)
    packages: dict[str, Pin] = {}
    for package, record in cast("dict[object, object]", decoded).items():
        if not isinstance(package, str) or not PACKAGE_NAME.fullmatch(package):
            msg = "Invalid input dependency pin"
            raise ValueError(msg)
        packages[package] = _pin(record)
    return packages


def validate(bundle: Path, packages: dict[str, Pin]) -> None:
    """Verify exactly the expected immutable source trees."""
    if bundle.is_symlink() or not bundle.is_dir():
        msg = f"Not a prepared bundle: {bundle}"
        raise ValueError(msg)
    if {p.name for p in bundle.iterdir()} != set(packages):
        msg = f"Unexpected or missing crates in {bundle}"
        raise ValueError(msg)
    for package, record in packages.items():
        if tree_digest(bundle / package) != record.tree:
            msg = f"Prepared source tree differs from its pin: {package}"
            raise ValueError(msg)


def _checked_directory(path: Path, description: str) -> None:
    path.mkdir(mode=0o700, exist_ok=True)
    if path.is_symlink() or not path.is_dir():
        msg = f"Not a local {description} directory: {path}"
        raise ValueError(msg)


def _patches(spec: Path, packages: dict[str, Pin]) -> dict[str, bytes]:
    # Checked-in patches are the source of record, including cache hits.
    patches: dict[str, bytes] = {}
    for package, record in packages.items():
        patches[package] = (spec / "patches" / (package + ".patch")).read_bytes()
        if digest(patches[package]) != record.patch:
            msg = f"Patch does not match pinned SHA-256: {package}"
            raise ValueError(msg)
    return patches


def prepare(root: Path, spec: Path, archive_dir: str | Path | None = None) -> Path:
    """Materialize and atomically publish the pinned source bundle offline."""
    raw = (spec / "manifest.json").read_bytes()
    packages = load_pins(raw)
    patches = _patches(spec, packages)
    target = root / "target"
    _checked_directory(target, "target")
    cache = target / "input-deps"
    _checked_directory(cache, "source")
    bundle = cache / digest(raw)[:16]
    if bundle.is_symlink() or bundle.exists():
        validate(bundle, packages)
        return bundle
    # Stage as siblings of the final immutable bundle. Only a complete,
    # verified set is published; racing builders can share the same result.
    with tempfile.TemporaryDirectory(dir=cache, prefix=".prepare-") as tmp:
        staged = Path(tmp) / "bundle"
        staged.mkdir()
        for package, record in packages.items():
            data = archive_for(package, record.archive, archive_dir)
            unpack(data, staged, package)
            # Fixed patch command with bytes from the verified manifest and
            # an isolated source tree. Use the host's existing PATH tool.
            subprocess.run(
                [  # noqa: S607
                    "patch",
                    "--batch",
                    "--forward",
                    "--fuzz=0",
                    "--strip=1",
                    "--no-backup-if-mismatch",
                    "--reject-file=-",
                ],
                input=patches[package],
                cwd=staged / package,
                check=True,
                stdout=subprocess.DEVNULL,
                env={**os.environ, "LC_ALL": "C", "VERSION_CONTROL": "never"},
            )
        validate(staged, packages)
        try:
            staged.rename(bundle)
        except OSError:
            if not bundle.is_dir():
                raise
            validate(bundle, packages)
    return bundle


class Options(argparse.Namespace):
    """Typed command-line options."""

    archive_dir: str | None
    input_only: bool
    vault_helper: str | None
    vault_sha256: str | None


def main() -> None:
    """Prepare input dependencies and optionally the configured vault helper."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--archive-dir",
        default=os.environ.get("RADIANCE_INPUT_ARCHIVES"),
        help="directory containing the pinned .crate archives (default: Cargo's registry cache)",
    )
    parser.add_argument(
        "--input-only",
        action="store_true",
        help="prepare only input sources, for isolated or cross builds",
    )
    parser.add_argument("--vault-helper", help="trusted native gocryptfs executable")
    parser.add_argument("--vault-sha256", help="independently verified helper SHA-256")
    args = parser.parse_args(namespace=Options())
    if args.input_only and (args.vault_helper or args.vault_sha256):
        parser.error("--input-only cannot be combined with vault helper options")
    try:
        bundle = prepare(ROOT, SPEC, args.archive_dir)
        helper = (
            None
            if args.input_only
            else prepare_native_vault(ROOT, args.vault_helper, args.vault_sha256)
        )
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        sys.exit(f"Cannot prepare build prerequisites: {error}")
    if not args.input_only and helper is None:
        sys.exit(
            "Cannot prepare build prerequisites: Native vault helper is not configured. "
            "Supply --vault-helper FILE --vault-sha256 TRUSTED_SHA256 once, "
            "or use --input-only for tests."
        )
    print(f"Verified Radiance input dependencies in {bundle}")  # noqa: T201
    if helper is not None:
        print(f"Verified native vault helper in {helper}")  # noqa: T201
