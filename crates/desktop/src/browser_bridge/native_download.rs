//! Opaque native response controls. Neither source URLs nor request headers
//! cross this interface; a grant identifies an encrypted manager-owned spool.
use serde::{Deserialize, Serialize};

pub const MAX_NATIVE_OFFERS: usize = 16;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeDownloadOffer {
    pub ticket: u64,
    pub suggested: String,
    pub host: String,
    pub total: u64,
}

impl NativeDownloadOffer {
    pub fn valid(&self) -> bool {
        self.ticket != 0
            && !self.suggested.is_empty()
            && self.suggested.len() <= 180
            && self.suggested.trim() == self.suggested
            && !self.suggested.starts_with('.')
            && !self
                .suggested
                .chars()
                .any(|c| c.is_control() || c == '/' || c == '\\')
            && !self.host.is_empty()
            && self.host.len() <= 254
            && self
                .host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".:_-[]".contains(&b))
    }
}

impl std::fmt::Debug for NativeDownloadOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeDownloadOffer")
            .field("ticket", &self.ticket)
            .field("total", &self.total)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeDownloadGrant {
    pub ticket: u64,
    pub id: u64,
    pub path: Vec<u8>,
}

impl NativeDownloadGrant {
    pub fn valid(&self) -> bool {
        self.ticket != 0
            && self.id != 0
            && !self.path.is_empty()
            && self.path.len() <= 4096
            && !self.path.contains(&0)
    }
}

impl std::fmt::Debug for NativeDownloadGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeDownloadGrant")
            .field("ticket", &self.ticket)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
