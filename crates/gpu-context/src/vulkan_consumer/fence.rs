//! Kernel descriptor type and allocation extent; no CPU map or implicit fence export.
use super::{Error, Result};
use std::os::fd::OwnedFd;
pub(super) fn verify_dmabuf(fd: &OwnedFd) -> Result<u64> {
    // Linux UAPI DMA_BUF_MAGIC; other anonymous files and regular files cannot qualify.
    if rustix::fs::fstatfs(fd)?.f_type != 0x444d4142 {
        return Err(Error::Invalid("not a DMA-BUF filesystem descriptor"));
    }
    u64::try_from(rustix::fs::fstat(fd)?.st_size)
        .ok()
        .filter(|s| *s > 0)
        .ok_or(Error::Invalid("invalid DMA-BUF extent"))
}
