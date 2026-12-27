#!/usr/bin/env bash
# Package an already verified native Radiance release for Fedora 45.
set -euo pipefail
export LC_ALL=C

usage() {
    cat <<'HELP'
Usage: build-rpm.sh --stage DIRECTORY --version YY.M.N --output DIRECTORY

Build a native Fedora 45 RPM from a staged release. The stage must contain
bin/radiance, bin/radiance-browser-host, bin/radiance-gocryptfs,
bin/radiance-gocryptfs-licenses/, radiance.desktop, radiance.svg, LICENSE
and NOTICE. Supports native x86_64 and AArch64. Does not install packages.
HELP
}

fail() {
    printf 'RPM packaging: %s\n' "$*" >&2
    exit 1
}

if [[ $# == 1 && ( $1 == --help || $1 == -h ) ]]; then
    usage
    exit 0
fi

stage=''
version=''
output=''
while (( $# )); do
    case $1 in
        --stage)
            [[ -z $stage && $# -ge 2 && -n $2 ]] || fail 'Expected one stage directory.'
            stage=$2
            ;;
        --version)
            [[ -z $version && $# -ge 2 && -n $2 ]] || fail 'Expected one release version.'
            version=$2
            ;;
        --output)
            [[ -z $output && $# -ge 2 && -n $2 ]] || fail 'Expected one output directory.'
            output=$2
            ;;
        *) fail "Unknown argument: $1. See --help." ;;
    esac
    shift 2
done
[[ -n $stage && -n $output && $version =~ ^[0-9]{2}\.(1[0-2]|[1-9])\.[1-9][0-9]*$ ]] ||
    fail 'Stage, output and a valid YY.M.N version are required.'
[[ -d $stage ]] || fail 'Stage directory does not exist.'
stage=$(realpath -e -- "$stage")

release=$(rpm --eval '%{?fedora}') || fail 'Cannot determine Fedora version.'
[[ $release == 45 ]] || fail 'Build this package on Fedora 45.'
arch=$(rpm --eval '%{_arch}')
case $arch in
    x86_64) machine='Advanced Micro Devices X86-64' ;;
    aarch64) machine='AArch64' ;;
    *) fail "Unsupported Fedora architecture: $arch" ;;
esac
[[ $(uname -m) == "$arch" ]] || fail 'Native builds only.'

for tool in rpmbuild rpm rpm2cpio cpio readelf desktop-file-validate tar gzip sha256sum; do
    command -v "$tool" >/dev/null || fail "Required build tool not installed: $tool."
done

for file in LICENSE NOTICE radiance.desktop radiance.svg; do
    [[ -f $stage/$file && ! -L $stage/$file && -s $stage/$file ]] ||
        fail "Missing or invalid release file: $file."
done
[[ -d $stage/bin && ! -L $stage/bin ]] || fail 'Invalid bin directory.'
for binary in radiance radiance-browser-host radiance-gocryptfs; do
    path=$stage/bin/$binary
    [[ -f $path && ! -L $path && -x $path ]] ||
        fail "Missing or invalid executable: $binary."
    header=$(readelf -h -- "$path") || fail "Cannot inspect ELF: $binary."
    [[ $(awk -F ': *' '/^ *Machine:/ { print $2 }' <<< "$header") == "$machine" &&
       $(awk -F ': *' '/^ *Class:/ { print $2 }' <<< "$header") == ELF64 ]] ||
        fail "Wrong architecture: $binary."
done
licenses=$stage/bin/radiance-gocryptfs-licenses
[[ -d $licenses && ! -L $licenses && -f $licenses/LICENSE && -s $licenses/LICENSE ]] ||
    fail 'Missing helper license directory.'
[[ -z $(find "$licenses" ! -type f ! -type d -print -quit) ]] ||
    fail 'Non-regular entry in helper licenses.'
desktop-file-validate "$stage/radiance.desktop"
helper_sha=$(sha256sum -- "$stage/bin/radiance-gocryptfs")
helper_sha=${helper_sha%% *}

spec=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../data/packaging/rpm" && pwd -P)/radiance.spec
scratch=$(mktemp -d /tmp/radiance-rpm.XXXXXXXX)
pending=''
cleanup() {
    if [[ -n $pending ]]; then rm -f -- "$pending"; fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT
mkdir -p "$scratch"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS,radiance-stage/bin}
snapshot=$scratch/radiance-stage
for file in LICENSE NOTICE radiance.desktop radiance.svg; do
    install -m 0644 -- "$stage/$file" "$snapshot/$file"
done
for binary in radiance radiance-browser-host radiance-gocryptfs; do
    install -m 0755 -- "$stage/bin/$binary" "$snapshot/bin/$binary"
done
cp -RP -- "$licenses" "$snapshot/bin/radiance-gocryptfs-licenses"
[[ -z $(find "$snapshot/bin/radiance-gocryptfs-licenses" ! -type f ! -type d -print -quit) ]] ||
    fail 'Non-regular entry in staged helper licenses.'
find "$snapshot/bin/radiance-gocryptfs-licenses" -type d -exec chmod 0755 -- {} +
find "$snapshot/bin/radiance-gocryptfs-licenses" -type f -exec chmod 0644 -- {} +
snapshot_sha=$(sha256sum -- "$snapshot/bin/radiance-gocryptfs")
[[ ${snapshot_sha%% *} == "$helper_sha" ]] || fail 'Vault helper changed during staging.'
mtime=()
if [[ -n ${SOURCE_DATE_EPOCH:-} ]]; then
    [[ $SOURCE_DATE_EPOCH =~ ^[0-9]+$ ]] || fail 'Invalid SOURCE_DATE_EPOCH.'
    mtime=(--mtime="@$SOURCE_DATE_EPOCH")
fi
tar --sort=name --owner=0 --group=0 --numeric-owner "${mtime[@]}" \
    -C "$scratch" -cf - radiance-stage | gzip -n > "$scratch/SOURCES/radiance-stage.tar.gz"

rpmbuild -bb --define "_topdir $scratch" --define "radiance_version $version" "$spec"
name=radiance-download-manager
filename=$name-$version-1.fc45.$arch.rpm
package=$scratch/RPMS/$arch/$filename
[[ -f $package ]] || fail "Expected RPM not created: $filename."
[[ $(rpm -qp --qf '%{NAME} %{VERSION} %{RELEASE} %{ARCH}' "$package") == "$name $version 1.fc45 $arch" ]] ||
    fail 'RPM metadata mismatch.'
requirements=$(rpm -qp --requires "$package")
[[ $requirements == *'libwebkitgtk-6.0.so.'* && $requirements == *'libgtk-4.so.'* &&
   $requirements == *'libc.so.6'* ]] || fail 'RPM did not generate required ELF dependencies.'
# Check the bytes from the built RPM rather than from the buildroot, because
# RPM post-install processing must not change the verified vault executable.
packaged_sha=$(rpm2cpio "$package" |
    cpio --quiet -i --to-stdout './usr/libexec/radiance/radiance-gocryptfs' | sha256sum)
[[ ${packaged_sha%% *} == "$helper_sha" ]] || fail 'RPM altered the vault helper.'

mkdir -p -- "$output"
pending=$(mktemp -- "$output/.radiance-rpm.XXXXXXXX")
install -m 0644 -- "$package" "$pending"
# Publish only complete output, without overwriting an existing release.
ln -T -- "$pending" "$output/$filename" || fail "Cannot publish RPM: $filename."
printf 'Fedora RPM: %s\n' "$output/$filename"
