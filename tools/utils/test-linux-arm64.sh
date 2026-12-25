#!/usr/bin/env bash
# Verify the GNU/Linux ARM64 build without installing a toolchain or modifying the host.
set -euo pipefail

usage() {
    printf 'Usage: %s [--runner EXECUTABLE | --build-only]\n' "${0##*/}"
}

fail() {
    printf 'ARM64 verification: %s\n' "$*" >&2
    exit 1
}

runner=
build_only=false
while (($#)); do
    case $1 in
        --runner)
            [[ -z $runner && $# -ge 2 && -n $2 && $2 != -* ]] || fail "expected one runner executable"
            runner=$2
            shift 2
            ;;
        --build-only)
            [[ $build_only == false ]] || fail "repeated --build-only"
            build_only=true
            shift
            ;;
        -h|--help)
            (( $# == 1 )) && [[ -z $runner && $build_only == false ]] || fail 'use --help on its own'
            usage
            exit 0
            ;;
        *)
            usage >&2
            fail "unknown argument: $1"
            ;;
    esac
done
[[ $build_only == false || -z $runner ]] || fail "--runner and --build-only cannot be combined"

if [[ -n $runner ]]; then
    runner=$(type -P -- "$runner") || fail "runner executable not found"
    [[ -f $runner && -x $runner ]] || fail "runner is not an executable file"
    runner=$(realpath -- "$runner")
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
cd "$root"
target=aarch64-unknown-linux-gnu
compiler=${RUSTC:-rustc}
host=$("$compiler" -vV | sed -n 's/^host: //p')
[[ -n $host ]] || fail "could not identify the Rust host"
if [[ $build_only == false && -z $runner && $host != "$target" ]]; then
    fail "use --runner on this host, or --build-only to skip execution"
fi
command -v readelf >/dev/null || fail "readelf is required to verify the executable"
command -v python3 >/dev/null || fail "Python 3 is required to read Cargo artifact messages"

tools/utils/prepare-input-deps.py --input-only

# Use the explicit runner rather than an inherited environment override.
# Forward it to the tests that re-execute themselves.
unset CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER RADIANCE_TEST_EXEC_RUNNER
config=()
executor=()
if [[ -n $runner ]]; then
    quoted=$(python3 -c 'import json, sys; print(json.dumps([sys.argv[1]], ensure_ascii=False))' "$runner")
    config=(--config "target.$target.runner=$quoted")
    executor=("$runner")
    export RADIANCE_TEST_EXEC_RUNNER="$runner"
fi
if [[ $build_only == false ]]; then
    command -v dbus-run-session >/dev/null || fail "dbus-run-session is required for the tray fixture"
fi

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

cargo "${config[@]}" build --locked --release --target "$target" \
    -p radiance-desktop --bins --message-format=json-render-diagnostics >"$work/build.jsonl"
python3 - "$work/build.jsonl" >"$work/artifacts" <<'PYARTIFACTS'
import json
import os
import sys

names = ("radiance", "radiance-browser-host")
paths = {name: [] for name in names}
with open(sys.argv[1], encoding="utf-8") as stream:
    for line in stream:
        if not line.strip():
            continue
        record = json.loads(line)
        if record.get("reason") != "compiler-artifact" or not record.get("executable"):
            continue
        name = record["target"]["name"]
        if name in paths and "bin" in record["target"]["kind"]:
            if set(record["features"]) != {"default", "browser", "browser-gpu"}:
                sys.exit(f"Unexpected {name} build features.")
            paths[name].append(record["executable"])
for name in names:
    if len(paths[name]) != 1:
        sys.exit(f"Expected exactly one {name} executable in Cargo output.")
    sys.stdout.buffer.write(os.fsencode(paths[name][0]) + b"\0")
PYARTIFACTS
mapfile -d '' -t artifacts <"$work/artifacts"
for artifact in "${artifacts[@]}"; do
    header=$(LC_ALL=C readelf --file-header -- "$artifact")
    grep -Eq 'Class:[[:space:]]+ELF64' <<<"$header" || fail "$artifact is not an ELF64 executable"
    grep -Eq 'Machine:[[:space:]]+AArch64' <<<"$header" || fail "$artifact is not an ARM64 executable"
    segments=$(LC_ALL=C readelf --wide --program-headers -- "$artifact")
    grep -Eq '^[[:space:]]*\[Requesting program interpreter: /lib/ld-linux-aarch64[.]so[.]1\][[:space:]]*$' <<<"$segments" \
        || fail "$artifact does not use the expected ARM64 glibc loader"
    printf 'Verified ARM64 glibc executable: %s\n' "$artifact"
done
if [[ $build_only == true ]]; then
    printf 'Execution and tests skipped (--build-only).\n'
    exit 0
fi

if [[ -n ${RADIANCE_BUILD_VERSION:-} ]]; then
    expected=$RADIANCE_BUILD_VERSION
elif git rev-parse --verify --quiet 'HEAD^{commit}' >/dev/null; then
    expected=$(tools/utils/release-version.sh --commit HEAD)
else
    expected=dev
fi
for artifact in "${artifacts[@]}"; do
    reported=$("${executor[@]}" "$artifact" --version)
    [[ $reported == "Radiance $expected" ]] || fail "unexpected version for $artifact: $reported"
    printf '%s\n' "$reported"
done

cargo "${config[@]}" test --locked --release --workspace --all-features --target "$target" -- --test-threads=1
# The outer process supplies a private bus; avoid re-executing the test without the runner.
fixture=linux::session::tray::tests::tray_round_trips_over_dbus
dbus-run-session -- env RADIANCE_TEST_PRIVATE_TRAY_SESSION=1 \
    cargo "${config[@]}" test --locked --release --target "$target" \
    -p radiance-platform --lib --features desktop "$fixture" -- --ignored --exact --format pretty --color never \
    | tee "$work/tray.log"
# libtest exits successfully even if an exact filter selects zero tests.
grep -Fxq -- "test $fixture ... ok" "$work/tray.log" || fail "private tray fixture did not run"
