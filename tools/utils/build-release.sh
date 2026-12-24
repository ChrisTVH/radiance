#!/usr/bin/env bash
# Compile a versioned Radiance binary from an immutable Git snapshot.
set -euo pipefail

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'HELP'
Usage: build-release.sh [--system linux --arch x86_64|aarch64] [--runner EXECUTABLE] [--browser | --browser-software]
       build-release.sh [--target RUST_TARGET] [--runner EXECUTABLE] [--browser | --browser-software]

Build an immutable release from a clean Git checkout. Native by default,
unless a supported target is configured in Cargo.
Supported targets: x86_64-unknown-linux-gnu and aarch64-unknown-linux-gnu.
Architecture aliases: amd64 and arm64. Use --system and --arch together.
Use --browser to build the optional native browser companion with GPU
acceleration enabled by default when supported and a software fallback.
Use --browser-software to omit the GPU backend entirely. With neither
option, build only the download manager.
Browser builds also require --vault-helper FILE --vault-sha256 SHA256
and --vault-licenses DIRECTORY from a trusted, target-matching gocryptfs build.
The optional runner receives each artifact path followed by --version.
For a foreign target without a runner, build the artifact but skip version verification.
HELP
}

target=
system=
arch=
runner=
browser=false
browser_feature=
vault_helper=
vault_sha256=
vault_licenses=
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
        --browser|--browser-software)
            [[ $browser == false ]] || fail 'Use one of --browser or --browser-software once.'
            browser=true
            if [[ $1 == --browser ]]; then
                browser_feature=browser-gpu
            else
                browser_feature=browser
            fi
            shift
            ;;
        --vault-helper)
            [[ -z $vault_helper && ${2:-} && $2 != -* ]] || fail 'Expected one --vault-helper FILE.'
            vault_helper=$2; shift 2 ;;
        --vault-sha256)
            [[ -z $vault_sha256 && ${2:-} =~ ^[[:xdigit:]]{64}$ ]] || fail 'Expected one --vault-sha256 SHA256.'
            vault_sha256=${2,,}; shift 2 ;;
        --vault-licenses)
            [[ -z $vault_licenses && ${2:-} && $2 != -* ]] || fail 'Expected one --vault-licenses DIRECTORY.'
            vault_licenses=$2; shift 2 ;;
        --help|-h)
            (( $# == 1 )) && [[ -z $target && -z $system && -z $arch && -z $runner && $browser == false && -z $vault_helper && -z $vault_sha256 && -z $vault_licenses ]] || fail 'Use --help on its own.'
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
if [[ $browser == true ]]; then
    [[ -f $vault_helper && -x $vault_helper && -d $vault_licenses && -f $vault_licenses/LICENSE && -n $vault_sha256 ]] || fail 'Browser release requires a trusted matching gocryptfs binary, SHA-256 and license directory.'
    vault_helper=$(realpath -- "$vault_helper")
    vault_licenses=$(realpath -- "$vault_licenses")
else
    [[ -z $vault_helper && -z $vault_sha256 && -z $vault_licenses ]] || fail 'Vault helper options require --browser or --browser-software.'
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
if [[ $browser == true ]]; then
    # Verify the snapshot that will actually be packaged, not a mutable
    # input pathname that may change during a long release build.
    install -m 0755 -- "$vault_helper" "$scratch/radiance-gocryptfs"
    vault_helper=$scratch/radiance-gocryptfs
    actual_sha256=$(sha256sum -- "$vault_helper")
    [[ ${actual_sha256%% *} == "$vault_sha256" ]] || fail 'Vault helper checksum mismatch.'
fi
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

args=(build --locked --release --no-default-features -p radiance-desktop
    --target-dir "$root/target" --message-format=json-render-diagnostics)
if [[ $browser == true ]]; then
    args+=(--features "$browser_feature" --bins)
else
    args+=(--bin radiance)
fi
if [[ -n $target ]]; then
    args+=(--target "$target")
fi
(
    cd "$scratch/source"
    RADIANCE_BUILD_VERSION="$version" cargo "${args[@]}"
) > "$scratch/build.jsonl"
# Use Cargo's reported executable, not a guessed binary path. Verify the actual
# target directory before running the artifact or reporting a release.
python3 - "$scratch/build.jsonl" "$root/target" "$target" "$host" "$browser_feature" > "$scratch/artifact" <<'PYJSON'
import json
import os
from pathlib import Path
import sys

log, target_dir, target, host, browser_feature = sys.argv[1:]
names = ["radiance", "radiance-browser-host"] if browser_feature else ["radiance"]
expected_features = {"browser"} if browser_feature else set()
if browser_feature == "browser-gpu":
    expected_features.add("browser-gpu")
try:
    with open(log, encoding="utf-8") as stream:
        matches = {name: [] for name in names}
        for line in stream:
            if not line.strip():
                continue
            message = json.loads(line)
            if message.get("reason") != "compiler-artifact" or not message.get("executable"):
                continue
            item = message["target"]
            if "bin" in item["kind"] and item["name"] in matches:
                features = message["features"]
                if not isinstance(features, list) or set(features) != expected_features:
                    sys.exit(f"Unexpected {item['name']} build features: {features}; "
                             f"expected {sorted(expected_features)}.")
                matches[item["name"]].append(message["executable"])
except (AttributeError, KeyError, TypeError, ValueError) as error:
    sys.exit(f"Invalid Cargo build output: {error}")

output = Path(target_dir)
artifacts = []
built_target = None
for name in names:
    candidates = matches[name]
    if len(candidates) != 1 or not isinstance(candidates[0], str) or not candidates[0]:
        sys.exit(f"Cannot identify a unique {name} executable in Cargo's build output.")
    executable = Path(candidates[0])
    if not executable.is_absolute() or not executable.is_file():
        sys.exit(f"Cargo did not report an absolute {name} executable path to a file.")
    try:
        parts = executable.resolve().relative_to(output.resolve()).parts
    except ValueError:
        sys.exit(f"Cannot identify the {name} target directory.")
    if not parts or parts[-1] != name:
        sys.exit(f"Cargo did not report the expected {name} executable.")
    if len(parts) == 2 and parts[0] == "release":
        actual_target = host
    elif len(parts) == 3 and parts[1] == "release":
        actual_target = parts[0]
    else:
        sys.exit(f"Cannot identify the {name} target directory.")
    if target and actual_target != target:
        sys.exit(f"Cargo reported {actual_target}, but {target} was requested.")
    if built_target is not None and (actual_target != built_target or executable.parent != artifacts[0].parent):
        sys.exit("Radiance and its browser host must share a target and directory.")
    built_target = actual_target
    machine = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}.get(built_target)
    if machine is None:
        sys.exit(f"Unsupported release target: {built_target}")
    with executable.open("rb") as stream:
        header = stream.read(64)
    if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
            or int.from_bytes(header[16:18], "little") not in (2, 3)
            or int.from_bytes(header[18:20], "little") != machine):
        sys.exit(f"{name} is not a 64-bit ELF image for {built_target}.")
    artifacts.append(executable)
sys.stdout.buffer.write(os.fsencode(artifacts[0]) + b"\0" + os.fsencode(built_target) + b"\0")
for executable in artifacts[1:]:
    sys.stdout.buffer.write(os.fsencode(executable) + b"\0")
PYJSON
mapfile -d '' -t artifact_info < "$scratch/artifact"
artifact=${artifact_info[0]}
built_target=${artifact_info[1]}
require_supported_target "$built_target"
if [[ $browser == true ]]; then
    command -v readelf >/dev/null || fail 'readelf is required to verify optional-browser linkage.'
    needed=$(LC_ALL=C readelf --dynamic -- "$artifact") || fail 'Cannot inspect Radiance dependencies.'
    if grep -Eq 'NEEDED.*(libgtk-4|libwebkitgtk|libjavascriptcoregtk|libpixman-1)' <<< "$needed"; then
        fail 'The lightweight Radiance executable must not link the private GTK/WebKit/Pixman browser libraries.'
    fi
fi

verify_artifact() {
    local binary=$1 actual
    if [[ -n $runner ]]; then
        actual=$("$runner" "$binary" --version) || fail "Version check runner failed for $binary."
    elif [[ $built_target == "$host" ]]; then
        actual=$("$binary" --version) || fail "Version check executable failed for $binary."
    else
        printf 'Version verification skipped for %s (host %s; expected Radiance %s). Use --runner to verify.\n' \
            "$built_target" "$host" "$version" >&2
        printf 'Radiance artifact (%s, %s): %s\n' "$commit" "$built_target" "$binary"
        return
    fi
    if [[ $actual != "Radiance $version" ]]; then
        fail "Version check failed for $binary: expected Radiance $version, got $actual."
    fi
    printf 'Radiance %s (%s): %s\n' "$version" "$commit" "$binary"
}

verify_artifact "$artifact"
if [[ $browser == true ]]; then
    verify_artifact "${artifact_info[2]}"
    printf 'Browser build feature: %s\n' "$browser_feature"
    # The vault helper is a separate distribution component,
    # not linked into Radiance. Check target architecture and package its
    # upstream license and dependency notices without downloading anything.
    python3 - "$vault_helper" "$built_target" <<'PYELF'
import sys
from pathlib import Path
path, target = sys.argv[1:]
with Path(path).open('rb') as stream:
    header = stream.read(64)
machine = {'x86_64-unknown-linux-gnu': 62, 'aarch64-unknown-linux-gnu': 183}[target]
if (len(header) != 64 or header[:7] != b'\x7fELF\x02\x01\x01'
        or int.from_bytes(header[16:18], 'little') not in (2, 3)
        or int.from_bytes(header[18:20], 'little') != machine):
    sys.exit('Vault helper is not a matching 64-bit Linux ELF image')
PYELF
    vault_output=$(dirname -- "$artifact")/radiance-gocryptfs
    install -m 0755 -- "$vault_helper" "$vault_output"
    actual_sha256=$(sha256sum -- "$vault_output")
    [[ ${actual_sha256%% *} == "$vault_sha256" ]] || fail 'Packaged vault helper failed checksum verification.'
    license_output=$(dirname -- "$artifact")/radiance-gocryptfs-licenses
    mkdir -p -- "$license_output"
    cp -a -- "$vault_licenses"/. "$license_output/"
    printf 'Vault helper (%s): %s (SHA-256 %s)\n' "$built_target" "$vault_output" "$vault_sha256"
    printf 'Vault helper licenses: %s\n' "$license_output"
fi
