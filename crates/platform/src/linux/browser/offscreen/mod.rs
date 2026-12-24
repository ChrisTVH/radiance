//! Private, damage-driven Wayland display for an embedded browser process.
#[cfg(feature = "offscreen-gpu")]
mod gpu;
mod ime;
mod paint_barrier;
pub use ime::{ImeInput, ImeSpec};
mod input;
mod keymap;
pub use keymap::{KeymapBackend, system_keymap};
mod render;

/// Physical pixels of a bounded private output for a logical viewport.
pub fn frame_size(size: [u32; 2], scale: f32) -> [u32; 2] {
    let (width, height) = render::Dimensions::new(size, scale).physical;
    [width as u32, height as u32]
}
mod selection;
mod server;
mod shell;
#[cfg(all(test, feature = "browser"))]
mod smoke;
mod socket;

use std::{
    collections::VecDeque,
    fs,
    io::{self, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};

/// The owner keeps this guard until the compositor and its client have exited.
pub struct DisplaySocket {
    _directory: tempfile::TempDir,
    path: PathBuf,
}
impl DisplaySocket {
    pub fn new() -> io::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("radiance-wl-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = directory.path().join("wayland");
        Ok(Self {
            _directory: directory,
            path,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Coordinates are relative to the browser in logical pixels. Keys are Linux
/// evdev codes, not XKB keycodes. Scroll deltas follow Iced's positive-up sign.
#[derive(Clone, Debug)]
pub enum Input {
    Pointer(Option<[f32; 2]>),
    Button { button: u16, pressed: bool },
    Scroll { x: f32, y: f32, lines: bool },
    Key { code: u32, pressed: bool },
    Focus(bool),
    Keymap(String),
    InstallKeymap { token: u64, map: String },
    Ime { generation: u64, input: ImeInput },
    Clipboard(String),
}
#[derive(Debug)]
pub enum Event {
    Frame {
        generation: u64,
        seq: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Ime(Option<ImeSpec>),
    Cursor(String),
    KeymapReady {
        token: u64,
        success: bool,
    },
    Clipboard(String),
    Failed(String),
}

enum Command {
    Input(Input),
    Resize([u32; 2], f32),
    Visible(bool),
    FrameGeneration(u64),
    FramePaintGeneration(u64),
    FramePainted(u64),
    FrameRelease { generation: u64, seq: u64 },
}
struct Queue {
    items: VecDeque<Command>,
    stopped: bool,
    overflow: bool,
}
pub struct Compositor {
    queue: Arc<Mutex<Queue>>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
}
impl Compositor {
    pub fn start(
        path: &Path,
        initial_size: [u32; 2],
        on_event: impl Fn(Event) + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_backend(path, initial_size, on_event, render::BackendKind::Software)
    }

    /// Hardware EGL with DMA-BUF import and RGBA readback. No software
    /// renderer is selected implicitly if startup fails.
    #[cfg(feature = "offscreen-gpu")]
    pub fn start_gpu(
        path: &Path,
        initial_size: [u32; 2],
        on_event: impl Fn(Event) + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_backend(path, initial_size, on_event, render::BackendKind::Gpu)
    }

    fn start_backend(
        path: &Path,
        initial_size: [u32; 2],
        on_event: impl Fn(Event) + Send + 'static,
        backend: render::BackendKind,
    ) -> io::Result<Self> {
        let (wake, receiver) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        receiver.set_nonblocking(true)?;
        let queue = Arc::new(Mutex::new(Queue {
            items: VecDeque::new(),
            stopped: false,
            overflow: false,
        }));
        let commands = queue.clone();
        let path = path.to_owned();
        let (send, ready) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("browser-display".into())
            .spawn(move || {
                let mut server =
                    match server::Server::new(&path, initial_size, Box::new(on_event), backend) {
                        Ok(server) => server,
                        Err(err) => {
                            let _ = send.send(Err(err));
                            return;
                        }
                    };
                if send.send(Ok(())).is_err() {
                    return;
                }
                // A Rust unwind in a renderer or protocol implementation
                // invalidates this worker. Never continue using its GL state.
                // Notify the owner so it can retire the helper normally.
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    server.run(receiver, &commands)
                })) {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => server.fail(error),
                    Err(_) => server.fail(io::Error::other("offscreen display worker panicked")),
                }
            })?;
        if let Err(error) = ready
            .recv()
            .map_err(|_| io::Error::other("offscreen display startup interrupted"))
            .and_then(|result| result)
        {
            // A fallback may immediately reuse the same socket. The failed
            // worker must drop its listener and renderer before we return.
            let _ = thread.join();
            return Err(error);
        }
        Ok(Self {
            queue,
            wake,
            thread: Some(thread),
        })
    }
    fn push(&self, command: Command) {
        let mut queue = self.queue.lock().expect("display commands");
        if queue.stopped || queue.overflow {
            return;
        }
        let newer_generation = matches!(
            (queue.items.back(), &command),
            (
                Some(Command::FrameGeneration(previous) | Command::FramePaintGeneration(previous)),
                Command::FrameGeneration(next) | Command::FramePaintGeneration(next)
            ) if next > previous
        );
        if newer_generation
            || matches!(
                (queue.items.back(), &command),
                (
                    Some(Command::Input(Input::Pointer(Some(_)))),
                    Command::Input(Input::Pointer(Some(_)))
                ) | (Some(Command::Resize(..)), Command::Resize(..))
                    | (
                        Some(Command::Input(Input::Clipboard(_))),
                        Command::Input(Input::Clipboard(_))
                    )
            )
        {
            *queue.items.back_mut().expect("queued sample") = command;
            return;
        }
        if queue.items.len() >= 256 {
            queue.overflow = true;
        } else {
            queue.items.push_back(command);
        }
        let _ = (&self.wake).write(&[1]);
    }
    pub fn resize(&self, size: [u32; 2], scale: f32) {
        self.push(Command::Resize(size, scale));
    }
    pub fn input(&self, mut input: Input) {
        if let Input::InstallKeymap { map, .. } = &mut input
            && (map.len() > 512 * 1024 || map.contains('\0'))
        {
            // Keep the token so the worker can acknowledge rejection.
            *map = String::new();
        }
        if matches!(&input,Input::Ime{input:e,..} if !e.valid())
            || matches!(&input,Input::Clipboard(text) if text.len()>256*1024)
            || matches!(&input,Input::Keymap(keymap) if keymap.is_empty() || keymap.len()>512*1024 || keymap.contains('\0'))
        {
            return;
        }
        self.push(Command::Input(input));
    }
    pub fn frame_generation(&self, generation: u64) {
        self.push(Command::FrameGeneration(generation));
    }
    pub fn frame_paint_generation(&self, generation: u64) {
        self.push(Command::FramePaintGeneration(generation));
    }
    pub fn frame_painted(&self, generation: u64) {
        self.push(Command::FramePainted(generation));
    }
    pub fn frame_release(&self, generation: u64, seq: u64) {
        self.push(Command::FrameRelease { generation, seq });
    }
    pub fn set_visible(&self, visible: bool) {
        self.push(Command::Visible(visible));
    }
}
impl Drop for Compositor {
    fn drop(&mut self) {
        self.queue.lock().expect("display commands").stopped = true;
        let _ = (&self.wake).write(&[1]);
        if let Some(t) = self.thread.take()
            && t.thread().id() != thread::current().id()
        {
            let _ = t.join();
        }
    }
}
