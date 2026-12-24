//! Bounded description of the host keyboard layout for the private seat.
//! No host surface is created, no keys are observed and the host map is not changed.
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with},
};
use std::{
    env,
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{fs::FileExt, net::UnixStream},
    },
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{wl_callback, wl_keyboard, wl_registry, wl_seat},
};

const LIMIT: usize = 512 * 1024;
const WAYLAND_WAIT: Duration = Duration::from_millis(650);
const X11_WAIT: Duration = Duration::from_millis(850);

#[derive(Clone, Copy, Debug)]
pub enum KeymapBackend {
    Wayland,
    X11,
}

/// Query the same display backend as the application's actual native window.
/// Do not substitute the XWayland layout when a Wayland probe fails. The
/// returned map may contain multiple groups; an unfocused Wayland client
/// cannot discover the focused client's active group or locked modifiers.
pub fn system_keymap(backend: KeymapBackend) -> Option<String> {
    match backend {
        KeymapBackend::Wayland => wayland_keymap(),
        KeymapBackend::X11 => x11_keymap(),
    }
}

fn map_text(mut bytes: Vec<u8>) -> Option<String> {
    if bytes.len() > LIMIT {
        return None;
    }
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.trim().is_empty() && !text.contains('\0')).then_some(text)
}
fn map_file(fd: OwnedFd, size: usize) -> Option<String> {
    let file = File::from(fd);
    let metadata = file.metadata().ok()?;
    // Wayland uses a seekable keymap file. Never wait on a pipe or read beyond
    // the size advertised by the compositor. Do not mutate a shared fd offset.
    if !(1..=LIMIT).contains(&size) || !metadata.is_file() || metadata.len() < size as u64 {
        return None;
    }
    let mut bytes = vec![0; size];
    file.read_exact_at(&mut bytes, 0).ok()?;
    map_text(bytes)
}

fn readable(fd: BorrowedFd<'_>, end: Instant) -> bool {
    loop {
        let Some(left) = end
            .checked_duration_since(Instant::now())
            .filter(|v| !v.is_zero())
        else {
            return false;
        };
        let mut fds = [PollFd::from_borrowed_fd(fd, PollFlags::IN)];
        let Ok(timeout) = left.try_into() else {
            return false;
        };
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => return false,
            Ok(_) => return fds[0].revents().intersects(PollFlags::IN | PollFlags::HUP),
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

fn wayland_keymap() -> Option<String> {
    // Connection::connect_to_env may consume WAYLAND_SOCKET, a one-shot fd
    // owned by the application. Always open a separate, short-lived connection.
    let display = env::var_os("WAYLAND_DISPLAY")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            (env::var_os("XDG_SESSION_TYPE")?.to_str()? == "wayland")
                .then(|| PathBuf::from("wayland-0"))
        })?;
    let path = if display.is_absolute() {
        display
    } else {
        let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
        if !dir.is_absolute() {
            return None;
        }
        dir.join(display)
    };
    let end = Instant::now() + WAYLAND_WAIT;
    let sock = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .ok()?;
    // A local socket whose accept queue is full is not a usable source.
    connect(&sock, &SocketAddrUnix::new(path).ok()?).ok()?;
    let conn = Connection::from_socket(UnixStream::from(sock)).ok()?;
    let mut queue = conn.new_event_queue::<Probe>();
    let handle = queue.handle();
    let display = conn.display();
    let _registry = display.get_registry(&handle, ());
    let _sync = display.sync(&handle, ());
    let mut probe = Probe::default();
    while Instant::now() < end {
        queue.dispatch_pending(&mut probe).ok()?;
        if let Some(map) = probe.map.take() {
            return Some(map);
        }
        if probe.registry_done && probe.seats == 0 {
            return None;
        }
        queue.flush().ok()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        if !readable(guard.connection_fd(), end) {
            return None;
        }
        guard.read().ok()?;
    }
    None
}

#[derive(Default)]
struct Probe {
    map: Option<String>,
    seats: usize,
    keyboards: Vec<u32>,
    registry_done: bool,
}
impl Dispatch<wl_registry::WlRegistry, ()> for Probe {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
            ..
        } = event
            && interface == "wl_seat"
            && version >= 1
            && state.seats < 8
        {
            state.seats += 1;
            // Keyboard version 7 permits a sealed keymap descriptor instead
            // of requiring a writable temporary file in the compositor.
            // Read-only pread works for both versions; no surface is created.
            registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, name);
        }
    }
}
impl Dispatch<wl_callback::WlCallback, ()> for Probe {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.registry_done = true;
    }
}
impl Dispatch<wl_seat::WlSeat, u32> for Probe {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        name: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
            && caps.contains(wl_seat::Capability::Keyboard)
            && !state.keyboards.contains(name)
        {
            state.keyboards.push(*name);
            seat.get_keyboard(qh, ());
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for Probe {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            fd,
            size,
        } = event
            && state.map.is_none()
        {
            state.map = map_file(fd, size as usize);
        }
    }
}

fn x_display(value: &str) -> bool {
    // xkbcomp interprets its first operand as either an X display or an input
    // filename. Only accept conventional X display names, never switches/paths.
    let Some((host, number)) = value.rsplit_once(':') else {
        return false;
    };
    let (display, screen) = number
        .split_once('.')
        .map_or((number, None), |(d, s)| (d, Some(s)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let host = host.strip_prefix("unix/").unwrap_or(host);
    !value.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:[]".contains(&b))
        && digits(display)
        && screen.is_none_or(digits)
}
fn x11_keymap() -> Option<String> {
    let display = env::var("DISPLAY").ok().filter(|v| x_display(v))?;
    let end = Instant::now() + X11_WAIT;
    // The server is the input; stdout is the only destination.
    let mut child = Command::new("xkbcomp")
        .arg("-xkb")
        .arg(display)
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| {
        let mut out = child.stdout.take()?;
        fcntl_setfl(&out, fcntl_getfl(&out).ok()? | OFlags::NONBLOCK).ok()?;
        let mut data = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            if Instant::now() >= end {
                return None;
            }
            match out.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) if n <= LIMIT - data.len() => data.extend_from_slice(&buffer[..n]),
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(ref e)
                    if e.kind() == io::ErrorKind::WouldBlock && readable(out.as_fd(), end) =>
                {
                    continue;
                }
                _ => return None,
            }
        }
        loop {
            if let Some(status) = child.try_wait().ok()? {
                return status.success().then(|| map_text(data)).flatten();
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_bounded_utf8_with_an_optional_final_nul() {
        assert_eq!(
            map_text(b"xkb_keymap {};\0".to_vec()).as_deref(),
            Some("xkb_keymap {};")
        );
        assert!(map_text(vec![0xff]).is_none());
        assert!(map_text(b"a\0b".to_vec()).is_none());
        assert!(map_text(vec![b'x'; LIMIT + 1]).is_none());
    }
    #[test]
    fn accepts_display_operands_but_not_files_or_options() {
        for name in [":0", ":2.0", "unix/:2", "localhost:10.0", "[::1]:0"] {
            assert!(x_display(name));
        }
        for name in [
            "",
            "-",
            "-w:1",
            "/tmp/layout",
            "evil/path:0",
            ":0.",
            ":0.2.3",
        ] {
            assert!(!x_display(name));
        }
    }
}
