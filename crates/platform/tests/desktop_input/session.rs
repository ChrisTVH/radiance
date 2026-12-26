//! Own the isolated desktop, temporary profile and private session services.
use super::{WAIT, renderer::Mode, seat::Seat};
use radiance_platform::offscreen::DisplaySocket;
use rustix::process::{Pid, Signal, WaitIdOptions, kill_process_group, waitid};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
mod filter_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/rust/fixtures/browser/filter_cache.rs"
    ));
}

pub(super) struct Session {
    child: Child,
    executable: PathBuf,
    mode: Mode,
    diagnostics: PathBuf,
    pub(super) seat: Seat,
    _socket: DisplaySocket,
    root: tempfile::TempDir,
}
impl Drop for Session {
    fn drop(&mut self) {
        // The group leader is not reaped until after the signal. Even if the
        // wrapper exited early, its PGID cannot be reused by another session.
        // Clean up private helpers on both failed and successful test paths.
        let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        let _ = self.child.wait();
        if thread::panicking() {
            eprintln!(
                "{}",
                fs::read_to_string(&self.diagnostics).unwrap_or_default()
            );
        }
    }
}

impl Session {
    pub(super) fn start() -> Self {
        Self::start_inner(true, false, super::SIZE)
    }
    pub(super) fn start_closed_only() -> Self {
        Self::start_inner(false, false, super::SIZE)
    }
    pub(super) fn with_startup_filter() -> Self {
        Self::start_inner(true, true, super::SIZE)
    }
    pub(super) fn start_visual(size: [u32; 2]) -> Self {
        Self::start_inner(true, false, size)
    }
    fn start_inner(prepare_mode: bool, startup_filter: bool, size: [u32; 2]) -> Self {
        let executable = PathBuf::from(
            std::env::var_os("RADIANCE_INPUT_SMOKE_BINARY")
                .expect("set RADIANCE_INPUT_SMOKE_BINARY to the built radiance executable"),
        )
        .canonicalize()
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let socket = DisplaySocket::new().unwrap();
        let mode = Mode::selected();
        let seat = Seat::start(&socket, mode.vulkan(), size);
        let bus = root.path().join("private-browser-bus.conf");
        fs::write(
            &bus,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tools/data/browser-fixtures/private-browser-bus.conf"
            )),
        )
        .unwrap();
        let keyring = root.path().join("browser-keyring.py");
        fs::write(
            &keyring,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tools/python/browser_fixtures/radiance_browser_fixtures/keyring.py"
            )),
        )
        .unwrap();
        let diagnostics = root.path().join("desktop.stderr");
        let stderr = fs::File::create(&diagnostics).unwrap();
        let mut command = Command::new("dbus-run-session");
        command
            // An inherited runtime, keyring, clipboard, toolkit module, or test
            // override must not escape into this isolated session.
            .env_clear()
            .env("PATH", std::env::var_os("PATH").expect("PATH"))
            .env("RADIANCE_BROWSER_DIAGNOSTICS", "1")
            .env("GSETTINGS_BACKEND", "memory")
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", root.path().join("no-system-bus").display()),
            )
            .arg(format!("--config-file={}", bus.display()))
            .args(["--", "python3"])
            .arg(keyring)
            .arg(&executable)
            .args([
                "--renderer-worker",
                if mode.vulkan() { "vulkan" } else { "software" },
            ])
            .process_group(0)
            .stdin(Stdio::null())
            .stderr(stderr)
            .env("HOME", root.path())
            .env("LC_ALL", "C.UTF-8")
            .env("LANG", "C.UTF-8")
            .env(
                "ICED_BACKEND",
                if mode.vulkan() { "wgpu" } else { "tiny-skia" },
            )
            .env("WAYLAND_DISPLAY", socket.path())
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CURRENT_DESKTOP", "RadianceSmoke")
            .env("GTK_A11Y", "none");
        if mode.vulkan() {
            command.env("WGPU_BACKEND", "vulkan");
        }
        for (name, dir) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_RUNTIME_DIR", "runtime"),
            ("XDG_DESKTOP_PORTAL_DIR", "portals"),
        ] {
            let path = root.path().join(dir);
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            command.env(name, path);
        }
        let profile = root.path().join("state/radiance");
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        filter_fixture::fresh_filter_cache(&profile);
        if startup_filter {
            // Replace only one synthetic rule in the known fresh, private
            // cache. A path rule targets loopback without requiring DNS.
            let cache = profile.join("browser-filters/subscriptions-v1.json");
            let data = fs::read_to_string(&cache).unwrap();
            let needle = "||blocked-3-0.fixture.test^";
            assert_eq!(data.matches(needle).count(), 1);
            fs::write(
                cache,
                data.replace(needle, "/radiance-startup-blocked$xmlhttprequest"),
            )
            .unwrap();
        }
        if prepare_mode {
            mode.prepare(&profile, &mut command);
        }
        if size != super::SIZE {
            // These representative screenshots use the same Spanish language
            // as the design reference. Only the synthetic profile is changed.
            let prefs = profile.join("categories");
            let raw = fs::read_to_string(&prefs)
                .expect("visual fixture requires software or gpu-vulkan mode");
            let mut fields: Vec<_> = raw.lines().collect();
            assert_eq!((fields[0], fields[7]), ("22", "en"));
            fields[7] = "es";
            fs::write(&prefs, format!("{}\n", fields.join("\n"))).unwrap();
        }
        let child = command.spawn().expect("private Iced session");
        Self {
            child,
            executable,
            mode,
            diagnostics,
            seat,
            _socket: socket,
            root,
        }
    }
    pub(super) fn root(&self) -> &Path {
        self.root.path()
    }
    pub(super) fn process_identity(&self) -> (u32, &Path) {
        (self.child.id(), &self.executable)
    }
    pub(super) fn gpu_unavailable(&self) -> bool {
        self.mode == Mode::Unavailable
    }
    pub(super) fn quit(self) {
        self.quit_after_browser_sessions(1);
    }
    pub(super) fn quit_after_browser_sessions(self, browser_sessions: usize) {
        self.quit_and_verify(Some(browser_sessions));
    }
    pub(super) fn quit_closed_only(self) {
        self.quit_and_verify(None);
    }
    fn quit_and_verify(self, browser_sessions: Option<usize>) {
        self.seat.shortcut(16);
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = waitid(
                rustix::process::WaitId::Pid(Pid::from_child(&self.child)),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            )
            .unwrap()
            {
                assert_eq!(
                    status.exit_status(),
                    Some(0),
                    "actual desktop exits normally: {status:?}"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "actual desktop exits after Ctrl+Q"
            );
            thread::sleep(Duration::from_millis(20));
        }
        if let Some(browser_sessions) = browser_sessions {
            self.mode.verify(
                &fs::read_to_string(&self.diagnostics).expect("private desktop diagnostics"),
                &self.root.path().join("state/radiance"),
                browser_sessions,
            );
        }
    }
}
