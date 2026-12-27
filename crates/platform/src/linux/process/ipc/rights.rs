//! Bounded SCM_RIGHTS framing on the existing private Unix stream.
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use std::{
    io::{self, IoSlice, IoSliceMut, Read},
    mem::MaybeUninit,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
};

const RIGHTS: usize = 2;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid browser descriptor packet",
    )
}

pub(super) fn send_marker(
    socket: impl AsFd,
    marker: u8,
    fds: [BorrowedFd<'_>; RIGHTS],
) -> io::Result<()> {
    let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(RIGHTS))];
    let mut control = SendAncillaryBuffer::new(&mut storage);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(invalid());
    }
    loop {
        // One byte makes descriptor transfer atomic with the header marker.
        // Never retry a successful short transfer carrying SCM_RIGHTS.
        match sendmsg(
            &socket,
            &[IoSlice::new(&[marker])],
            &mut control,
            SendFlags::NOSIGNAL,
        ) {
            Ok(1) => return Ok(()),
            Ok(_) => return Err(io::ErrorKind::WriteZero.into()),
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn receive(
    socket: BorrowedFd<'_>,
    bytes: &mut [u8],
    allow_rights: bool,
) -> io::Result<(usize, Vec<OwnedFd>)> {
    if bytes.is_empty() {
        return Ok((0, Vec::new()));
    }
    let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(RIGHTS))];
    let mut control = RecvAncillaryBuffer::new(&mut storage);
    let result = loop {
        match recvmsg(
            socket,
            &mut [IoSliceMut::new(bytes)],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        ) {
            Ok(result) => break result,
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    };
    let mut fds = Vec::new();
    // Drain every descriptor into an owned handle, including on a malformed
    // or truncated packet. Linux closes truncated descriptors not delivered
    // in this buffer. All owned handles are dropped on every error path.
    let mut bad = result
        .flags
        .intersects(ReturnFlags::CTRUNC | ReturnFlags::TRUNC);
    let mut seen_rights = false;
    for msg in control.drain() {
        match msg {
            RecvAncillaryMessage::ScmRights(rights) => {
                bad |= !allow_rights || seen_rights;
                seen_rights = true;
                for fd in rights {
                    if fds.len() == RIGHTS {
                        bad = true;
                    } else {
                        fds.push(fd);
                    }
                }
            }
            _ => bad = true,
        }
    }
    if bad || (seen_rights && fds.len() != RIGHTS) || (result.bytes == 0 && seen_rights) {
        return Err(invalid());
    }
    Ok((result.bytes, fds))
}

pub(super) fn receive_marker(socket: impl AsFd) -> io::Result<(u8, Option<[OwnedFd; RIGHTS]>)> {
    let mut marker = [0];
    let (count, fds) = receive(socket.as_fd(), &mut marker, true)?;
    if count != 1 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let fds = if fds.is_empty() {
        None
    } else {
        Some(fds.try_into().map_err(|_| invalid())?)
    };
    Ok((marker[0], fds))
}

/// Read only normal bytes. Do not use BufReader or an ordinary read on the
/// event stream: doing so could discard ancillary data at a packet boundary.
pub struct CleanReader<'a>(pub(super) BorrowedFd<'a>);

impl Read for CleanReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        receive(self.0, bytes, false).map(|(count, _)| count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, io::Write, os::unix::net::UnixStream};

    fn unexpected(socket: &UnixStream, count: usize, marker: u8) {
        let file = File::open("/dev/null").unwrap();
        let fds = vec![file.as_fd(); count];
        let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(32))];
        let mut control = SendAncillaryBuffer::new(&mut storage);
        assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
        assert_eq!(
            sendmsg(
                socket,
                &[IoSlice::new(&[marker])],
                &mut control,
                SendFlags::NOSIGNAL
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn adjacent_plain_and_descriptor_frames_are_not_confused() {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let (mut first, source) = UnixStream::pair().unwrap();
        let (mut second, fence) = UnixStream::pair().unwrap();
        writer.write_all(b"abcd").unwrap();
        send_marker(&writer, b'e', [source.as_fd(), fence.as_fd()]).unwrap();
        writer.write_all(b"fghijk").unwrap();
        let (plain, fds) = receive_marker(&reader).unwrap();
        assert_eq!(plain, b'a');
        assert!(fds.is_none());
        let mut rest = [0; 3];
        CleanReader(reader.as_fd()).read_exact(&mut rest).unwrap();
        assert_eq!(&rest, b"bcd");
        let (marker, fds) = receive_marker(&reader).unwrap();
        let [plane, ready] = fds.unwrap();
        assert_eq!(marker, b'e');
        for fd in [&plane, &ready] {
            assert!(
                rustix::io::fcntl_getfd(fd)
                    .unwrap()
                    .contains(rustix::io::FdFlags::CLOEXEC)
            );
        }
        first.write_all(b"x").unwrap();
        second.write_all(b"y").unwrap();
        let mut got = [0; 1];
        UnixStream::from(plane).read_exact(&mut got).unwrap();
        assert_eq!(got, *b"x");
        UnixStream::from(ready).read_exact(&mut got).unwrap();
        assert_eq!(got, *b"y");
        let mut rest = [0; 6];
        CleanReader(reader.as_fd()).read_exact(&mut rest).unwrap();
        assert_eq!(&rest, b"fghijk");
    }

    #[test]
    fn malformed_count_truncation_and_unexpected_position_are_rejected() {
        for count in [1, 3, 32] {
            let (writer, reader) = UnixStream::pair().unwrap();
            unexpected(&writer, count, b'a');
            assert_eq!(
                receive_marker(&reader).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        let (writer, reader) = UnixStream::pair().unwrap();
        unexpected(&writer, 2, b'a');
        assert_eq!(
            CleanReader(reader.as_fd())
                .read(&mut [0])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn unexpected_credentials_are_rejected() {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        rustix::net::sockopt::set_socket_passcred(&reader, true).unwrap();
        writer.write_all(b"a").unwrap();
        assert_eq!(
            receive_marker(&reader).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn rejected_and_truncated_rights_do_not_keep_sent_socket_alive() {
        for count in [1, 3, 32] {
            let (writer, reader) = UnixStream::pair().unwrap();
            let (source, mut witness) = UnixStream::pair().unwrap();
            witness
                .set_read_timeout(Some(std::time::Duration::from_secs(1)))
                .unwrap();
            {
                let fds = vec![source.as_fd(); count];
                let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(32))];
                let mut control = SendAncillaryBuffer::new(&mut space);
                assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
                assert_eq!(
                    sendmsg(
                        &writer,
                        &[IoSlice::new(b"x")],
                        &mut control,
                        SendFlags::NOSIGNAL
                    )
                    .unwrap(),
                    1
                );
            }
            drop(source);
            assert!(receive_marker(&reader).is_err());
            // The peer sees EOF only if all duplicated socket descriptors
            // from the rejected transfer were closed, including truncated ones.
            assert_eq!(witness.read(&mut [0]).unwrap(), 0);
        }
    }

    #[test]
    fn eof_does_not_create_a_marker_or_descriptor() {
        let (writer, reader) = UnixStream::pair().unwrap();
        drop(writer);
        assert_eq!(
            receive_marker(&reader).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
