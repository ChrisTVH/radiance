#!/usr/bin/env bash
# Prepare the authenticated native static gocryptfs release for packaging.
set -euo pipefail
export LC_ALL=C
umask 077

usage() {
    cat <<'USAGE'
Usage: prepare-vault-helper.sh --output DIRECTORY

Prepare the pinned Linux gocryptfs helper for the native x86_64 or aarch64
architecture. Creates radiance-gocryptfs, radiance-gocryptfs-licenses/,
and radiance-gocryptfs.sha256 in DIRECTORY, without overwriting existing files.
Requires curl, GnuPG (gpg and gpgv), GNU tar/gzip and coreutils, awk/grep,
and binutils (readelf). No compiler or OpenSSL development package is needed.
USAGE
}

fail() {
    printf 'prepare-vault-helper: %s\n' "$*" >&2
    exit 1
}

if [[ $# == 1 && ( $1 == --help || $1 == -h ) ]]; then
    usage
    exit 0
fi
[[ $# == 2 && $1 == --output && -n $2 ]] || {
    usage >&2
    exit 2
}
output=$2

for tool in curl gpg gpgv sha256sum tar gzip readelf awk grep mktemp install mv uname     dirname mkdir rm; do
    command -v "$tool" >/dev/null || fail "required tool unavailable: $tool"
done

[[ $(uname -s) == Linux ]] || fail "only Linux is supported"
case $(uname -m) in
    x86_64) arch=amd64; machine='Advanced Micro Devices X86-64' ;;
    aarch64|arm64) arch=arm64; machine=AArch64 ;;
    *) fail "unsupported native architecture: $(uname -m)" ;;
esac

version=2.7.0
go_version=go1.27.3
fingerprint=FFF3E01444FED7C316A3545A895F5BC123A02740
release="https://github.com/rfjakob/gocryptfs/releases/download/v${version}"
binary_archive="gocryptfs_v${version}_linux-static_${arch}.tar.gz"
source_archive="gocryptfs_v${version}_src-deps.tar.gz"
source_prefix="gocryptfs_v${version}_src-deps"

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
metadata="$script_dir/../../data/packaging/vault"
[[ -f $metadata/SHA256SUMS ]] || fail "pinned checksums not found"

verify_hash() {
    local name=$1 path=$2 expected actual
    expected=$(awk -v file="$name" '$2 == file { print $1 }' "$metadata/SHA256SUMS")
    [[ $expected =~ ^[a-f0-9]{64}$ ]] || fail "missing or ambiguous pinned checksum: $name"
    actual=$(sha256sum < "$path")
    actual=${actual%% *}
    [[ $actual == "$expected" ]] || fail "SHA-256 mismatch: $name"
}

for name in gocryptfs-signing-key.asc license-members.txt go-runtime-notices.txt; do
    verify_hash "$name" "$metadata/$name"
done

# Check output destinations before networking. Never overwrite other files,
# including dangling symbolic links from a previous interrupted preparation.
[[ ! -L "${output%/}" ]] || fail "output directory is a symbolic link"
(umask 022; mkdir -p -- "$output")
output=$(cd -- "$output" && pwd -P)
for name in radiance-gocryptfs radiance-gocryptfs-licenses radiance-gocryptfs.sha256; do
    [[ ! -e $output/$name && ! -L $output/$name ]] || fail "output already exists: $name"
done

work=$(mktemp -d "${TMPDIR:-/tmp}/radiance-vault-helper.XXXXXXXX")
stage=''
cleanup() {
    [[ -z $stage ]] || rm -rf -- "$stage"
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

download() {
    local name=$1
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https'         --connect-timeout 20 --max-time 180 --retry 2         --output "$work/$name" "$release/$name"
    verify_hash "$name" "$work/$name"
}

# Isolate key handling from the user's normal GnuPG home. The public key is
# pinned by hash and its complete fingerprint is independently documented.
mkdir -m 700 -- "$work/gnupg"
key_details=$(gpg --no-options --homedir "$work/gnupg" --batch --with-colons     --show-keys "$metadata/gocryptfs-signing-key.asc")
primary=$(awk -F: '$1 == "pub" {want=1; next} want && $1 == "fpr" {print $10; want=0}'     <<< "$key_details")
[[ $primary == "$fingerprint" ]] || fail "unexpected release signing key"
gpg --no-options --homedir "$work/gnupg" --batch --dearmor     --output "$work/signing-key.gpg" "$metadata/gocryptfs-signing-key.asc"

authenticate_archive() {
    local name=$1
    download "$name"
    download "$name.asc"
    gpgv --homedir "$work/gnupg" --keyring "$work/signing-key.gpg" --status-fd 1         "$work/$name.asc" "$work/$name" > "$work/verification.status"
    awk -v fingerprint="$fingerprint" '
        $1 == "[GNUPG:]" && $2 == "VALIDSIG" && $3 == fingerprint && $NF == fingerprint { valid++ }
        END { exit (valid == 1 ? 0 : 1) }
    ' "$work/verification.status" || fail "release signature does not match the pinned fingerprint"
}

authenticate_archive "$binary_archive"
authenticate_archive "$source_archive"

# Extract only a known executable member. The signed, pinned release also
# contains a diagnostic executable and manpages; these are not shipped.
tar -xOzf "$work/$binary_archive" -- gocryptfs > "$work/gocryptfs-$arch"
verify_hash "gocryptfs-$arch" "$work/gocryptfs-$arch"
header=$(readelf -hW "$work/gocryptfs-$arch")
segments=$(readelf -lW "$work/gocryptfs-$arch")
dynamic=$(readelf -dW "$work/gocryptfs-$arch")
grep -Eq 'Class:[[:space:]]*ELF64$' <<< "$header" || fail "helper is not ELF64"
grep -Eq "Machine:[[:space:]]*$machine$" <<< "$header" || fail "helper architecture mismatch"
if grep -Eq '^[[:space:]]*(INTERP|DYNAMIC)[[:space:]]' <<< "$segments" ||
   grep -Eq '\(NEEDED\)' <<< "$dynamic"; then
    fail "helper is not statically linked"
fi

# Stage every output on the destination filesystem before publishing it.
stage=$(mktemp -d "$output/.prepare-vault-helper.XXXXXXXX")
install -m 0755 -- "$work/gocryptfs-$arch" "$stage/radiance-gocryptfs"
# Only now execute the verified native executable, for a non-mounting version check.
reported=$("$stage/radiance-gocryptfs" -version)
[[ $reported == "gocryptfs v$version without_openssl;"*" $go_version linux/$arch" ]] ||
    fail "unexpected verified helper version/backend: $reported"

(
    umask 022
    licenses="$stage/radiance-gocryptfs-licenses"
    mkdir -p -- "$licenses/gocryptfs-v$version"
    # Preserve the upstream relative paths. The checked-in allowlist contains
    # all vendored license files plus the module/dependency inventory.
    count=0
    while IFS= read -r member; do
        [[ $member =~ ^[A-Za-z0-9_./+-]+$ &&
           $member != /* && /$member/ != */../* && /$member/ != */./* &&
           /$member/ != *//* ]] || fail "invalid license archive member"
        path="$licenses/gocryptfs-v$version/$member"
        mkdir -p -- "$(dirname -- "$path")"
        tar -xOzf "$work/$source_archive" -- "$source_prefix/$member" > "$path"
        [[ -s $path ]] || fail "empty upstream license member: $member"
        count=$((count + 1))
    done < "$metadata/license-members.txt"
    (( count > 0 )) || fail "empty upstream license inventory"
    # Keep the original layout above, and expose the primary license at the
    # conventional root path consumed by all packaging entry points.
    install -m 0644 -- "$licenses/gocryptfs-v$version/LICENSE" "$licenses/LICENSE"
    install -m 0644 -- "$metadata/go-runtime-notices.txt" "$licenses/go-runtime-notices.txt"
    install -m 0644 -- "$metadata/README.md" "$licenses/UPSTREAM.md"
    cd -- "$stage"
    sha256sum radiance-gocryptfs > radiance-gocryptfs.sha256
)

# The checksum is the final published marker. A failed run never silently
# reuses existing output; the caller can use a fresh staging directory.
for name in radiance-gocryptfs radiance-gocryptfs-licenses radiance-gocryptfs.sha256; do
    mv -T --no-clobber -- "$stage/$name" "$output/$name"
    [[ ! -e $stage/$name && ! -L $stage/$name ]] || fail "output appeared concurrently: $name"
done
printf '%s\nPrepared authenticated helper in %s\n' "$reported" "$output"
