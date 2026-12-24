//! Own the isolated desktop, temporary profile and private session services.
use super::{WAIT, seat::Seat};
use radiance_platform::offscreen::DisplaySocket;
use rustix::process::{Pid, Signal, WaitIdOptions, kill_process_group, waitid};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
mod filter_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/utils/fixtures/browser-filter-cache.rs"
    ));
}

pub(super) struct Session {
    child: Child,
    pub(super) seat: Seat,
    _socket: DisplaySocket,
    _root: tempfile::TempDir,
}
impl Drop for Session {
    fn drop(&mut self) {
        // The group leader is not reaped until after the signal. Even if the
        // wrapper exited early, its PGID cannot be reused by another session.
        // Clean up private helpers on both failed and successful test paths.
        let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        let _ = self.child.wait();
    }
}

impl Session {
    pub(super) fn start() -> Self {
        let executable = PathBuf::from(
            std::env::var_os("RADIANCE_INPUT_SMOKE_BINARY")
                .expect("set RADIANCE_INPUT_SMOKE_BINARY to the built radiance executable"),
        )
        .canonicalize()
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let socket = DisplaySocket::new().unwrap();
        let seat = Seat::start(&socket);
        let bus = root.path().join("private-browser-bus.conf");
        fs::write(
            &bus,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tools/utils/fixtures/private-browser-bus.conf"
            )),
        )
        .unwrap();
        let keyring = root.path().join("browser-keyring.py");
        fs::write(
            &keyring,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tools/utils/fixtures/browser-keyring.py"
            )),
        )
        .unwrap();
        let mut command = Command::new("dbus-run-session");
        command
            // An inherited runtime, keyring, clipboard, toolkit module, or test
            // override must not escape into this isolated session.
            .env_clear()
            .env("PATH", std::env::var_os("PATH").expect("PATH"))
            .env("GSETTINGS_BACKEND", "memory")
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", root.path().join("no-system-bus").display()),
            )
            .arg(format!("--config-file={}", bus.display()))
            .args(["--", "python3"])
            .arg(keyring)
            .arg(executable)
            .args(["--renderer-worker", "software"])
            .process_group(0)
            .stdin(Stdio::null())
            .env("HOME", root.path())
            .env("LC_ALL", "C.UTF-8")
            .env("LANG", "C.UTF-8")
            .env("ICED_BACKEND", "tiny-skia")
            .env("WAYLAND_DISPLAY", socket.path())
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CURRENT_DESKTOP", "RadianceSmoke")
            .env("GTK_A11Y", "none");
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
        let child = command.spawn().expect("private Iced session");
        Self {
            child,
            seat,
            _socket: socket,
            _root: root,
        }
    }
    pub(super) fn quit(self) {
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
    }
}
