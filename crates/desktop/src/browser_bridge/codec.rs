//! Bounded versioned framing; RGBA bytes are never embedded in JSON.
use super::types::{
    BrowserFrame, BrowserInput, CHROME_NOTICE_LIMIT, HostCommand, HostEvent, SELECTION_TEXT_LIMIT,
};
use radiance_platform::process::ipc::{Endpoint, InheritedOutput};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read, Write},
    os::fd::{AsFd, OwnedFd},
};

const GREETING: &[u8; 13] = b"RadianceGUI\0\x19";
pub(super) const CONTROL_LIMIT: usize = 2 * 1024 * 1024;
const PIXEL_LIMIT: usize = 16_777_216;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid browser presentation packet",
    )
}

pub fn write_hello(mut writer: impl Write) -> io::Result<()> {
    writer.write_all(GREETING)?;
    writer.flush()
}
pub fn read_hello(mut reader: impl Read) -> io::Result<()> {
    let mut buf = [0; GREETING.len()];
    reader.read_exact(&mut buf)?;
    if &buf != GREETING {
        return Err(invalid());
    }
    Ok(())
}

fn read_header<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<T> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    let len = u32::from_be_bytes(bytes) as usize;
    if len == 0 || len > CONTROL_LIMIT {
        return Err(invalid());
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload).map_err(|_| invalid())
}

/// Stop serialization at the wire limit, including JSON escape expansion.
#[derive(Default)]
struct ControlBuffer(Vec<u8>);

impl Write for ControlBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > CONTROL_LIMIT - self.0.len() {
            return Err(invalid());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_header<T: Serialize>(writer: &mut impl Write, header: &T) -> io::Result<()> {
    let mut payload = ControlBuffer::default();
    serde_json::to_writer(&mut payload, header).map_err(|_| invalid())?;
    writer.write_all(&(payload.0.len() as u32).to_be_bytes())?;
    writer.write_all(&payload.0)
}

pub(super) fn frame_length(frame: &BrowserFrame) -> io::Result<usize> {
    let pixels = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .ok_or_else(invalid)?;
    if pixels == 0
        || pixels > PIXEL_LIMIT
        || frame.width > 8192
        || frame.height > 8192
        || (frame.generation != 0 && frame.seq == 0)
    {
        return Err(invalid());
    }
    Ok(pixels * 4)
}

fn valid_command(command: &HostCommand) -> bool {
    match command {
        HostCommand::FrameTransport(offer) => offer.valid(),
        HostCommand::AbandonGpuFrame { generation, seq } => {
            !matches!(*generation, 0 | u64::MAX) && !matches!(*seq, 0 | u64::MAX)
        }
        HostCommand::FocusTraversal(travel) | HostCommand::FocusEnter(travel) => travel.valid(),
        HostCommand::SourceQuery(query) => query.valid(),
        HostCommand::ChromeBootstrap(seed) => seed.valid(),
        HostCommand::NativeDownloadGrant(grant) => grant.valid(),
        HostCommand::NativeDownloadCancel(ticket) => *ticket != 0,
        HostCommand::ChromeAction(action) => action.valid(),
        HostCommand::PageZoom { tab, action } => *tab != 0 && action.is_page_zoom(),
        HostCommand::ChromeReplacement { serial, origin } => {
            *serial != 0 && origin.profile_id != Some(0) && origin.valid()
        }
        HostCommand::Input(BrowserInput::SelectionPress {
            nonce,
            scope,
            kind,
            input,
        }) => *nonce != 0 && *scope != 0 && input.matches_kind(*kind),
        HostCommand::Input(BrowserInput::SelectionReply { ticket, text }) => {
            ticket.valid()
                && text
                    .as_ref()
                    .is_none_or(|s| s.len() <= SELECTION_TEXT_LIMIT && !s.contains('\0'))
        }
        HostCommand::Input(BrowserInput::SelectionCancel { nonce }) => *nonce != 0,
        _ => true,
    }
}
fn valid_event(event: &HostEvent) -> bool {
    match event {
        HostEvent::BrowserDmabufFrame(frame) => frame.meta.valid(),
        HostEvent::FrameTransportReady(reply) => reply.valid_reply(),
        HostEvent::FrameTransportLost { request } => !matches!(*request, 0 | u64::MAX),
        HostEvent::FocusExited(travel) => travel.valid(),
        HostEvent::SourceInvalidated(revision) => *revision != 0,
        HostEvent::SourceReply(reply) => reply.valid(),
        HostEvent::ChromeState(state) => state.valid(),
        HostEvent::WebProcessTerminated { tab, .. } => *tab != 0,
        HostEvent::ChromeNotice(notice) => notice
            .as_ref()
            .is_none_or(|text| !text.is_empty() && text.len() <= CHROME_NOTICE_LIMIT),
        HostEvent::NativeDownloadOffer(offer) => offer.valid(),
        HostEvent::NativeDownloadProgress { ticket, .. }
        | HostEvent::NativeDownloadFinished { ticket, .. } => *ticket != 0,
        HostEvent::ChromeReplacementRejected { serial } => *serial != 0,
        HostEvent::PrimaryOwner { revision } => *revision != 0,
        HostEvent::SelectionDemand(ticket) => ticket.valid(),
        HostEvent::SelectionFinished { nonce } => *nonce != 0,
        _ => true,
    }
}
pub fn read_command(mut reader: impl Read) -> io::Result<HostCommand> {
    let command = read_header(&mut reader)?;
    if !valid_command(&command) {
        return Err(invalid());
    }
    Ok(command)
}
pub fn write_command(mut writer: impl Write, command: &HostCommand) -> io::Result<()> {
    if !valid_command(command) {
        return Err(invalid());
    }
    write_header(&mut writer, command)?;
    writer.flush()
}

fn receive_event(mut reader: impl Read, rights: Option<[OwnedFd; 2]>) -> io::Result<HostEvent> {
    let mut event: HostEvent = read_header(&mut reader)?;
    if !valid_event(&event) {
        return Err(invalid());
    }
    if let HostEvent::DirectDownloadIntent(intent) = &event
        && !intent.valid()
    {
        return Err(invalid());
    }
    match &mut event {
        HostEvent::BrowserDmabufFrame(frame) => {
            let [plane, ready] = rights.ok_or_else(invalid)?;
            frame.fds = Some(super::DmabufFds { plane, ready });
        }
        _ if rights.is_some() => return Err(invalid()),
        HostEvent::BrowserFrame(frame) => {
            frame.rgba.resize(frame_length(frame)?, 0);
            reader.read_exact(&mut frame.rgba)?;
        }
        _ => {}
    }
    Ok(event)
}

pub fn read_event(reader: impl Read) -> io::Result<HostEvent> {
    receive_event(reader, None)
}

/// The marker is the only byte where rights may occur. All other bytes
/// are read with recvmsg by the descriptor-rejecting platform adapter.
pub fn read_socket_event(socket: &Endpoint) -> io::Result<HostEvent> {
    let (marker, rights) = socket.receive_marker()?;
    receive_event(
        io::Cursor::new([marker]).chain(socket.clean_reader()),
        rights,
    )
}

pub fn write_event(mut writer: impl Write, event: &HostEvent) -> io::Result<()> {
    if matches!(event, HostEvent::BrowserDmabufFrame(_)) || !valid_event(event) {
        return Err(invalid());
    }
    if let HostEvent::DirectDownloadIntent(intent) = event
        && !intent.valid()
    {
        return Err(invalid());
    }
    if let HostEvent::BrowserFrame(frame) = event
        && frame_length(frame)? != frame.rgba.len()
    {
        return Err(invalid());
    }
    write_header(&mut writer, event)?;
    if let HostEvent::BrowserFrame(frame) = event {
        writer.write_all(&frame.rgba)?;
    }
    writer.flush()
}

/// Socket output is the sole production route for descriptor-bearing frames.
/// Standalone file/pipe fixtures can continue using the ordinary RGBA codec.
pub fn write_socket_event(output: &mut InheritedOutput, event: &HostEvent) -> io::Result<()> {
    let HostEvent::BrowserDmabufFrame(frame) = event else {
        return write_event(output, event);
    };
    if !valid_event(event) || !output.supports_rights() {
        return Err(invalid());
    }
    let fds = frame.fds.as_ref().ok_or_else(invalid)?;
    let mut header = Vec::new();
    write_header(&mut header, event)?;
    let (marker, remainder) = header.split_first().ok_or_else(invalid)?;
    output.send_marker(*marker, [fds.plane.as_fd(), fds.ready.as_fd()])?;
    output.write_all(remainder)?;
    output.flush()
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;
    use crate::browser_bridge::{
        DmabufCaps, DmabufFds, DmabufFrame, DmabufMeta, FrameTransport, FrameTransportOffer,
    };
    use radiance_platform::process::ipc;
    use std::fs::File;

    fn frame() -> DmabufFrame {
        DmabufFrame {
            meta: DmabufMeta {
                generation: 1,
                seq: 2,
                width: 64,
                height: 64,
                device_id: 1,
                modifier: 0,
                stride: 256,
                offset: 0,
            },
            fds: Some(DmabufFds {
                plane: File::open("/dev/null").unwrap().into(),
                ready: File::open("/dev/null").unwrap().into(),
            }),
        }
    }

    #[test]
    fn metadata_only_cannot_enter_file_codec_and_socket_requires_rights() {
        let event = HostEvent::BrowserDmabufFrame(frame());
        assert!(write_event(Vec::new(), &event).is_err());
        let mut bytes = Vec::new();
        write_header(&mut bytes, &event).unwrap();
        assert!(read_event(bytes.as_slice()).is_err());

        let (mut writer, reader) = ipc::pair().unwrap();
        writer.write_all(&bytes).unwrap();
        assert!(read_socket_event(&reader).is_err());
    }

    #[test]
    fn adjacent_rgba_and_dmabuf_events_bind_descriptors_to_exact_header() {
        let (mut writer, reader) = ipc::pair().unwrap();
        let rgba = HostEvent::BrowserFrame(BrowserFrame {
            generation: 1,
            seq: 1,
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        });
        write_event(&mut writer, &rgba).unwrap();
        let frame = frame();
        let expected = frame.meta;
        let event = HostEvent::BrowserDmabufFrame(frame);
        let HostEvent::BrowserDmabufFrame(frame) = &event else {
            unreachable!()
        };
        let fds = frame.fds.as_ref().unwrap();
        let mut bytes = Vec::new();
        write_header(&mut bytes, &event).unwrap();
        writer
            .send_marker(bytes[0], [fds.plane.as_fd(), fds.ready.as_fd()])
            .unwrap();
        writer.write_all(&bytes[1..]).unwrap();
        write_event(&mut writer, &HostEvent::Retired).unwrap();
        assert!(
            matches!(read_socket_event(&reader).unwrap(), HostEvent::BrowserFrame(frame) if frame.rgba == [1,2,3,4])
        );
        assert!(
            matches!(read_socket_event(&reader).unwrap(), HostEvent::BrowserDmabufFrame(frame) if frame.meta == expected && frame.fds.is_some())
        );
        assert!(matches!(
            read_socket_event(&reader).unwrap(),
            HostEvent::Retired
        ));
    }

    #[test]
    fn rights_attached_to_control_event_or_payload_are_rejected() {
        let frame = frame();
        let fds = frame.fds.as_ref().unwrap();
        let mut bytes = Vec::new();
        write_header(&mut bytes, &HostEvent::Retired).unwrap();
        for position in [0, 1, 4] {
            let (mut writer, reader) = ipc::pair().unwrap();
            writer.write_all(&bytes[..position]).unwrap();
            writer
                .send_marker(bytes[position], [fds.plane.as_fd(), fds.ready.as_fd()])
                .unwrap();
            writer.write_all(&bytes[position + 1..]).unwrap();
            assert!(read_socket_event(&reader).is_err());
        }
    }

    #[test]
    fn explicit_caps_and_single_modifier_reply_are_current_and_bounded() {
        let offer = FrameTransportOffer {
            request: 1,
            mode: FrameTransport::Dmabuf(DmabufCaps {
                device_id: 3,
                modifiers: vec![0, 7],
            }),
        };
        let selected = FrameTransportOffer {
            request: 1,
            mode: FrameTransport::Dmabuf(DmabufCaps {
                device_id: 3,
                modifiers: vec![7],
            }),
        };
        assert!(offer.accepts_reply(&selected));
        assert!(!offer.accepts_reply(&offer));
        assert!(offer.accepts_reply(&FrameTransportOffer {
            request: 1,
            mode: FrameTransport::Rgba
        }));
        assert!(!offer.accepts_reply(&FrameTransportOffer {
            request: 2,
            ..selected.clone()
        }));
        assert!(!offer.accepts_reply(&FrameTransportOffer {
            request: 1,
            mode: FrameTransport::Dmabuf(DmabufCaps {
                device_id: 4,
                modifiers: vec![7],
            })
        }));
        let mut bytes = Vec::new();
        write_command(&mut bytes, &HostCommand::FrameTransport(offer.clone())).unwrap();
        assert!(
            matches!(read_command(bytes.as_slice()), Ok(HostCommand::FrameTransport(value)) if value==offer)
        );
        bytes.clear();
        write_event(
            &mut bytes,
            &HostEvent::FrameTransportReady(selected.clone()),
        )
        .unwrap();
        assert!(
            matches!(read_event(bytes.as_slice()), Ok(HostEvent::FrameTransportReady(value)) if value==selected)
        );
        assert!(write_event(Vec::new(), &HostEvent::FrameTransportReady(offer)).is_err());
    }

    #[test]
    fn abandon_is_typed_and_cannot_accept_zero_or_exhausted_identity() {
        let mut bytes = Vec::new();
        write_command(
            &mut bytes,
            &HostCommand::AbandonGpuFrame {
                generation: 1,
                seq: 2,
            },
        )
        .unwrap();
        assert!(matches!(
            read_command(bytes.as_slice()),
            Ok(HostCommand::AbandonGpuFrame {
                generation: 1,
                seq: 2
            })
        ));
        assert!(
            write_command(
                Vec::new(),
                &HostCommand::AbandonGpuFrame {
                    generation: 0,
                    seq: 2
                }
            )
            .is_err()
        );
        assert!(
            write_command(
                Vec::new(),
                &HostCommand::AbandonGpuFrame {
                    generation: 1,
                    seq: u64::MAX
                }
            )
            .is_err()
        );
        bytes.clear();
        write_event(&mut bytes, &HostEvent::FrameTransportLost { request: 7 }).unwrap();
        assert!(matches!(
            read_event(bytes.as_slice()),
            Ok(HostEvent::FrameTransportLost { request: 7 })
        ));
        assert!(write_event(Vec::new(), &HostEvent::FrameTransportLost { request: 0 }).is_err());
    }

    #[test]
    fn invalid_dimensions_epoch_device_stride_and_implicit_layout_fail() {
        let meta = frame().meta;
        assert!(meta.valid());
        for invalid in [
            DmabufMeta {
                generation: 0,
                ..meta
            },
            DmabufMeta {
                seq: u64::MAX,
                ..meta
            },
            DmabufMeta { width: 0, ..meta },
            DmabufMeta {
                width: 8192,
                height: 8192,
                stride: 32768,
                ..meta
            },
            DmabufMeta {
                device_id: 0,
                ..meta
            },
            DmabufMeta {
                stride: 255,
                ..meta
            },
            DmabufMeta {
                offset: u32::MAX,
                ..meta
            },
            DmabufMeta {
                modifier: (1u64 << 56) - 1,
                ..meta
            },
        ] {
            assert!(!invalid.valid());
        }
    }
}
