//! Validate the identity history of a disposable host. Retired IDs are
//! represented by one high-water mark, not a growing set of tombstones.
use super::{ChromeBootstrap, ChromeSeed, ChromeSnapshot};
use std::collections::HashMap;

pub struct ChromeSequence {
    revision: u64,
    last_action_serial: u64,
    next_id: u64,
    live: HashMap<u64, ChromeSeed>,
    pins: HashMap<u64, u64>,
}

impl ChromeSequence {
    pub fn start(seed: &ChromeBootstrap, first: &ChromeSnapshot) -> Option<Self> {
        if !seed.valid()
            || !first.valid()
            || first.last_action_serial != 0
            || seed.active != first.active
            || seed
                .tabs
                .iter()
                .copied()
                .ne(first.tabs.iter().map(|t| t.seed()))
            || first
                .tabs
                .iter()
                .any(|t| t.has_page || t.loading || t.restorable || t.dormant != t.pin_id.is_some())
        {
            return None;
        }
        let mut sequence = Self {
            revision: first.revision,
            last_action_serial: 0,
            next_id: seed.next_id,
            live: HashMap::new(),
            pins: HashMap::new(),
        };
        sequence.remember(first);
        Some(sequence)
    }

    /// A producer can coalesce revisions, reorder tabs and skip reservations.
    /// No coalescing operation can reassign an already observed runtime ID or
    /// change the browsing identity of a live tab. A rejected update is atomic.
    pub fn accept(&mut self, next: &ChromeSnapshot) -> bool {
        if next.revision <= self.revision
            || next.last_action_serial < self.last_action_serial
            || !next.valid()
        {
            return false;
        }
        let mut watermark = self.next_id;
        for tab in &next.tabs {
            if let Some(prior) = self.live.get(&tab.id) {
                if prior.profile_id != tab.profile_id || prior.mode != tab.mode {
                    return false;
                }
            } else {
                let Some(after) = tab.id.checked_add(1) else {
                    return false;
                };
                // Compare against the former snapshot, not the display order of this one.
                if tab.id < self.next_id {
                    return false;
                }
                watermark = watermark.max(after);
            }
            if tab
                .pin_id
                .and_then(|pin| self.pins.get(&pin))
                .is_some_and(|&owner| owner != tab.id)
            {
                return false;
            }
        }
        self.revision = next.revision;
        self.last_action_serial = next.last_action_serial;
        self.next_id = watermark;
        self.remember(next);
        true
    }

    fn remember(&mut self, snapshot: &ChromeSnapshot) {
        self.live.clear();
        self.pins.clear();
        for tab in &snapshot.tabs {
            self.live.insert(tab.id, tab.seed());
            if let Some(pin) = tab.pin_id {
                self.pins.insert(pin, tab.id);
            }
        }
    }
}
