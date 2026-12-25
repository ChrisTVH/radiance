//! Bounded versioned framing; RGBA bytes are never embedded in JSON.
use super::types::{BrowserFrame, HostCommand, HostEvent};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

const GREETING: &[u8; 13] = b"RadianceGUI\0\x0e";
const CONTROL_LIMIT: usize = 2 * 1024 * 1024;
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

pub fn read_command(mut reader: impl Read) -> io::Result<HostCommand> {
    read_header(&mut reader)
}
pub fn write_command(mut writer: impl Write, command: &HostCommand) -> io::Result<()> {
    write_header(&mut writer, command)?;
    writer.flush()
}

pub fn read_event(mut reader: impl Read) -> io::Result<HostEvent> {
    let mut event: HostEvent = read_header(&mut reader)?;
    if let HostEvent::DirectDownloadIntent(intent) = &event
        && !intent.valid()
    {
        return Err(invalid());
    }
    if let HostEvent::BrowserFrame(frame) = &mut event {
        frame.rgba.resize(frame_length(frame)?, 0);
        reader.read_exact(&mut frame.rgba)?;
    }
    Ok(event)
}

pub fn write_event(mut writer: impl Write, event: &HostEvent) -> io::Result<()> {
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
