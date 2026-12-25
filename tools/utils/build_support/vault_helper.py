"""Prepare a pinned native vault executable for working-tree builds."""

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import stat
import tempfile

CONFIG = Path(".cargo/radiance-vault-helper.json")
LIMIT = 64 << 20
MACHINES = {"x86_64": 62, "aarch64": 183}


def local_directory(path):
    path.mkdir(mode=0o700, exist_ok=True)
    info = path.lstat()
    if (not stat.S_ISDIR(info.st_mode) or info.st_mode & 0o022
            or info.st_uid not in (os.geteuid(), 0, Path("/").stat().st_uid)):
        raise ValueError(f"Not a trusted local directory: {path}")


def native_helper(source, checksum):
    """Verify the exact bytes to be staged without executing the source."""
    if not re.fullmatch(r"[0-9a-fA-F]{64}", checksum):
        raise ValueError("Vault helper requires its trusted SHA-256")
    source = Path(source)
    if not source.is_absolute():
        raise ValueError("Vault helper must use an absolute source path")
    fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not info.st_mode & 0o111:
            raise ValueError("Vault helper must be a regular executable")
        if info.st_size > LIMIT:
            raise ValueError("Oversized vault helper")
        data = stream.read(info.st_size + 1)
    if len(data) != info.st_size or hashlib.sha256(data).hexdigest() != checksum.lower():
        raise ValueError("Vault helper does not match its pinned SHA-256")
    machine = MACHINES.get(platform.machine())
    if (machine is None or len(data) < 64 or data[:7] != b"\x7fELF\x02\x01\x01"
            or int.from_bytes(data[16:18], "little") not in (2, 3)
            or int.from_bytes(data[18:20], "little") != machine):
        raise ValueError("Vault helper is not a matching native Linux ELF executable")
    return data


def atomic_write(path, data, mode):
    if path.is_symlink() or (path.exists() and not path.is_file()):
        raise ValueError(f"Unsafe destination: {path}")
    fd, temporary = tempfile.mkstemp(prefix=f".{path.name}-", dir=path.parent)
    temporary = Path(temporary)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fchmod(stream.fileno(), mode)
            os.fsync(stream.fileno())
        # Replace a directory entry, never write through a destination link.
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def _same_bytes(stream, data):
    """Compare an existing artifact to verified bytes without a second full-size allocation."""
    view = memoryview(data)
    for offset in range(0, len(view), 1 << 16):
        part = view[offset:offset + (1 << 16)]
        if stream.read(len(part)) != part:
            return False
    return not stream.read(1)


def prepare_native_vault(root, source=None, checksum=None):
    """Restore the native release helper from explicit local build configuration."""
    config = root / CONFIG
    configuring = source is not None or checksum is not None
    if configuring:
        if source is None or checksum is None:
            raise ValueError("Supply both --vault-helper and --vault-sha256")
        source = str(Path(source).resolve(strict=True))
        local_directory(config.parent)
        if config.is_symlink() or (config.exists() and not config.is_file()):
            raise ValueError(f"Unsafe vault configuration: {config}")
    else:
        if config.is_symlink():
            raise ValueError(f"Unsafe vault configuration: {config}")
        if not config.exists():
            return None
        local_directory(config.parent)
        if not config.is_file():
            raise ValueError(f"Unsafe vault configuration: {config}")
        fd = os.open(config, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                    or info.st_mode & 0o022):
                raise ValueError(f"Untrusted vault configuration: {config}")
            raw = stream.read(65537)
        if len(raw) > 65536:
            raise ValueError("Oversized local vault helper configuration")
        record = json.loads(raw)
        if (not isinstance(record, dict) or set(record) != {"source", "sha256"}
                or not all(isinstance(value, str) for value in record.values())):
            raise ValueError("Invalid local vault helper configuration")
        source, checksum = record["source"], record["sha256"]

    target = root / "target"
    if target.resolve() in Path(source).resolve().parents:
        raise ValueError("Vault helper source must be outside target to survive cargo clean")
    data = native_helper(source, checksum)
    local_directory(target)
    release = target / "release"
    local_directory(release)
    output = release / "radiance-gocryptfs"
    if output.is_symlink() or (output.exists() and not output.is_file()):
        raise ValueError(f"Unsafe vault helper destination: {output}")
    matches = False
    if output.exists():
        fd = os.open(output, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            matches = (stat.S_ISREG(info.st_mode) and info.st_size == len(data)
                       and info.st_uid in (os.geteuid(), 0, Path("/").stat().st_uid)
                       and stat.S_IMODE(info.st_mode) == 0o755
                       and _same_bytes(stream, data))
    if not matches:
        atomic_write(output, data, 0o755)
    if configuring:
        record = {"source": source, "sha256": checksum.lower()}
        atomic_write(config, (json.dumps(record, indent=2) + "\n").encode(), 0o600)
    return output
