//! Private, damage-driven Wayland display for an embedded browser process.
#[cfg(feature = "offscreen-gpu")]
mod gpu;
mod ime;
mod paint_barrier;
pub use ime::{ImeInput, ImeSpec};
mod input;
#[cfg(feature = "input-fixture")]
mod topology_fixture;
#[cfg(feature = "input-fixture")]
pub use topology_fixture::Fixture as FixtureTopology;
mod keymap;
mod raw_keyboard;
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
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("radiance-wl-")
            .permissions(fs::Permissions::from_mode(0o700));
        #[cfg(all(feature = "desktop", feature = "browser-storage"))]
        let directory = Self::source_compatible_directory(&builder, &tempfile::env::temp_dir())?;
        #[cfg(not(all(feature = "desktop", feature = "browser-storage")))]
        let directory = builder.tempdir()?;
        let path = directory.path().join("wayland");
        Ok(Self {
            _directory: directory,
            path,
        })
    }

    #[cfg(all(feature = "desktop", feature = "browser-storage"))]
    fn source_compatible_directory(
        builder: &tempfile::Builder<'_, '_>,
        preferred: &Path,
    ) -> io::Result<tempfile::TempDir> {
        // Resolve aliases before creating the guard, so both the Wayland
        // socket and the private D-Bus socket have the same canonical owner.
        let directory = builder.tempdir_in(preferred.canonicalize()?)?;
        if super::source_bus::compatible_display_directory(directory.path()) {
            return Ok(directory);
        }
        // A valid TMPDIR may contain non-ASCII characters or be too long for
        // the source endpoint. Keep the browser usable without a public
        // accessibility fallback by using a short private local path.
        drop(directory);
        let directory = builder.tempdir_in(Path::new("/tmp").canonicalize()?)?;
        if !super::source_bus::compatible_display_directory(directory.path()) {
            return Err(io::Error::other(
                "private browser socket directory unavailable",
            ));
        }
        Ok(directory)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(all(test, feature = "desktop", feature = "browser-storage"))]
mod display_directory_tests {
    use super::*;

    fn builder() -> tempfile::Builder<'static, 'static> {
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("radiance-wl-")
            .permissions(fs::Permissions::from_mode(0o700));
        builder
    }

    #[test]
    fn canonical_usable_preferred_directory_is_retained() {
        let parent = tempfile::tempdir_in("/tmp").unwrap();
        let alias = parent.path().join("alias");
        let destination = parent.path().join("actual");
        fs::create_dir(&destination).unwrap();
        std::os::unix::fs::symlink(&destination, &alias).unwrap();
        let directory = DisplaySocket::source_compatible_directory(&builder(), &alias).unwrap();
        assert_eq!(
            directory.path().parent(),
            Some(destination.canonicalize().unwrap().as_path())
        );
        assert!(super::super::source_bus::compatible_display_directory(
            directory.path()
        ));
    }

    #[test]
    fn unusual_preferred_directory_uses_short_private_guard() {
        let parent = tempfile::tempdir_in("/tmp").unwrap();
        let unusual = parent.path().join("with space");
        fs::create_dir(&unusual).unwrap();
        let directory = DisplaySocket::source_compatible_directory(&builder(), &unusual).unwrap();
        assert_eq!(
            directory.path().parent(),
            Some(Path::new("/tmp").canonicalize().unwrap().as_path())
        );
        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let path = directory.path().to_owned();
        assert!(super::super::source_bus::compatible_display_directory(
            &path
        ));
        assert_eq!(fs::read_dir(&unusual).unwrap().count(), 0);
        drop(directory);
        assert!(!path.exists());
    }
}

/// Selection targets on the private compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionKind {
    Standard,
    Primary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionTicket {
    pub nonce: u64,
    pub scope: u64,
    pub kind: SelectionKind,
}
#[derive(Clone)]
pub enum SelectionPressInput {
    RawKey(RawKey),
    MiddleButton { supersedes: Option<u64> },
}

/// Coordinates are relative to the browser in logical pixels. Keys are Linux
/// evdev codes, not XKB keycodes. Scroll deltas follow Iced's positive-up sign.
#[derive(Clone)]
pub enum Input {
    Pointer(Option<[f32; 2]>),
    Button {
        button: u16,
        pressed: bool,
    },
    Scroll {
        x: f32,
        y: f32,
        lines: bool,
    },
    Key {
        code: u32,
        pressed: bool,
    },
    RawKey(RawKey),
    InstallRawKeymap {
        token: u64,
        state: RawKeyboardState,
        map: String,
    },
    RawKeyboardState(RawKeyboardState),
    RawKeyboardRevoked,
    /// Isolated prototype test fixture only; not transmitted by browser IPC.
    #[doc(hidden)]
    #[cfg(feature = "input-fixture")]
    TestSecondKeyboard(bool),
    #[cfg(feature = "input-fixture")]
    FixtureTopology(FixtureTopology),
    Focus(bool),
    Keymap(String),
    InstallKeymap {
        token: u64,
        map: String,
    },
    Ime {
        generation: u64,
        input: ImeInput,
    },
    #[cfg(feature = "ime-fixture")]
    FixtureIme(FixtureIme),
    Clipboard(String),
    SelectionPress {
        ticket: SelectionTicket,
        input: SelectionPressInput,
    },
    SelectionReply {
        ticket: SelectionTicket,
        text: Option<String>,
    },
    SelectionCancel {
        nonce: u64,
    },
    /// Test-only synthetic outer selection source; no corresponding host IPC.
    #[cfg(feature = "clipboard-fixture")]
    FixtureSelection {
        kind: SelectionKind,
        text: String,
        withhold: bool,
    },
    /// Release an intentionally delayed synthetic source, never accessible via IPC.
    #[cfg(feature = "clipboard-fixture")]
    FixtureReleaseSelection,
}
impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Pointer(_) => "Pointer",
            Self::Button { .. } => "Button",
            Self::Scroll { .. } => "Scroll",
            Self::Key { .. } => "Key",
            Self::RawKey(_) => "RawKey([redacted])",
            Self::InstallRawKeymap { .. } => "InstallRawKeymap([redacted])",
            Self::RawKeyboardState(_) => "RawKeyboardState",
            Self::RawKeyboardRevoked => "RawKeyboardRevoked",
            #[cfg(feature = "input-fixture")]
            Self::TestSecondKeyboard(_) => "TestSecondKeyboard",
            #[cfg(feature = "input-fixture")]
            Self::FixtureTopology(_) => "FixtureTopology",
            Self::Focus(_) => "Focus",
            Self::Keymap(_) => "Keymap",
            Self::InstallKeymap { .. } => "InstallKeymap",
            Self::Ime { .. } => "Ime",
            #[cfg(feature = "ime-fixture")]
            Self::FixtureIme(_) => "FixtureIme",
            Self::Clipboard(_) => "Clipboard",
            Self::SelectionPress { .. } => "SelectionPress",
            Self::SelectionReply { .. } => "SelectionReply([redacted])",
            Self::SelectionCancel { .. } => "SelectionCancel",
            #[cfg(feature = "clipboard-fixture")]
            Self::FixtureSelection { .. } => "FixtureSelection([redacted])",
            #[cfg(feature = "clipboard-fixture")]
            Self::FixtureReleaseSelection => "FixtureReleaseSelection",
        })
    }
}

/// Explicit private-prototype-only fault injection (synthetic fixed markers).
#[cfg(feature = "ime-fixture")]
#[derive(Clone, Copy, Debug)]
pub enum FixtureIme {
    Remember,
    ReplayOldDone,
    DeleteAndCommit,
}
/// Focused Wayland key plus authoritative pre-transition XKB state.
#[derive(Clone)]
pub struct RawKey {
    pub code: u32,
    pub pressed: bool,
    pub identity: [u64; 3],
    pub sequence: u64,
    pub masks: [u32; 4],
}
impl std::fmt::Debug for RawKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RawKey([redacted])")
    }
}

/// State of the authoritative keyboard grant; no map bytes or text.
#[derive(Clone, Copy, Debug)]
pub struct RawKeyboardState {
    pub identity: [u64; 3],
    pub sequence: u64,
    pub masks: [u32; 4],
    pub repeat: [i32; 2],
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
    DmabufFrame {
        generation: u64,
        seq: u64,
        device_id: u64,
        width: u32,
        height: u32,
        modifier: u64,
        stride: u32,
        offset: u32,
        plane: std::os::fd::OwnedFd,
        ready: std::os::fd::OwnedFd,
    },
    FrameTransportReady {
        request: u64,
        selected: Option<(u64, u64)>,
    },
    FrameTransportLost {
        request: u64,
    },
    Ime(Option<ImeSpec>),
    Cursor(String),
    KeymapReady {
        token: u64,
        success: bool,
    },
    Clipboard(String),
    PrimaryOwner {
        revision: u64,
    },
    SelectionDemand(SelectionTicket),
    SelectionFinished {
        nonce: u64,
    },
    #[cfg(feature = "clipboard-fixture")]
    FixtureSelectionRead(SelectionKind),
    Failed(String),
}

enum Command {
    Input(Input),
    Resize([u32; 2], f32),
    Visible(bool),
    FrameGeneration(u64),
    FramePaintGeneration(u64),
    FramePainted(u64),
    FrameRelease {
        generation: u64,
        seq: u64,
    },
    FrameTransport {
        request: u64,
        offer: Option<(u64, Vec<u64>)>,
    },
    AbandonGpuFrame {
        generation: u64,
        seq: u64,
    },
}
// The item count alone cannot bound repeated large keymap/clipboard packets.
fn command_bytes(command: &Command) -> usize {
    match command {
        Command::Input(
            Input::InstallRawKeymap { map, .. }
            | Input::InstallKeymap { map, .. }
            | Input::Keymap(map)
            | Input::Clipboard(map),
        ) => map.len(),
        Command::Input(Input::SelectionReply {
            text: Some(text), ..
        }) => text.len(),
        #[cfg(feature = "clipboard-fixture")]
        Command::Input(Input::FixtureSelection { text, .. }) => text.len(),
        Command::Input(Input::Ime {
            input: ImeInput::Preedit(text, _) | ImeInput::Commit(text),
            ..
        }) => text.len(),
        Command::Input(Input::Ime {
            input: ImeInput::Batch {
                preedit, commit, ..
            },
            ..
        }) => preedit
            .len()
            .saturating_add(commit.as_ref().map_or(0, String::len)),
        Command::FrameTransport {
            offer: Some((_, modifiers)),
            ..
        } => modifiers.len() * std::mem::size_of::<u64>(),
        _ => 0,
    }
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Command>,
    bytes: usize,
    stopped: bool,
    overflow: bool,
}
impl Queue {
    /// Return true when the worker must be woken (including on overflow).
    fn enqueue(&mut self, command: Command) -> bool {
        if self.stopped || self.overflow {
            return false;
        }
        let newer_generation = matches!(
            (self.items.back(), &command),
            (
                Some(Command::FrameGeneration(previous) | Command::FramePaintGeneration(previous)),
                Command::FrameGeneration(next) | Command::FramePaintGeneration(next)
            ) if next > previous
        );
        let replace = newer_generation
            || matches!(
                (self.items.back(), &command),
                (
                    Some(Command::Input(Input::Pointer(Some(_)))),
                    Command::Input(Input::Pointer(Some(_)))
                ) | (Some(Command::Resize(..)), Command::Resize(..))
                    | (
                        Some(Command::Input(Input::Clipboard(_))),
                        Command::Input(Input::Clipboard(_))
                    )
            );
        // Count only the payload that survives coalescing. No scans or
        // allocations on the high-frequency pointer, key and frame paths.
        let replaced_bytes = if replace {
            command_bytes(self.items.back().expect("queued sample"))
        } else {
            0
        };
        let bytes = (self.bytes - replaced_bytes).saturating_add(command_bytes(&command));
        if bytes > 1024 * 1024 || (!replace && self.items.len() >= 256) {
            self.overflow = true;
            return true;
        }
        self.bytes = bytes;
        if replace {
            *self.items.back_mut().expect("queued sample") = command;
            false // Its original wake is still pending.
        } else {
            self.items.push_back(command);
            true
        }
    }

    fn take(&mut self) -> VecDeque<Command> {
        self.bytes = 0;
        std::mem::take(&mut self.items)
    }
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
        let queue = Arc::new(Mutex::new(Queue::default()));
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
        if queue.enqueue(command) {
            let _ = (&self.wake).write(&[1]);
        }
    }
    pub fn resize(&self, size: [u32; 2], scale: f32) {
        self.push(Command::Resize(size, scale));
    }
    pub fn input(&self, mut input: Input) {
        if let Input::InstallKeymap { map, .. } | Input::InstallRawKeymap { map, .. } = &mut input
            && (map.len() > 512 * 1024 || map.contains('\0'))
        {
            // Keep the token so the worker can acknowledge rejection.
            *map = String::new();
        }
        if matches!(&input,Input::Ime{input:e,..} if !e.valid())
            || matches!(&input,Input::Clipboard(text) if text.len()>256*1024)
            || matches!(&input,Input::SelectionReply { text: Some(text), .. } if text.len()>256*1024 || text.contains('\0'))
            || matches!(&input,Input::Keymap(keymap) if keymap.is_empty() || keymap.len()>512*1024 || keymap.contains('\0'))
        {
            return;
        }
        #[cfg(feature = "clipboard-fixture")]
        if matches!(&input, Input::FixtureSelection { text, .. } if text.len() > 256*1024 || text.contains('\0'))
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
    /// A single exact consumer capability offer; None selects ordinary RGBA.
    pub fn frame_transport(&self, request: u64, offer: Option<(u64, Vec<u64>)>) {
        if matches!(request, 0 | u64::MAX) {
            return;
        }
        if let Some((device, modifiers)) = &offer
            && (matches!(*device, 0 | u64::MAX)
                || modifiers.is_empty()
                || modifiers.len() > 64
                || modifiers.iter().enumerate().any(|(i, m)| {
                    matches!(*m, 0x00ff_ffff_ffff_ffff | u64::MAX) || modifiers[..i].contains(m)
                }))
        {
            return;
        }
        self.push(Command::FrameTransport { request, offer });
    }
    pub fn abandon_gpu_frame(&self, generation: u64, seq: u64) {
        if !matches!(generation, 0 | u64::MAX) && !matches!(seq, 0 | u64::MAX) {
            self.push(Command::AbandonGpuFrame { generation, seq });
        }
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

#[cfg(test)]
mod queue_tests {
    use super::*;

    fn clipboard(size: usize) -> Command {
        Command::Input(Input::Clipboard("x".repeat(size)))
    }

    #[test]
    fn replacement_is_charged_once_and_drain_resets_the_budget() {
        let mut queue = Queue::default();
        for _ in 0..3 {
            assert!(queue.enqueue(clipboard(256 * 1024)));
            assert!(queue.enqueue(Command::Visible(true)));
        }
        assert!(queue.enqueue(clipboard(256 * 1024)));
        assert!(!queue.enqueue(clipboard(256 * 1024)));
        assert!(!queue.overflow);
        assert_eq!(queue.bytes, 1024 * 1024);
        assert_eq!(queue.take().len(), 7);
        assert!(queue.enqueue(clipboard(256 * 1024)));
        assert_eq!(queue.bytes, 256 * 1024);
    }

    #[test]
    fn batch_preedit_and_commit_both_count_toward_the_queue_budget() {
        let mut queue = Queue::default();
        for _ in 0..132 {
            queue.enqueue(Command::Input(Input::Ime {
                generation: 7,
                input: ImeInput::Batch {
                    authority: Some([1, 2, 3]),
                    preedit: "x".repeat(4000),
                    selection: None,
                    commit: Some("y".repeat(4000)),
                },
            }));
        }
        assert!(queue.overflow);
        assert_eq!(queue.items.len(), 131);
        assert_eq!(queue.bytes, 131 * 8000);
    }
}
