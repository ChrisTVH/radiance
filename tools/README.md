# Radiance developer tools

Each script is its own executable entry point. Run it with `--help` to see its options.

## Build and verification

| Entry point | Purpose |
| --- | --- |
| [`utils/build-release.sh`](utils/build-release.sh) | Build the current Git commit from a clean checkout. |
| [`utils/release-version.sh`](utils/release-version.sh) | Calculate the release version from Git history. |
| [`utils/test-linux-arm64.sh`](utils/test-linux-arm64.sh) | Build and verify Linux ARM64 from the working tree. |
| [`utils/test-browser-vault.sh`](utils/test-browser-vault.sh) | Run synthetic browser tests with a private in-memory Secret Service. |

The release tool supports GNU/Linux on x86-64 and ARM64. It uses the native
target by default unless Cargo is configured for another supported target.
To select a target explicitly, use `--system linux --arch` (aliases: `amd64`
and `arm64`):

```sh
tools/utils/build-release.sh --system linux --arch x86_64 --browser \
    --vault-helper /path/to/gocryptfs --vault-sha256 "$TRUSTED_SHA256" \
    --vault-licenses /path/to/gocryptfs-licenses
tools/utils/build-release.sh --system linux --arch aarch64 --runner /path/to/arm64-runner
```

A cross-build requires the matching Rust target and a compatible C compiler
and linker. For a foreign target, supply `--runner` to verify the resulting
binary's version. See [Linux ARM64 verification](utils/arm64-testing.md) for
setup and isolated test instructions.

## Integrated browser development

On Linux, the optional `browser` feature builds two executables next to one
another: `radiance` (the Iced download manager) and the on-demand
`radiance-browser-host` companion (GTK4, WebKitGTK, and a private Smithay compositor). The main executable
must not link GTK or WebKit. The companion is started internally when browsing
is requested; it is not a standalone browser or launcher. Build the optional
host with GTK 4.10+, WebKitGTK 2.40+, Pixman and XKB development libraries
(`gtk4`, `webkitgtk-6.0`, `pixman-1`, and `xkbcommon`). On Fedora the
additional development packages are `pixman-devel` and `libxkbcommon-devel`.

Build from the working tree and launch the lightweight executable:

```sh
cargo build --locked --release -p radiance-desktop --features browser --bins
target/release/radiance
```

The clean release builder accepts `--browser` to package both matching Radiance ELF
executables with the same version and the separate `radiance-gocryptfs` helper.
Supply a trusted target-specific gocryptfs build, an independently verified SHA-256,
and its upstream license directory (including dependency notices). It never downloads
or installs gocryptfs. Persistent browser profiles require working FUSE and an
unlocked Linux Secret Service; data is not written to an unencrypted fallback.
If the protected catalog cannot be opened, the user can explicitly choose a
temporary browser session. Without `--browser`, the release builder produces
only the lightweight download manager. Keep the browser host, `radiance-gocryptfs`
and its license directory next to `radiance` when distributing the browser-enabled
build. Include `LICENSE` and `NOTICE` when distributing it.
For working-tree builds, stage the trusted executable as `radiance-gocryptfs` beside
the actual Radiance executable or test binary (Cargo may place test executables in
a distinct output directory). The browser does not search PATH for this helper.
Persistent profiles retain the exclusive lease through ordinary FUSE unmount.
The browser host waits for native downloads, view/session destruction, pending
profile workers and unmount completion before exiting. Forced or lazy unmounts
are not used. An abnormal process termination can leave a mounted vault until
normal cleanup succeeds; desktop startup checks stale mounts asynchronously,
without starting WebKit or opening the keyring, and reopening the same profile
also checks and closes a stale mount under its exclusive lock. A still-busy mount is not
reused and never becomes an unencrypted fallback.
Unencrypted browser profile data, pin records and old browser-source sidecars
are rejected without reading or modifying them. Browser profile data, pinned URLs
and identified browser download source records use encrypted storage. A schedule
containing browser offers is also encrypted, including the source URL, suggested
name and landing-page identity. Session credentials are never persisted in the
schedule. A queue containing only ordinary downloads needs no wallet. Ordinary
download history and active transfer recovery journals are outside this browser
storage format.

The desktop-side controller and embedded Iced surface live in
`crates/desktop/src/host/`. Iced owns the visible desktop toplevel for the
whole session. The temporary browser host draws its GTK panel into an
isolated Smithay Wayland display and returns bounded RGBA frames; Iced
forwards pane-local input. The compositor implementation belongs to
`radiance_platform::offscreen`, the GTK panel to
`crates/desktop/src/bin/browser_host/`, and the shared protocol to
`crates/desktop/src/browser_bridge/`. Linux socket and inherited descriptor
primitives belong to `radiance_platform::process::ipc`.


The ignored native smoke tests use a private display, an isolated D-Bus
session with no desktop service activation, synthetic input, and temporary profiles. The browser-host test
requires both current executables and loopback network access:

```sh
scratch=$(mktemp -d)
mkdir -p "$scratch"/{runtime,data,cache,config,state,empty-portals}
chmod 700 "$scratch/runtime"
export XDG_RUNTIME_DIR="$scratch/runtime" XDG_DATA_HOME="$scratch/data"
export XDG_CACHE_HOME="$scratch/cache" XDG_CONFIG_HOME="$scratch/config"
export XDG_STATE_HOME="$scratch/state" XDG_CURRENT_DESKTOP=RadianceSmoke
export XDG_DESKTOP_PORTAL_DIR="$scratch/empty-portals"

tools/utils/test-browser-vault.sh cargo test --locked --release -p radiance-desktop \
    --features browser --bin radiance-browser-host -- --ignored \
    --exact host::window::smoke::offscreen_panel_frames_input_and_native_sessions

tools/utils/test-browser-vault.sh cargo test --locked --release -p radiance-platform \
    --features browser,desktop,offscreen --lib -- --ignored \
    --exact linux::browser::offscreen::smoke::private_webkit_input_and_resume
```

For end-to-end desktop verification, exercise open, resize, expand,
last-tab close and reopen on an isolated native window. The Iced toplevel
must survive, and the browser child must exit after handing off pending
download requests. Confirm that Radiance can complete accepted downloads
without keeping the browser process alive.

## Icon generation

Use `--check` to verify the tracked assets without rewriting them.

| Entry point | Assets |
| --- | --- |
| [`icons/build-notification-icons.py`](icons/build-notification-icons.py) | Notification atlas. |
| [`icons/build-picker-icons.py`](icons/build-picker-icons.py) | File picker icon font. |
| [`icons/build-tray-icons.py`](icons/build-tray-icons.py) | System tray atlas. |
