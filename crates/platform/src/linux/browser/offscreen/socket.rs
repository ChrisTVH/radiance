//! Only the embedding process or its descendants may connect, even if a
//! different application of the same user discovers the socket path.
use smithay::reexports::wayland_server::ListeningSocket;
use std::{
    fs, io,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::Path,
};
pub(super) fn bind(path: &Path) -> io::Result<ListeningSocket> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a new socket in a private display directory",
        )
    };
    if !path.is_absolute() || path.file_name() != Some("wayland".as_ref()) {
        return Err(invalid());
    }
    let meta = fs::symlink_metadata(path.parent().ok_or_else(invalid)?)?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(invalid());
    }
    for candidate in [path.to_owned(), path.with_extension("lock")] {
        match fs::symlink_metadata(candidate) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) => return Err(e),
        }
    }
    ListeningSocket::bind_absolute(path.to_owned()).map_err(io::Error::other)
}

fn parent_pid(stat: &[u8]) -> Option<u32> {
    let fields = stat.get(stat.iter().rposition(|b| *b == b')')? + 1..)?;
    let parent = fields
        .split(|b| b.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .nth(1)?;
    std::str::from_utf8(parent).ok()?.parse().ok()
}
pub(super) fn private_peer(stream: &UnixStream) -> bool {
    let Ok(peer) = rustix::net::sockopt::socket_peercred(stream) else {
        return false;
    };
    if peer.uid != rustix::process::geteuid() {
        return false;
    }
    let own = std::process::id();
    let mut pid = peer.pid.as_raw_nonzero().get() as u32;
    for _ in 0..32 {
        if pid == own {
            return true;
        }
        if pid <= 1 {
            return false;
        }
        let Some(parent) = fs::read(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| parent_pid(&s))
        else {
            return false;
        };
        if parent == pid {
            return false;
        }
        pid = parent;
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parent_ignores_parentheses_and_non_utf8_in_comm() {
        assert_eq!(parent_pid(b"123 (a ) \xff) S 456 7"), Some(456));
    }
    #[test]
    fn same_process_socket_is_private() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert!(private_peer(&a));
    }
    #[test]
    fn refuses_to_replace_a_file_or_bind_in_public_directory() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("wayland");
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&path, b"preserve").unwrap();
        assert!(bind(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"preserve");
        fs::remove_file(&path).unwrap();
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bind(&path).is_err());
    }
}
