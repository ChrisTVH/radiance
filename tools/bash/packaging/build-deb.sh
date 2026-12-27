#!/usr/bin/env bash
# Build a native Debian binary package from the complete, prepared release.
set -euo pipefail
export LC_ALL=C TZ=UTC
umask 022

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'HELP'
Usage: build-deb.sh --stage DIRECTORY --version YY.M.N --output DIRECTORY

Package the staged release for the native amd64 or arm64 Debian architecture.
Build on Ubuntu 24.04 to target the shared Debian/Ubuntu ABI baseline. System
library dependencies are derived from all three binaries using dpkg-shlibdeps.
The stage must contain bin/radiance, bin/radiance-browser-host,
bin/radiance-gocryptfs, bin/radiance-gocryptfs-licenses/, radiance.desktop,
radiance.svg, LICENSE and NOTICE. The supplied release must already be trusted.
No dependencies are installed, and existing artifacts are not overwritten.
HELP
}

stage=
version=
output=
while (( $# )); do
    case $1 in
        --stage)
            [[ -z $stage && ${2:-} && $2 != -* ]] || fail 'Expected one --stage DIRECTORY.'
            stage=$2; shift 2 ;;
        --version)
            [[ -z $version && ${2:-} && $2 != -* ]] || fail 'Expected one --version YY.M.N.'
            version=$2; shift 2 ;;
        --output)
            [[ -z $output && ${2:-} && $2 != -* ]] || fail 'Expected one --output DIRECTORY.'
            output=$2; shift 2 ;;
        --help|-h)
            (( $# == 1 )) && [[ -z $stage && -z $version && -z $output ]] || fail 'Use --help on its own.'
            usage; exit 0 ;;
        *) fail "Unknown argument: $1. See --help." ;;
    esac
done
[[ -n $stage && -n $output && $version =~ ^[0-9]{2}\.(1[0-2]|[1-9])\.[1-9][0-9]*$ ]] || fail 'A stage, release version and output directory are required.'
[[ -d $stage && ! -L $stage && -d $stage/bin && ! -L $stage/bin ]] || fail 'Expected a regular release stage directory.'
stage=$(realpath -- "$stage")
license_dir=$stage/bin/radiance-gocryptfs-licenses
[[ -d $license_dir && ! -L $license_dir ]] || fail 'Missing helper license directory.'
nonregular=$(find "$license_dir" ! -type f ! -type d -print -quit)
[[ -z $nonregular ]] || fail 'The helper license directory must contain only regular files and directories.'
for name in LICENSE NOTICE radiance.desktop radiance.svg bin/radiance-gocryptfs-licenses/LICENSE; do
    [[ -f $stage/$name && ! -L $stage/$name && -s $stage/$name ]] || fail "Missing or invalid staged file: $name."
done
for name in radiance radiance-browser-host radiance-gocryptfs; do
    [[ -f $stage/bin/$name && ! -L $stage/bin/$name && -x $stage/bin/$name ]] || fail "Missing or invalid staged executable: $name."
done
for tool in dpkg dpkg-deb dpkg-shlibdeps readelf; do
    command -v "$tool" >/dev/null || fail "Required packaging tool not found: $tool."
done

arch=$(dpkg --print-architecture)
case $arch in
    amd64) machine='Advanced Micro Devices X86-64' ;;
    arm64) machine='AArch64' ;;
    *) fail "Unsupported Debian architecture: $arch." ;;
esac

# Rebuild on the shared baseline rather than silently shipping an incompatible host binary.
verify_elf() {
    local header versions newest
    header=$(readelf -hW "$1") || fail "Invalid ELF: $1."
    [[ $(awk '/Class:/{print $2}' <<< "$header") == ELF64 &&
       $(awk '/Data:/{sub(/^[^:]*:[[:space:]]*/, ""); print}' <<< "$header") == *'little endian' &&
       $(awk '/Machine:/{sub(/^[^:]*:[[:space:]]*/, ""); print}' <<< "$header") == "$machine" ]] || fail "ELF architecture mismatch: $1."
    versions=$(readelf --version-info --wide "$1") || fail "Cannot read ELF versions: $1."
    newest=$(awk '{for (i=1;i<=NF;i++) if ($i ~ /^GLIBC_[0-9]+(\.[0-9]+)+$/) print substr($i,7)}' <<< "$versions" | sort -V | tail -1)
    if [[ -n $newest ]] && dpkg --compare-versions "$newest" gt 2.39; then
        fail "$1 requires GLIBC_$newest; rebuild for the GLIBC_2.39 baseline."
    fi
}

package=radiance-download-manager
filename=${package}_${version}_${arch}.deb
mkdir -p -- "$output"
output=$(realpath -- "$output")
[[ ! -e $output/$filename && ! -L $output/$filename ]] || fail "Artifact already exists: $output/$filename."
scratch=$(mktemp -d)
pending=
cleanup() {
    rm -rf -- "$scratch"
    if [[ -n $pending ]]; then rm -f -- "$pending"; fi
}
trap cleanup EXIT

root=$scratch/debian/$package
app=$root/usr/lib/$package
doc=$root/usr/share/doc/$package
install -d -m 0755 "$root/DEBIAN" "$app/radiance-gocryptfs-licenses" "$root/usr/bin" \
    "$root/usr/share/applications" "$root/usr/share/icons/hicolor/scalable/apps" "$doc"
for name in radiance radiance-browser-host radiance-gocryptfs; do
    install -m 0755 -- "$stage/bin/$name" "$app/$name"
    verify_elf "$app/$name"
done
# The real ELF files must be siblings, with no writable installation ancestors.
ln -s "../lib/$package/radiance" "$root/usr/bin/radiance"
cp -R --no-dereference -- "$license_dir"/. "$app/radiance-gocryptfs-licenses/"
nonregular=$(find "$app/radiance-gocryptfs-licenses" ! -type f ! -type d -print -quit)
[[ -z $nonregular ]] || fail 'Non-regular helper license entry in the copied package.'
find "$app/radiance-gocryptfs-licenses" -type d -exec chmod 0755 -- {} +
find "$app/radiance-gocryptfs-licenses" -type f -exec chmod 0644 -- {} +
install -m 0644 -- "$stage/radiance.desktop" "$root/usr/share/applications/radiance.desktop"
install -m 0644 -- "$stage/radiance.svg" "$root/usr/share/icons/hicolor/scalable/apps/radiance.svg"
install -m 0644 -- "$stage/LICENSE" "$doc/LICENSE"
install -m 0644 -- "$stage/NOTICE" "$doc/NOTICE"
{
    cat "$doc/NOTICE"
    printf '\nRadiance license:\n\n'
    cat "$doc/LICENSE"
    printf '\nThe separate gocryptfs executable includes its upstream license and dependency notices in /usr/lib/%s/radiance-gocryptfs-licenses/.\n' "$package"
} > "$doc/copyright"

# Supply the source-package context dpkg-shlibdeps expects and resolve symbols
# in the actual build environment. No missing-library information is ignored.
maintainer='Radiance maintainers <ChrisTVH@users.noreply.github.com>'
cat > "$scratch/debian/control" <<CONTROL
Source: $package
Section: net
Priority: optional
Maintainer: $maintainer

Package: $package
Architecture: any
Description: Native Linux download manager with an integrated browser
CONTROL
shlibs=$(
    cd -- "$scratch"
    dpkg-shlibdeps -O -e"$app/radiance" -e"$app/radiance-browser-host" -e"$app/radiance-gocryptfs"
) || fail 'Could not resolve shared-library dependencies for the complete release.'
[[ $shlibs == shlibs:Depends=* && $shlibs != *$'\n'* && -n ${shlibs#shlibs:Depends=} ]] || fail 'Unexpected shared-library dependency output.'
# Iced and the GPU backend load libraries dynamically; desktop helpers are
# feature-specific and must be listed independently of ELF dependencies.
installed_size=$(du -sk --apparent-size -- "$root" | awk '{print $1}')
cat > "$root/DEBIAN/control" <<CONTROL
Package: $package
Version: $version
Section: net
Priority: optional
Architecture: $arch
Maintainer: $maintainer
Installed-Size: $installed_size
Depends: ${shlibs#shlibs:Depends=}, ca-certificates, libgtk-4-1 (>= 4.10), libwebkitgtk-6.0-4 (>= 2.40), libwayland-client0, libwayland-cursor0, libx11-6, libxcursor1, libxrandr2, libxi6, libxcb1, libxkbcommon0, libxkbcommon-x11-0, xkb-data, bubblewrap, xdg-dbus-proxy, dbus-daemon, at-spi2-core, fuse3, fonts-dejavu-core | fonts-liberation
Recommends: libsecret-tools, libnotify-bin, x11-xkb-utils, libegl1, libgl1, libgles2, libgbm1, libwayland-egl1, libvulkan1
Homepage: https://github.com/ChrisTVH/radiance
Description: Native Linux download manager with an integrated browser
 Radiance manages downloads and provides an on-demand WebKit browser,
 protected profiles, desktop notifications, and accessible controls.
CONTROL

# Write in the output filesystem and publish atomically without overwriting.
pending=$(mktemp --tmpdir="$output" ".${filename}.XXXXXX")
dpkg-deb --root-owner-group --build "$root" "$pending"
[[ $(dpkg-deb --field "$pending" Package) == "$package" &&
   $(dpkg-deb --field "$pending" Version) == "$version" &&
   $(dpkg-deb --field "$pending" Architecture) == "$arch" ]] || fail 'Package metadata verification failed.'
chmod 0644 -- "$pending"
ln -T -- "$pending" "$output/$filename"
printf 'Debian package: %s\n' "$output/$filename"
