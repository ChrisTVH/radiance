# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Select and validate Cargo-reported executables for release and ARM64 checks."""

from __future__ import annotations

import argparse
import json
import os
import sys
from enum import Enum
from pathlib import Path
from typing import cast

from .elf import ELF_HEADER_SIZE, TARGET_MACHINES, matches_elf64

NAMES = ("radiance", "radiance-browser-host")
EXPECTED_FEATURES = {
    "radiance": {"browser", "browser-gpu"},
    "radiance-browser-host": {"browser", "browser-gpu", "browser-host", "browser-host-gpu"},
}
NATIVE_RELEASE_PARTS = 2
TARGET_RELEASE_PARTS = 3


class Mode(Enum):
    """The two entry points deliberately have different artifact checks."""

    RELEASE = "release"
    ARM64 = "arm64"


class ArtifactError(ValueError):
    """Cargo output or an executable does not meet the build contract."""


def _mapping(value: object) -> dict[object, object]:
    if not isinstance(value, dict):
        msg = "expected a JSON object"
        raise ValueError(msg)  # noqa: TRY004 - Invalid Cargo JSON data, not caller type.
    return cast("dict[object, object]", value)


def _features_match(name: str, value: object) -> bool:
    if not isinstance(value, list):
        return False
    features = cast("list[object]", value)
    return (
        all(isinstance(part, str) for part in features) and set(features) == EXPECTED_FEATURES[name]
    )


def _artifact(line: str, mode: Mode) -> tuple[str, object] | None:
    record = _mapping(json.loads(line))
    executable = record.get("executable")
    if record.get("reason") != "compiler-artifact" or not executable:
        return None
    target = _mapping(record["target"])
    name = target["name"]
    if not isinstance(name, str) or name not in NAMES:
        return None
    kind = target["kind"]
    if not isinstance(kind, list) or "bin" not in cast("list[object]", kind):
        return None
    features = record["features"]
    if not _features_match(name, features):
        if mode is Mode.RELEASE:
            msg = (
                f"Unexpected {name} build features: {features}; "
                f"expected {sorted(EXPECTED_FEATURES[name])}."
            )
        else:
            msg = f"Unexpected {name} build features."
        raise ArtifactError(msg)
    return name, executable


def read_artifacts(log: Path, mode: Mode) -> dict[str, list[object]]:
    """Collect the two exact binary artifacts, preserving Cargo message order."""
    matches: dict[str, list[object]] = {name: [] for name in NAMES}
    try:
        with log.open(encoding="utf-8") as stream:
            for line in stream:
                if not line.strip():
                    continue
                artifact = _artifact(line, mode)
                if artifact is not None:
                    name, executable = artifact
                    matches[name].append(executable)
    except ArtifactError:
        raise
    except (AttributeError, KeyError, TypeError, ValueError) as error:
        msg = f"Invalid Cargo build output: {error}"
        raise ArtifactError(msg) from error
    return matches


def _release_path(name: str, candidates: list[object]) -> Path:
    if len(candidates) != 1 or not isinstance(candidates[0], str) or not candidates[0]:
        msg = f"Cannot identify a unique {name} executable in Cargo's build output."
        raise ArtifactError(msg)
    executable = Path(candidates[0])
    if not executable.is_absolute() or executable.is_symlink() or not executable.is_file():
        msg = f"Cargo did not report an absolute {name} executable path to a file."
        raise ArtifactError(msg)
    return executable


def _target(executable: Path, output: Path, name: str, host: str) -> str:
    try:
        parts = executable.resolve().relative_to(output.resolve()).parts
    except ValueError as error:
        msg = f"Cannot identify the {name} target directory."
        raise ArtifactError(msg) from error
    if not parts or parts[-1] != name:
        msg = f"Cargo did not report the expected {name} executable."
        raise ArtifactError(msg)
    if len(parts) == NATIVE_RELEASE_PARTS and parts[0] == "release":
        return host
    if len(parts) == TARGET_RELEASE_PARTS and parts[1] == "release":
        return parts[0]
    msg = f"Cannot identify the {name} target directory."
    raise ArtifactError(msg)


def _elf_header(executable: Path) -> bytes:
    with executable.open("rb") as stream:
        return stream.read(ELF_HEADER_SIZE)


def verify_release(
    log: Path,
    output: Path,
    target: str,
    host: str,
) -> tuple[Path, str, Path]:
    """Require local release paths, a shared actual target and matching ELF images."""
    matches = read_artifacts(log, Mode.RELEASE)
    artifacts: list[Path] = []
    built_target: str | None = None
    for name in NAMES:
        executable = _release_path(name, matches[name])
        actual_target = _target(executable, output, name, host)
        if target and actual_target != target:
            msg = f"Cargo reported {actual_target}, but {target} was requested."
            raise ArtifactError(msg)
        if built_target is not None and (
            actual_target != built_target or executable.parent != artifacts[0].parent
        ):
            msg = "Radiance and its browser host must share a target and directory."
            raise ArtifactError(msg)
        built_target = actual_target
        machine = TARGET_MACHINES.get(built_target)
        if machine is None:
            msg = f"Unsupported release target: {built_target}"
            raise ArtifactError(msg)
        if not matches_elf64(_elf_header(executable), machine):
            msg = f"{name} is not a 64-bit ELF image for {built_target}."
            raise ArtifactError(msg)
        artifacts.append(executable)
    if built_target is None:
        msg = "Cargo did not report a release target."
        raise ArtifactError(msg)
    return artifacts[0], built_target, artifacts[1]


def select_arm64(log: Path) -> tuple[str, str]:
    """Select one artifact per binary; ARM64's shell validates ELF and glibc loader."""
    matches = read_artifacts(log, Mode.ARM64)
    artifacts: list[str] = []
    for name in NAMES:
        candidates = matches[name]
        if len(candidates) != 1 or not isinstance(candidates[0], str):
            msg = f"Expected exactly one {name} executable in Cargo output."
            raise ArtifactError(msg)
        artifacts.append(candidates[0])
    return artifacts[0], artifacts[1]


def verify_vault_elf(path: Path, target: str) -> None:
    """Check a separately supplied vault image against the actual release target."""
    machine = TARGET_MACHINES.get(target)
    if machine is None or not matches_elf64(_elf_header(path), machine):
        msg = "Vault helper is not a matching 64-bit Linux ELF image"
        raise ArtifactError(msg)


def _write_paths(*paths: Path | str) -> None:
    sys.stdout.buffer.write(b"".join(os.fsencode(path) + b"\0" for path in paths))


class Options(argparse.Namespace):
    """Typed CLI arguments, with command-specific mandatory positions."""

    command: str = ""
    log: Path = Path()
    target_dir: Path = Path()
    target: str = ""
    host: str = ""
    path: Path = Path()
    runner: str = ""


def main() -> None:
    """Expose build artifact checks and safe runner JSON serialization."""
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    release = subcommands.add_parser("release", help="verify release artifacts and actual target")
    release.add_argument("log", type=Path)
    release.add_argument("target_dir", type=Path)
    release.add_argument("target")
    release.add_argument("host")
    arm64 = subcommands.add_parser("arm64", help="select artifacts for ARM64's readelf checks")
    arm64.add_argument("log", type=Path)
    vault = subcommands.add_parser("vault-elf", help="verify the separately packaged vault ELF")
    vault.add_argument("path", type=Path)
    vault.add_argument("target")
    runner = subcommands.add_parser("runner-json", help="encode a Cargo runner as JSON")
    runner.add_argument("runner")
    args = parser.parse_args(namespace=Options())
    try:
        if args.command == "release":
            _write_paths(*verify_release(args.log, args.target_dir, args.target, args.host))
        elif args.command == "arm64":
            _write_paths(*select_arm64(args.log))
        elif args.command == "vault-elf":
            verify_vault_elf(args.path, args.target)
        elif args.command == "runner-json":
            print(json.dumps([args.runner], ensure_ascii=False))  # noqa: T201
    except (ArtifactError, OSError) as error:
        sys.exit(str(error))
