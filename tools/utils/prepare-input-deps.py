#!/usr/bin/env python3
"""Prepare pinned input crates and the configured native release helper."""

import argparse
import hashlib
import io
import json
import os
import re
from pathlib import Path
import stat
import subprocess
import sys
import tarfile
import tempfile

# Keep the optional native helper preparation separate from source materialization.
sys.dont_write_bytecode = True
from build_support.vault_helper import prepare_native_vault

HERE = Path(__file__).resolve().parent
SPEC = HERE / "input-deps"
ROOT = HERE.parent.parent
MAX_ARCHIVE = 16 << 20
MAX_CONTENT = 32 << 20


def digest(data):
    return hashlib.sha256(data).hexdigest()


def tree_digest(root):
    """Hash relative names, executable bits and contents; reject links/special files."""
    if root.is_symlink() or not root.is_dir():
        raise ValueError(f"Not a source directory: {root}")
    result = hashlib.sha256()
    total = 0
    entries = []
    for path in root.rglob("*"):
        entries.append(path)
        if len(entries) > 8192:
            raise ValueError(f"Too many prepared source entries: {root}")
    for path in sorted(entries, key=lambda p: p.relative_to(root).as_posix()):
        info = path.lstat()
        mode = info.st_mode
        if stat.S_ISDIR(mode):
            continue
        if not stat.S_ISREG(mode) or info.st_nlink != 1:
            raise ValueError(f"Unexpected link or special file: {path}")
        total += info.st_size
        if total > MAX_CONTENT:
            raise ValueError(f"Oversized prepared source tree: {root}")
        name = path.relative_to(root).as_posix().encode()
        result.update(name + b"\0" + bytes([bool(mode & 0o111)]))
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            opened = os.fstat(stream.fileno())
            if (not os.path.samestat(info, opened) or opened.st_size != info.st_size
                    or opened.st_mode != mode or opened.st_nlink != 1):
                raise ValueError(f"Changed prepared source: {path}")
            content = stream.read(info.st_size + 1)
            if len(content) != info.st_size:
                raise ValueError(f"Changed prepared source: {path}")
            result.update(hashlib.sha256(content).digest())
    return result.hexdigest()


def unpack(data, directory, package):
    """Extract regular files into a fresh private tree; do not apply archive metadata."""
    seen = set()
    total = 0
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for entry in archive:
            parts = entry.name.split("/")
            if (not parts or parts[0] != package or entry.name in seen
                    or any(p in ("", ".", "..") or "\\" in p for p in parts)
                    or not (entry.isdir() or entry.isreg()) or entry.issparse()):
                raise ValueError(f"Invalid member in {package}: {entry.name!r}")
            seen.add(entry.name)
            total += entry.size
            if len(seen) > 4096 or total > MAX_CONTENT:
                raise ValueError(f"Oversized crate contents: {package}")
            path = directory.joinpath(*parts)
            if entry.isdir():
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                with path.open("xb") as out, archive.extractfile(entry) as src:
                    out.write(src.read())
                path.chmod(0o755 if entry.mode & 0o111 else 0o644)


def archive_for(package, expected, archive_dir):
    filename = package + ".crate"
    if archive_dir:
        candidates = [Path(archive_dir) / filename]
    else:
        home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
        candidates = sorted((home / "registry/cache").glob("*/" + filename))
    for path in candidates:
        if path.is_file():
            with path.open("rb") as stream:
                data = stream.read(MAX_ARCHIVE + 1)
            if len(data) > MAX_ARCHIVE or digest(data) != expected:
                raise ValueError(f"Archive does not match pinned SHA-256: {path}")
            return data
    raise ValueError(f"Missing {filename}: supply its original .crate in "
                     "RADIANCE_INPUT_ARCHIVES or populate Cargo's cache (see tools/README.md).")


def validate(bundle, packages):
    if bundle.is_symlink() or not bundle.is_dir():
        raise ValueError(f"Not a prepared bundle: {bundle}")
    if {p.name for p in bundle.iterdir()} != set(packages):
        raise ValueError(f"Unexpected or missing crates in {bundle}")
    for package, record in packages.items():
        if tree_digest(bundle / package) != record["tree"]:
            raise ValueError(f"Prepared source tree differs from its pin: {package}")


def prepare(root, spec, archive_dir=None):
    raw = (spec / "manifest.json").read_bytes()
    packages = json.loads(raw)
    if not isinstance(packages, dict) or not packages:
        raise ValueError("Missing input dependency pins")
    patches = {}
    # The checked-in patches are the source of record, including on cache hits.
    for package, record in packages.items():
        if (not re.fullmatch(r"[a-z][a-z0-9_-]*-[0-9]+\.[0-9]+\.[0-9]+", package)
                or not isinstance(record, dict) or set(record) != {"archive", "patch", "tree"}
                or not all(isinstance(v, str) and re.fullmatch("[0-9a-f]{64}", v)
                           for v in record.values())):
            raise ValueError("Invalid input dependency pin")
        patches[package] = (spec / "patches" / (package + ".patch")).read_bytes()
        if digest(patches[package]) != record["patch"]:
            raise ValueError(f"Patch does not match pinned SHA-256: {package}")
    target = root / "target"
    target.mkdir(mode=0o700, exist_ok=True)
    if target.is_symlink() or not target.is_dir():
        raise ValueError(f"Not a local target directory: {target}")
    cache = target / "input-deps"
    cache.mkdir(mode=0o700, exist_ok=True)
    if cache.is_symlink() or not cache.is_dir():
        raise ValueError(f"Not a local source directory: {cache}")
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
            data = archive_for(package, record["archive"], archive_dir)
            unpack(data, staged, package)
            subprocess.run(["patch", "--batch", "--forward", "--fuzz=0", "--strip=1",
                            "--no-backup-if-mismatch", "--reject-file=-"],
                           input=patches[package],
                           cwd=staged / package, check=True, stdout=subprocess.DEVNULL,
                           env={**os.environ, "LC_ALL": "C", "VERSION_CONTROL": "never"})
        validate(staged, packages)
        try:
            staged.rename(bundle)
        except OSError:
            if not bundle.is_dir():
                raise
            validate(bundle, packages)
    return bundle


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive-dir", default=os.environ.get("RADIANCE_INPUT_ARCHIVES"),
                        help="directory containing the pinned .crate archives "
                             "(default: Cargo's registry cache)")
    parser.add_argument("--input-only", action="store_true",
                        help="prepare only input sources, for isolated or cross builds")
    parser.add_argument("--vault-helper", help="trusted native gocryptfs executable")
    parser.add_argument("--vault-sha256", help="independently verified helper SHA-256")
    args = parser.parse_args()
    if args.input_only and (args.vault_helper or args.vault_sha256):
        parser.error("--input-only cannot be combined with vault helper options")
    try:
        bundle = prepare(ROOT, SPEC, args.archive_dir)
        helper = (None if args.input_only else
                  prepare_native_vault(ROOT, args.vault_helper, args.vault_sha256))
        if not args.input_only and helper is None:
            raise ValueError("Native vault helper is not configured. Supply --vault-helper FILE "
                             "--vault-sha256 TRUSTED_SHA256 once, or use --input-only for tests.")
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        sys.exit(f"Cannot prepare build prerequisites: {error}")
    print(f"Verified Radiance input dependencies in {bundle}")
    if helper is not None:
        print(f"Verified native vault helper in {helper}")


if __name__ == "__main__":
    main()
