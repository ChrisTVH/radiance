# Bundled vault helper: gocryptfs 2.7.0

Radiance packages the upstream **gocryptfs** static Linux binary for the native
architecture (amd64 or arm64), renamed `radiance-gocryptfs`. These release builds
use the Go crypto implementation rather than OpenSSL; the executable has no ELF
interpreter or dynamic dependencies. FUSE and the system's keyring still
belong to the host system.

- Release and checksums: [gocryptfs v2.7.0](https://github.com/rfjakob/gocryptfs/releases/tag/v2.7.0),
  [GitHub release asset metadata](https://api.github.com/repos/rfjakob/gocryptfs/releases/tags/v2.7.0).
- Signing key: [upstream verification instructions](https://nuetzlich.net/gocryptfs/releases/),
  [published public key](https://nuetzlich.net/gocryptfs-signing-key.pub).
  Its complete primary fingerprint is `FFF3E01444FED7C316A3545A895F5BC123A02740`.
- gocryptfs and all vendored dependency license notices: the authenticated
  `gocryptfs_v2.7.0_src-deps.tar.gz` archive. The packaging tool extracts the exact
  members listed in `license-members.txt`, preserving their relative paths.
- Go runtime notices: `go-runtime-notices.txt` contains the root LICENSE and
  PATENTS and standard-library license notices from the Go 1.27.3 source archive.
  Its SHA-256, `6e7749035cf360f06b2575d162ea79df9fda8ef671889e5c375f8e50777f26bb`,
  is published by the [Go download service](https://go.dev/dl/?mode=json&include=all).
  The archive is available at
  [go.dev/dl/go1.27.3.src.tar.gz](https://go.dev/dl/go1.27.3.src.tar.gz).

The preparation script verifies pinned archive and signature SHA-256 values, then
checks detached signatures against the pinned public key in an isolated keyring.
It checks the native static ELF and its version before publishing the executable,
license notices, and an executable SHA-256 record. It requires Bash, curl, GnuPG
(`gpg`, `gpgv`), GNU tar/gzip and coreutils, awk/grep, and binutils (`readelf`).
Neither Go nor OpenSSL development packages are needed. No checksum or signing
failure falls back to an unverified or system-installed executable.

When updating this helper, independently verify the release's signing key and
signatures, replace the pinned archive, signature and extracted-binary hashes,
reconcile the full vendored license inventory, and update the Go runtime notices
for the compiler version actually embedded in the release.
