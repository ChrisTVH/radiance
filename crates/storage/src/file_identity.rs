pub(super) use radiance_platform::fs::{FileIdentity as Identity, output_file_name as file_name};
use std::io;
use std::path::{Path, PathBuf};

pub(super) fn canonical_file_path(destination: &Path) -> io::Result<PathBuf> {
    let name = file_name(destination)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing filename"))?;
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = parent.canonicalize()?;
    Ok(directory.join(name))
}
