#!/usr/bin/env bash
# Compile a versioned Radiance binary from an immutable Git snapshot.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
commit=$(git -C "$root" rev-parse --verify --quiet 'HEAD^{commit}') || {
    printf 'Cannot build a release: Radiance has no commit at HEAD.\n' >&2
    exit 1
}
status=$(git -C "$root" status --porcelain --untracked-files=normal)
if [[ -n $status ]]; then
    printf 'Cannot build a release from a dirty checkout. Commit or set aside your changes first.\n' >&2
    exit 1
fi
version=$(bash "$root/tools/utils/release-version.sh" --commit "$commit")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/source"
git -C "$root" archive "$commit" | tar -x -C "$scratch/source"
(
    cd "$scratch/source"
    RADIANCE_BUILD_VERSION="$version" cargo build --locked --release -p radiance-desktop \
        --bin radiance --target-dir "$root/target" --message-format=json-render-diagnostics
) > "$scratch/build.jsonl"
# Cargo can place the binary in a target-triple subdirectory even on native builds.
artifact=$(python3 - "$scratch/build.jsonl" <<'PYJSON'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as stream:
    matches = [m["executable"] for line in stream if line.strip()
               and (m := json.loads(line)).get("reason") == "compiler-artifact"
               and m["target"]["name"] == "radiance" and "bin" in m["target"]["kind"]
               and m.get("executable")]
if len(matches) != 1:
    sys.exit("Cannot identify a unique Radiance executable in Cargo's build output.")
print(matches[0])
PYJSON
)
actual=$("$artifact" --version)
if [[ $actual != "Radiance $version" ]]; then
    printf 'Version check failed: expected Radiance %s, got %s.\n' "$version" "$actual" >&2
    exit 1
fi
printf 'Radiance %s (%s): %s\n' "$version" "$commit" "$artifact"
