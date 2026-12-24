//! Versioned encrypted checkpoint envelope with a read-only discovery hint.
use super::{
    invalid, journal,
    record::{MANIFEST_LIMIT, Record},
};
#[cfg(feature = "protected-journals")]
use radiance_platform::browser_storage::RecordCipher;
use radiance_platform::fs::{path_from_unix_bytes, unix_path_bytes};
use std::{
    fs::File,
    io,
    path::{Component, Path, PathBuf},
};

const MAGIC: &[u8; 9] = b"RADIANCE\x03";
const HINT_LIMIT: usize = 65_536 + 24;
const SEALED_LIMIT: usize = MANIFEST_LIMIT + 52;
pub(super) const ENVELOPE_LIMIT: usize = MAGIC.len() + 4 + HINT_LIMIT + SEALED_LIMIT;

// A retired marker remains an anti-downgrade guard, but represents deliberate
// authenticated removal of a checkpoint rather than a missing live record.
// The public prefix is only a discovery hint. The sentinel must authenticate
// with the same path-bound record cipher before an absent journal is trusted.
pub(super) const RETIREMENT_MAGIC: &[u8; 8] = b"RADRET01";
const RETIREMENT_SENTINEL: &[u8] = b"radiance.download-checkpoint.retired.v1";
pub(super) const RETIREMENT_LIMIT: usize = RETIREMENT_MAGIC.len() + 52 + RETIREMENT_SENTINEL.len();

pub(super) fn retired_ciphertext(bytes: &[u8]) -> io::Result<&[u8]> {
    if bytes.len() != RETIREMENT_LIMIT {
        return Err(invalid("invalid retired checkpoint marker"));
    }
    let ciphertext = bytes
        .strip_prefix(RETIREMENT_MAGIC)
        .ok_or_else(|| invalid("invalid retired checkpoint marker"))?;
    if !ciphertext.starts_with(b"RADBENC1") {
        return Err(invalid("invalid retired checkpoint marker"));
    }
    Ok(ciphertext)
}

/// Discovery-only information. These values are not authenticated until the
/// full checkpoint is opened; never use them to authorize filesystem or network
/// operations. Publication intent does not imply successful publication.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryHint {
    pub destination: PathBuf,
    pub received: u64,
    pub total: u64,
    pub publishing: bool,
}

impl RecoveryHint {
    fn from_record(record: &Record) -> Self {
        Self {
            destination: record.destination.clone(),
            received: if record.publishing {
                record.committed
            } else {
                record.committed.min(record.total.saturating_sub(1))
            },
            total: record.total,
            publishing: record.publishing,
        }
    }

    #[cfg(feature = "protected-journals")]
    fn encode(&self) -> io::Result<Vec<u8>> {
        let path = unix_path_bytes(&self.destination);
        if path.is_empty() || path.len() > 65_536 {
            return Err(invalid("invalid checkpoint discovery path"));
        }
        let mut bytes = Vec::with_capacity(17 + path.len());
        bytes.extend_from_slice(&self.received.to_le_bytes());
        bytes.extend_from_slice(&self.total.to_le_bytes());
        bytes.push(u8::from(self.publishing));
        bytes.extend_from_slice(path);
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        if !(18..=HINT_LIMIT).contains(&bytes.len()) {
            return Err(invalid("invalid checkpoint discovery fields"));
        }
        let received = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let total = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let publishing = match bytes[16] {
            0 => false,
            1 => true,
            _ => return Err(invalid("invalid checkpoint discovery fields")),
        };
        let destination = path_from_unix_bytes(bytes[17..].to_vec());
        if received > total
            || (publishing && received != total)
            || !destination.is_absolute()
            || destination.file_name().is_none()
            || destination
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            || bytes[17..].contains(&0)
            || bytes.len() - 17 > 65_536
        {
            return Err(invalid("invalid checkpoint discovery fields"));
        }
        Ok(Self {
            destination,
            received,
            total,
            publishing,
        })
    }
}

fn split(bytes: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let bytes = bytes
        .strip_prefix(MAGIC)
        .ok_or_else(|| invalid("invalid protected checkpoint"))?;
    let (size, tail) = bytes
        .split_at_checked(4)
        .ok_or_else(|| invalid("invalid protected checkpoint"))?;
    let size = u32::from_le_bytes(size.try_into().unwrap()) as usize;
    let (hint, sealed) = tail
        .split_at_checked(size)
        .ok_or_else(|| invalid("invalid protected checkpoint"))?;
    if hint.len() > HINT_LIMIT || sealed.len() < 52 || sealed.len() > SEALED_LIMIT {
        return Err(invalid("invalid protected checkpoint"));
    }
    Ok((hint, sealed))
}

#[cfg(feature = "protected-journals")]
fn authenticate(hint: &[u8], plaintext: &[u8]) -> io::Result<Record> {
    let record = Record::decode(plaintext)?;
    if RecoveryHint::from_record(&record).encode()? != hint {
        return Err(invalid(
            "protected checkpoint metadata failed authentication",
        ));
    }
    Ok(record)
}

#[cfg(feature = "protected-journals")]
fn purpose(path: &Path) -> String {
    use std::fmt::Write as _;
    // Bind the ciphertext to this journal's canonical location. No pathname
    // appears in the encrypted record's keyring attributes.
    let mut purpose = String::from("radiance.download-checkpoint.v3:");
    for byte in unix_path_bytes(path) {
        let _ = write!(purpose, "{byte:02x}");
    }
    purpose
}

#[cfg(feature = "protected-journals")]
fn wallet_error(error: io::Error) -> io::Error {
    // A missing credential is not a missing checkpoint.
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::new(io::ErrorKind::PermissionDenied, error)
    } else {
        error
    }
}

pub(super) enum Protection {
    Plain,
    #[cfg(feature = "protected-journals")]
    Sealed(RecordCipher),
}

impl Protection {
    pub(super) fn create(path: &Path) -> io::Result<Self> {
        #[cfg(feature = "protected-journals")]
        {
            RecordCipher::create(purpose(path))
                .map(Self::Sealed)
                .map_err(wallet_error)
        }
        #[cfg(not(feature = "protected-journals"))]
        {
            let _ = path;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "protected checkpoints unavailable",
            ))
        }
    }

    /// Prepare the authenticated retirement proof before removing any data.
    /// The existing cipher is reused; no wallet request or new key is needed.
    pub(super) fn retirement_marker(&self) -> io::Result<Option<Vec<u8>>> {
        match self {
            Self::Plain => Ok(None),
            #[cfg(feature = "protected-journals")]
            Self::Sealed(cipher) => {
                let ciphertext = cipher.encrypt(RETIREMENT_SENTINEL)?;
                let mut marker = RETIREMENT_MAGIC.to_vec();
                marker.extend_from_slice(&ciphertext);
                retired_ciphertext(&marker)?;
                Ok(Some(marker))
            }
        }
    }

    pub(super) fn is_protected(&self) -> bool {
        match self {
            Self::Plain => false,
            #[cfg(feature = "protected-journals")]
            Self::Sealed(_) => true,
        }
    }

    pub(super) fn load(path: &Path, file: &File, allow_legacy: bool) -> io::Result<(Record, Self)> {
        let marker = journal::protected_marker(path)?;
        let bytes = journal::read_bytes(file)?;
        if bytes.starts_with(MAGIC) {
            let (hint, sealed) = split(&bytes)?;
            #[cfg(feature = "protected-journals")]
            {
                let (cipher, plaintext) =
                    RecordCipher::open(purpose(path), sealed).map_err(wallet_error)?;
                return Ok((authenticate(hint, &plaintext)?, Self::Sealed(cipher)));
            }
            #[cfg(not(feature = "protected-journals"))]
            {
                let _ = (hint, sealed);
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "protected checkpoints unavailable",
                ));
            }
        }
        if marker {
            return Err(invalid("protected checkpoint has an unencrypted record"));
        }
        if !allow_legacy && journal::legacy_browser_marker(path)? {
            return Err(invalid(
                "browser checkpoint requires explicit protected migration",
            ));
        }
        Ok((Record::decode(&bytes)?, Self::Plain))
    }

    pub(super) fn load_plain(path: &Path, file: &File) -> io::Result<(Record, Self)> {
        let bytes = journal::read_bytes(file)?;
        if bytes.starts_with(MAGIC)
            || journal::protected_marker(path)?
            || journal::legacy_browser_marker(path)?
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "checkpoint requires protected recovery",
            ));
        }
        Ok((Record::decode(&bytes)?, Self::Plain))
    }

    pub(super) fn read_current(&self, path: &Path) -> io::Result<Record> {
        let bytes = journal::read_bytes(&journal::open_regular(path, false)?)?;
        match self {
            Self::Plain
                if !journal::protected_marker(path)? && !journal::legacy_browser_marker(path)? =>
            {
                Record::decode(&bytes)
            }
            Self::Plain => Err(invalid("checkpoint protection changed")),
            #[cfg(feature = "protected-journals")]
            Self::Sealed(cipher) => {
                let (hint, sealed) = split(&bytes)?;
                authenticate(hint, &cipher.decrypt(sealed)?)
            }
        }
    }

    pub(super) fn write(&self, path: &Path, record: &Record, replace: bool) -> io::Result<()> {
        match self {
            Self::Plain
                if !journal::protected_marker(path)? && !journal::legacy_browser_marker(path)? =>
            {
                journal::write_private(path, &record.encode()?, replace)
            }
            Self::Plain => Err(invalid("checkpoint requires encryption")),
            #[cfg(feature = "protected-journals")]
            Self::Sealed(cipher) => {
                let hint = RecoveryHint::from_record(record).encode()?;
                let sealed = cipher.encrypt(&record.encode()?)?;
                let mut bytes = Vec::with_capacity(MAGIC.len() + 4 + hint.len() + sealed.len());
                bytes.extend_from_slice(MAGIC);
                bytes.extend_from_slice(&(hint.len() as u32).to_le_bytes());
                bytes.extend_from_slice(&hint);
                bytes.extend_from_slice(&sealed);
                journal::write_private(path, &bytes, replace)
            }
        }
    }
}

/// Read a public hint without accessing the keyring or modifying a checkpoint.
/// If legacy protection was explicitly identified by the caller, inspect its
/// old plain record for discovery only; persisted protection forbids downgrade.
pub fn inspect_protected_checkpoint(path: &Path, legacy: bool) -> io::Result<Option<RecoveryHint>> {
    let path = journal::journal_path(path)?;
    let bytes = journal::read_bytes(&journal::open_regular(&path, false)?)?;
    if bytes.starts_with(MAGIC) {
        let (hint, _) = split(&bytes)?;
        return Ok(Some(RecoveryHint::decode(hint)?));
    }
    if journal::protected_marker(&path)? {
        return Err(invalid("protected checkpoint has an unencrypted record"));
    }
    if legacy || journal::legacy_browser_marker(&path)? {
        return Ok(Some(RecoveryHint::from_record(&Record::decode(&bytes)?)));
    }
    Ok(None)
}

/// Recognize persisted protection even if the record is malformed or missing.
pub fn checkpoint_is_protected(path: &Path) -> io::Result<bool> {
    let path = journal::journal_path(path)?;
    if journal::protected_marker(&path)? || journal::legacy_browser_marker(&path)? {
        return Ok(true);
    }
    let mut file = match journal::open_regular(&path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    use std::io::Read;
    let mut header = [0; MAGIC.len()];
    match file.read_exact(&mut header) {
        Ok(()) => Ok(&header == MAGIC),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

/// Authenticate the absence of a formerly protected record. An active or
/// malformed marker, unauthenticated retirement proof, or a reappearing
/// journal cannot authorize an unverified file-operation fallback.
pub(super) fn check_absent_checkpoint(path: &Path) -> io::Result<()> {
    match journal::marker_state(path)? {
        journal::MarkerState::Absent => Ok(()),
        journal::MarkerState::Active(_) => Err(invalid("protected checkpoint is missing")),
        journal::MarkerState::Retired {
            identity,
            ciphertext,
        } => {
            #[cfg(feature = "protected-journals")]
            {
                let (_, plaintext) =
                    RecordCipher::open(purpose(path), &ciphertext).map_err(wallet_error)?;
                if plaintext.as_slice() != RETIREMENT_SENTINEL {
                    return Err(invalid("retired checkpoint marker failed authentication"));
                }
                if !matches!(
                    journal::marker_state(path)?,
                    journal::MarkerState::Retired { identity: current_id, ciphertext: current }
                        if current_id == identity && current == ciphertext
                ) || !matches!(
                    std::fs::symlink_metadata(path),
                    Err(error) if error.kind() == io::ErrorKind::NotFound
                ) {
                    return Err(invalid("retired checkpoint changed while authenticating"));
                }
                Ok(())
            }
            #[cfg(not(feature = "protected-journals"))]
            {
                let _ = (identity, ciphertext);
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "protected checkpoints unavailable",
                ))
            }
        }
    }
}

/// An active journal marker always requires authentication. A structurally
/// retired marker with no journal is discovery-only; callers must still
/// authenticate its retirement proof before any fallback operation.
pub fn checkpoint_requires_authentication(path: &Path) -> io::Result<bool> {
    let path = journal::journal_path(path)?;
    if matches!(
        journal::marker_state(&path)?,
        journal::MarkerState::Active(_)
    ) {
        return Ok(true);
    }
    match journal::open_regular(&path, false) {
        Ok(_) => checkpoint_is_protected(&path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}
