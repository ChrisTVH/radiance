# Radiance developer tools

Tools are organized by language, then by family and responsibility. Each public
script is an executable entry point. Run it with `--help` to see its options.

- `bash/build/`, `bash/packaging/` and `bash/verification/` orchestrate builds, native distributions and isolated verification.
- `python/build/`, `python/icons/` and `python/browser_fixtures/` contain independent importable Python packages and their CLI entry points.
- `rust/fixtures/` contains Rust sources shared by native verification fixtures.
- `data/` holds pinned source patches and synthetic fixture configuration.
- `docs/` contains tool-specific documentation.

## Python quality

Each Python family has a `pyproject.toml` with strict Pyright checking and Ruff
linting and formatting. Use the installed developer tools; normal Radiance build
and asset commands do not install Python packages. From the repository root:

```sh
for family in build icons browser_fixtures; do
    (
        cd "tools/python/$family" &&
        pyright --project pyproject.toml &&
        ruff check --no-cache . &&
        ruff format --check --no-cache .
    ) || exit 1
done
```

Verify behavior through the actual tool entry points (including asset
`--check`, the offline preparer and isolated native fixtures). Python test
suites are not included in the tool packages.

## Build and verification

| Entry point | Purpose |
| --- | --- |
| [`bash/build/build-release.sh`](bash/build/build-release.sh) | Build and package the complete application from a clean Git checkout. |
| [`python/build/prepare-input-deps.py`](python/build/prepare-input-deps.py) | Prepare the pinned input and accessibility library patches and configured native vault helper. |
| [`python/build/cargo-artifacts.py`](python/build/cargo-artifacts.py) | Validate Cargo artifact messages, target ELF images, and runner configuration for the Bash build tools. |
| [`bash/build/release-version.sh`](bash/build/release-version.sh) | Calculate the release version from Git history. |
| [`bash/verification/test-linux-arm64.sh`](bash/verification/test-linux-arm64.sh) | Build and verify Linux ARM64 from the working tree. |
| [`bash/verification/test-browser-vault.sh`](bash/verification/test-browser-vault.sh) | Run synthetic browser tests with a private in-memory Secret Service. |

The release tool supports GNU/Linux on x86-64 and ARM64. It uses Git, Bash,
Python, binutils, GNU coreutils, findutils, diffutils and patch. It uses the native
target by default unless Cargo is configured for another supported target.
To select a target explicitly, use `--system linux --arch` (aliases: `amd64`
and `arm64`):

```sh
tools/bash/build/build-release.sh --system linux --arch x86_64 \
    --vault-helper /path/to/gocryptfs --vault-sha256 "$TRUSTED_SHA256" \
    --vault-licenses /path/to/gocryptfs-licenses
tools/bash/build/build-release.sh --system linux --arch aarch64 --runner /path/to/arm64-runner \
    --vault-helper /path/to/arm64/gocryptfs --vault-sha256 "$TRUSTED_ARM64_SHA256" \
    --vault-licenses /path/to/gocryptfs-licenses
```

A cross-build requires the matching Rust target and a compatible C compiler
and linker. For a foreign target, supply `--runner` to verify the resulting
binary's version. See [Linux ARM64 verification](docs/arm64-testing.md) for
setup and isolated test instructions.

## Linux distribution packages

The [Linux packages workflow](../.github/workflows/linux-release.yml) builds
native x86-64 and ARM64 releases from the selected commit. It builds the Debian
package and AppImage on Ubuntu 24.04, and the RPM on Fedora 45. The same Debian
artifact is checked on Debian 13, Ubuntu 24.04 and Ubuntu 26.04. The AppImage
requires the compatible host WebKitGTK and desktop runtime, not development
packages; see the [user requirements](../README.md#system-dependencies).

The packaging family accepts the independently verified helper and its notices
from `prepare-vault-helper.sh`. `stage-release.sh` assembles the three
executables, assets and licenses. `build-deb.sh`, `build-rpm.sh` and
`build-appimage.sh` consume the same staging contract; run each with
`--help` for its required tools and arguments. Packages and SHA-256 records
are uploaded as workflow artifacts. Publishing is disabled by default: select
`main` and enable the `publish` input only when you intend to make a release.

The workflow resolves the exact dispatch commit and derives its version from
Git history before building. No existing tag is needed, including for the
first release. The format, lint, test, build and installation jobs must pass
before the publication step runs. Only then does it check all twelve files
(six packages and six checksum records), render release notes against the last
published release, and reserve the version tag at the verified commit.
A draft release receives the assets, and publication requires every server-side
SHA-256 digest to match the local artifact. A retry can resume an incomplete
managed draft with the identical artifact set without replacing uploaded
files. Conflicting tags, unrelated drafts, mismatched assets, and already
published or older versions fail closed; the workflow never moves a tag or
overwrites a release. If a run fails after reserving a tag, rerun its failed
publication job using the original artifacts. Drafts and unpublished tags do
not form the next release's changelog boundary.

Preview notes from local Git tags without publishing:

```sh
tools/python/build/release-notes.py --commit HEAD
```

Installation checks run in disposable native distribution containers. They
verify executable identity, runtime linkage, desktop assets, helper integrity
and AppImage extraction. These checks do not certify physical GPU, graphical
desktop integration, FUSE mounts or hardware accessibility; those require a
real session on the target system.

## Preparing the locked input libraries

For native development, first register the trusted helper once. Use a durable
source outside the workspace’s `target/` and an independently verified SHA-256:

```sh
tools/python/build/prepare-input-deps.py --vault-helper /path/to/gocryptfs \
    --vault-sha256 "$TRUSTED_SHA256"
```

After cleaning or updating the checkout, run:

```sh
tools/python/build/prepare-input-deps.py
```

This tool requires Python 3 and GNU patch. It reconstructs the pinned patched
Iced, Winit, Smithay and AccessKit crates under the ignored `target/input-deps/` directory.
It does not install anything, use the network or modify the Cargo registry.
A normal `cargo clean` removes the generated sources along with other build
outputs. Run the preparer again after cleaning or updating Radiance and before
any direct Cargo command that resolves dependencies; unchanged inputs are
verified and reused. A configured native vault helper is restored to
`target/release/radiance-gocryptfs` in the same step. Release builds prepare
the archived source snapshot; the ARM64 verification tool prepares the
working checkout automatically. Use `--input-only` for source-only checks,
cross builds or an isolated target directory. Normal preparation refuses to
report an unconfigured native build as ready. The release builder packages its
own explicitly supplied target-specific helper.

Each original crate must be available in Cargo's registry cache or in one
directory specified by `RADIANCE_INPUT_ARCHIVES` (absolute path). For a cold
cache, outside the checkout use `cargo info --registry crates-io NAME@VERSION`
for each [pinned crate](data/input-deps/manifest.json), or provide its original
`NAME-VERSION.crate` archive from crates.io. Keeping a copy of these pinned
archives allows a clean source snapshot to be prepared offline. The rest of
Cargo's locked dependencies must also be cached for an offline build.

The manifest pins the archive SHA-256, patch SHA-256 and resulting source
tree for each crate. The first 16 hexadecimal digits of the manifest's
SHA-256 identify the bundle used by the workspace manifest. Patches apply
without fuzz to fresh originals; incomplete bundles are not published. If
verification finds local edits, move the affected generated bundle aside
before rebuilding. Do not edit the generated crates as a source of record.
Carry upstream copyright and license notices in distributions (see `NOTICE`).

## Integrated browser development

On Linux, the default desktop build includes the integrated browser with GPU
acceleration and software fallback. It builds two executables next to one another: `radiance` (the Iced download
manager) and the on-demand `radiance-browser-host` companion (GTK4, WebKitGTK,
and a private Smithay compositor). The main executable must not link GTK
or WebKit. The companion is started internally when browsing
is requested; it is not a standalone browser or launcher. Build the
host with GTK 4.10+, WebKitGTK 2.40+, Pixman and XKB development libraries
(`gtk4`, `webkitgtk-6.0`, `pixman-1`, and `xkbcommon`). On Fedora the
additional development packages are `pixman-devel` and `libxkbcommon-devel`.

Build from the working tree:

```sh
tools/python/build/prepare-input-deps.py
cargo build --locked --release -p radiance-desktop --no-default-features --features browser-gpu --bin radiance
cargo build --locked --release -p radiance-desktop --no-default-features --features browser-host-gpu --bin radiance-browser-host
```

Launch `target/release/radiance`. The preparation step restores the configured
helper automatically, including after a clean.

The default `browser-host-gpu` feature includes the software browser and the
EGL/OpenGL ES compositor. Smithay loads `libEGL.so.1` at runtime; the system
needs a hardware EGL/OpenGL ES 3 driver with DMA-BUF texture import support
for the GPU path. Browser GPU acceleration is enabled by default when the
build and hardware support it, independently of the main Iced renderer.
Disable it under Settings → Performance to use software the next time the
integrated browser opens; changing the setting does not restart an active
browser session. GPU compositor initialization occurs only in the on-demand
browser companion. After a recoverable GPU backend failure, Radiance retires
the companion and uses the software compositor (Pixman) until Radiance
restarts. The saved GPU preference is retained. Both compositors use the
same bounded RGBA frame transport. Iced's GPU renderer can reuse a texture
for these frames; its software renderer uses the image allocation path.
The integrated browser itself can be disabled from Settings. No separate
lightweight or software-only release is needed. Developer-only reduced
builds must explicitly use `--no-default-features` (add `--features browser-host`
for a software-only browser) and a separate `--target-dir` to avoid replacing
the normal runnable pair.

The clean release builder compiles the Iced client with `browser-gpu` and
the private browser host with `browser-host-gpu` in separate Cargo invocations,
so the client does not inherit native WebKitGTK or Pixman dependencies. It
always packages both matching Radiance ELF executables with the same version
and the separate `radiance-gocryptfs` helper.
The native build uses the standard `target/release/` directory; explicitly
targeted builds use `target/<target>/release/`. Close Radiance before replacing
the runnable pair. The tool reports the actual artifact directory.
Supply a trusted target-specific gocryptfs build, an independently verified SHA-256,
and its upstream license directory (regular files and directories, including dependency notices).
Move an old license directory aside if its contents differ; releases do not merge stale notices.
The builder never downloads
or installs gocryptfs. Persistent browser profiles require working FUSE and an
unlocked Linux Secret Service; data is not written to an unencrypted fallback.
If the protected catalog has a storage error but the required services are
available, the user may be offered a temporary browser session. This is not a
fallback for an unavailable keyring or a missing original key. Keep the browser
host, `radiance-gocryptfs` and
its license directory next to `radiance` when distributing the complete build. Include `LICENSE` and `NOTICE` when distributing it.
The [one-time native preparation](#preparing-the-locked-input-libraries) records
only the explicit source path and pinned checksum in the ignored
local `.cargo/radiance-vault-helper.json`. The preparation command checks the
actual bytes and native ELF architecture before restoring the executable.
`cargo clean` removes the prepared helper but not the local configuration.
If the trusted source changes, preparation fails until its new checksum is
explicitly verified and configured. No helper is downloaded or installed.
Use `--input-only` for isolated or cross builds, and stage their independently
verified corresponding helper beside the actual Radiance or test executable
(Cargo may place test executables in a distinct output directory). The browser
does not search PATH for this helper.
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

The browser checks its prerequisites on demand, including an unlocked Secret
Service default collection. The following synthetic tests exercise the missing,
locked and unconfigured keyring cases without touching the desktop wallet:

```sh
dbus-run-session --config-file=tools/data/browser-fixtures/private-browser-bus.conf -- \
    env RADIANCE_TEST_NO_KEYRING=1 cargo test --locked -p radiance-desktop \
    --bin radiance absent_keyring_blocks_browser_and_protected_download_but_not_direct_http -- --ignored

for mode in locked no-default; do
    RADIANCE_TEST_KEYRING_FAILURE="$mode" tools/bash/verification/test-browser-vault.sh \
        cargo test --locked -p radiance-desktop --bin radiance \
        keyring_preflight_blocks_locked_or_unconfigured_collections -- --ignored
done
```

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

tools/bash/verification/test-browser-vault.sh cargo test --locked --release -p radiance-desktop \
    --bin radiance-browser-host -- --ignored \
    --exact host::window::smoke::offscreen_panel_frames_input_and_native_sessions

tools/bash/verification/test-browser-vault.sh cargo test --locked --release -p radiance-platform \
    --features browser,desktop,offscreen --lib -- --ignored \
    --exact linux::browser::offscreen::smoke::private_webkit_input_and_resume
```

With the same isolated environment, run the native GTK/WebKit smoke tests
on the GPU compositor explicitly. A usable hardware render node is required;
stage the trusted `radiance-gocryptfs` helper beside the native test executable
for the persistent-profile test. The GPU test selector is test-only; omit it
to use Pixman.

```sh
for test in \
    fractional_scale::fractional_scale_cold_start_125_and_live_150 \
    fractional_scale::fractional_scale_cold_start_150_and_live_125 \
    profile_release::native_persistent_upload_chooser_releases_profile \
    raw_download::raw_octet_stream_link_offers_download_without_attachment_header
do
    RADIANCE_GTK_SMOKE_GPU=1 tools/bash/verification/test-browser-vault.sh \
        cargo test --locked --release -p radiance-desktop \
        --bin radiance-browser-host -- --ignored \
        --exact "host::window::smoke::$test"
done
```

The outer Wayland integration fixture also tests physical Spanish keys,
AltGr, IME, clipboard, tab shortcuts and browser expand/collapse with real
desktop and browser executables. It creates its own private profile,
display and D-Bus session. The fixture defaults to
`RADIANCE_INPUT_SMOKE_MODE=software`, which explicitly disables browser GPU
acceleration in its private profile. A software-only browser build can use
this mode too. Build the GPU-enabled
executables before testing the additional modes:

```sh
cargo build --locked --release -p radiance-desktop --bins
for mode in software gpu gpu-vulkan gpu-unavailable; do
    RADIANCE_INPUT_SMOKE_BINARY="$PWD/target/release/radiance" \
    RADIANCE_INPUT_SMOKE_MODE="$mode" \
    cargo test --locked --release --workspace \
        --test desktop_input -- --ignored --test-threads=1
done
```

`gpu` combines browser GPU acceleration with the software Iced renderer.
`gpu-vulkan` uses the Vulkan Iced renderer and GPU outer compositor.
Both require a usable hardware render node. On systems using GLVND,
`gpu-unavailable` exercises software recovery by hiding the EGL vendor
only from the fixture's child processes. These fixtures use isolated
preferences and verify the requested backend or its expected fallback.

### Physical input, IME and clipboard isolation

The extended input fixtures exercise real Iced, GTK and WebKit clients on
two private Wayland seats. Build the matching application and companion
**without test-only features**. Enable `input-fixture` only on the separate
platform integration test; it provides synthetic sources and protocol fault
injection. The normal binaries do not need it.

Run the following from the prepared working tree. The outer fixture process
also needs a private, writable, mode-0700 runtime directory; the fixture
creates its own child runtime, preferences, clipboard sources and D-Bus
session. Normal fixtures require `dbus-run-session` and Python 3 with
D-Bus and PyGObject (GLib) bindings for the private Secret Service. To
test software rendering, use the `software` mode in the loop. The regular
build contains the software backend.

```sh
cargo build --locked --release -p radiance-desktop --bins && (
    runtime=$(mktemp -d) || exit 1
    trap 'rm -rf -- "$runtime"' EXIT
    chmod 700 "$runtime" || exit 1
    export XDG_RUNTIME_DIR="$runtime"
    export RADIANCE_INPUT_SMOKE_BINARY="$PWD/target/release/radiance"

    for mode in software gpu-vulkan; do
        for test in \
            actual_iced_and_browser_input_clipboard \
            parity::group_changed_before_browser_focus \
            parity::caps_lock_before_browser_focus \
            parity::replace_map_without_browser_refocus \
            parity::composition_cancel_and_multibyte_commit \
            parity::masks_only_change_during_repeat \
            parity::held_modifier_before_click_no_synthetic_press \
            parity::second_keyboard_seat_revokes_browser_focus \
            parity::scoped_batch_drops_retired_done_and_unsupported_deletion \
            actual_browser_lazy_selection_primary_and_standard \
            pointer::fast_middle_click_uses_the_new_link_without_hover_ack
        do
            RADIANCE_INPUT_SMOKE_MODE="$mode" cargo test --locked --release \
                -p radiance-platform --features browser,desktop,offscreen-gpu,input-fixture \
                --test desktop_input -- --ignored --exact "$test" --test-threads=1 || exit 1
        done
    done
)
```

For an all-targets workspace check with these fixture features, enable
both `radiance-platform/input-fixture` and
`radiance-desktop/clipboard-fixture`; Cargo unifies the platform features
across workspace members. Do not use either fixture feature for releases.

The tests cover keyboard groups and live map/modifier changes, revocation
when a second keyboard seat appears, IME cancellation and multibyte text,
retired or unsupported text-input batches, and explicit PRIMARY/standard
clipboard import. The clipboard fixture observes actual selection receives
and native paste results, including cancellation and middle-click behavior.
A fast middle-click fixture also checks that a press reaches its new target
without waiting for hover acknowledgement.

The additional `real_engine::real_ibus_engine_signals_reach_iced_gtk_and_webkit`
case uses an actual IBus Hangul engine through an isolated test-only adapter
to the outer Wayland text-input-v3 protocol. It does not verify the desktop's
stock compositor-to-IBus integration or other input-method engines. In
addition to the normal fixture requirements, the host needs:

- `/usr/bin/python3` with PyGObject (`gi`), the IBus 1.0 and GLib
  introspection bindings;
- `dbus-run-session`, `ibus-daemon`, `ibus` and `gsettings`;
- the IBus Hangul engine, its GSettings schemas, and the general IBus schema.
  The adapter currently expects the IBus configuration executable at
  `/usr/libexec/ibus-dconf`.

To run it, repeat the preceding isolated-runtime command for the preferred
renderer with `real_engine::real_ibus_engine_signals_reach_iced_gtk_and_webkit`
as the sole test name. The fixture privately starts and stops the engine; do
not attach it to a live user IBus session.

For end-to-end desktop verification, exercise open, resize, expand,
last-tab close and reopen on an isolated native window. The Iced toplevel
must survive, and the browser child must exit after handing off pending
download requests. Confirm that Radiance can complete accepted downloads
without keeping the browser process alive.

## Icon generation

Use `--check` to verify the tracked assets without rewriting them.

| Entry point | Assets |
| --- | --- |
| [`python/icons/build-notification-icons.py`](python/icons/build-notification-icons.py) | Notification atlas. |
| [`python/icons/build-picker-icons.py`](python/icons/build-picker-icons.py) | File picker icon font. |
| [`python/icons/build-tray-icons.py`](python/icons/build-tray-icons.py) | System tray atlas. |
