#!/usr/bin/env bash
# Assemble the common native release layout without rebuilding or altering ELF files.
set -euo pipefail
if [[ $# == 1 && $1 == --help ]]; then
    printf '%s\n' 'Usage: stage-release.sh --release DIRECTORY --version VERSION --output DIRECTORY'
    exit 0
fi
[[ $# == 6 && $1 == --release && $3 == --version && $5 == --output ]] || {
    echo 'See --help.' >&2; exit 2;
}
source_dir=$(realpath -e -- "$2")
version=$4
output=$6
[[ $version =~ ^[0-9]{2}\.(1[0-2]|[1-9])\.[1-9][0-9]*$ && ! -e $output && ! -L $output ]] || exit 2
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd -P)
for name in radiance radiance-browser-host radiance-gocryptfs; do
    [[ -f $source_dir/$name && ! -L $source_dir/$name && -x $source_dir/$name ]]
    readelf -h "$source_dir/$name" >/dev/null
done
[[ "$("$source_dir/radiance" --version)" == "Radiance $version" ]]
[[ "$("$source_dir/radiance-browser-host" --version)" == "Radiance $version" ]]
licenses=$source_dir/radiance-gocryptfs-licenses
[[ -d $licenses && ! -L $licenses && -f $licenses/LICENSE ]]
[[ -z $(find "$licenses" ! -type f ! -type d -print -quit) ]]
mkdir -p -- "$(dirname -- "$output")"
scratch=$(mktemp -d -- "$(dirname -- "$output")/.stage-release.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
install -d -m 0755 "$scratch/bin"
install -m 0755 -- "$source_dir"/{radiance,radiance-browser-host,radiance-gocryptfs} "$scratch/bin/"
cp -R -- "$licenses" "$scratch/bin/"
find "$scratch/bin/radiance-gocryptfs-licenses" -type d -exec chmod 0755 {} +
find "$scratch/bin/radiance-gocryptfs-licenses" -type f -exec chmod 0644 {} +
install -m 0644 -- "$root/crates/desktop/assets/launcher/radiance.desktop" "$root/crates/desktop/assets/branding/radiance.svg" "$root/LICENSE" "$root/NOTICE" "$scratch/"
desktop-file-validate "$scratch/radiance.desktop"
chmod 0755 "$scratch"
mv -T --no-clobber -- "$scratch" "$output"
[[ ! -e $scratch ]]
