#!/usr/bin/env bash
# Fetch pinned native AppImage construction tools, verifying upstream release digests.
set -euo pipefail
if [[ $# == 1 && $1 == --help ]]; then
    printf '%s\n' 'Usage: prepare-appimage-tools.sh --output DIRECTORY'
    exit 0
fi
[[ $# == 2 && $1 == --output && ! -e $2 && ! -L $2 ]] || exit 2
arch=$(uname -m)
case $arch in
    x86_64)
        tool=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
        runtime=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    aarch64)
        tool=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
        runtime=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    *) exit 2 ;;
esac
mkdir -p -- "$(dirname -- "$2")"
work=$(mktemp -d -- "$(dirname -- "$2")/.appimage-tools.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
fetch() {
    local url=$1 file=$2 sha=$3
    curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 "$url" -o "$work/$file"
    printf '%s  %s\n' "$sha" "$work/$file" | sha256sum -c -
    chmod 0755 "$work/$file"
}
fetch "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$arch.AppImage" appimagetool "$tool"
fetch "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$arch" runtime "$runtime"
mv -T --no-clobber -- "$work" "$2"
[[ ! -e $work ]]
