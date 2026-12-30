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
- Customize keyboard shortcuts and page zoom in **Settings → Browser**.

Radiance's own HTTP download engine is the default. The browser's download
mode switch can use a native WebKit transfer when a download depends on an
existing browser response. Native transfers have progress reporting, but
their cancellation cannot be resumed like a regular HTTP transfer.

Startpage is the default search engine; choose another in **Settings → Browser**.

The entire browser is optional. Disable it in **Settings → Browser** to use
Radiance as a standalone download manager.

## Privacy & security

![Encrypted browser profiles and local download history.](.github/assets/privacy-security-banner.svg)

- Persistent browser profiles use encrypted local storage.
- Site credentials can be remembered for the current session or saved in
  the system keyring when you explicitly choose to save them for an HTTPS
  site.
- Separate browser profiles keep their browsing data apart.
- Persistent profiles keep a separate encrypted history of selected upload
  filenames, not verified completed uploads.
- Download history is stored locally. Downloaded files remain ordinary files
  in the destination you select; they are not automatically encrypted.

The browser requires an unlocked Secret Service-compatible keyring.
Persistent browser profiles and encrypted native download spools require FUSE.
Ordinary HTTP downloads remain available if browser requirements are missing.

For keyring setup, file selection history and recovery of encrypted data,
see [browser storage and recovery](docs/browser-storage.md). Content
filtering and encrypted storage do not guarantee anonymity or download safety.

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
  languages, and configurable history columns and toolbar actions.
- **Performance:** choose the interface renderer in **Settings → Performance**.
  Vulkan, OpenGL and software rendering are available, including automatic
  renderer fallback. Configure browser GPU acceleration separately.

System tray and notification behavior depend on the desktop environment.
Radiance keeps its regular window available when a system tray is unavailable.

## Compatibility & FAQ

![Linux compatibility, system requirements, and common questions.](.github/assets/compatibility-faq-banner.svg)

Radiance targets Linux. Choose the package matching your distribution and
architecture and consult the notes of the corresponding release for verified
system requirements. The AppImage is intended for compatible Linux
distributions, not as a guarantee that every Linux system is supported.

### System dependencies

Radiance uses the system's graphical libraries and services. The optional
browser also requires WebKitGTK, an unlocked Secret Service keyring, and
FUSE 3 for persistent encrypted profiles. Hardware acceleration is optional.

See [runtime requirements](docs/runtime-requirements.md) for the component
and distribution package lists.

### Common questions

- **Can I use Radiance without its browser?** Yes. Disable it in
  **Settings → Browser**.
- **What if a link expires?** Use **Change link** in the progress window.
  Radiance verifies compatibility with saved progress before resuming.
- **Why can't every download be resumed?** The server must support recovery
  and the response must match saved data. One-time browser responses cannot
  simply be repeated.
- **What if hardware acceleration fails?** Choose another renderer in
  **Settings → Performance**.
- **Where are my files?** Downloads are saved to the destination selected
  for each transfer. Manage default destinations in **Settings → Downloads**.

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
