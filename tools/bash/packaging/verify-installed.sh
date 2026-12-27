#!/usr/bin/env bash
# Verify a package on a fresh, disposable native CI distribution container.
set -euo pipefail
if [[ $# == 1 && $1 == --help ]]; then
    printf '%s\n' 'Usage: verify-installed.sh ubuntu24|ubuntu26|debian13|fedora45 VERSION PACKAGE_DIRECTORY (disposable CI container only)'
    exit 0
fi
[[ $# == 3 && ${RADIANCE_CI_CONTAINER:-} == 1 && $EUID == 0 ]] || exit 2
os=$1
version=$2
packages=$(realpath -e -- "$3")
[[ $version =~ ^[0-9]{2}\.(1[0-2]|[1-9])\.[1-9][0-9]*$ ]]
arch=$(uname -m)
case $arch in
    x86_64) deb_arch=amd64 ;;
    aarch64) deb_arch=arm64 ;;
    *) exit 2 ;;
esac
case $os in
    ubuntu24|ubuntu26|debian13)
        package="$packages/radiance-download-manager_${version}_$deb_arch.deb"
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y "$package" binutils desktop-file-utils util-linux
        base=/usr/lib/radiance-download-manager
        ;;
    fedora45)
        package="$packages/radiance-download-manager-$version-1.fc45.$arch.rpm"
        dnf install -y "$package" binutils desktop-file-utils util-linux
        base=/usr/libexec/radiance
        ;;
    *) exit 2 ;;
esac
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
install -d -o nobody -m 0700 "$work/home"
chmod 0755 "$work"
as_user() {
    runuser -u nobody -- env HOME="$work/home" XDG_CONFIG_HOME="$work/home/config" XDG_CACHE_HOME="$work/home/cache" XDG_DATA_HOME="$work/home/data" "$@"
}
check_binary() {
    local binary=$1 dependencies
    [[ -f $binary && ! -L $binary && -x $binary ]]
    dependencies=$(ldd "$binary")
    if grep -q 'not found' <<< "$dependencies"; then printf '%s\n' "$dependencies" >&2; exit 1; fi
    [[ $(as_user "$binary" --version) == "Radiance $version" ]]
}
[[ $(realpath /usr/bin/radiance) == "$base/radiance" ]]
[[ $(as_user /usr/bin/radiance --version) == "Radiance $version" ]]
check_binary "$base/radiance"
check_binary "$base/radiance-browser-host"
[[ -f $base/radiance-gocryptfs-licenses/LICENSE ]]
as_user "$base/radiance-gocryptfs" -version
helper_dynamic=$(readelf -d "$base/radiance-gocryptfs")
if grep -q NEEDED <<< "$helper_dynamic"; then exit 1; fi
desktop-file-validate /usr/share/applications/radiance.desktop
[[ -f /usr/share/icons/hicolor/scalable/apps/radiance.svg ]]
# AppImage extraction deliberately does not pretend to test FUSE or a real compositor.
image="$packages/Radiance-$version-$arch.AppImage"
install -m 0755 "$image" "$work/Radiance test.AppImage"
[[ $(as_user "$work/Radiance test.AppImage" --appimage-extract-and-run --version) == "Radiance $version" ]]
install -d -o nobody -m 0700 "$work/extracted"
(
    cd "$work/extracted"
    as_user "$work/Radiance test.AppImage" --appimage-extract >/dev/null
    root=$PWD/squashfs-root
    [[ $(as_user "$root/AppRun" --version) == "Radiance $version" ]]
    check_binary "$root/usr/bin/radiance"
    check_binary "$root/usr/bin/radiance-browser-host"
    [[ -f $root/usr/bin/radiance-gocryptfs-licenses/LICENSE ]]
    cmp "$base/radiance-gocryptfs" "$root/usr/bin/radiance-gocryptfs"
    as_user "$root/usr/bin/radiance-gocryptfs" -version
)
printf 'Native package and extracted AppImage runtime checks passed on %s (%s).\n' "$os" "$arch"
