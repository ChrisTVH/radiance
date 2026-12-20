use super::invalid;
use crate::file_identity::Identity;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

const MAGIC: &[u8] = b"RADIANCE\x01";
const FIELD_LIMIT: usize = 65_536;
pub(super) const MANIFEST_LIMIT: usize = 4 * FIELD_LIMIT + 64;

#[derive(Clone, Eq, PartialEq)]
pub(super) struct Record {
    pub(super) temporary: PathBuf,
    pub(super) destination: PathBuf,
    pub(super) url: String,
    pub(super) etag: String,
    pub(super) total: u64,
    pub(super) committed: u64,
    pub(super) identity: Identity,
    pub(super) publishing: bool,
}

impl Record {
    pub(super) fn validate(&self) -> io::Result<()> {
        for field in self.fields() {
            check_field_length(field.len())?;
        }
        let valid_path = |path: &Path| {
            path.is_absolute()
                && path.file_name().is_some()
                && !path.components().any(|c| matches!(c, Component::ParentDir))
                && !path.as_os_str().as_bytes().contains(&0)
        };
        let partial_name = self
            .temporary
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix(".radiance-")?.strip_suffix(".part"))
            .and_then(|name| name.split_once('-'))
            .is_some_and(|(pid, serial)| {
                !pid.is_empty()
                    && pid.bytes().all(|b| b.is_ascii_digit())
                    && serial.len() == 16
                    && serial.bytes().all(|b| b.is_ascii_hexdigit())
            });
        let tag = self.etag.as_bytes();
        let valid_etag = tag.len() >= 2
            && tag[0] == b'"'
            && tag[tag.len() - 1] == b'"'
            && tag[1..tag.len() - 1]
                .iter()
                .all(|b| matches!(b, 0x21 | 0x23..=0x7e));
        if !valid_path(&self.temporary)
            || !valid_path(&self.destination)
            || self.temporary.parent() != self.destination.parent()
            || self.temporary == self.destination
            || !partial_name
            || self.url.is_empty()
            || self.url.bytes().any(|byte| byte.is_ascii_control())
            || !valid_etag
            || self.committed > self.total
            || (self.publishing && self.committed != self.total)
        {
            return Err(invalid("invalid recovery journal fields"));
        }
        Ok(())
    }

    fn fields(&self) -> [&[u8]; 4] {
        [
            self.temporary.as_os_str().as_bytes(),
            self.destination.as_os_str().as_bytes(),
            self.url.as_bytes(),
            self.etag.as_bytes(),
        ]
    }

    pub(super) fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = MAGIC.to_vec();
        bytes.push(u8::from(self.publishing));
        for value in [
            self.total,
            self.committed,
            self.identity.device,
            self.identity.inode,
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for field in self.fields() {
            check_field_length(field.len())?;
            bytes.extend_from_slice(&(field.len() as u32).to_le_bytes());
            bytes.extend_from_slice(field);
        }
        Ok(bytes)
    }

    pub(super) fn decode(bytes: &[u8]) -> io::Result<Self> {
        let mut bytes = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| invalid("unknown recovery journal format"))?;
        let publishing = match take::<1>(&mut bytes)? {
            [0] => false,
            [1] => true,
            _ => return Err(invalid("invalid publication state")),
        };
        let total = u64::from_le_bytes(take(&mut bytes)?);
        let committed = u64::from_le_bytes(take(&mut bytes)?);
        let identity = Identity {
            device: u64::from_le_bytes(take(&mut bytes)?),
            inode: u64::from_le_bytes(take(&mut bytes)?),
        };
        let temporary = PathBuf::from(OsString::from_vec(take_field(&mut bytes)?));
        let destination = PathBuf::from(OsString::from_vec(take_field(&mut bytes)?));
        let text = |field| String::from_utf8(field).map_err(|_| invalid("invalid journal text"));
        let url = text(take_field(&mut bytes)?)?;
        let etag = text(take_field(&mut bytes)?)?;
        if !bytes.is_empty() {
            return Err(invalid("unexpected trailing journal bytes"));
        }
        let record = Self {
            temporary,
            destination,
            url,
            etag,
            total,
            committed,
            identity,
            publishing,
        };
        record.validate()?;
        Ok(record)
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> io::Result<[u8; N]> {
    let (value, rest) = bytes
        .split_at_checked(N)
        .ok_or_else(|| invalid("truncated journal"))?;
    *bytes = rest;
    value
        .try_into()
        .map_err(|_| invalid("truncated journal field"))
}

fn check_field_length(length: usize) -> io::Result<()> {
    if length > FIELD_LIMIT {
        return Err(invalid("recovery field is too large"));
    }
    Ok(())
}

fn take_field(bytes: &mut &[u8]) -> io::Result<Vec<u8>> {
    let length = u32::from_le_bytes(take(bytes)?) as usize;
    check_field_length(length)?;
    let (value, rest) = bytes
        .split_at_checked(length)
        .ok_or_else(|| invalid("truncated journal field"))?;
    *bytes = rest;
    Ok(value.to_vec())
}
