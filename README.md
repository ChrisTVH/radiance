# Radiance

![Radiance: your downloads, in control.](.github/assets/radiance-banner.svg)

Radiance is a native Linux download manager built in Rust. It brings reliable
file transfers and an optional integrated browser together in one application.

Manage large downloads, recover saved progress after an interrupted connection,
renew expired download links, and organize your files without leaving your
desktop.

## Download & install

![Package formats for Debian and Ubuntu, Fedora, and portable Linux.](.github/assets/download-install-banner.svg)

Download the package for your distribution and CPU architecture from
[GitHub Releases](https://github.com/ChrisTVH/radiance/releases).

| Distribution | Package | Installation |
| --- | --- | --- |
| Debian 13 / Ubuntu 24.04 LTS and 26.04 LTS | `.deb` | Install with your distribution's package manager. |
| Fedora 45 | `.rpm` | Install with your distribution's package manager. |
| Other compatible Linux distributions | `.AppImage` | Make the file executable and launch it. |

You can also install the downloaded package from a terminal. Replace
`PACKAGE` below with the actual filename, and run only the command for
your package type from the directory where you saved it.

**Debian / Ubuntu**

```sh
sudo apt install ./PACKAGE.deb
```

**Fedora**

```sh
sudo dnf install ./PACKAGE.rpm
```

**AppImage**

```sh
chmod +x ./PACKAGE.AppImage
./PACKAGE.AppImage
```

After installation, open Radiance from your application menu or launch
the AppImage directly. Run the application as your normal user, not as root.

The listed distributions are the release targets. Package availability and system compatibility depend on the release. See
the release notes for tested distributions, architectures and requirements.
The [system dependencies](#system-dependencies) below explain what Radiance
uses on your desktop, including when running from an AppImage.

## Get started

![Paste a link, choose a destination, and start a download.](.github/assets/get-started-banner.svg)

1. Open Radiance and select **Add URL** using the link icon.
2. Paste the HTTP or HTTPS download link. Choose a destination folder or
   filename and, if desired, a category or description.
3. Select **Start download**. Open the progress window to see transfer speed,
   estimated time remaining, and saved progress.

To download several files, switch to **Add multiple links**. You can also
schedule a download instead of starting it immediately.

If you prefer to find the file inside Radiance, open the integrated browser
and navigate to the download page. Radiance can capture the download and let
you choose where to save it.

## Download management

![Download progress with flat transfer actions.](.github/assets/download-management-banner.svg)

### Reliable transfers

- Pause and resume compatible HTTP and HTTPS downloads while keeping saved
  progress. Automatic retries help recover from temporary connection failures.
- Renew an expired link with **Change link**. Radiance checks the replacement
  against saved data before continuing and asks you before restarting when
  necessary.
- Use multiple connections for a file when the server supports them. Choose
  between continuous storage and separate parts assembled at completion.
- Inspect the transfer details, including individual connections, downloaded
  data and the progress saved for recovery.

### Organize and control

- Filter and search your local download history by filename, description,
  category or status.
- Set custom categories and destination folders.
- Queue and schedule downloads, including recurring schedules.
- Set simultaneous download limits, connections per file, speed limits,
  data quotas and proxy preferences.
- Choose decimal or binary units and optionally preserve the file's remote
  modification date.

Pause and resume are available when the source and transfer mode permit them.
A file must be compatible with the saved progress; Radiance does not simply
append data from an unrelated response.

## Integrated browsing

![Download history beside the integrated browser.](.github/assets/integrated-browsing-banner.svg)

Find files and manage downloads in the same window. The browser opens in a
resizable side panel, can expand to a full view, and can be hidden when not
needed.

- Search or enter a URL directly from the new-tab page.
- Open multiple tabs, pin pages, and organize browsing with separate,
  color-coded profiles.
- Capture downloads from pages and links, including new links for interrupted
  transfers.
- Use built-in request and content filtering to reduce unwanted browsing
  content.
- Use memory-saving options to unload inactive tabs. Browser components load
  when needed rather than remaining active all the time.
- Customize keyboard shortcuts, including page zoom, in **Settings → Browser**.
  Updates keep your bindings and disabled shortcuts; new actions use free
  default combinations.

Radiance's own HTTP download engine is the default. The browser's download
mode switch can use a native WebKit transfer when a download depends on an
existing browser response. Native transfers have progress reporting, but
their cancellation cannot be resumed like a regular HTTP transfer.

The entire browser is optional. Disable it in **Settings → Browser** to use
Radiance as a standalone download manager.

## Privacy & security

![Encrypted browser profiles and local download history.](.github/assets/privacy-security-banner.svg)

- Persistent browser profiles use encrypted local storage.
- Site credentials can be remembered for the current session or saved in
  the system keyring when you explicitly choose to save them for an HTTPS
  site.
- Separate browser profiles keep their browsing data apart.
- Download history is stored locally. Downloaded files remain ordinary files
  in the destination you select; they are not automatically encrypted.

The integrated browser requires an available, unlocked Secret Service-compatible
system keyring with a default collection, even for temporary browsing. It does
not open when its required services or runtime components are missing; ordinary
HTTP downloads remain available. Persistent profiles and encrypted native
download spools also require FUSE. Keep any encryption keys required by your
existing profiles. Radiance supports authorization prompts from Secret Service
providers such as KeePassXC. In KeePassXC, enable [Secret Service integration](https://keepassxc.org/docs/KeePassXC_UserGuide)
and expose a dedicated group from an unlocked database. The browser extension
alone does not provide the system keyring.

If an original encryption key is missing, keep the existing data and restore
the key, or explicitly reset browsing storage
in Settings → Browser → Profiles. Resetting activates a fresh, encrypted
generation; the previous browsing data is retained separately. Existing
downloads, history, and scheduled transfers are not erased. Older encrypted
transfer data may still need its original key.

Content filtering and encrypted local storage do not guarantee anonymity or
make all files downloaded from the web safe.

## Desktop experience

![Live tray status, keyboard navigation, and configurable themes.](.github/assets/desktop-experience-banner.svg)

Radiance is designed to stay responsive while downloads continue in the
background.

- **System tray:** see live transfer status, combined progress, speed and
  estimated time remaining without opening the window.
- **Notifications:** choose which download events produce system
  notifications and configure their sounds independently.
- **Accessibility:** keyboard navigation, visible keyboard focus, adjustable
  text size and screen-reader integration on supported Linux desktops.
- **Personalization:** light and dark themes, system theme and language
  integration, English and Spanish translations, editable themes and
  languages, and configurable history columns and toolbar actions. Generated
  presentation examples advertise new schema fields without overwriting
  existing custom values.
- **Performance:** choose the interface renderer in **Settings → Performance**.
  Radiance supports Vulkan, OpenGL and software rendering. If Vulkan cannot
  initialize, it tries OpenGL before software rendering without replacing
  the saved renderer preference. Browser GPU acceleration can be configured
  separately.

System tray and notification behavior depend on the desktop environment.
Radiance keeps its regular window available when a system tray is unavailable.

## Compatibility & FAQ

![Linux compatibility, system requirements, and common questions.](.github/assets/compatibility-faq-banner.svg)

Radiance targets Linux. Choose the package matching your distribution and
architecture and consult the notes of the corresponding release for verified
system requirements. The AppImage is intended for compatible Linux
distributions, not as a guarantee that every Linux system is supported.

### System dependencies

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

### Can I use Radiance without its integrated browser?

Yes. Disable the integrated browser in **Settings → Browser**. Direct links,
the download manager, history, scheduling and notifications remain available.

### What happens if a download link expires?

Open the download's progress window, select **Change link**, and supply a new
link to the same file. You can also capture a replacement from the integrated
browser. Radiance verifies compatible saved progress before resuming.

### Why can't every download be resumed?

The server must allow recovery, and its response must match the saved data.
One-time browser responses or a changed file may require starting again.
If a native browser transfer is cancelled, its response cannot be resumed
through a new request.

### What if hardware acceleration does not work?

Radiance can use another renderer or software rendering. Review the active
backend and change the requested renderer in **Settings → Performance** if
necessary.

### Where can I find my files and settings?

Downloads are saved to the destination you chose. Use the history to review
their status and change default destinations in **Settings → Downloads**.
Appearance, scale, language, connection limits, profiles and notifications
each have their own settings section.

## License & support

![Apache-2.0 license and issue reporting.](.github/assets/license-support-banner.svg)

Radiance is open source under the [Apache License 2.0](LICENSE).
See [NOTICE](NOTICE) for third-party copyright and license notices.

Report bugs or suggest improvements through
[GitHub Issues](https://github.com/ChrisTVH/radiance/issues).

For a useful bug report, include your Radiance version, Linux distribution,
desktop environment, what you expected to happen, and the steps to reproduce
the issue. Screenshots and relevant error messages are helpful. Remove private
download URLs, tokens, credentials, and personal paths before posting.
