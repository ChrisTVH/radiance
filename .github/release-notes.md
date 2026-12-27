Radiance **{{VERSION}}** brings the download manager and its optional integrated
browser together in a native Linux application.

## Download

Choose the package for your distribution and CPU architecture. Each download
has a matching SHA-256 checksum.

{{PACKAGES}}

### Install

- **Debian 13 / Ubuntu 24.04 and 26.04 LTS:** `sudo apt install ./PACKAGE.deb`
- **Fedora 45:** `sudo dnf install ./PACKAGE.rpm`
- **Other compatible Linux systems:** `chmod +x ./PACKAGE.AppImage`, then launch it.

Replace `PACKAGE` with the downloaded filename. Run Radiance as your normal
user, not as root.

To verify any downloaded package, keep its matching `.sha256` file in the same
directory and run `sha256sum -c PACKAGE.sha256`.

### System requirements

Native packages declare their runtime dependencies. AppImage users need a
compatible GNU/Linux desktop and system libraries, including GTK4 and WebKitGTK
6.0 for integrated browsing. Encrypted persistent browser profiles require
FUSE 3 and an available Secret Service-compatible keyring. Hardware acceleration
uses the system's graphics drivers, with software rendering available as a
fallback.

See the [complete runtime requirements](https://github.com/ChrisTVH/radiance/blob/{{COMMIT}}/README.md#system-dependencies)
and [user guide](https://github.com/ChrisTVH/radiance/blob/{{COMMIT}}/README.md).
No compiler or development toolchain is required to use the packages.

## What's changed in {{VERSION}}

{{CHANGES}}

---

[Source commit](https://github.com/ChrisTVH/radiance/commit/{{COMMIT}}) ·
[Report an issue](https://github.com/ChrisTVH/radiance/issues) ·
[License](https://github.com/ChrisTVH/radiance/blob/{{COMMIT}}/LICENSE)
