# Verify Radiance on Linux ARM64

Use `aarch64-unknown-linux-gnu` for the graphical build. Radiance loads Wayland or X11 libraries at runtime, so a static musl executable or a successful `cargo check` alone does not verify the desktop.

The verification script builds the Iced client and the on-demand browser host in separate Cargo invocations. It checks that the main executable does not link WebKitGTK, GTK or Pixman. Both the normal build and the full workspace tests require the development libraries and pkg-config metadata for GTK 4.10 or newer (`gtk4`) and WebKitGTK 2.40 or newer (`webkitgtk-6.0`), plus Pixman and XKB development libraries (`pixman-1`, `xkbcommon`). The legacy `webkit2gtk-4.1` ABI is not interchangeable.

The script prepares the [pinned input sources](../README.md#preparing-the-locked-input-libraries) before building. GNU patch and the original registry archives listed in the pinned manifest are required on the build host.

On a native ARM64 GNU/Linux host with Rust, a compiler, binutils, Python 3, the native libraries above, the desktop runtime libraries, and `dbus-run-session`:

```sh
tools/bash/verification/test-linux-arm64.sh
```

On another architecture, first configure the C compiler and Rust linker for the ARM64 GNU target. Use a GNU cross-compiler and linker compatible with the runtime glibc, or use Zig for C compilation with a separate linker that accepts Rust’s ARM64 linker options. Install the matching Rust target separately. To run the tests without registering a system emulator, provide one executable wrapper that calls `qemu-aarch64 -L /path/to/arm64-sysroot "$@"`.

```sh
export CC_aarch64_unknown_linux_gnu=/path/to/aarch64-cc
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=/path/to/aarch64-linker
tools/bash/verification/test-linux-arm64.sh --runner /path/to/arm64-runner
```

For cross-compilation of the full test suite, ensure pkg-config resolves the ARM64 sysroot's target libraries and their transitive dependencies, not the host libraries. Configure a target-specific pkg-config wrapper or set the target-specific `PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu` and `PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu` variables for the sysroot.

The script validates the ELF architecture and glibc loader of both executables, checks their versions, runs the non-ignored workspace tests, and exercises the tray against a private D-Bus session. It does not exercise the ignored native WebKit display fixtures; verify them separately in an isolated graphical session on the target. A runner is passed to tests that re-execute their own binary. Use `--build-only` to check both executables without running them; this does not run the tests. Use `CARGO_NET_OFFLINE=true` if all dependencies are already cached.

A desktop smoke test also needs a private Wayland compositor or X server, the matching ARM64 client libraries, and a temporary profile. In user-mode QEMU without binfmt registration, bypass the application's in-place renderer handoff for the smoke test by launching `env ICED_BACKEND=tiny-skia /path/to/arm64-runner /path/to/radiance --renderer-worker software` in that test session. This does not validate the normal renderer handoff or GPU acceleration. Check normal launch, Vulkan, and OpenGL separately on ARM64 hardware.
