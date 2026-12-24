//! The GTK shell has no listening endpoint. Its parent gives it one end of a private inherited transport.
use crate::host::block_on;
use iced::futures::{SinkExt, channel::mpsc};
use radiance_desktop::browser_bridge::{
    self as wire, BrowserFrame, BrowserInput, HostCommand, HostEvent,
};
use radiance_platform::offscreen::DisplaySocket;
use radiance_platform::process::ipc::{self, Endpoint, ParentChannel};
use std::{
    collections::VecDeque,
    io::{self, BufReader, BufWriter},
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
}
#[derive(Default)]
struct Outbox {
    queue: Mutex<Queue>,
    wake: Condvar,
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
        if q.items.len() >= 128 {
            q.closed = true;
            q.items.clear();
            self.wake.notify_all();
            return false;
        }
        q.items.push_back(command);
        self.wake.notify_one();
        true
    }
    fn next(&self) -> Option<HostCommand> {
        let mut q = self.queue.lock().expect("browser outbox");
        loop {
            if let Some(item) = q.items.pop_front() {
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
        q.closed = true;
        self.wake.notify_all();
    }
}

pub(super) struct Connection {
    /// A validated shell may own an accepted native download. EOF retires it
    /// without a two-second kill deadline; still reap it when it finishes.
    pub(super) accepted: bool,
    child: Option<Child>,
    control: Endpoint,
    outbox: Arc<Outbox>,
    display: Option<DisplaySocket>,
    latest_frame: Arc<Mutex<Option<BrowserFrame>>>,
}
impl Connection {
    #[cfg(test)]
    pub(super) fn test_connection() -> io::Result<(Self, Endpoint)> {
        let (control, peer) = ipc::pair()?;
        Ok((
            Self {
                accepted: true,
                child: None,
                control,
                outbox: Arc::new(Outbox::default()),
                display: None,
                latest_frame: Arc::new(Mutex::new(None)),
            },
            peer,
        ))
    }

    #[cfg(test)]
    pub(super) fn take_test_commands(&self) -> Vec<HostCommand> {
        self.outbox.queue.lock().unwrap().items.drain(..).collect()
    }

    pub(super) fn open() -> io::Result<(Self, mpsc::Receiver<Incoming>)> {
        let host = radiance_platform::fs::trusted_sibling_executable("radiance-browser-host")?;
        let display = DisplaySocket::new()?;
        let mut command = Command::new(host);
        command
            .arg("--stdio-private")
            .stderr(Stdio::inherit())
            .env("GDK_BACKEND", "wayland")
            .env("GTK_IM_MODULE", "wayland")
            .env("WAYLAND_DISPLAY", display.path())
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .env("GSK_RENDERER", "cairo")
            .env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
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
        let this = Self {
            accepted: false,
            child: Some(child),
            control,
            outbox: Arc::clone(&outbox),
            display: Some(display),
            latest_frame,
        };
        let (mut sink, events) = mpsc::channel(32);
        let mut notify_write = sink.clone();
        thread::Builder::new()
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
            })?;
        thread::Builder::new()
            .name("browser-presentation-read".into())
            .spawn(move || {
                let mut rx = BufReader::new(rx);
                if wire::read_hello(&mut rx).is_ok() {
                    while let Ok(event) = wire::read_event(&mut rx) {
                        let incoming = match event {
                            HostEvent::BrowserFrame(frame) => {
                                let already_pending = frame_slot
                                    .lock()
                                    .expect("browser frame slot")
                                    .replace(frame)
                                    .is_some();
                                if already_pending {
                                    continue;
                                }
                                Incoming::FrameAvailable
                            }
                            event => Incoming::Event(event),
                        };
                        if block_on(sink.send(incoming)).is_err() {
                            return;
                        }
                    }
                }
                let _ = block_on(sink.send(Incoming::Disconnected));
            })?;
        Ok((this, events))
    }
    pub(super) fn take_frame(&self) -> Option<BrowserFrame> {
        self.latest_frame.lock().expect("browser frame slot").take()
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
        let Some(mut child) = self.child.take() else {
            if let Some(done) = done {
                let _ = done.send(());
            }
            return;
        };
        let accepted = self.accepted;
        let display = self.display.take();
        thread::spawn(move || {
            let _display = display;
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
            if child.wait().is_ok()
                && let Some(done) = done
            {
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

#[cfg(test)]
mod tests {
    use super::*;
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
