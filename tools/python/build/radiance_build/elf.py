# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Shared validation of a native Linux ELF executable header."""

ELF_HEADER_SIZE = 64
ELF_MAGIC = b"\x7fELF\x02\x01\x01"
MACHINES = {"x86_64": 62, "aarch64": 183}
TARGET_MACHINES = {
    "x86_64-unknown-linux-gnu": MACHINES["x86_64"],
    "aarch64-unknown-linux-gnu": MACHINES["aarch64"],
}


def matches_elf64(header: bytes, machine: int) -> bool:
    """Check class, byte order, version, executable type and machine."""
    return (
        len(header) == ELF_HEADER_SIZE
        and header[:7] == ELF_MAGIC
        and int.from_bytes(header[16:18], "little") in (2, 3)
        and int.from_bytes(header[18:20], "little") == machine
    )
