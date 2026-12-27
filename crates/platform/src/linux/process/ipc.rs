//! Private, inherited process I/O. No endpoint has a path or listening address.
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsFd, OwnedFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::FileTypeExt,
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

#[cfg(feature = "browser-client")]
mod rights;
#[cfg(feature = "browser-client")]
pub use rights::CleanReader;

/// One endpoint of a connected, anonymous Unix socket pair.
pub struct Endpoint(UnixStream);

pub fn pair() -> io::Result<(Endpoint, Endpoint)> {
    UnixStream::pair().map(|(a, b)| (Endpoint(a), Endpoint(b)))
}

impl Endpoint {
    #[cfg(feature = "browser-client")]
    pub fn receive_marker(&self) -> io::Result<(u8, Option<[OwnedFd; 2]>)> {
        rights::receive_marker(&self.0)
    }
    #[cfg(feature = "browser-client")]
    pub fn clean_reader(&self) -> CleanReader<'_> {
        CleanReader(self.0.as_fd())
    }
    #[cfg(feature = "browser-client")]
    pub fn send_marker(&self, marker: u8, fds: [std::os::fd::BorrowedFd<'_>; 2]) -> io::Result<()> {
        rights::send_marker(&self.0, marker, fds)
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }
    pub fn close_write(&self) -> io::Result<()> {
        self.0.shutdown(Shutdown::Write)
    }
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }
}

impl Read for Endpoint {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}
impl Write for Endpoint {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl Read for &Endpoint {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&self.0).read(buffer)
    }
}
impl Write for &Endpoint {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&self.0).write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&self.0).flush()
    }
}

/// Independent handles for the parent's reader, writer and half-close controller.
pub struct ParentChannel {
    pub control: Endpoint,
    pub reader: Endpoint,
    pub writer: Endpoint,
}

/// Connect the child's stdin and stdout to the same private endpoint. Preserve
/// the caller's executable, arguments, environment, stderr and child lifecycle.
pub fn spawn(mut command: Command) -> io::Result<(Child, ParentChannel)> {
    let (control, peer) = pair()?;
    let reader = control.try_clone()?;
    let writer = control.try_clone()?;
    let input: OwnedFd = peer.0.try_clone()?.into();
    let output: OwnedFd = peer.0.into();
    command
        .stdin(Stdio::from(input))
        .stdout(Stdio::from(output));
    let child = command.spawn()?;
    Ok((
        child,
        ParentChannel {
            control,
            reader,
            writer,
        },
    ))
}

/// Output inherited by a child. The standard output descriptor itself remains
/// valid for the lifetime of the process, so socket shutdown must be explicit.
pub struct InheritedOutput(Output);
enum Output {
    Socket(UnixStream),
    File(File),
}
impl InheritedOutput {
    pub fn open(write_timeout: Duration) -> io::Result<Self> {
        Self::from_file(
            io::stdout().as_fd().try_clone_to_owned()?.into(),
            write_timeout,
        )
    }
    fn from_file(file: File, timeout: Duration) -> io::Result<Self> {
        if file.metadata()?.file_type().is_socket() {
            let socket = UnixStream::from(OwnedFd::from(file));
            socket.set_write_timeout(Some(timeout))?;
            Ok(Self(Output::Socket(socket)))
        } else {
            // A standalone fixture may supply ordinary pipes instead of a socket.
            Ok(Self(Output::File(file)))
        }
    }
    #[cfg(feature = "browser-client")]
    pub fn supports_rights(&self) -> bool {
        matches!(self.0, Output::Socket(_))
    }
    #[cfg(feature = "browser-client")]
    pub fn send_marker(&self, marker: u8, fds: [std::os::fd::BorrowedFd<'_>; 2]) -> io::Result<()> {
        match &self.0 {
            Output::Socket(s) => rights::send_marker(s, marker, fds),
            Output::File(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    pub fn close_write(&self) -> io::Result<()> {
        match &self.0 {
            Output::Socket(s) => s.shutdown(Shutdown::Write),
            Output::File(_) => Ok(()),
        }
    }
}
impl Write for InheritedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            Output::Socket(s) => s.write(bytes),
            Output::File(f) => f.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            Output::Socket(s) => s.flush(),
            Output::File(f) => f.flush(),
        }
    }
}

/// Encode and reconstruct native Unix paths without assuming UTF-8.
pub fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_owned()
}
pub fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    OsString::from_vec(bytes).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn half_close_survives_a_live_inherited_descriptor() {
        let (mut parent, mut child) = pair().unwrap();
        parent
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let fd: OwnedFd = child.0.try_clone().unwrap().into();
        let mut inherited =
            InheritedOutput::from_file(File::from(fd), Duration::from_secs(2)).unwrap();
        inherited.write_all(b"retire").unwrap();
        inherited.close_write().unwrap();
        let mut buffer = Vec::new();
        parent.read_to_end(&mut buffer).unwrap();
        assert_eq!(buffer, b"retire");
        parent.write_all(b"ok").unwrap();
        let mut got = [0; 2];
        child.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ok");
    }
    #[test]
    fn spawned_command_receives_only_its_endpoint_as_standard_io() {
        let (mut child, mut channel) = spawn(Command::new("/bin/cat")).unwrap();
        channel
            .reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        channel.writer.write_all(b"private fixture").unwrap();
        channel.control.close_write().unwrap();
        let mut bytes = Vec::new();
        channel.reader.read_to_end(&mut bytes).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(bytes, b"private fixture");
    }
    #[cfg(feature = "browser-client")]
    #[test]
    fn inherited_socket_can_send_rights_but_plain_file_cannot() {
        let (parent, child) = pair().unwrap();
        let fd: OwnedFd = child.0.try_clone().unwrap().into();
        let inherited = InheritedOutput::from_file(File::from(fd), Duration::from_secs(1)).unwrap();
        let file = File::open("/dev/null").unwrap();
        assert!(inherited.supports_rights());
        inherited
            .send_marker(7, [file.as_fd(), file.as_fd()])
            .unwrap();
        assert!(matches!(parent.receive_marker().unwrap(), (7, Some(_))));
        let file_output =
            InheritedOutput::from_file(File::open("/dev/null").unwrap(), Duration::from_secs(1))
                .unwrap();
        assert!(!file_output.supports_rights());
        assert_eq!(
            file_output
                .send_marker(7, [file.as_fd(), file.as_fd()])
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn paths_preserve_non_utf8_bytes() {
        let bytes = b"/private/Radiance-\xff".to_vec();
        assert_eq!(path_bytes(&path_from_bytes(bytes.clone())), bytes);
    }
}
