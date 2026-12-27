#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'USAGE'
Usage: build-appimage.sh --stage DIRECTORY --version VERSION --output DIRECTORY
                         --appimagetool FILE --runtime FILE

Build a native-architecture Type 2 AppImage from an already prepared release.
The caller must supply checksum-verified appimagetool and runtime binaries.
GTK, WebKitGTK, GPU drivers and the desktop session remain system-provided.
USAGE
}

fail() { printf 'AppImage: %s\n' "$*" >&2; exit 1; }

if [[ ${1:-} == --help && $# == 1 ]]; then
    usage
    exit 0
fi

stage='' version='' output='' appimagetool='' runtime=''
while (( $# )); do
    [[ $# -ge 2 && -n $2 && $2 != --* ]] || fail "Missing value for $1."
    case $1 in
        --stage) [[ -z $stage ]] || fail "Duplicate $1."; stage=$2 ;;
        --version) [[ -z $version ]] || fail "Duplicate $1."; version=$2 ;;
        --output) [[ -z $output ]] || fail "Duplicate $1."; output=$2 ;;
        --appimagetool) [[ -z $appimagetool ]] || fail "Duplicate $1."; appimagetool=$2 ;;
        --runtime) [[ -z $runtime ]] || fail "Duplicate $1."; runtime=$2 ;;
        *) fail "Unexpected argument: $1" ;;
    esac
    shift 2
done
[[ -d $stage && -n $output && $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'Invalid release stage, output or version.'
[[ -f $appimagetool && ! -L $appimagetool && -x $appimagetool ]] || fail 'Expected a verified executable appimagetool.'
[[ -f $runtime && ! -L $runtime ]] || fail 'Expected a verified runtime file.'
stage=$(realpath -- "$stage")
appimagetool=$(realpath -- "$appimagetool")
runtime=$(realpath -- "$runtime")
for name in radiance radiance-browser-host radiance-gocryptfs; do
    [[ -f $stage/bin/$name && ! -L $stage/bin/$name && -x $stage/bin/$name ]] || fail "Missing regular executable: $name"
done
[[ -d $stage/bin && ! -L $stage/bin ]] || fail 'Invalid binary directory.'
licenses=$stage/bin/radiance-gocryptfs-licenses
[[ -d $licenses && ! -L $licenses && -f $licenses/LICENSE ]] || fail 'Missing vault helper licenses.'
[[ -z $(find "$licenses" ! -type d ! -type f -print -quit) ]] || fail 'Unsafe vault helper license entries.'
for name in radiance.desktop radiance.svg LICENSE NOTICE; do
    [[ -f $stage/$name && ! -L $stage/$name ]] || fail "Missing regular release file: $name"
done

case $(uname -m) in
    x86_64) arch=x86_64; machine='Advanced Micro Devices X86-64' ;;
    aarch64) arch=aarch64; machine='AArch64' ;;
    *) fail 'Unsupported native architecture.' ;;
esac
for file in "$appimagetool" "$runtime" "$stage/bin/radiance" "$stage/bin/radiance-browser-host" "$stage/bin/radiance-gocryptfs"; do
    header=$(LC_ALL=C readelf -h -- "$file")
    grep -Eq "^[[:space:]]*Machine:[[:space:]]*$machine$" <<< "$header" || fail "Unexpected ELF architecture: $file"
    grep -Eq '^[[:space:]]*Class:[[:space:]]*ELF64$' <<< "$header" || fail "Expected ELF64: $file"
done

mkdir -p -- "$output"
output=$(realpath -- "$output")
artifact=$output/Radiance-$version-$arch.AppImage
[[ ! -e $artifact && ! -L $artifact ]] || fail 'Output already exists.'
umask 022
scratch=$(mktemp -d -- "$output/.radiance-appimage.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
appdir=$scratch/Radiance.AppDir
install -d -m 0755 -- "$appdir/usr/bin" "$appdir/usr/share/doc/radiance" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/scalable/apps"
chmod 0755 "$appdir"
for name in radiance radiance-browser-host radiance-gocryptfs; do
    install -m 0755 -- "$stage/bin/$name" "$appdir/usr/bin/$name"
done
cmp -- "$stage/bin/radiance-gocryptfs" "$appdir/usr/bin/radiance-gocryptfs"
cp -R -- "$licenses" "$appdir/usr/bin/"
find "$appdir/usr/bin/radiance-gocryptfs-licenses" -type d -exec chmod 0755 {} +
find "$appdir/usr/bin/radiance-gocryptfs-licenses" -type f -exec chmod 0644 {} +
install -m 0644 -- "$stage/LICENSE" "$stage/NOTICE" "$appdir/usr/share/doc/radiance/"
install -m 0644 -- "$stage/radiance.desktop" "$appdir/usr/share/applications/radiance.desktop"
install -m 0644 -- "$stage/radiance.svg" "$appdir/usr/share/icons/hicolor/scalable/apps/radiance.svg"
ln -s usr/share/applications/radiance.desktop "$appdir/radiance.desktop"
ln -s usr/share/icons/hicolor/scalable/apps/radiance.svg "$appdir/radiance.svg"
# The AppImage marker lets the application recognise its relocatable deployment
# without trusting launcher environment variables.
printf 'Radiance AppImage v1\n' > "$appdir/.radiance-appimage"
cat > "$appdir/AppRun" <<'APPRUN'
#!/bin/sh
set -eu
appdir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
exec "$appdir/usr/bin/radiance" "$@"
APPRUN
chmod 0755 "$appdir/AppRun"
# Use the verified runtime explicitly; appimagetool must not fetch a newer one.
# Extract-and-run only applies to the tool, not to the generated application.
ARCH=$arch VERSION=$version "$appimagetool" --appimage-extract-and-run --runtime-file "$runtime" --comp zstd "$appdir" "$scratch/image.AppImage"
[[ -f $scratch/image.AppImage && ! -L $scratch/image.AppImage ]] || fail 'appimagetool did not produce a regular output.'
chmod 0755 "$scratch/image.AppImage"
# Publish without overwriting a concurrent release.
ln -T -- "$scratch/image.AppImage" "$artifact"
printf '%s\n' "$artifact"
