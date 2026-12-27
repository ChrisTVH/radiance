//! The GTK shell has no listening endpoint. Its parent gives it one end of a private inherited transport.
mod frame;
pub(in crate::host) use frame::FrameLease;
#[cfg(feature = "browser-gpu")]
pub(in crate::host) use frame::InFlightFrame;
pub(super) use frame::ReceivedFrame;
use frame::{CreditLedger, release_frame};

use crate::{host::block_on, runtime::browser_issue::BrowserIssue};
use iced::futures::{SinkExt, channel::mpsc};
use radiance_desktop::browser_bridge::{self as wire, BrowserInput, HostCommand, HostEvent};
use radiance_platform::browser_client::DisplaySocket;
use radiance_platform::process::ipc::{self, Endpoint, ParentChannel};
use std::{
    collections::VecDeque,
    io::{self, BufWriter},
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

pub(super) enum Incoming {
    Event(HostEvent),
    Disconnected,
    FrameAvailable,
    WriteFailed,
}
#[derive(Default)]
struct Queue {
    items: VecDeque<HostCommand>,
    closed: bool,
    input_bytes: usize,
}
#[derive(Default)]
struct Outbox {
    queue: Mutex<Queue>,
    wake: Condvar,
    frame_credits: Mutex<CreditLedger>,
}
const MAX_INPUT_BYTES: usize = 512 * 1024;

/// Variable-size input payloads waiting for the private seat. Motion and
/// lifecycle controls cost no payload bytes and have a separate item cap.
pub(super) fn input_cost(command: &HostCommand) -> usize {
    use wire::ImeInput;
    match command {
        HostCommand::Input(
            BrowserInput::Clipboard(text)
            | BrowserInput::Keymap(text)
            | BrowserInput::InstallKeymap { map: text, .. }
            | BrowserInput::InstallRawKeymap { map: text, .. }
            | BrowserInput::SelectionReply {
                text: Some(text), ..
            }
            | BrowserInput::Ime {
                input: ImeInput::Preedit(text, _) | ImeInput::Commit(text),
                ..
            },
        ) => text.len(),
        HostCommand::Input(BrowserInput::Ime {
            input: ImeInput::Batch {
                preedit, commit, ..
            },
            ..
        }) => preedit
            .len()
            .saturating_add(commit.as_ref().map_or(0, String::len)),
        HostCommand::ChromeAction(wire::ChromeActionRequest {
            action: wire::ChromeAction::Navigate { text, .. },
            ..
        }) => text.len(),
        HostCommand::ChromeReplacement { origin, .. } => origin.page.len() + origin.suggested.len(),
        HostCommand::ChromeBootstrap(seed) => seed.tabs.len().saturating_mul(64),
        HostCommand::NativeDownloadGrant(grant) => grant.path.len(),
        _ => 0,
    }
}
impl Outbox {
    fn send(&self, command: HostCommand) -> bool {
        let mut q = self.queue.lock().expect("browser outbox");
        if q.closed {
            return false;
        }
        // Replace adjacent motion/resize samples, never crossing input or lifecycle
        // controls. A press must see the pointer location that preceded it.
        if matches!(
            (q.items.back(), &command),
            (
                Some(HostCommand::Input(BrowserInput::Pointer(Some(_)))),
                HostCommand::Input(BrowserInput::Pointer(Some(_)))
            ) | (
                Some(HostCommand::Viewport { .. }),
                HostCommand::Viewport { .. }
            )
        ) {
            *q.items.back_mut().expect("queued sample") = command;
            return true;
        }
        let bytes = q.input_bytes.saturating_add(input_cost(&command));
        if q.items.len() >= 128 || bytes > MAX_INPUT_BYTES {
            q.closed = true;
            q.items.clear();
            q.input_bytes = 0;
            self.wake.notify_all();
            return false;
        }
        q.input_bytes = bytes;
        q.items.push_back(command);
        self.wake.notify_one();
        true
    }
    fn next(&self) -> Option<HostCommand> {
        let mut q = self.queue.lock().expect("browser outbox");
        loop {
            if let Some(item) = q.items.pop_front() {
                q.input_bytes -= input_cost(&item);
                return Some(item);
            }
            if q.closed {
                return None;
            }
            q = self.wake.wait(q).expect("browser outbox");
        }
    }
    fn close(&self) {
        let mut q = self.queue.lock().expect("browser outbox");
        q.items.clear();
        q.input_bytes = 0;
        q.closed = true;
        self.wake.notify_all();
    }
}

// The read half stays authoritative for retirement and accepted native
// downloads even when the write half is closed. A failed credit return
// prevents further publication, not delivery of reliable events.
fn receive_events(
    authenticated: bool,
    mut read: impl FnMut() -> io::Result<HostEvent>,
    frame_slot: &Mutex<Option<ReceivedFrame>>,
    outbox: &Arc<Outbox>,
    mut sink: mpsc::Sender<Incoming>,
) {
    if authenticated {
        while let Ok(event) = read() {
            let received = match event {
                HostEvent::BrowserFrame(frame) => {
                    if !outbox
                        .frame_credits
                        .lock()
                        .expect("browser frame credits")
                        .reserve(frame.generation, frame.seq)
                    {
                        outbox.close();
                        break;
                    }
                    ReceivedFrame::Rgba(frame)
                }
                HostEvent::BrowserDmabufFrame(frame) => {
                    let Some(lease) = FrameLease::new(frame, outbox.clone()) else {
                        outbox.close();
                        break;
                    };
                    ReceivedFrame::Dmabuf(lease)
                }
                event => {
                    if block_on(sink.send(Incoming::Event(event))).is_err() {
                        return;
                    }
                    continue;
                }
            };
            let replaced = frame_slot
                .lock()
                .expect("browser frame slot")
                .replace(received);
            if let Some(old) = replaced {
                old.discard(outbox);
                continue;
            }
            if block_on(sink.send(Incoming::FrameAvailable)).is_err() {
                return;
            }
        }
    }
    let _ = block_on(sink.send(Incoming::Disconnected));
}

pub(super) type Opened = (Connection, mpsc::Receiver<Incoming>);

#[derive(Clone, Copy, Debug)]
pub(super) enum OpenFailure {
    Prerequisite(BrowserIssue),
    Transport,
}

/// The trusted executable must load its shared libraries before navigation
/// can be enabled. This probe does not initialize GTK or a browser profile.
fn browser_helper() -> Result<std::path::PathBuf, BrowserIssue> {
    let host = BrowserIssue::helper()?;
    let mut probe = Command::new(&host)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| BrowserIssue::Helper)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match probe.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(host),
            Ok(Some(_)) => return Err(BrowserIssue::Helper),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = probe.kill();
                let _ = probe.wait();
                return Err(BrowserIssue::Helper);
            }
        }
    }
}

pub(super) struct Connection {
    /// A validated shell may own an accepted native download. EOF retires it
    /// without a two-second kill deadline; still reap it when it finishes.
    pub(super) accepted: bool,
    last_direct_intent: u64,
    // Each fresh host starts in HTTP mode; no redundant initial false IPC.
    pub(super) native_policy_sent: Option<bool>,
    pub(super) last_native_offer: u64,
    metadata: Option<radiance_platform::browser_storage::NativeMetadataBoundary>,
    source: Option<radiance_platform::browser_source::SourceBus>,
    source_owner: Option<std::sync::mpsc::Sender<()>>,
    generation_lease: Option<std::fs::File>,
    child: Option<Child>,
    pub(super) memory_source: Option<radiance_platform::browser_client::BrowserMemorySource>,
    control: Endpoint,
    outbox: Arc<Outbox>,
    display: Option<DisplaySocket>,
    latest_frame: Arc<Mutex<Option<ReceivedFrame>>>,
}
impl Connection {
    #[cfg(test)]
    pub(super) fn test_connection() -> io::Result<(Self, Endpoint)> {
        let (control, peer) = ipc::pair()?;
        Ok((
            Self {
                accepted: true,
                last_direct_intent: 0,
                native_policy_sent: Some(false),
                last_native_offer: 0,
                metadata: None,
                source: None,
                source_owner: None,
                generation_lease: None,
                child: None,
                memory_source: None,
                control,
                outbox: Arc::new(Outbox::default()),
                display: None,
                latest_frame: Arc::new(Mutex::new(None)),
            },
            peer,
        ))
    }

    /// Consume valid intents once, even when the form is currently blocked.
    /// The watermark follows this private connection, not a reusable tab ID.
    pub(super) fn accept_direct_intent(&mut self, serial: u64) -> bool {
        if serial <= self.last_direct_intent {
            return false;
        }
        self.last_direct_intent = serial;
        true
    }

    #[cfg(test)]
    pub(super) fn take_test_commands(&self) -> Vec<HostCommand> {
        let mut queue = self.outbox.queue.lock().unwrap();
        queue.input_bytes = 0;
        queue.items.drain(..).collect()
    }

    /// Keep the spawning thread alive until the exact child and its source
    /// processes are reaped; their Linux parent-death signal belongs to this
    /// thread. Opening (including readiness timeout) never blocks Iced.
    pub(super) fn begin_open(
        gpu: bool,
        generation: Option<(std::path::PathBuf, std::path::PathBuf)>,
    ) -> iced::futures::channel::oneshot::Receiver<Result<Opened, OpenFailure>> {
        let (send, receive) = iced::futures::channel::oneshot::channel();
        let (owner, lifetime) = std::sync::mpsc::channel::<()>();
        let _ = thread::Builder::new()
            .name("browser-source-owner".into())
            .spawn(move || {
                let lease = generation
                    .map(|(base, expected)| {
                        crate::profile::browser_recovery::lease(&base, &expected)
                    })
                    .transpose();
                let opened = lease
                    .map_err(|_| BrowserIssue::Storage)
                    .and_then(|lease| BrowserIssue::prerequisites().map(|()| lease))
                    .and_then(|lease| browser_helper().map(|host| (host, lease)))
                    .map_err(OpenFailure::Prerequisite)
                    .and_then(|(host, lease)| {
                        Self::open(gpu, &host)
                            .map(|(mut connection, events)| {
                                connection.generation_lease = lease;
                                connection.source_owner = Some(owner);
                                (connection, events)
                            })
                            .map_err(|_| OpenFailure::Transport)
                    });
                // A dropped task drops the unconfigured Connection as well; its
                // existing Drop/reap closes the helper and source before releasing
                // this thread. No authority or profile is given before acceptance.
                let _ = send.send(opened);
                let _ = lifetime.recv();
            });
        receive
    }

    fn open(gpu: bool, host: &std::path::Path) -> io::Result<Opened> {
        let display = DisplaySocket::new()?;
        let mut command = Command::new(host);
        command
            .arg("--stdio-private")
            .stderr(Stdio::inherit())
            .env("GDK_BACKEND", "wayland")
            .env("GTK_IM_MODULE", "wayland")
            .env("WAYLAND_DISPLAY", display.path())
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY");
        configure_renderer(&mut command, gpu);
        let metadata = display.path().parent().and_then(|directory| {
            radiance_platform::browser_storage::NativeMetadataBoundary::start(directory).ok()
        });
        if let Some(boundary) = &metadata {
            boundary.configure(&mut command);
        }
        let directory = display
            .path()
            .parent()
            .ok_or_else(|| io::Error::other("missing private browser directory"))?;
        let source = radiance_platform::browser_source::SourceBus::start(directory, host).ok();
        if let Some(source) = &source {
            source.configure(&mut command);
        } else {
            radiance_platform::browser_source::configure_disabled(directory, &mut command)?;
        }
        let (
            child,
            ParentChannel {
                control,
                reader: rx,
                writer: tx,
            },
        ) = ipc::spawn(command)?;
        let outbox = Arc::new(Outbox::default());
        let latest_frame = Arc::new(Mutex::new(None));
        let frame_slot = latest_frame.clone();
        let frame_outbox = outbox.clone();
        let memory_source =
            radiance_platform::browser_client::BrowserMemorySource::for_child(child.id());
        let this = Self {
            accepted: false,
            last_direct_intent: 0,
            native_policy_sent: Some(false),
            last_native_offer: 0,
            metadata,
            source,
            source_owner: None,
            generation_lease: None,
            child: Some(child),
            memory_source,
            control,
            outbox: Arc::clone(&outbox),
            display: Some(display),
            latest_frame,
        };
        let (mut sink, events) = mpsc::channel(32);
        let mut notify_write = sink.clone();
        let writer = thread::Builder::new()
            .name("browser-presentation-write".into())
            .spawn(move || {
                let mut tx = BufWriter::new(tx);
                let result = wire::write_hello(&mut tx).and_then(|()| {
                    while let Some(command) = outbox.next() {
                        wire::write_command(&mut tx, &command)?;
                    }
                    Ok(())
                });
                outbox.close();
                let _ = tx.get_ref().close_write();
                if result.is_err() {
                    let _ = block_on(notify_write.send(Incoming::WriteFailed));
                }
            });
        if writer.is_err() {
            this.close_input();
            let _ = sink.try_send(Incoming::Disconnected);
            return Ok((this, events));
        }
        let mut failure = sink.clone();
        let reader = thread::Builder::new()
            .name("browser-presentation-read".into())
            .spawn(move || {
                receive_events(
                    wire::read_hello(rx.clean_reader()).is_ok(),
                    || wire::read_socket_event(&rx),
                    &frame_slot,
                    &frame_outbox,
                    sink,
                );
            });
        if reader.is_err() {
            this.close_input();
            let _ = failure.try_send(Incoming::Disconnected);
        }
        Ok((this, events))
    }
    /// Broker acceptance must take this private address and live child PID
    /// from the actual Connection, not an AT request or system registry.
    pub(super) fn source_endpoint(
        &mut self,
    ) -> Option<(radiance_platform::browser_source::SourceEndpoint, u32)> {
        let source = self.source.as_mut()?;
        let child = self.child.as_mut()?;
        if !source.alive() || !matches!(child.try_wait(), Ok(None)) {
            return None;
        }
        Some((source.endpoint(), child.id()))
    }
    pub(super) fn native_metadata_supported(&self) -> bool {
        self.metadata.is_some()
    }
    pub(super) fn native_metadata_available(&mut self) -> bool {
        if self.metadata.as_mut().is_some_and(|guard| !guard.alive()) {
            self.metadata.take();
        }
        self.metadata.is_some()
    }
    pub(super) fn take_frame(&self) -> Option<ReceivedFrame> {
        let frame = self
            .latest_frame
            .lock()
            .expect("browser frame slot")
            .take()?;
        if let ReceivedFrame::Rgba(frame) = &frame {
            let _ = release_frame(&self.outbox, frame.generation, frame.seq);
        }
        Some(frame)
    }
    pub(super) fn cancel_source_queries(&self) {
        let mut queue = self.outbox.queue.lock().expect("browser outbox");
        // SourceQuery carries no variable input bytes. If already in flight,
        // revision/visibility checks at either endpoint reject the response.
        queue
            .items
            .retain(|item| !matches!(item, HostCommand::SourceQuery(_)));
    }

    pub(super) fn close_input(&self) {
        self.outbox.close();
        let _ = self.control.close_write();
    }
    pub(super) fn send(&self, command: HostCommand) -> bool {
        self.outbox.send(command)
    }
    pub(super) fn released(mut self) -> iced::futures::channel::oneshot::Receiver<()> {
        let (done, exited) = iced::futures::channel::oneshot::channel();
        self.reap(Some(done));
        exited
    }
    fn reap(&mut self, done: Option<iced::futures::channel::oneshot::Sender<()>>) {
        // EOF is the authoritative end of the relationship; GTK can quit cleanly.
        // Do not stall the Iced thread if a broken/mismatched helper is unresponsive.
        self.close_input();
        // Drop any unimported DMA-BUF reference when this connection retires.
        self.latest_frame.lock().expect("browser frame slot").take();
        let Some(mut child) = self.child.take() else {
            if let Some(done) = done {
                let _ = done.send(());
            }
            return;
        };
        let accepted = self.accepted;
        let display = self.display.take();
        let metadata = self.metadata.take();
        let source = self.source.take();
        let source_owner = self.source_owner.take();
        // An accepted download may keep the helper alive after IPC retirement.
        let generation_lease = self.generation_lease.take();
        thread::spawn(move || {
            if !accepted {
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(40))
                        }
                        _ => {
                            let _ = child.kill();
                            break;
                        }
                    }
                }
            }
            let exited = child.wait().is_ok();
            drop(source);
            drop(metadata);
            drop(display);
            drop(source_owner);
            drop(generation_lease);
            if exited && let Some(done) = done {
                let _ = done.send(());
            }
        });
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.reap(None);
    }
}

// Select the backend in the child's environment before any GTK/WebKit
// threads start. No inherited software override may leak into a GPU attempt.
fn configure_renderer(command: &mut Command, gpu: bool) {
    if gpu {
        command
            .arg("--gpu")
            .env("GSK_RENDERER", "gl")
            .env_remove("WEBKIT_DISABLE_DMABUF_RENDERER");
    } else {
        command
            .env("GSK_RENDERER", "cairo")
            .env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wire::BrowserFrame;
    #[test]
    fn retirement_holds_generation_lease_until_child_exits() {
        let (mut connection, _peer) = Connection::test_connection().unwrap();
        let path = std::env::temp_dir().join(format!(
            "radiance-reaper-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let lease = std::fs::File::create_new(&path).unwrap();
        let contender = std::fs::File::open(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        lease.lock_shared().unwrap();
        connection.generation_lease = Some(lease);
        // EOF is controlled by the test, not a sleep or timing assumption.
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        connection.child = Some(child);
        let exited = connection.released();
        assert!(matches!(
            contender.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(input);
        block_on(exited).unwrap();
        contender.try_lock().unwrap();
    }

    #[test]
    fn write_half_close_reaches_parent_even_while_download_keeps_helper_open() {
        let (mut parent, child) = ipc::pair().unwrap();
        parent
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut presentation = child.try_clone().unwrap();
        wire::write_event(&mut presentation, &HostEvent::Retired).unwrap();
        presentation.close_write().unwrap();
        assert!(matches!(
            wire::read_event(&mut parent),
            Ok(HostEvent::Retired)
        ));
        assert_eq!(
            wire::read_event(&mut parent).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        // The child endpoint is still alive and can read the other direction.
        wire::write_hello(&mut parent).unwrap();
        wire::read_hello(&child).unwrap();
    }
    #[test]
    fn renderer_selection_overrides_inherited_environment_only_for_child() {
        let mut software = Command::new("radiance-browser-host");
        software.env("GSK_RENDERER", "ngl");
        configure_renderer(&mut software, false);
        assert_eq!(software.get_args().count(), 0);
        let variables: std::collections::HashMap<_, _> = software.get_envs().collect();
        assert_eq!(
            variables[std::ffi::OsStr::new("GSK_RENDERER")],
            Some(std::ffi::OsStr::new("cairo"))
        );
        assert_eq!(
            variables[std::ffi::OsStr::new("WEBKIT_DISABLE_DMABUF_RENDERER")],
            Some(std::ffi::OsStr::new("1"))
        );

        let mut gpu = Command::new("radiance-browser-host");
        gpu.env("GSK_RENDERER", "cairo")
            .env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        configure_renderer(&mut gpu, true);
        assert_eq!(
            gpu.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("--gpu")]
        );
        let variables: std::collections::HashMap<_, _> = gpu.get_envs().collect();
        assert_eq!(
            variables[std::ffi::OsStr::new("GSK_RENDERER")],
            Some(std::ffi::OsStr::new("gl"))
        );
        assert_eq!(
            variables[std::ffi::OsStr::new("WEBKIT_DISABLE_DMABUF_RENDERER")],
            None
        );
    }

    #[test]
    fn closing_write_half_cannot_drop_later_download_or_retirement_events() {
        use iced::futures::StreamExt;
        let outbox = Arc::new(Outbox::default());
        outbox.close();
        let mut input = Vec::new();
        wire::write_hello(&mut input).unwrap();
        for seq in [1, 2] {
            wire::write_event(
                &mut input,
                &HostEvent::BrowserFrame(BrowserFrame {
                    generation: 1,
                    seq,
                    width: 1,
                    height: 1,
                    rgba: vec![seq as u8; 4],
                }),
            )
            .unwrap();
        }
        wire::write_event(&mut input, &HostEvent::Retired).unwrap();
        wire::write_event(
            &mut input,
            &HostEvent::DownloadOffer(wire::DownloadOffer {
                url: "https://example.test/file".into(),
                suggested: "file".into(),
                origin: None,
                user_agent: None,
                referer: None,
                cookie: None,
            }),
        )
        .unwrap();
        wire::write_event(&mut input, &HostEvent::Drained).unwrap();
        let (sender, mut events) = mpsc::channel(8);
        let slot = Mutex::new(None);
        let mut input = &input[..];
        let authenticated = wire::read_hello(&mut input).is_ok();
        receive_events(
            authenticated,
            || wire::read_event(&mut input),
            &slot,
            &outbox,
            sender,
        );
        assert!(matches!(
            block_on(events.next()),
            Some(Incoming::FrameAvailable)
        ));
        assert!(
            matches!(slot.lock().unwrap().as_ref(), Some(ReceivedFrame::Rgba(frame)) if frame.seq == 2)
        );
        assert!(matches!(
            block_on(events.next()),
            Some(Incoming::Event(HostEvent::Retired))
        ));
        assert!(matches!(
            block_on(events.next()),
            Some(Incoming::Event(HostEvent::DownloadOffer(_)))
        ));
        assert!(matches!(
            block_on(events.next()),
            Some(Incoming::Event(HostEvent::Drained))
        ));
        assert!(matches!(
            block_on(events.next()),
            Some(Incoming::Disconnected)
        ));
        assert!(block_on(events.next()).is_none());
    }

    #[test]
    fn input_byte_budget_is_shared_and_released_on_dequeue() {
        let queue = Outbox::default();
        let map = || {
            HostCommand::Input(BrowserInput::InstallRawKeymap {
                token: 1,
                identity: [1; 3],
                sequence: 1,
                masks: [0; 4],
                repeat: [0; 2],
                map: "x".repeat(MAX_INPUT_BYTES),
            })
        };
        assert!(queue.send(map()));
        assert!(queue.next().is_some());
        assert!(queue.send(map()));
        assert!(!queue.send(HostCommand::Input(BrowserInput::Ime {
            generation: 1,
            input: wire::ImeInput::Batch {
                authority: [1; 3],
                preedit: String::new(),
                selection: None,
                commit: Some("x".into()),
            }
        })));
        assert!(queue.next().is_none());
    }

    fn viewport(n: u32) -> HostCommand {
        HostCommand::Viewport {
            size: [n, 480],
            scale: 1.,
            history_search: None,
        }
    }
    #[test]
    fn coalesces_adjacent_samples_without_crossing_controls() {
        let queue = Outbox::default();
        assert!(queue.send(viewport(1)));
        assert!(queue.send(viewport(2)));
        assert!(queue.send(HostCommand::Conceal));
        assert!(queue.send(viewport(3)));
        assert!(matches!(
            queue.next(),
            Some(HostCommand::Viewport { size: [2, 480], .. })
        ));
        assert!(matches!(queue.next(), Some(HostCommand::Conceal)));
        assert!(matches!(
            queue.next(),
            Some(HostCommand::Viewport { size: [3, 480], .. })
        ));
        queue.close();
        assert!(queue.next().is_none());
        assert!(!queue.send(HostCommand::Present));
    }
}
