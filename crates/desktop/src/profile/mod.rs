pub(crate) mod browser_recovery;
pub(crate) mod formats;
pub(crate) mod history;
pub(crate) mod notification_sounds;
pub(crate) mod preferences;
pub(crate) mod proxy;
pub(crate) mod quota;
pub(crate) mod scheduled;
mod site;
pub(crate) use site::{rules as site_rules, secrets as site_secrets};
pub(crate) mod sources;

use radiance_platform::fs as native_fs;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::Path,
};

/// Read only a bounded regular record from the private profile. The initial
/// check avoids opening an accidental non-file; the opened inode must match.
fn read_regular(path: &Path, limit: u64) -> io::Result<String> {
    let valid = |metadata: &Metadata| {
        metadata.is_file() && native_fs::link_count(metadata) == 1 && metadata.len() <= limit
    };
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid profile record");
    let expected = fs::symlink_metadata(path)?;
    if !valid(&expected) {
        return Err(invalid());
    }
    let file = File::open(path)?;
    let actual = file.metadata()?;
    if !valid(&actual) || !native_fs::same_file(&expected, &actual) {
        return Err(invalid());
    }
    let mut data = String::new();
    file.take(limit + 1).read_to_string(&mut data)?;
    if data.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(data)
}
