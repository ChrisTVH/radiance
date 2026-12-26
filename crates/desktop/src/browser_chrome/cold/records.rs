//! Reconcile authenticated pin records and catalog edits without opening a session.
use super::*;
use std::collections::HashSet;

pub(super) fn valid_pins(pins: &[PinnedTab]) -> bool {
    let mut ids = HashSet::new();
    pins.len() <= 64
        && pins
            .iter()
            .all(|pin| pin.id != 0 && ids.insert(pin.id) && pin.page.valid())
}

impl ColdWorkspace {
    /// Acknowledge a successful durable removal, never just a click or a failed write.
    pub fn confirm_pin_removal(
        &mut self,
        tab: u64,
        expected: &PinnedTab,
        close: bool,
    ) -> ColdEffect {
        let Some(index) = self.rows.iter().position(|row| {
            row.seed.id == tab
                && row.seed.pin_id == Some(expected.id)
                && row.saved.as_ref() == Some(&expected.page)
        }) else {
            return ColdEffect::Ignored;
        };
        if close {
            return self.remove(index);
        }
        self.rows[index].seed.pin_id = None;
        self.order_pins();
        self.changed()
    }

    /// Invalid identities lose their rows; an obsolete pin is not rewritten or deleted.
    pub fn reconcile_catalog(&mut self, catalog: &ProfileCatalog) -> ColdEffect {
        let previous = self.rows.len();
        self.rows
            .retain(|row| mode(catalog, row.seed.profile_id) == Some(row.seed.mode));
        if previous == self.rows.len() {
            return ColdEffect::Ignored;
        }
        if !self.rows.iter().any(|row| Some(row.seed.id) == self.active) {
            self.active = self
                .rows
                .iter()
                .find(|r| r.seed.pin_id.is_none())
                .map(|r| r.seed.id);
            if self.active.is_none() && self.add(catalog.default_id(), catalog).is_none() {
                self.rows.clear();
                self.changed();
                return ColdEffect::Closed;
            }
        }
        self.changed()
    }

    /// Reconcile an authenticated read for the same catalog/root. Do not use
    /// an empty list as the fallback on read failure. Preserve row identities
    /// only for the same pin and profile mode.
    pub fn reconcile_pins(
        &mut self,
        catalog: &ProfileCatalog,
        pins: Vec<PinnedTab>,
    ) -> Option<bool> {
        if self.active.is_none() || !valid_pins(&pins) {
            return None;
        }
        let mut pins: Vec<_> = pins
            .into_iter()
            .filter(|p| p.page.matches_profile(catalog))
            .collect();
        let ordinary = self.rows.iter().filter(|r| r.seed.pin_id.is_none()).count();
        let matches = |row: &Row, p: &PinnedTab| {
            row.seed.pin_id == Some(p.id)
                && row.seed.profile_id == p.page.profile
                && row.seed.mode == p.page.mode
        };
        let added = pins
            .iter()
            .filter(|p| !self.rows.iter().any(|r| matches(r, p)))
            .count();
        if ordinary + pins.len() > CHROME_TAB_LIMIT || self.next_id + added as u64 > MAX_SEED_NEXT {
            return None;
        }
        let mut changed = false;
        self.rows.retain_mut(|row| {
            if row.seed.pin_id.is_none() {
                return true;
            }
            let Some(index) = pins.iter().position(|p| matches(row, p)) else {
                changed = true;
                return false;
            };
            let pin = pins.swap_remove(index);
            if row.saved.as_ref() != Some(&pin.page) {
                row.saved = Some(pin.page);
                changed = true;
            }
            true
        });
        for pin in pins {
            self.insert_pin(pin)?;
            changed = true;
        }
        if changed {
            self.order_pins();
            self.changed();
        }
        Some(changed)
    }
}
