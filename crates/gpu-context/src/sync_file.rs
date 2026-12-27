//! Fixed-size Linux sync-file status. A signaled fault is not success.
use rustix::{
    event::{PollFd, PollFlags, poll},
    ioctl::{self, Updater, opcode},
};
use std::{
    io,
    os::fd::BorrowedFd,
    time::{Duration, Instant},
};

const MAX_WAIT: Duration = Duration::from_secs(3);

/// Linux UAPI sync_file_info (linux/sync_file.h). num_fences=0 requests
/// just this header, never the pointed-to per-fence records.
#[repr(C)]
#[derive(Default)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}
const FILE_INFO: ioctl::Opcode = opcode::read_write::<SyncFileInfo>(b'>', 4);
const _: () = assert!(size_of::<SyncFileInfo>() == 56);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceStatus {
    Active,
    Signaled,
}

fn checked_status(info: &SyncFileInfo) -> io::Result<FenceStatus> {
    if info.num_fences == 0 || info.flags != 0 || info.pad != 0 || info.sync_fence_info != 0 {
        return Err(io::Error::other("invalid native sync file"));
    }
    match info.status {
        0 => Ok(FenceStatus::Active),
        1 => Ok(FenceStatus::Signaled),
        _ => Err(io::Error::other("GPU fence failed")),
    }
}

/// Query one actual kernel sync-file without waiting on the GPU. Reject
/// regular files, eventfd, pipes and signaled-error fences.
pub fn fence_status(fd: BorrowedFd<'_>) -> io::Result<FenceStatus> {
    // Linux ANON_INODE_FS_MAGIC. Names in /proc/self/fd are not used
    // as authentication; the exact sync-file ioctl identifies the kernel
    // object and returns its actual status without waiting.
    if rustix::fs::fstatfs(fd)?.f_type != 0x0904_1934 {
        return Err(io::Error::other("not an anonymous native sync file"));
    }
    let mut info = SyncFileInfo::default();
    // SAFETY: fixed Linux UAPI SYNC_IOC_FILE_INFO; valid borrowed sync-file
    // descriptor and initialized 56 byte C structure, no nested pointer or
    // arbitrary request/size, and zero num_fences requests only the header.
    unsafe { ioctl::ioctl(fd, Updater::<FILE_INFO, _>::new(&mut info))? };
    checked_status(&info)
}

/// Worker-only bounded wait for actual positive GPU completion. No GL calls,
/// no busy polling, no indefinite timeout. On any error, never return credit.
pub fn wait_fence(fd: BorrowedFd<'_>, timeout: Duration) -> io::Result<()> {
    if timeout > MAX_WAIT {
        return Err(io::Error::other("native fence wait exceeds budget"));
    }
    let deadline = Instant::now() + timeout;
    loop {
        if fence_status(fd)? == FenceStatus::Signaled {
            return Ok(());
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "native fence timeout",
            ));
        };
        let mut pfd = [PollFd::new(&fd, PollFlags::IN)];
        let timeout = rustix::event::Timespec::try_from(remaining).map_err(io::Error::other)?;
        match poll(&mut pfd, Some(&timeout)) {
            Ok(1) if pfd[0].revents() == PollFlags::IN => {
                // A ready sync-file can still report a negative fence status.
                return match fence_status(fd)? {
                    FenceStatus::Signaled => Ok(()),
                    FenceStatus::Active => Err(io::Error::other("premature native fence")),
                };
            }
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "native fence timeout",
                ));
            }
            Err(rustix::io::Errno::INTR) => continue,
            _ => return Err(io::Error::other("native fence poll failed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, os::fd::AsFd};
    #[test]
    fn a_non_fence_never_counts_as_gpu_completion() {
        let file = File::open("/dev/null").unwrap();
        assert!(fence_status(file.as_fd()).is_err());
        assert!(wait_fence(file.as_fd(), Duration::ZERO).is_err());
    }
    #[test]
    fn only_positive_kernel_header_status_completes() {
        let mut info = SyncFileInfo {
            num_fences: 1,
            ..Default::default()
        };
        assert_eq!(checked_status(&info).unwrap(), FenceStatus::Active);
        info.status = 1;
        assert_eq!(checked_status(&info).unwrap(), FenceStatus::Signaled);
        info.status = -5;
        assert!(checked_status(&info).is_err());
        info.status = 1;
        info.num_fences = 0;
        assert!(checked_status(&info).is_err());
    }
}
