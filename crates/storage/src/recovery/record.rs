use super::invalid;
use crate::file_identity::Identity;
use radiance_platform::fs::{path_from_unix_bytes, unix_path_bytes};
use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAGIC_PARTS: &[u8] = b"RADIANCE\x04";
const MAGIC_V2: &[u8] = b"RADIANCE\x02";
const MAGIC: &[u8] = b"RADIANCE\x01";
const FIELD_LIMIT: usize = 65_536;
pub(super) const MAX_PARTS: usize = 64;
pub(super) const MANIFEST_LIMIT: usize = 5 * FIELD_LIMIT + 96 + MAX_PARTS * 136;

#[derive(Clone, Eq, PartialEq)]
pub(super) struct PartExtent {
    pub(super) end: u64,
    pub(super) committed: u64,
    pub(super) file: Option<(String, Identity)>,
}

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
    pub(super) remote_modified: Option<SystemTime>,
    pub(super) stage: Option<(PathBuf, Identity)>,
    pub(super) parts: Option<Vec<PartExtent>>,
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
                && !unix_path_bytes(path).contains(&0)
        };
        let partial_name = |path: &Path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .and_then(|name| name.strip_prefix(".radiance-")?.strip_suffix(".part"))
                .and_then(|name| name.split_once('-'))
                .is_some_and(|(pid, serial)| {
                    !pid.is_empty()
                        && pid.bytes().all(|b| b.is_ascii_digit())
                        && serial.len() == 16
                        && serial.bytes().all(|b| b.is_ascii_hexdigit())
                })
        };
        let tag = self.etag.as_bytes();
        let valid_etag = tag.len() >= 2
            && tag[0] == b'"'
            && tag[tag.len() - 1] == b'"'
            && tag[1..tag.len() - 1]
                .iter()
                .all(|b| matches!(b, 0x21 | 0x23..=0x7e));
        if !valid_path(&self.temporary)
            || !valid_path(&self.destination)
            || self.stage.as_ref().is_some_and(|(path, identity)| {
                !self.publishing
                    || !valid_path(path)
                    || !partial_name(path)
                    || path.parent() != self.destination.parent()
                    || *path == self.destination
                    || *path == self.temporary
                    || *identity == self.identity
            })
            || self.temporary == self.destination
            || !partial_name(&self.temporary)
            || self.url.is_empty()
            || self.url.bytes().any(|byte| byte.is_ascii_control())
            || !valid_etag
            || self.committed > self.total
            || (self.publishing && self.committed != self.total)
        {
            return Err(invalid("invalid recovery journal fields"));
        }
        if let Some(parts) = &self.parts {
            if parts.is_empty()
                || parts.len() > MAX_PARTS
                || (self.total == 0 && parts.len() != 1)
                || parts.last().unwrap().end != self.total
                || parts[0].file.as_ref().is_none_or(|(name, id)| {
                    self.temporary.file_name().and_then(OsStr::to_str) != Some(name.as_str())
                        || *id != self.identity
                })
            {
                return Err(invalid("invalid physical part plan"));
            }
            let mut start = 0;
            for (index, part) in parts.iter().enumerate() {
                if part.end < start
                    || (part.end == start && self.total != 0)
                    || part.committed > part.end - start
                    || (part.committed > 0 && part.file.is_none())
                {
                    return Err(invalid("invalid physical part extent"));
                }
                if let Some((name, identity)) = &part.file {
                    let name_path = Path::new(name);
                    let path = self.temporary.with_file_name(name);
                    let valid_name = if index == 0 {
                        partial_name(name_path)
                    } else {
                        let anchor = self
                            .temporary
                            .file_name()
                            .and_then(OsStr::to_str)
                            .unwrap_or_default();
                        let prefix = format!("{anchor}.s{index:02}-");
                        name.strip_prefix(&prefix)
                            .and_then(|rest| rest.split_once('-'))
                            .is_some_and(|(pid, nonce)| {
                                !pid.is_empty()
                                    && pid.bytes().all(|byte| byte.is_ascii_digit())
                                    && nonce.len() == 16
                                    && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
                            })
                    };
                    if name.len() > 96
                        || name_path.file_name().and_then(OsStr::to_str) != Some(name.as_str())
                        || !valid_name
                        || path == self.destination
                        || self
                            .stage
                            .as_ref()
                            .is_some_and(|(stage, id)| *stage == path || id == identity)
                        || parts[..index].iter().any(|other| {
                            other
                                .file
                                .as_ref()
                                .is_some_and(|(n, i)| n == name || i == identity)
                        })
                    {
                        return Err(invalid("invalid physical part identity"));
                    }
                }
                start = part.end;
            }
            if self.prefix() != self.committed || (self.publishing && self.durable() != self.total)
            {
                return Err(invalid("invalid physical part progress"));
            }
        }
        Ok(())
    }

    pub(super) fn prefix(&self) -> u64 {
        let Some(parts) = &self.parts else {
            return self.committed;
        };
        let mut prefix = 0;
        for part in parts {
            prefix += part.committed;
            if prefix != part.end {
                break;
            }
        }
        prefix
    }

    pub(super) fn durable(&self) -> u64 {
        self.parts.as_ref().map_or_else(
            || {
                if self.publishing {
                    self.committed
                } else {
                    self.committed.min(self.total.saturating_sub(1))
                }
            },
            |parts| parts.iter().map(|part| part.committed).sum(),
        )
    }

    pub(super) fn anchor_len(&self) -> u64 {
        self.parts
            .as_ref()
            .map_or(self.committed, |parts| parts[0].committed)
    }

    pub(super) fn overlaps(&self, path: &Path) -> bool {
        path == self.temporary
            || path == self.destination
            || self.stage.as_ref().is_some_and(|(stage, _)| stage == path)
            || self.parts.as_ref().is_some_and(|parts| {
                parts.iter().any(|part| {
                    part.file
                        .as_ref()
                        .is_some_and(|(name, _)| self.temporary.with_file_name(name) == path)
                })
            })
    }

    fn fields(&self) -> [&[u8]; 4] {
        [
            unix_path_bytes(&self.temporary),
            unix_path_bytes(&self.destination),
            self.url.as_bytes(),
            self.etag.as_bytes(),
        ]
    }

    pub(super) fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = if self.parts.is_some() {
            MAGIC_PARTS.to_vec()
        } else if self.stage.is_some()
            || self.remote_modified.is_some()
            || self.temporary.parent() != self.destination.parent()
        {
            MAGIC_V2.to_vec()
        } else {
            MAGIC.to_vec()
        };
        bytes.push(u8::from(self.publishing));
        let (device, inode) = self.identity.unix_parts();
        for value in [self.total, self.committed, device, inode] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for field in self.fields() {
            check_field_length(field.len())?;
            bytes.extend_from_slice(&(field.len() as u32).to_le_bytes());
            bytes.extend_from_slice(field);
        }
        if bytes.starts_with(MAGIC_V2) || bytes.starts_with(MAGIC_PARTS) {
            bytes.push(
                u8::from(self.stage.is_some()) | (u8::from(self.remote_modified.is_some()) << 1),
            );
        }
        if let Some((path, identity)) = &self.stage {
            let path = unix_path_bytes(path);
            check_field_length(path.len())?;
            bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
            bytes.extend_from_slice(path);
            let (device, inode) = identity.unix_parts();
            bytes.extend_from_slice(&device.to_le_bytes());
            bytes.extend_from_slice(&inode.to_le_bytes());
        }
        if let Some(modified) = self.remote_modified {
            let nanos = modified.duration_since(UNIX_EPOCH).map_or_else(
                |error| -(error.duration().as_nanos() as i128),
                |elapsed| elapsed.as_nanos() as i128,
            );
            bytes.extend_from_slice(&nanos.to_le_bytes());
        }
        if let Some(parts) = &self.parts {
            bytes.push(parts.len() as u8);
            for part in parts {
                bytes.extend_from_slice(&part.end.to_le_bytes());
                bytes.extend_from_slice(&part.committed.to_le_bytes());
                if let Some((name, identity)) = &part.file {
                    bytes.push(name.len() as u8);
                    bytes.extend_from_slice(name.as_bytes());
                    let (device, inode) = identity.unix_parts();
                    bytes.extend_from_slice(&device.to_le_bytes());
                    bytes.extend_from_slice(&inode.to_le_bytes());
                } else {
                    bytes.push(0);
                }
            }
        }
        Ok(bytes)
    }

    pub(super) fn decode(bytes: &[u8]) -> io::Result<Self> {
        let (mut bytes, v2, segmented) = if let Some(bytes) = bytes.strip_prefix(MAGIC) {
            (bytes, false, false)
        } else if let Some(bytes) = bytes.strip_prefix(MAGIC_V2) {
            (bytes, true, false)
        } else if let Some(bytes) = bytes.strip_prefix(MAGIC_PARTS) {
            (bytes, true, true)
        } else {
            return Err(invalid("unknown recovery journal format"));
        };
        let publishing = match take::<1>(&mut bytes)? {
            [0] => false,
            [1] => true,
            _ => return Err(invalid("invalid publication state")),
        };
        let total = u64::from_le_bytes(take(&mut bytes)?);
        let committed = u64::from_le_bytes(take(&mut bytes)?);
        let identity = Identity::from_unix_parts(
            u64::from_le_bytes(take(&mut bytes)?),
            u64::from_le_bytes(take(&mut bytes)?),
        );
        let temporary = path_from_unix_bytes(take_field(&mut bytes)?);
        let destination = path_from_unix_bytes(take_field(&mut bytes)?);
        let text = |field| String::from_utf8(field).map_err(|_| invalid("invalid journal text"));
        let url = text(take_field(&mut bytes)?)?;
        let etag = text(take_field(&mut bytes)?)?;
        let flags = if v2 { take::<1>(&mut bytes)?[0] } else { 0 };
        if flags & !3 != 0 {
            return Err(invalid("invalid journal flags"));
        }
        let stage = if flags & 1 != 0 {
            Some((
                path_from_unix_bytes(take_field(&mut bytes)?),
                Identity::from_unix_parts(
                    u64::from_le_bytes(take(&mut bytes)?),
                    u64::from_le_bytes(take(&mut bytes)?),
                ),
            ))
        } else {
            None
        };
        let remote_modified = if flags & 2 != 0 {
            let nanos = i128::from_le_bytes(take(&mut bytes)?);
            let magnitude = nanos.unsigned_abs();
            let seconds = u64::try_from(magnitude / 1_000_000_000)
                .map_err(|_| invalid("invalid journal timestamp"))?;
            let duration = Duration::new(seconds, (magnitude % 1_000_000_000) as u32);
            Some(
                if nanos < 0 {
                    UNIX_EPOCH.checked_sub(duration)
                } else {
                    UNIX_EPOCH.checked_add(duration)
                }
                .ok_or_else(|| invalid("invalid journal timestamp"))?,
            )
        } else {
            None
        };
        let parts = if segmented {
            let count = take::<1>(&mut bytes)?[0] as usize;
            if count == 0 || count > MAX_PARTS {
                return Err(invalid("invalid part count"));
            }
            let mut parts = Vec::with_capacity(count);
            for _ in 0..count {
                let end = u64::from_le_bytes(take(&mut bytes)?);
                let committed = u64::from_le_bytes(take(&mut bytes)?);
                let length = take::<1>(&mut bytes)?[0] as usize;
                let file = if length == 0 {
                    None
                } else {
                    let (name, rest) = bytes
                        .split_at_checked(length)
                        .ok_or_else(|| invalid("truncated physical part name"))?;
                    bytes = rest;
                    Some((
                        text(name.to_vec())?,
                        Identity::from_unix_parts(
                            u64::from_le_bytes(take(&mut bytes)?),
                            u64::from_le_bytes(take(&mut bytes)?),
                        ),
                    ))
                };
                parts.push(PartExtent {
                    end,
                    committed,
                    file,
                });
            }
            Some(parts)
        } else {
            None
        };
        if !bytes.is_empty() || (!v2 && temporary.parent() != destination.parent()) {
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
            remote_modified,
            stage,
            parts,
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
