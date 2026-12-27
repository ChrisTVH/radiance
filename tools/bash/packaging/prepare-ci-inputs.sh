#!/usr/bin/env bash
# Download exact original crate archives and verify the repository's pinned hashes.
set -euo pipefail
if [[ $# == 1 && $1 == --help ]]; then
    printf '%s\n' 'Usage: prepare-ci-inputs.sh --output DIRECTORY'
    exit 0
fi
[[ $# == 2 && $1 == --output && ! -e $2 && ! -L $2 ]] || exit 2
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd -P)
mkdir -p -- "$(dirname -- "$2")"
dest=$(mktemp -d -- "$(dirname -- "$2")/.input-archives.XXXXXXXX")
trap 'rm -rf -- "$dest"' EXIT
python3 - "$root/tools/data/input-deps/manifest.json" <<'PY' > "$dest/manifest"
import json
import re
import sys
with open(sys.argv[1], encoding="utf-8") as source:
    entries = json.load(source)
for crate, entry in sorted(entries.items()):
    name, sep, version = crate.rpartition("-")
    checksum = entry["archive"]
    if not sep or not re.fullmatch(r"[a-zA-Z0-9_-]+", name) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or not re.fullmatch(r"[a-f0-9]{64}", checksum):
        raise ValueError("Invalid crate pin")
    print(name, version, checksum)
PY
while read -r name version checksum; do
    archive="$dest/$name-$version.crate"
    curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 \
        "https://static.crates.io/crates/$name/$name-$version.crate" -o "$archive"
    printf '%s  %s\n' "$checksum" "$archive" | sha256sum -c -
done < "$dest/manifest"
rm -- "$dest/manifest"
mv -T --no-clobber -- "$dest" "$2"
[[ ! -e $dest ]]
