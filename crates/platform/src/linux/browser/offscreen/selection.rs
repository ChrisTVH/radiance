//! Text-only clipboard exchange on the private display. Descriptor readiness, not
//! periodic timers or blocking copies, drives transfers on the compositor loop.
use super::{Event, SelectionKind, SelectionTicket, server::State};
mod lazy;
pub(super) use lazy::{LazySelection, SelectionUserData};
use rustix::{
    event::{PollFd, PollFlags},
    fs::{FileType, OFlags, fcntl_getfl, fcntl_setfl, fstat},
};
use smithay::{
    delegate_data_device,
    input::Seat,
    reexports::wayland_server::{Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    wayland::selection::{
        SelectionHandler, SelectionSource, SelectionTarget,
        data_device::{
            ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            clear_data_device_selection, request_data_device_client_selection,
            set_data_device_focus, set_data_device_selection,
        },
    },
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::Arc,
    time::{Duration, Instant},
};

const TEXT_LIMIT: usize = 256 * 1024;
const MAX_WRITES: usize = 4;
const CHUNK: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
const FORMATS: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

struct Incoming {
    stream: UnixStream,
    bytes: Vec<u8>,
    expires: Instant,
}

enum ReadStep {
    Pending,
    Complete(String),
    Invalid,
}
impl Incoming {
    fn step(&mut self, now: Instant) -> ReadStep {
        if now >= self.expires {
            return ReadStep::Invalid;
        }
        let mut buffer = [0u8; CHUNK];
        match self.stream.read(&mut buffer) {
            Ok(0) => match String::from_utf8(std::mem::take(&mut self.bytes)) {
                Ok(text) => ReadStep::Complete(text),
                Err(_) => ReadStep::Invalid,
            },
            Ok(n) if n <= TEXT_LIMIT - self.bytes.len() => {
                self.bytes.extend_from_slice(&buffer[..n]);
                ReadStep::Pending
            }
            Err(ref e) if retry(e) => ReadStep::Pending,
            _ => ReadStep::Invalid,
        }
    }
}
struct Outgoing {
    file: File,
    bytes: Arc<str>,
    offset: usize,
    expires: Instant,
}
impl Outgoing {
    fn new(fd: OwnedFd, bytes: Arc<str>, now: Instant) -> Option<Self> {
        // GTK supplies a transfer pipe (a socket is also valid). Do not write to
        // arbitrary files or devices supplied by a display client.
        let mode = fstat(&fd).ok()?.st_mode;
        if !matches!(
            FileType::from_raw_mode(mode),
            FileType::Fifo | FileType::Socket
        ) {
            return None;
        }
        fcntl_setfl(&fd, fcntl_getfl(&fd).ok()? | OFlags::NONBLOCK).ok()?;
        Some(Self {
            file: fd.into(),
            bytes,
            offset: 0,
            expires: now + TIMEOUT,
        })
    }
    fn pending(&mut self, now: Instant) -> bool {
        if now >= self.expires || self.offset == self.bytes.len() {
            return false;
        }
        let end = self.bytes.len().min(self.offset + CHUNK);
        match self.file.write(&self.bytes.as_bytes()[self.offset..end]) {
            Ok(0) => false,
            Ok(n) => {
                self.offset += n;
                self.offset < self.bytes.len()
            }
            Err(e) => retry(&e),
        }
    }
}
fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[derive(Default)]
pub(super) struct Clipboard {
    client: Option<ClientId>,
    // Smithay notifies new_selection just before installing the offer.
    // Request the latest offer only after display dispatch returns.
    mime: Option<String>,
    incoming: Option<Incoming>,
    outgoing: Vec<Outgoing>,
    // Server-side offers carry only a token. Stale offers cannot retrieve text
    // from a later paste or retain a copy after this focus owner goes away.
    offer: Option<(u64, Arc<str>)>,
    serial: u64,
    #[cfg(feature = "clipboard-fixture")]
    fixture: [Option<(u64, Arc<str>, bool)>; 2],
    #[cfg(feature = "clipboard-fixture")]
    fixture_held: Option<Outgoing>,
}
impl Clipboard {
    pub(super) fn pollfds(&self) -> Vec<PollFd<'_>> {
        self.incoming
            .iter()
            .map(|r| PollFd::new(&r.stream, PollFlags::IN))
            .chain(
                self.outgoing
                    .iter()
                    .map(|w| PollFd::new(&w.file, PollFlags::OUT)),
            )
            .collect()
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        let deadline = self
            .incoming
            .iter()
            .map(|r| r.expires)
            .chain(self.outgoing.iter().map(|w| w.expires));
        #[cfg(feature = "clipboard-fixture")]
        let deadline = deadline.chain(self.fixture_held.iter().map(|w| w.expires));
        deadline.min()
    }
    fn cancel(&mut self) {
        self.mime = None;
        self.incoming = None;
        self.outgoing.clear();
        #[cfg(feature = "clipboard-fixture")]
        {
            self.fixture_held = None;
        }
    }
}
impl State {
    pub(super) fn selection_focus(&mut self, surface: Option<&WlSurface>) {
        let client = surface
            .and_then(Resource::client)
            .filter(|_| self.visible && self.focused);
        // The lazy grant identifies the actual surface, not just the GTK
        // process (several tabs/popovers share one Wayland client).
        self.lazy_focus(surface.filter(|_| client.is_some()));
        let id = client.as_ref().map(|c| c.id());
        if self.clipboard.client != id {
            self.clipboard.cancel();
            if self.clipboard.offer.take().is_some() {
                clear_data_device_selection(&self.handle, &self.seat);
            }
            self.clipboard.client = id;
        }
        smithay::wayland::selection::primary_selection::set_primary_focus(
            &self.handle,
            &self.seat,
            client.clone(),
        );
        set_data_device_focus(&self.handle, &self.seat, client);
    }
    fn can_exchange_text(&self) -> bool {
        self.visible && self.focused && self.clipboard.client.is_some()
    }
    pub(super) fn set_clipboard(&mut self, text: String) {
        // Only a paste operation from the owner injects system clipboard data.
        if !self.can_exchange_text() || text.len() > TEXT_LIMIT {
            return;
        }
        self.cancel_lazy(None, true);
        self.clipboard.cancel();
        self.clipboard.serial = self.clipboard.serial.wrapping_add(1);
        let serial = self.clipboard.serial;
        self.clipboard.offer = Some((serial, Arc::from(text)));
        set_data_device_selection(
            &self.handle,
            &self.seat,
            FORMATS.map(str::to_owned).to_vec(),
            SelectionUserData::Legacy(serial),
        );
    }
    pub(super) fn drive_clipboard(&mut self) {
        if !self.can_exchange_text() {
            self.clipboard.cancel();
            return;
        }
        let now = Instant::now();
        if let Some(mime) = self.clipboard.mime.take()
            && let Ok((stream, peer)) = UnixStream::pair()
            && stream.set_nonblocking(true).is_ok()
            && request_data_device_client_selection(&self.seat, mime, peer.into()).is_ok()
        {
            self.clipboard.incoming = Some(Incoming {
                stream,
                bytes: Vec::new(),
                expires: now + TIMEOUT,
            });
        }
        if let Some(read) = self.clipboard.incoming.as_mut() {
            match read.step(now) {
                ReadStep::Complete(text) => {
                    self.clipboard.incoming = None;
                    (self.callback)(Event::Clipboard(text));
                }
                ReadStep::Invalid => self.clipboard.incoming = None,
                ReadStep::Pending => {}
            }
        }
        self.clipboard.outgoing.retain_mut(|w| w.pending(now));
        #[cfg(feature = "clipboard-fixture")]
        if self
            .clipboard
            .fixture_held
            .as_ref()
            .is_some_and(|w| w.expires <= now)
        {
            self.clipboard.fixture_held = None;
        }
    }
}

impl SelectionHandler for State {
    type SelectionUserData = SelectionUserData;
    fn new_selection(
        &mut self,
        target: SelectionTarget,
        source: Option<SelectionSource>,
        seat: Seat<Self>,
    ) {
        if seat != self.seat {
            return;
        }
        self.lazy_owner_changed(target, source.is_some());
        #[cfg(feature = "clipboard-fixture")]
        {
            self.clipboard.fixture[fixture_index(match target {
                SelectionTarget::Clipboard => SelectionKind::Standard,
                SelectionTarget::Primary => SelectionKind::Primary,
            })] = None;
        }
        if target != SelectionTarget::Clipboard {
            return;
        }
        self.clipboard.cancel();
        self.clipboard.offer = None;
        if !self.can_exchange_text() {
            return;
        }
        if let Some(source) = source {
            let types = source.mime_types();
            self.clipboard.mime = FORMATS.iter().find_map(|wanted| {
                types
                    .iter()
                    .find(|ty| ty.eq_ignore_ascii_case(wanted))
                    .cloned()
            });
        }
    }
    fn send_selection(
        &mut self,
        target: SelectionTarget,
        mime: String,
        fd: OwnedFd,
        seat: Seat<Self>,
        data: &SelectionUserData,
    ) {
        if seat != self.seat {
            return;
        }
        let serial = match data {
            SelectionUserData::Lazy(ticket) => {
                self.receive_lazy(target, &mime, fd, *ticket);
                return;
            }
            SelectionUserData::Legacy(serial) => serial,
            #[cfg(feature = "clipboard-fixture")]
            SelectionUserData::Fixture(serial, kind) => {
                if match target {
                    SelectionTarget::Clipboard => SelectionKind::Standard,
                    SelectionTarget::Primary => SelectionKind::Primary,
                } != *kind
                    || !self.can_exchange_text()
                    || !FORMATS.contains(&mime.as_str())
                    || self.clipboard.outgoing.len() >= MAX_WRITES
                {
                    return;
                }
                if let Some((current, text, withhold)) =
                    &self.clipboard.fixture[fixture_index(*kind)]
                    && current == serial
                    && let Some(write) = Outgoing::new(fd, Arc::clone(text), Instant::now())
                {
                    if *withhold {
                        if self.clipboard.fixture_held.is_some() {
                            return;
                        }
                        self.clipboard.fixture_held = Some(write);
                    } else {
                        self.clipboard.outgoing.push(write);
                    }
                    (self.callback)(Event::FixtureSelectionRead(*kind));
                }
                return;
            }
        };
        if target != SelectionTarget::Clipboard
            || !self.can_exchange_text()
            || self.clipboard.outgoing.len() >= MAX_WRITES
            || !FORMATS.contains(&mime.as_str())
        {
            return;
        }
        if let Some((current, text)) = &self.clipboard.offer
            && current == serial
            && let Some(write) = Outgoing::new(fd, Arc::clone(text), Instant::now())
        {
            self.clipboard.outgoing.push(write);
            #[cfg(feature = "clipboard-fixture")]
            (self.callback)(Event::FixtureSelectionRead(SelectionKind::Standard));
        }
    }
}
#[cfg(feature = "clipboard-fixture")]
fn fixture_index(kind: SelectionKind) -> usize {
    match kind {
        SelectionKind::Standard => 0,
        SelectionKind::Primary => 1,
    }
}
#[cfg(feature = "clipboard-fixture")]
impl State {
    pub(super) fn fixture_release_selection(&mut self) {
        if let Some(write) = self.clipboard.fixture_held.take()
            && self.clipboard.outgoing.len() < MAX_WRITES
        {
            self.clipboard.outgoing.push(write);
        }
    }
    pub(super) fn fixture_selection(&mut self, kind: SelectionKind, text: String, withhold: bool) {
        if !self.can_exchange_text() || text.len() > TEXT_LIMIT || text.contains('\0') {
            return;
        }
        self.clipboard.serial = self
            .clipboard
            .serial
            .checked_add(1)
            .expect("synthetic fixture serial");
        let serial = self.clipboard.serial;
        self.clipboard.fixture_held = None;
        self.clipboard.fixture[fixture_index(kind)] = Some((serial, Arc::from(text), withhold));
        let data = SelectionUserData::Fixture(serial, kind);
        match kind {
            SelectionKind::Standard => {
                self.clipboard.offer = None;
                set_data_device_selection(
                    &self.handle,
                    &self.seat,
                    FORMATS.map(str::to_owned).to_vec(),
                    data,
                );
            }
            SelectionKind::Primary => {
                smithay::wayland::selection::primary_selection::set_primary_selection(
                    &self.handle,
                    &self.seat,
                    FORMATS.map(str::to_owned).to_vec(),
                    data,
                )
            }
        }
    }
}
impl DataDeviceHandler for State {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data
    }
}
impl ClientDndGrabHandler for State {}
impl ServerDndGrabHandler for State {}
delegate_data_device!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_bounded_utf8_is_published() {
        for (input, prefix) in [
            (b"hello".as_slice(), 0),
            (&[0xff][..], 0),
            (b"x".as_slice(), TEXT_LIMIT),
        ] {
            let (stream, mut source) = UnixStream::pair().unwrap();
            stream.set_nonblocking(true).unwrap();
            let now = Instant::now();
            let mut read = Incoming {
                stream,
                bytes: vec![b'w'; prefix],
                expires: now + TIMEOUT,
            };
            assert!(matches!(read.step(now), ReadStep::Pending));
            source.write_all(input).unwrap();
            drop(source);
            let step = match read.step(now) {
                ReadStep::Pending => read.step(now),
                other => other,
            };
            match step {
                ReadStep::Complete(text) => {
                    assert_eq!(input, b"hello");
                    assert_eq!(text, "hello");
                }
                ReadStep::Invalid => assert_ne!(input, b"hello"),
                ReadStep::Pending => panic!("expected end of selection"),
            }
        }
    }

    #[test]
    fn stopped_consumer_expires_and_transfer_cannot_target_a_regular_file() {
        let now = Instant::now();
        let (w, _reader) = UnixStream::pair().unwrap();
        let mut stream = Outgoing::new(w.into(), "x".into(), now).unwrap();
        assert!(!stream.pending(now + TIMEOUT));
        let file = tempfile::tempfile().unwrap();
        assert!(Outgoing::new(file.into(), "x".into(), now).is_none());
    }
}
