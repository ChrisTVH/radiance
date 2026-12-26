//! One physical traversal across the private browser/chrome focus boundary.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FocusDirection {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FocusTravel {
    /// Parent-owned, monotonically increasing receipt within this host.
    pub nonce: u64,
    pub tab: u64,
    pub frame: u64,
    pub direction: FocusDirection,
}

impl FocusTravel {
    pub fn valid(self) -> bool {
        [self.nonce, self.tab, self.frame]
            .into_iter()
            .all(|n| n != 0 && n != u64::MAX)
    }
}
