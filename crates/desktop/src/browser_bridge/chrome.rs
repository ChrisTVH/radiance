//! Semantic presentation messages. Seeds contain identities, never navigable URLs.
use radiance_browser::{PIN_ICON_BYTES, ProfileMode};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const CHROME_TAB_LIMIT: usize = 128;
pub const CHROME_TITLE_LIMIT: usize = 512;
pub const CHROME_ADDRESS_LIMIT: usize = 8192;
/// Reserve envelope headroom within the versioned control frame.
pub const CHROME_SNAPSHOT_BUDGET: usize = super::codec::CONTROL_LIMIT - 1024;

// Leave ample headroom for local allocations after accepting a bootstrap.
pub(crate) const MAX_SEED_NEXT: u64 = u32::MAX as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChromeSeed {
    pub id: u64,
    pub profile_id: Option<u64>,
    pub mode: ProfileMode,
    pub pin_id: Option<u64>,
}

impl ChromeSeed {
    pub fn valid(&self) -> bool {
        self.id != 0
            && self.profile_id != Some(0)
            && self.pin_id != Some(0)
            && (self.profile_id.is_some() || self.mode == ProfileMode::Ephemeral)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChromeBootstrap {
    pub tabs: Vec<ChromeSeed>,
    pub active: Option<u64>,
    /// Next unused runtime identity, including identities of already retired tabs.
    pub next_id: u64,
}

impl std::fmt::Debug for ChromeBootstrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromeBootstrap")
            .field("count", &self.tabs.len())
            .field("active", &self.active)
            .field("next_id", &self.next_id)
            .finish()
    }
}

fn valid_inventory(tabs: impl ExactSizeIterator<Item = ChromeSeed>, active: Option<u64>) -> bool {
    if tabs.len() > CHROME_TAB_LIMIT {
        return false;
    }
    let mut ids = HashSet::with_capacity(tabs.len());
    let mut pins = HashSet::new();
    for seed in tabs {
        if !seed.valid() || !ids.insert(seed.id) || seed.pin_id.is_some_and(|id| !pins.insert(id)) {
            return false;
        }
    }
    active.map_or(ids.is_empty(), |id| ids.contains(&id))
}

impl ChromeBootstrap {
    pub fn valid(&self) -> bool {
        (1..=MAX_SEED_NEXT).contains(&self.next_id)
            && valid_inventory(self.tabs.iter().copied(), self.active)
            && self.tabs.iter().all(|tab| tab.id < self.next_id)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChromeTab {
    pub id: u64,
    pub profile_id: Option<u64>,
    pub mode: ProfileMode,
    pub pin_id: Option<u64>,
    pub dormant: bool,
    /// An automatically suspended document can restore its native history.
    /// Unlike a blank row, selecting it demands the page host.
    pub restorable: bool,
    pub title: String,
    pub uri: String,
    pub icon: Option<Vec<u8>>,
    pub loading: bool,
    /// An actual attached WebView, not pending authorization or filter preparation.
    pub has_page: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub can_pin: bool,
    pub can_hibernate: bool,
}

impl ChromeTab {
    pub fn seed(&self) -> ChromeSeed {
        ChromeSeed {
            id: self.id,
            profile_id: self.profile_id,
            mode: self.mode,
            pin_id: self.pin_id,
        }
    }

    pub fn valid(&self) -> bool {
        self.seed().valid()
            && (!self.dormant || self.pin_id.is_some())
            && (!self.restorable || (!self.has_page && !self.dormant && !self.loading))
            && (!self.can_pin || (self.pin_id.is_none() && self.has_page))
            && (!self.can_hibernate || (self.pin_id.is_some() && !self.dormant))
            && (self.has_page || !(self.can_back || self.can_forward))
            && valid_text(&self.title, CHROME_TITLE_LIMIT)
            && valid_text(&self.uri, CHROME_ADDRESS_LIMIT)
            && self
                .icon
                .as_ref()
                .is_none_or(|bytes| bytes.len() == PIN_ICON_BYTES)
    }
}

fn valid_text(text: &str, limit: usize) -> bool {
    text.len() <= limit && !text.chars().any(char::is_control)
}

impl std::fmt::Debug for ChromeTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromeTab")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChromeSnapshot {
    pub revision: u64,
    /// Cumulative receipt of parent actions, including actions that changed no state.
    pub last_action_serial: u64,
    pub tabs: Vec<ChromeTab>,
    pub active: Option<u64>,
}

impl ChromeSnapshot {
    pub fn valid(&self) -> bool {
        self.revision != 0
            && valid_inventory(self.tabs.iter().map(ChromeTab::seed), self.active)
            && self.byte_cost() <= CHROME_SNAPSHOT_BUDGET
            && self.tabs.iter().all(ChromeTab::valid)
    }

    /// Downgrade display-only background metadata if needed; never truncate
    /// an address into a different navigable URL. Selection produces a fresh
    /// full address before it can be edited. Engine/pin records are untouched.
    pub fn fit_wire_budget(&mut self) -> bool {
        if self.tabs.len() > CHROME_TAB_LIMIT {
            return false;
        }
        let mut cost = self.byte_cost();
        for tab in self
            .tabs
            .iter_mut()
            .rev()
            .filter(|tab| Some(tab.id) != self.active)
        {
            if cost <= CHROME_SNAPSHOT_BUDGET {
                return true;
            }
            if let Some(icon) = tab.icon.take() {
                cost = cost.saturating_sub(icon.len().saturating_mul(4));
            }
        }
        for tab in self
            .tabs
            .iter_mut()
            .rev()
            .filter(|tab| Some(tab.id) != self.active)
        {
            if cost <= CHROME_SNAPSHOT_BUDGET {
                return true;
            }
            cost = cost.saturating_sub(tab.uri.len().saturating_mul(2));
            tab.uri.clear();
        }
        cost <= CHROME_SNAPSHOT_BUDGET
    }

    /// Conservative queue accounting: even the most expensive JSON byte in
    /// an RGBA icon needs at most four bytes, and text excludes controls.
    pub fn byte_cost(&self) -> usize {
        self.tabs.iter().fold(128usize, |total, t| {
            total
                .saturating_add(512)
                .saturating_add(t.title.len().saturating_mul(2))
                .saturating_add(t.uri.len().saturating_mul(2))
                .saturating_add(t.icon.as_ref().map_or(0, |i| i.len().saturating_mul(4)))
        })
    }
}

impl std::fmt::Debug for ChromeSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromeSnapshot")
            .field("revision", &self.revision)
            .field("last_action_serial", &self.last_action_serial)
            .field("count", &self.tabs.len())
            .field("active", &self.active)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChromeAction {
    Add(Option<u64>),
    Select(u64),
    Close(u64),
    CloseOthers(u64),
    Pin(u64),
    Unpin(u64),
    Hibernate(u64),
    Navigate { id: u64, text: String },
    Back(u64),
    Forward(u64),
    Reload(u64),
    Stop(u64),
    ZoomIn(u64),
    ZoomOut(u64),
    ZoomReset(u64),
}

impl ChromeAction {
    pub fn valid(&self) -> bool {
        match self {
            Self::Add(profile_id) => *profile_id != Some(0),
            Self::Navigate { id, text } => {
                *id != 0 && valid_text(text, CHROME_ADDRESS_LIMIT) && !text.trim().is_empty()
            }
            Self::Select(id)
            | Self::Close(id)
            | Self::CloseOthers(id)
            | Self::Pin(id)
            | Self::Unpin(id)
            | Self::Hibernate(id)
            | Self::Back(id)
            | Self::Forward(id)
            | Self::Reload(id)
            | Self::Stop(id)
            | Self::ZoomIn(id)
            | Self::ZoomOut(id)
            | Self::ZoomReset(id) => *id != 0,
        }
    }
}

impl std::fmt::Debug for ChromeAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Add(_) => "Add",
            Self::Select(_) => "Select",
            Self::Close(_) => "Close",
            Self::CloseOthers(_) => "CloseOthers",
            Self::Pin(_) => "Pin",
            Self::Unpin(_) => "Unpin",
            Self::Hibernate(_) => "Hibernate",
            Self::Navigate { .. } => "Navigate([redacted])",
            Self::Back(_) => "Back",
            Self::Forward(_) => "Forward",
            Self::Reload(_) => "Reload",
            Self::Stop(_) => "Stop",
            Self::ZoomIn(_) => "ZoomIn",
            Self::ZoomOut(_) => "ZoomOut",
            Self::ZoomReset(_) => "ZoomReset",
        })
    }
}

// Navigation text remains redacted by the nested action's Debug implementation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChromeActionRequest {
    pub serial: u64,
    pub action: ChromeAction,
}

impl ChromeActionRequest {
    pub fn valid(&self) -> bool {
        self.serial != 0 && self.action.valid()
    }
}
