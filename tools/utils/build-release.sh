#!/usr/bin/env bash
# Compile a versioned Radiance binary from an immutable Git snapshot.
set -euo pipefail

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'HELP'
Usage: build-release.sh [--system linux --arch x86_64|aarch64] [--runner EXECUTABLE]
       build-release.sh [--target RUST_TARGET] [--runner EXECUTABLE]

Build an immutable release from a clean Git checkout. Native by default,
unless a supported target is configured in Cargo.
Supported targets: x86_64-unknown-linux-gnu and aarch64-unknown-linux-gnu.
Architecture aliases: amd64 and arm64. Use --system and --arch together.
The optional runner receives the artifact path followed by --version.
For a foreign target without a runner, build the artifact but skip version verification.
HELP
}

target=
system=
arch=
runner=
while (( $# )); do
    case $1 in
        --system)
            [[ -z $system && ${2:-} && $2 != -* ]] || fail 'Expected one --system linux.'
            system=$2
            shift 2
            ;;
        --arch)
            [[ -z $arch && ${2:-} && $2 != -* ]] || fail 'Expected one --arch x86_64|aarch64.'
            arch=$2
            shift 2
            ;;
        --target)
            [[ -z $target && ${2:-} && $2 != -* ]] || fail 'Expected one --target <rust-target>.'
            target=$2
            shift 2
            ;;
        --runner)
            [[ -z $runner && ${2:-} && $2 != -* ]] || fail 'Expected one --runner <executable>.'
            runner=$2
            shift 2
            ;;
        --help|-h)
            (( $# == 1 )) && [[ -z $target && -z $system && -z $arch && -z $runner ]] || fail 'Use --help on its own.'
            usage
            exit 0
            ;;
        *) fail "Unknown argument: $1. See --help." ;;
    esac
done

require_supported_target() {
    case $1 in
        x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu) ;;
        *) fail "Unsupported release target: $1 (only GNU/Linux x86_64 and AArch64)." ;;
    esac
}

if [[ -n $system || -n $arch ]]; then
    [[ -z $target ]] || fail 'Use either --target or --system and --arch, not both.'
    [[ -n $system && -n $arch ]] || fail 'Use --system and --arch together.'
    [[ $system == linux ]] || fail "Unsupported release system: $system (only Linux)."
    case $arch in
        x86_64|amd64) target=x86_64-unknown-linux-gnu ;;
        aarch64|arm64) target=aarch64-unknown-linux-gnu ;;
        *) fail "Unsupported release architecture: $arch (only x86_64 and aarch64)." ;;
    esac
fi
if [[ -n $target ]]; then
    require_supported_target "$target"
elif [[ -n ${CARGO_BUILD_TARGET:-} ]]; then
    require_supported_target "$CARGO_BUILD_TARGET"
fi

rust_compiler() (
    cd "$scratch/source"
    "$compiler" "$@"
)

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
commit=$(git -C "$root" rev-parse --verify --quiet 'HEAD^{commit}') || {
    printf 'Cannot build a release: Radiance has no commit at HEAD.\n' >&2
    exit 1
}
status=$(git -C "$root" status --porcelain --untracked-files=normal)
if [[ -n $status ]]; then
    printf 'Cannot build a release from a dirty checkout. Commit or set aside your changes first.\n' >&2
    exit 1
fi
if [[ -n $runner ]]; then
    if [[ $runner != */* ]]; then
        runner=$(type -P -- "$runner") || fail 'Cannot find the specified runner executable.'
    fi
    [[ -f $runner && -x $runner ]] || fail "Not an executable runner: $runner"
fi

version=$("$root/tools/utils/release-version.sh" --commit "$commit")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/source"
git -C "$root" archive "$commit" | tar -x -C "$scratch/source"
compiler=${RUSTC:-rustc}
compiler_info=$(rust_compiler -vV) || fail 'Cannot query the Rust compiler host.'
mapfile -t hosts < <(sed -n 's/^host: //p' <<< "$compiler_info")
(( ${#hosts[@]} == 1 )) || fail 'Cannot identify a unique Rust compiler host.'
host=${hosts[0]}
[[ $host =~ ^[a-zA-Z0-9_]+(-[a-zA-Z0-9_]+)+$ ]] || fail "Invalid Rust compiler host: $host"
if [[ -z $target ]]; then
    require_supported_target "$host"
fi

args=(build --locked --release -p radiance-desktop --bin radiance
    --target-dir "$root/target" --message-format=json-render-diagnostics)
if [[ -n $target ]]; then
    args+=(--target "$target")
fi
(
    cd "$scratch/source"
    RADIANCE_BUILD_VERSION="$version" cargo "${args[@]}"
) > "$scratch/build.jsonl"
# Use Cargo's reported executable, not a guessed binary path. Verify the actual
# target directory before running the artifact or reporting a release.
python3 - "$scratch/build.jsonl" "$root/target" "$target" "$host" > "$scratch/artifact" <<'PYJSON'
import json
import os
from pathlib import Path
import sys

try:
    with open(sys.argv[1], encoding="utf-8") as stream:
        matches = [
            m["executable"]
            for line in stream
            if line.strip()
            and (m := json.loads(line)).get("reason") == "compiler-artifact"
            and m["target"]["name"] == "radiance"
            and "bin" in m["target"]["kind"]
            and m.get("executable")
        ]
except (AttributeError, KeyError, TypeError, ValueError) as error:
    sys.exit(f"Invalid Cargo build output: {error}")
if len(matches) != 1 or not isinstance(matches[0], str) or not matches[0]:
    sys.exit("Cannot identify a unique Radiance executable in Cargo's build output.")
executable = Path(matches[0])
if not executable.is_absolute() or not executable.is_file():
    sys.exit("Cargo did not report an absolute Radiance executable path to a file.")

output = Path(sys.argv[2])
target, host = sys.argv[3:]
try:
    components = executable.resolve().relative_to(output.resolve()).parts
except ValueError:
    sys.exit("Cannot identify the Radiance executable's target directory.")
if not components or components[-1] != "radiance":
    sys.exit("Cargo did not report the expected Radiance executable.")
if len(components) == 2 and components[0] == "release":
    built_target = host
elif len(components) == 3 and components[1] == "release":
    built_target = components[0]
else:
    sys.exit("Cannot identify the Radiance executable's target directory.")
if target and built_target != target:
    sys.exit(f"Cargo reported {built_target}, but {target} was requested.")
# An output directory identifies Cargo's selected target, not the image inside.
# Even when there is no foreign runner, require a matching 64-bit Linux ELF.
machine = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}.get(built_target)
if machine is None:
    sys.exit(f"Unsupported release target: {built_target}")
with executable.open("rb") as stream:
    header = stream.read(64)
if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
        or int.from_bytes(header[16:18], "little") not in (2, 3)
        or int.from_bytes(header[18:20], "little") != machine):
    sys.exit(f"Executable is not a 64-bit ELF image for {built_target}.")
sys.stdout.buffer.write(os.fsencode(matches[0]) + b"\0" + os.fsencode(built_target) + b"\0")
PYJSON
mapfile -d '' -t artifact_info < "$scratch/artifact"
artifact=${artifact_info[0]}
built_target=${artifact_info[1]}
require_supported_target "$built_target"
if [[ -n $runner ]]; then
    actual=$("$runner" "$artifact" --version) || fail 'Version check runner failed.'
elif [[ $built_target == "$host" ]]; then
    actual=$("$artifact" --version) || fail 'Version check executable failed.'
else
    printf 'Version verification skipped for %s (host %s; expected Radiance %s). Use --runner to verify.\n' \
        "$built_target" "$host" "$version" >&2
    printf 'Radiance artifact (%s, %s): %s\n' "$commit" "$built_target" "$artifact"
    exit 0
fi
if [[ $actual != "Radiance $version" ]]; then
    printf 'Version check failed: expected Radiance %s, got %s.\n' "$version" "$actual" >&2
    exit 1
fi
printf 'Radiance %s (%s): %s\n' "$version" "$commit" "$artifact"
