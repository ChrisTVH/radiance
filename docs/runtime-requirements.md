# Runtime requirements

The complete Radiance distribution includes its integrated browser companion
and the `radiance-gocryptfs` encryption helper. You do not need Rust, Go or a
compiler to run the packaged application. The native packages declare their
external libraries; your package manager resolves those dependencies. An
AppImage still requires compatible system libraries, drivers and services.

| Feature | System runtime requirements |
| --- | --- |
| Desktop application | A compatible GNU/Linux C runtime, standard system fonts, a graphical desktop session, Wayland client libraries or X11 client libraries, and XKB keyboard libraries and data. |
| Integrated browser | GTK 4.10 or newer, WebKitGTK 6.0 (WebKitGTK 2.40 or newer), Pixman, XKB, GLib, Pango, Cairo, GdkPixbuf, Graphene and libsoup 3. Use the distribution's WebKitGTK runtime with its auxiliary processes, GStreamer support and sandbox tools (`bubblewrap`, `xdg-dbus-proxy` and `dbus-daemon`), and an unlocked Secret Service-compatible keyring with a default collection. |
| Persistent browser profiles and native download spools | FUSE 3 with `/dev/fuse` and `fusermount3`, plus the integrated browser requirements. |
| Saved site credentials | `secret-tool` and an available Secret Service-compatible keyring. |
| Open a completed download’s location | A desktop file manager that supports the FileManager1 D-Bus interface, or `xdg-open` to open the containing folder. |
| Tray and desktop notifications | A user D-Bus session, a compatible desktop tray and notification service, and `notify-send` for pop-up notifications. |
| Screen-reader integration | AT-SPI 2, including its registry service and `dbus-daemon` for integrated browser accessibility. |
| Hardware acceleration (optional) | A compatible GPU driver; Vulkan loader for Vulkan rendering, or the appropriate EGL/OpenGL ES, DRM and GBM libraries for browser GPU acceleration. Software rendering remains available. |
| X11 browser keyboard integration | X11 client libraries, `libxkbcommon-x11` and `xkbcomp` for the host keyboard layout. |
| System proxy discovery (optional) | The desktop's configuration tools: `gsettings` on GNOME, or `kreadconfig6` on Plasma 6, and `timeout`. |
| PAC proxy configuration (optional) | `pactester`, `bubblewrap`, `prlimit` and `timeout`. Requires these system tools; package availability differs by distribution. |

Common package names for the targeted distributions:

| Component | Debian / Ubuntu | Fedora 45 |
| --- | --- | --- |
| Wayland and XKB | `libwayland-client0`, `libxkbcommon0`, `xkb-data` | `libwayland-client`, `libxkbcommon`, `xkeyboard-config` |
| GTK4, WebKitGTK and Pixman | `libgtk-4-1`, `libwebkitgtk-6.0-4`, `libpixman-1-0` | `gtk4`, `webkitgtk6.0`, `pixman` |
| Browser sandbox and private bus | `bubblewrap`, `xdg-dbus-proxy`, `dbus-daemon` | `bubblewrap`, `xdg-dbus-proxy`, `dbus-daemon` |
| Encrypted profiles and site credentials | `fuse3`, `libsecret-tools` | `fuse3`, `libsecret` |
| Desktop notifications | `libnotify-bin` | `libnotify` |
| Accessibility | `at-spi2-core` | `at-spi2-core` |
| X11 keyboard support | `libxkbcommon-x11-0`, `x11-xkb-utils` | `libxkbcommon-x11`, `xkbcomp` |
| Optional GPU libraries | `libvulkan1`, `libegl1`, `libgles2`, `libgbm1` | `vulkan-loader`, `libglvnd-egl`, `libglvnd-gles`, `mesa-libgbm` |

These are the principal runtime packages, not a list of every transitive
dependency. Install only the optional components needed for the features
you use. For example, the browser can be disabled and the software renderer
does not require a hardware GPU. A working keyring service is necessary
for the integrated browser; the credential utility alone is not a replacement
for that service.

The AppImage and encrypted browser storage have separate FUSE requirements.
Running an AppImage without mounting the image does not remove the need for
FUSE 3 when using persistent browser profiles.

For installation instructions and supported package formats, see the [README](../README.md#download--install).

For configuring the keyring or recovering encrypted browser data, see
[Browser storage and recovery](browser-storage.md).
