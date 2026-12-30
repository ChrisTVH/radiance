//! Authenticated, versioned records for application-owned browser metadata.
use super::keys::{self, Key, KeyId};
use crate::fs as native_fs;
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"RADBENC1";
const ID_END: usize = MAGIC.len() + 16;
const HEADER: usize = ID_END + 12;
const TAG: usize = 16;
pub const OVERHEAD: u64 = (HEADER + TAG) as u64;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Browser encrypted record is invalid or failed authentication",
    )
}
fn cipher(key: &Key) -> io::Result<LessSafeKey> {
    UnboundKey::new(&aead::AES_256_GCM, key.as_slice())
        .map(LessSafeKey::new)
        .map_err(|_| invalid())
}
fn identity(record: &[u8]) -> io::Result<KeyId> {
    if record.len() < HEADER + TAG || &record[..MAGIC.len()] != MAGIC {
        return Err(invalid());
    }
    record[MAGIC.len()..ID_END]
        .try_into()
        .map_err(|_| invalid())
}
fn aad(header: &[u8], purpose: &str) -> Vec<u8> {
    let mut out = header.to_vec();
    out.extend_from_slice(purpose.as_bytes());
    out
}
fn encrypt(id: KeyId, key: &Key, purpose: &str, plaintext: &[u8]) -> io::Result<Vec<u8>> {
    let nonce = keys::random::<12>()?;
    let mut result = Vec::with_capacity(HEADER + plaintext.len() + TAG);
    result.extend_from_slice(MAGIC);
    result.extend_from_slice(&id);
    result.extend_from_slice(&nonce);
    let mut data = Zeroizing::new(plaintext.to_vec());
    cipher(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(&result, purpose)),
            &mut *data,
        )
        .map_err(|_| invalid())?;
    result.extend_from_slice(&data);
    Ok(result)
}
fn decrypt(key: &Key, purpose: &str, record: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    identity(record)?;
    let nonce = record[ID_END..HEADER].try_into().map_err(|_| invalid())?;
    let mut data = Zeroizing::new(record[HEADER..].to_vec());
    let len = cipher(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(&record[..HEADER], purpose)),
            &mut data,
        )
        .map_err(|_| invalid())?
        .len();
    data.truncate(len);
    Ok(data)
}

pub fn open_record(purpose: &str, record: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    let id = identity(record)?;
    decrypt(&keys::lookup(id)?, purpose, record)
}

/// A credential held only for the lifetime of an exclusively owned record
/// writer. Reuse it for repeated checkpoints without querying Secret Service
/// for every update. The underlying key is zeroized when this value is dropped.
pub struct RecordCipher {
    id: KeyId,
    key: Key,
    purpose: String,
}

impl RecordCipher {
    pub fn create(purpose: String) -> io::Result<Self> {
        let (id, key) = keys::create()?;
        Ok(Self { id, key, purpose })
    }

    /// Opaque key identity plus independent scope nonce. Persist and sync
    /// this non-secret reservation before invoking the credential provider.
    #[cfg(feature = "desktop")]
    pub fn reserve_queue_key() -> io::Result<[u8; 32]> {
        keys::random()
    }

    /// Only for a queue with no previously authenticated record or anchor.
    /// Recheck provider scope and reuse any interrupted initial creation.
    #[cfg(feature = "desktop")]
    pub fn recover_queue_key(purpose: String, reservation: &[u8; 32]) -> io::Result<Self> {
        const QUEUE_PURPOSE: &str = "radiance.browser-download-queue.v1";
        if purpose != QUEUE_PURPOSE {
            return Err(invalid());
        }
        let id: KeyId = reservation[..16].try_into().map_err(|_| invalid())?;
        let nonce: String = reservation[16..]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let key = keys::recover_reserved_queue(id, format!("scheduled-queue-v1:{nonce}"))?;
        Ok(Self { id, key, purpose })
    }

    #[cfg(feature = "desktop")]
    pub fn matches_queue_reservation(&self, reservation: &[u8; 32]) -> bool {
        self.id == reservation[..16]
    }

    pub fn open(purpose: String, record: &[u8]) -> io::Result<(Self, Zeroizing<Vec<u8>>)> {
        let id = identity(record)?;
        let key = keys::lookup(id)?;
        let cipher = Self { id, key, purpose };
        let data = cipher.decrypt(record)?;
        Ok((cipher, data))
    }

    pub fn decrypt(&self, record: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        if identity(record)? != self.id {
            return Err(invalid());
        }
        decrypt(&self.key, &self.purpose, record)
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> io::Result<Vec<u8>> {
        encrypt(self.id, &self.key, &self.purpose, plaintext)
    }
}

/// Call under the record's existing exclusive lock. Existing ciphertext must
/// authenticate before the key is reused; a missing key never creates one.
pub fn seal_record(
    purpose: &str,
    previous: Option<&[u8]>,
    plaintext: &[u8],
) -> io::Result<Vec<u8>> {
    let (id, key) = if let Some(previous) = previous {
        let id = identity(previous)?;
        let key = keys::lookup(id)?;
        decrypt(&key, purpose, previous)?;
        (id, key)
    } else {
        keys::create()?
    };
    encrypt(id, &key, purpose, plaintext)
}

fn open_private_record(path: &Path, limit: u64) -> io::Result<Option<fs::File>> {
    let before = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let valid = |info: &fs::Metadata| {
        info.is_file()
            && native_fs::is_private(info)
            && native_fs::link_count(info) == 1
            && info.len() <= limit
    };
    if !valid(&before) {
        return Err(invalid());
    }
    #[cfg(feature = "desktop")]
    let file = native_fs::open_regular_readonly(path)?;
    #[cfg(not(feature = "desktop"))]
    let file = fs::File::open(path)?;
    let after = file.metadata()?;
    if !valid(&after) || !native_fs::same_file(&before, &after) {
        return Err(invalid());
    }
    Ok(Some(file))
}

/// Check only whether the recorded key is known to the selected provider.
/// This neither reads the secret nor grants access to data: consumers still
/// authenticate the complete record and obtain consent at the point of use.
#[cfg(feature = "desktop")]
pub fn check_record_key_presence(path: &Path, limit: u64) -> io::Result<bool> {
    let Some(mut file) = open_private_record(path, limit)? else {
        return Ok(false);
    };
    let mut header = [0; HEADER + TAG];
    file.read_exact(&mut header)?;
    keys::check_present(identity(&header)?)?;
    Ok(true)
}

/// Bounded private regular-file read used for ciphertext.
pub fn read_private_record(path: &Path, limit: u64) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let Some(file) = open_private_record(path, limit)? else {
        return Ok(None);
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(Some(bytes))
}

/// Never read or overwrite a pre-encryption browser file, even if a
/// protected record also exists. A dangling symlink is likewise rejected.
pub fn reject_legacy(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unsupported unencrypted browser data; existing files were left unchanged",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_legacy_paths_without_following_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("legacy");
        assert!(reject_legacy(&legacy).is_ok());
        std::os::unix::fs::symlink(temp.path().join("missing"), &legacy).unwrap();
        assert_eq!(
            reject_legacy(&legacy).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(fs::symlink_metadata(&legacy).unwrap().is_symlink());
    }

    #[test]
    fn authenticates_metadata_and_rejects_cross_record_substitution() {
        let id = [1; 16];
        let key = Key::new([2; 32]);
        let a = encrypt(id, &key, "pins", b"synthetic secret").unwrap();
        let b = encrypt(id, &key, "pins", b"synthetic secret").unwrap();
        assert_ne!(a, b);
        assert!(!a.windows(16).any(|part| part == b"synthetic secret"));
        assert_eq!(
            decrypt(&key, "pins", &a).unwrap().as_slice(),
            b"synthetic secret"
        );
        assert!(decrypt(&key, "catalog", &a).is_err());
        assert!(decrypt(&Key::new([0; 32]), "pins", &a).is_err());
        for pos in 0..a.len() {
            let mut corrupt = a.clone();
            corrupt[pos] ^= 1;
            assert!(decrypt(&key, "pins", &corrupt).is_err());
        }
    }
}
