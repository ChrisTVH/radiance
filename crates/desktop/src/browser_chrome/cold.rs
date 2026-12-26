//! Browser chrome before the first explicit page demand. No engine, file,
//! protected store, toolkit object, navigation URL parser or network request.
use crate::browser_bridge::{
    CHROME_TAB_LIMIT, ChromeAction, ChromeBootstrap, ChromeSeed, ChromeSnapshot, ChromeTab,
    MAX_SEED_NEXT,
};
use radiance_browser::{PinnedPage, PinnedTab, ProfileCatalog, ProfileMode};
mod records;

#[derive(PartialEq, Eq)]
pub enum ColdEffect {
    Ignored,
    Changed,
    /// Caller must launch an authorized host and forward exactly this gesture.
    Demand(ChromeAction),
    /// Caller must compare-and-remove the authenticated record before changing the row.
    RemovePin {
        tab: u64,
        expected: PinnedTab,
        close: bool,
    },
    /// The last ordinary tab closed. No dormant pin was woken or removed.
    Closed,
}

impl std::fmt::Debug for ColdEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ignored => "Ignored",
            Self::Changed => "Changed",
            Self::Demand(_) => "Demand",
            Self::RemovePin { .. } => "RemovePin([redacted])",
            Self::Closed => "Closed",
        })
    }
}

struct Row {
    seed: ChromeSeed,
    // Retain the editable address when a dormant pin is explicitly unpinned.
    saved: Option<PinnedPage>,
}

impl Row {
    fn snapshot(&self) -> ChromeTab {
        let seed = self.seed;
        ChromeTab {
            id: seed.id,
            profile_id: seed.profile_id,
            mode: seed.mode,
            pin_id: seed.pin_id,
            dormant: seed.pin_id.is_some(),
            restorable: false,
            title: self
                .saved
                .as_ref()
                .map(|p| super::labels::safe_label(&p.title))
                .unwrap_or_default(),
            uri: self
                .saved
                .as_ref()
                .map(|p| p.url.clone())
                .unwrap_or_default(),
            icon: self.saved.as_ref().and_then(|p| p.icon.clone()),
            has_page: false,
            loading: false,
            can_back: false,
            can_forward: false,
            can_pin: false,
            can_hibernate: false,
        }
    }
    fn expected_pin(&self) -> Option<PinnedTab> {
        Some(PinnedTab {
            id: self.seed.pin_id?,
            page: self.saved.clone()?,
        })
    }
}

pub struct ColdWorkspace {
    rows: Vec<Row>,
    next_id: u64,
    active: Option<u64>,
    revision: u64,
}

fn mode(catalog: &ProfileCatalog, profile: Option<u64>) -> Option<ProfileMode> {
    match profile {
        Some(id) => Some(catalog.get(id)?.mode()),
        None => Some(ProfileMode::Ephemeral),
    }
}

impl ColdWorkspace {
    /// Pass only freshly authenticated records (or an explicitly authorized
    /// temporary profile). A storage error is not an empty list.
    pub fn new(catalog: &ProfileCatalog, pins: Vec<PinnedTab>) -> Option<Self> {
        if !records::valid_pins(&pins) {
            return None;
        }
        let mut this = Self {
            rows: Vec::new(),
            active: None,
            next_id: 1,
            revision: 1,
        };
        for pin in pins
            .into_iter()
            .filter(|pin| pin.page.matches_profile(catalog))
        {
            this.insert_pin(pin)?;
        }
        this.order_pins();
        this.add(catalog.default_id(), catalog)?;
        Some(this)
    }

    fn allocate(&mut self) -> Option<u64> {
        if self.rows.len() >= CHROME_TAB_LIMIT || self.next_id >= MAX_SEED_NEXT {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        Some(id)
    }

    fn insert_pin(&mut self, pin: PinnedTab) -> Option<()> {
        let id = self.allocate()?;
        self.rows.push(Row {
            seed: ChromeSeed {
                id,
                profile_id: pin.page.profile,
                mode: pin.page.mode,
                pin_id: Some(pin.id),
            },
            saved: Some(pin.page),
        });
        Some(())
    }

    fn add(&mut self, profile: Option<u64>, catalog: &ProfileCatalog) -> Option<()> {
        let mode = mode(catalog, profile)?;
        let id = self.allocate()?;
        self.rows.push(Row {
            seed: ChromeSeed {
                id,
                profile_id: profile,
                mode,
                pin_id: None,
            },
            saved: None,
        });
        self.active = Some(id);
        Some(())
    }

    fn order_pins(&mut self) {
        self.rows
            .sort_by_key(|row| row.seed.pin_id.map_or((true, 0), |id| (false, id)));
    }

    fn changed(&mut self) -> ColdEffect {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("chrome revision overflow");
        ColdEffect::Changed
    }

    pub fn snapshot(&self) -> ChromeSnapshot {
        let mut snapshot = ChromeSnapshot {
            revision: self.revision,
            last_action_serial: 0,
            active: self.active,
            tabs: self.rows.iter().map(Row::snapshot).collect(),
        };
        snapshot.fit_wire_budget();
        snapshot
    }

    pub fn bootstrap(&self) -> ChromeBootstrap {
        ChromeBootstrap {
            next_id: self.next_id,
            active: self.active,
            tabs: self.rows.iter().map(|r| r.seed).collect(),
        }
    }

    pub fn apply(&mut self, action: ChromeAction, catalog: &ProfileCatalog) -> ColdEffect {
        if !action.valid() {
            return ColdEffect::Ignored;
        }
        if let ChromeAction::Add(profile) = action {
            return if self.add(profile, catalog).is_some() {
                self.changed()
            } else {
                ColdEffect::Ignored
            };
        }
        let id = match &action {
            ChromeAction::Select(id)
            | ChromeAction::Close(id)
            | ChromeAction::CloseOthers(id)
            | ChromeAction::Unpin(id)
            | ChromeAction::Navigate { id, .. } => *id,
            _ => return ColdEffect::Ignored, // No committed document, history or active request.
        };
        let Some(index) = self.rows.iter().position(|row| row.seed.id == id) else {
            return ColdEffect::Ignored;
        };
        let row = &self.rows[index];
        if mode(catalog, row.seed.profile_id) != Some(row.seed.mode) {
            return ColdEffect::Ignored;
        }
        match action {
            ChromeAction::Select(_) if row.seed.pin_id.is_some() => ColdEffect::Demand(action),
            ChromeAction::Select(_) if self.active != Some(id) => {
                self.active = Some(id);
                self.changed()
            }
            ChromeAction::Navigate { .. } if self.active == Some(id) => ColdEffect::Demand(action),
            ChromeAction::Close(_) | ChromeAction::Unpin(_) if row.seed.pin_id.is_some() => {
                ColdEffect::RemovePin {
                    tab: id,
                    expected: row.expected_pin().expect("pinned record"),
                    close: matches!(action, ChromeAction::Close(_)),
                }
            }
            ChromeAction::Close(_) => self.remove(index),
            ChromeAction::CloseOthers(_) => {
                let previous = self.rows.len();
                self.rows.retain(|row| {
                    row.seed.pin_id.is_some()
                        || row.seed.id == id
                        || self.active == Some(row.seed.id)
                });
                if self.rows.len() == previous {
                    ColdEffect::Ignored
                } else {
                    self.changed()
                }
            }
            _ => ColdEffect::Ignored,
        }
    }

    fn remove(&mut self, index: usize) -> ColdEffect {
        let removed = self.rows.remove(index);
        if self.active == Some(removed.seed.id) {
            self.active = self.rows[index..]
                .iter()
                .chain(self.rows[..index].iter().rev())
                .find(|row| row.seed.pin_id.is_none())
                .map(|row| row.seed.id);
        }
        self.changed();
        if self.active.is_none() {
            self.rows.clear(); // Presentation only. Persisted pins stay intact.
            ColdEffect::Closed
        } else {
            ColdEffect::Changed
        }
    }
}

#[cfg(test)]
mod tests;
