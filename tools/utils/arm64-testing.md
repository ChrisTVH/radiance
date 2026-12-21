# Verify Radiance on Linux ARM64

Use `aarch64-unknown-linux-gnu` for the graphical build. Radiance loads Wayland or X11 libraries at runtime, so a static musl executable or a successful `cargo check` alone does not verify the desktop.

On a native ARM64 GNU/Linux host with Rust, a compiler, binutils, Python 3, the desktop runtime libraries, and `dbus-run-session`:

```sh
tools/utils/test-linux-arm64.sh
```

On another architecture, first configure the C compiler and Rust linker for the ARM64 GNU target. Use a GNU cross-compiler and linker compatible with the runtime glibc, or use Zig for C compilation with a separate linker that accepts Rust’s ARM64 linker options. Install the matching Rust target separately. To run the tests without registering a system emulator, provide one executable wrapper that calls `qemu-aarch64 -L /path/to/arm64-sysroot "$@"`.

```sh
export CC_aarch64_unknown_linux_gnu=/path/to/aarch64-cc
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=/path/to/aarch64-linker
tools/utils/test-linux-arm64.sh --runner /path/to/arm64-runner
```

The script validates the ELF architecture and glibc loader, checks the executable's version, runs the workspace tests, and exercises the tray against a private D-Bus session. A runner is passed to tests that re-execute their own binary. Use `--build-only` to check the executable without running it; this does not run the tests. Use `CARGO_NET_OFFLINE=true` if all dependencies are already cached.

A desktop smoke test also needs a private Wayland compositor or X server, the matching ARM64 client libraries, and a temporary profile. In user-mode QEMU without binfmt registration, bypass the application's in-place renderer handoff for the smoke test by launching `env ICED_BACKEND=tiny-skia /path/to/arm64-runner /path/to/radiance --renderer-worker software` in that test session. This does not validate the normal renderer handoff or GPU acceleration. Check normal launch, Vulkan, and OpenGL separately on ARM64 hardware.
