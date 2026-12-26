# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Prepare a pinned native vault executable for working-tree builds."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import re
import stat
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, cast

from .elf import ELF_HEADER_SIZE, MACHINES, matches_elf64

if TYPE_CHECKING:
    from typing import BinaryIO

CONFIG = Path(".cargo/radiance-vault-helper.json")
LIMIT = 64 << 20
CONFIG_LIMIT = 65536
CHUNK_SIZE = 1 << 16
EXECUTABLE_MODE = 0o755
SHA256 = re.compile(r"[0-9a-fA-F]{64}")


def local_directory(path: Path) -> None:
    """Ensure the directory is local, owned and not group/world writable."""
    path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    if (
        not stat.S_ISDIR(info.st_mode)
        or info.st_mode & 0o022
        or info.st_uid not in (os.geteuid(), 0, Path("/").stat().st_uid)
    ):
        msg = f"Not a trusted local directory: {path}"
        raise ValueError(msg)


def native_helper(source: str | Path, checksum: str) -> bytes:
    """Verify the exact bytes to be staged without executing the source."""
    if not SHA256.fullmatch(checksum):
        msg = "Vault helper requires its trusted SHA-256"
        raise ValueError(msg)
    path = Path(source)
    if not path.is_absolute():
        msg = "Vault helper must use an absolute source path"
        raise ValueError(msg)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not info.st_mode & 0o111:
            msg = "Vault helper must be a regular executable"
            raise ValueError(msg)
        if info.st_size > LIMIT:
            msg = "Oversized vault helper"
            raise ValueError(msg)
        data = stream.read(info.st_size + 1)
    if len(data) != info.st_size or hashlib.sha256(data).hexdigest() != checksum.lower():
        msg = "Vault helper does not match its pinned SHA-256"
        raise ValueError(msg)
    machine = MACHINES.get(platform.machine())
    if machine is None or not matches_elf64(data[:ELF_HEADER_SIZE], machine):
        msg = "Vault helper is not a matching native Linux ELF executable"
        raise ValueError(msg)
    return data


def atomic_write(path: Path, data: bytes, mode: int) -> None:
    """Write verified bytes to a sibling and replace the directory entry."""
    if path.is_symlink() or (path.exists() and not path.is_file()):
        msg = f"Unsafe destination: {path}"
        raise ValueError(msg)
    fd, name = tempfile.mkstemp(prefix=f".{path.name}-", dir=path.parent)
    temporary = Path(name)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fchmod(stream.fileno(), mode)
            os.fsync(stream.fileno())
        # Replace a directory entry, never write through a destination link.
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def _same_bytes(stream: BinaryIO, data: bytes) -> bool:
    """Compare without a second full-size allocation."""
    view = memoryview(data)
    for offset in range(0, len(view), CHUNK_SIZE):
        part = view[offset : offset + CHUNK_SIZE]
        if memoryview(stream.read(len(part))) != part:
            return False
    return not stream.read(1)


def _validate_destination(path: Path, description: str) -> None:
    if path.is_symlink() or (path.exists() and not path.is_file()):
        msg = f"Unsafe {description}: {path}"
        raise ValueError(msg)


def _configured_source(config: Path) -> tuple[str, str] | None:
    if config.is_symlink():
        msg = f"Unsafe vault configuration: {config}"
        raise ValueError(msg)
    if not config.exists():
        return None
    local_directory(config.parent)
    if not config.is_file():
        msg = f"Unsafe vault configuration: {config}"
        raise ValueError(msg)
    fd = os.open(config, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o022:
            msg = f"Untrusted vault configuration: {config}"
            raise ValueError(msg)
        raw = stream.read(CONFIG_LIMIT + 1)
    if len(raw) > CONFIG_LIMIT:
        msg = "Oversized local vault helper configuration"
        raise ValueError(msg)
    decoded: object = json.loads(raw)
    msg = "Invalid local vault helper configuration"
    if not isinstance(decoded, dict):
        raise ValueError(msg)  # noqa: TRY004 - Invalid local configuration data.
    record = cast("dict[object, object]", decoded)
    if set(record) != {"source", "sha256"}:
        raise ValueError(msg)
    source, checksum = record["source"], record["sha256"]
    if not isinstance(source, str) or not isinstance(checksum, str):
        raise ValueError(msg)  # noqa: TRY004 - Invalid local configuration data.
    return source, checksum


def _matches_output(output: Path, data: bytes) -> bool:
    if not output.exists():
        return False
    fd = os.open(output, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        return (
            stat.S_ISREG(info.st_mode)
            and info.st_size == len(data)
            and info.st_uid in (os.geteuid(), 0, Path("/").stat().st_uid)
            and stat.S_IMODE(info.st_mode) == EXECUTABLE_MODE
            and _same_bytes(stream, data)
        )


def prepare_native_vault(
    root: Path,
    source: str | Path | None = None,
    checksum: str | None = None,
) -> Path | None:
    """Restore the native release helper from explicit local build configuration."""
    config = root / CONFIG
    configuring = source is not None or checksum is not None
    if configuring:
        if source is None or checksum is None:
            msg = "Supply both --vault-helper and --vault-sha256"
            raise ValueError(msg)
        source = str(Path(source).resolve(strict=True))
        local_directory(config.parent)
        _validate_destination(config, "vault configuration")
    else:
        saved = _configured_source(config)
        if saved is None:
            return None
        source, checksum = saved

    target = root / "target"
    if target.resolve() in Path(source).resolve().parents:
        msg = "Vault helper source must be outside target to survive cargo clean"
        raise ValueError(msg)
    data = native_helper(source, checksum)
    local_directory(target)
    release = target / "release"
    local_directory(release)
    output = release / "radiance-gocryptfs"
    _validate_destination(output, "vault helper destination")
    if not _matches_output(output, data):
        atomic_write(output, data, EXECUTABLE_MODE)
    if configuring:
        record = {"source": source, "sha256": checksum.lower()}
        atomic_write(config, (json.dumps(record, indent=2) + "\n").encode(), 0o600)
    return output
