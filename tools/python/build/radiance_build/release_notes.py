# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Render versioned release notes from the release template and Git history."""

from __future__ import annotations

import argparse
import html
import re
import subprocess
import sys
from pathlib import Path

VERSION = re.compile(r"[0-9]{2}\.(?:1[0-2]|[1-9])\.[1-9][0-9]*")
COMMIT = re.compile(r"(?:[0-9a-f]{40}|[0-9a-f]{64})")
CONVENTIONAL = re.compile(r"^([a-z]+)(?:\(([^)]+)\))?(!)?:\s*(.*)$")
MAX_COMMITS = 20
BASE_URL = "https://github.com/ChrisTVH/radiance"
SECTIONS = (
    "Breaking changes",
    "Features",
    "Fixes",
    "Performance",
    "Other changes",
)


def _git(root: Path, *arguments: str) -> str:
    # Invoke Git without a shell; revisions are resolved before building ranges.
    return subprocess.run(  # noqa: S603
        ["git", *arguments],  # noqa: S607
        cwd=root,
        check=True,
        capture_output=True,
        encoding="utf-8",
        errors="replace",
    ).stdout.rstrip("\n")


def _version_key(tag: str) -> tuple[int, ...]:
    return tuple(int(part) for part in tag.split("."))


def _previous_tag(root: Path, commit: str, published: set[str] | None) -> str | None:
    """Choose the latest valid release on this commit's first-parent chain."""
    tags: dict[str, str] = {}
    refs = _git(
        root,
        "for-each-ref",
        "--format=%(refname:strip=2)%00%(objectname)%00%(*objectname)",
        "refs/tags",
    )
    for line in refs.splitlines():
        tag, target, peeled = line.split("\0")
        target = peeled or target
        if (
            VERSION.fullmatch(tag) is None
            or target == commit
            or (published is not None and tag not in published)
        ):
            continue
        old = tags.get(target)
        if old is None or _version_key(tag) > _version_key(old):
            tags[target] = tag
    if tags:
        for ancestor in _git(root, "rev-list", "--first-parent", commit).splitlines():
            if ancestor in tags:
                return tags[ancestor]
    return None


def _literal(text: str) -> str:
    # Render commit subjects as text, not raw HTML, mentions, or Markdown links.
    escaped = html.escape(text, quote=False)
    return re.sub(r"([\\`*_\[\]#~|])", r"\\\1", escaped).replace("@", "&#64;")


def _group(subject: str, *, has_previous: bool) -> str:
    match = CONVENTIONAL.fullmatch(subject)
    if match is None:
        return "Other changes"
    kind, _, breaking, _ = match.groups()
    if breaking and has_previous:
        return "Breaking changes"
    return {"feat": "Features", "fix": "Fixes", "perf": "Performance"}.get(kind, "Other changes")


def _changes(root: Path, commit: str, published: set[str] | None) -> str:
    previous = _previous_tag(root, commit, published)
    revision = f"refs/tags/{previous}..{commit}" if previous else commit
    count = int(_git(root, "rev-list", "--count", revision))
    history = _git(root, "log", f"--max-count={MAX_COMMITS}", "--format=%H%x00%s", revision)
    if previous:
        overview = (
            f"{count} commit{'s' if count != 1 else ''} since **{previous}**. "
            f"[Full comparison]({BASE_URL}/compare/{previous}...{commit})."
        )
    else:
        overview = (
            "First release: recent changes from the repository history. "
            f"[Full history]({BASE_URL}/commits/{commit})."
        )
    if not history:
        return f"{overview}\n\nNo changes since the previous release."
    groups: dict[str, list[str]] = {section: [] for section in SECTIONS}
    for line in history.split("\n"):
        identity, subject = line.split("\0", 1)
        if COMMIT.fullmatch(identity) is None:
            msg = "Unexpected Git commit identity."
            raise ValueError(msg)
        groups[_group(subject, has_previous=previous is not None)].append(
            f"- [`{identity[:7]}`]({BASE_URL}/commit/{identity}) {_literal(subject)}",
        )
    result = [overview]
    for section, entries in groups.items():
        if entries:
            result.extend((f"### {section}", "\n".join(entries)))
    if count > MAX_COMMITS:
        result.append(f"_Showing the {MAX_COMMITS} most recent of {count} commits._")
    return "\n\n".join(result)


def _packages(version: str, assets: Path | None) -> str:
    rows = (
        (
            "Debian / Ubuntu",
            f"radiance-download-manager_{version}_amd64.deb",
            f"radiance-download-manager_{version}_arm64.deb",
        ),
        (
            "Fedora 45",
            f"radiance-download-manager-{version}-1.fc45.x86_64.rpm",
            f"radiance-download-manager-{version}-1.fc45.aarch64.rpm",
        ),
        ("AppImage", f"Radiance-{version}-x86_64.AppImage", f"Radiance-{version}-aarch64.AppImage"),
    )
    lines = ["| Format | x86-64 | ARM64 |", "| --- | --- | --- |"]
    expected: set[str] = set()
    for label, x86, arm in rows:
        cells: list[str] = []
        for filename in (x86, arm):
            expected.update((filename, f"{filename}.sha256"))
            url = f"{BASE_URL}/releases/download/{version}/{filename}"
            cells.append(f"[Download]({url}) · [SHA-256]({url}.sha256)")
        lines.append(f"| {label} | {' | '.join(cells)} |")
    if assets is not None:
        actual = {
            path.name for path in assets.iterdir() if path.is_file() and not path.is_symlink()
        }
        if expected != actual:
            msg = (
                f"Release asset mismatch: missing {sorted(expected - actual)}, "
                f"extra {sorted(actual - expected)}."
            )
            raise ValueError(msg)
    return "\n".join(lines)


def generate(
    root: Path,
    revision: str,
    version: str | None,
    assets: Path | None,
    published_tags: Path | None = None,
) -> str:
    """Generate notes for a resolved commit; optionally check the release asset set."""
    if _git(root, "rev-parse", "--is-shallow-repository") != "false":
        msg = "Release notes require the complete Git history."
        raise ValueError(msg)
    commit = _git(root, "rev-parse", "--verify", "--end-of-options", f"{revision}^{{commit}}")
    if COMMIT.fullmatch(commit) is None:
        msg = "Invalid resolved release commit."
        raise ValueError(msg)
    resolved = subprocess.run(  # noqa: S603
        [str(root / "tools/bash/build/release-version.sh"), "--commit", commit],
        cwd=root,
        check=True,
        capture_output=True,
        encoding="utf-8",
    ).stdout.strip()
    if VERSION.fullmatch(resolved) is None or (version is not None and version != resolved):
        msg = "Release version does not match the selected commit."
        raise ValueError(msg)

    template = (root / ".github/release-notes.md").read_text(encoding="utf-8")
    published = (
        set(published_tags.read_text(encoding="utf-8").splitlines())
        if published_tags is not None
        else None
    )
    values = {
        "VERSION": resolved,
        "COMMIT": commit,
        "PACKAGES": _packages(resolved, assets),
        "CHANGES": _changes(root, commit, published),
    }
    placeholders = set(re.findall(r"\{\{([A-Z_]+)\}\}", template))
    if placeholders != values.keys():
        msg = "Unexpected release note template placeholders."
        raise ValueError(msg)
    return re.sub(r"\{\{([A-Z_]+)\}\}", lambda match: values[match.group(1)], template)


def main() -> None:
    """Print release notes; no tag, artifact, or repository state is modified."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--commit", default="HEAD")
    parser.add_argument("--version", help="Verify the version supplied by the release workflow.")
    parser.add_argument(
        "--assets",
        type=Path,
        help="Check the exact package and checksum filenames.",
    )
    parser.add_argument(
        "--published-tags",
        type=Path,
        help="Restrict previous release tags to published releases.",
    )
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[4]
    try:
        notes = generate(root, args.commit, args.version, args.assets, args.published_tags)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Cannot generate release notes: {error}\n")
    sys.stdout.write(notes)
