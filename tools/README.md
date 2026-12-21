# Radiance developer tools

Each script is its own executable entry point. Run it with `--help` to see its options.

## Build and verification

| Entry point | Purpose |
| --- | --- |
| [`utils/build-release.sh`](utils/build-release.sh) | Build the current Git commit from a clean checkout. |
| [`utils/release-version.sh`](utils/release-version.sh) | Calculate the release version from Git history. |
| [`utils/test-linux-arm64.sh`](utils/test-linux-arm64.sh) | Build and verify Linux ARM64 from the working tree. |

The release tool supports GNU/Linux on x86-64 and ARM64. It uses the native
target by default unless Cargo is configured for another supported target.
To select a target explicitly, use `--system linux --arch` (aliases: `amd64`
and `arm64`):

```sh
tools/utils/build-release.sh --system linux --arch x86_64
tools/utils/build-release.sh --system linux --arch aarch64 --runner /path/to/arm64-runner
```

A cross-build requires the matching Rust target and a compatible C compiler
and linker. For a foreign target, supply `--runner` to verify the resulting
binary's version. See [Linux ARM64 verification](utils/arm64-testing.md) for
setup and isolated test instructions.

## Icon generation

Use `--check` to verify the tracked assets without rewriting them.

| Entry point | Assets |
| --- | --- |
| [`icons/build-notification-icons.py`](icons/build-notification-icons.py) | Notification atlas. |
| [`icons/build-picker-icons.py`](icons/build-picker-icons.py) | File picker icon font. |
| [`icons/build-tray-icons.py`](icons/build-tray-icons.py) | System tray atlas. |
