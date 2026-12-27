#!/usr/bin/env bash
# Install a pinned Rust toolchain in the ephemeral CI environment.
set -euo pipefail
if [[ $# == 1 && $1 == --help ]]; then
    printf '%s\n' 'Usage: prepare-ci-toolchain.sh (ephemeral GitHub Actions job only)'
    exit 0
fi
[[ $# == 0 && ${GITHUB_ACTIONS:-} == true && -n ${GITHUB_PATH:-} ]] || exit 2
case $(uname -m) in
    x86_64) sha=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13 ;;
    aarch64) sha=62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125 ;;
    *) exit 2 ;;
esac
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 \
    "https://static.rust-lang.org/rustup/archive/1.29.4/$(uname -m)-unknown-linux-gnu/rustup-init" -o "$work/rustup-init"
printf '%s  %s\n' "$sha" "$work/rustup-init" | sha256sum -c -
chmod 0755 "$work/rustup-init"
"$work/rustup-init" -y --no-modify-path --profile minimal --default-toolchain 1.100.1 --component rustfmt --component clippy
printf '%s\n' "${CARGO_HOME:-$HOME/.cargo}/bin" >> "$GITHUB_PATH"
