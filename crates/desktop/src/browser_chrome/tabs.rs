//! One ordered inventory and selection for a browser host lifetime.
use std::{
    cell::{Cell, Ref, RefCell},
    rc::Rc,
};

pub trait TabEntry {
    fn id(&self) -> u64;
    fn pin_id(&self) -> Option<u64>;
    fn dormant(&self) -> bool;
}

pub struct TabInventory<T> {
    entries: RefCell<Vec<Rc<T>>>,
    active: Cell<Option<u64>>,
    next: Cell<u64>,
    bootstrapped: Cell<bool>,
}

impl<T> Default for TabInventory<T> {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            active: Default::default(),
            next: Cell::new(1),
            bootstrapped: Cell::new(false),
        }
    }
}

/// One-use identity reservation tied to its inventory, without holding
/// an entries borrow across native widget construction or callbacks.
pub struct TabReservation<'a, T> {
    owner: &'a TabInventory<T>,
    id: u64,
}

impl<T: TabEntry> TabReservation<'_, T> {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn insert(self, entry: Rc<T>) {
        assert_eq!(entry.id(), self.id);
        self.owner.entries.borrow_mut().push(entry);
    }
}

pub struct RemovedTab<T> {
    pub entry: Rc<T>,
    pub was_active: bool,
    pub neighbor: Option<u64>,
}

impl<T: TabEntry> TabInventory<T> {
    /// Seed an untouched host with the exact identities issued by the parent.
    /// The whole batch is validated before any identity can be consumed. A
    /// dropped reservation leaves a permanent gap; a drained host is not fresh.
    pub fn bootstrap_reservations(
        &self,
        ids: &[u64],
        next_id: u64,
    ) -> Option<Vec<TabReservation<'_, T>>> {
        use crate::browser_bridge::{CHROME_TAB_LIMIT, MAX_SEED_NEXT};
        if self.bootstrapped.get()
            || self.next.get() != 1
            || !self.entries.borrow().is_empty()
            || ids.len() > CHROME_TAB_LIMIT
            || !(1..=MAX_SEED_NEXT).contains(&next_id)
        {
            return None;
        }
        let mut seen = std::collections::HashSet::with_capacity(ids.len());
        if !ids
            .iter()
            .all(|&id| id != 0 && id < next_id && seen.insert(id))
        {
            return None;
        }
        self.bootstrapped.set(true);
        self.next.set(next_id);
        Some(
            ids.iter()
                .map(|&id| TabReservation { owner: self, id })
                .collect(),
        )
    }

    /// Reserve a fresh identity while the presentation constructs its entry.
    /// Dropping the reservation skips the ID. It cannot be inserted twice.
    pub fn reserve(&self) -> TabReservation<'_, T> {
        let id = self.next.get();
        self.next.set(id.checked_add(1).expect("tab ID overflow"));
        TabReservation { owner: self, id }
    }

    pub fn entries(&self) -> Ref<'_, Vec<Rc<T>>> {
        self.entries.borrow()
    }

    pub fn get(&self, id: u64) -> Option<Rc<T>> {
        self.entries
            .borrow()
            .iter()
            .find(|tab| tab.id() == id)
            .cloned()
    }

    pub fn active(&self) -> Option<u64> {
        self.active.get()
    }

    /// Only an owned entry can become active. Distinguish a stale ID from
    /// an already selected entry.
    pub fn activate(&self, id: u64) -> Option<bool> {
        self.get(id)?;
        Some(self.active.replace(Some(id)) != Some(id))
    }

    /// Keep ordinary tabs in insertion order; pin IDs encode pin order.
    pub fn reorder_pins(&self) -> Vec<Rc<T>> {
        let mut entries = self.entries.borrow_mut();
        entries.sort_by_key(|tab| tab.pin_id().map_or((true, 0), |id| (false, id)));
        entries.clone()
    }

    /// Remove ownership and invalidate selection before native teardown can
    /// call back into the host with the retired ID. Never wake a dormant pin
    /// just to choose a replacement tab.
    pub fn remove(&self, id: u64) -> Option<RemovedTab<T>> {
        let mut entries = self.entries.borrow_mut();
        let index = entries.iter().position(|tab| tab.id() == id)?;
        let entry = entries.remove(index);
        let was_active = self.active.get() == Some(id);
        if was_active {
            self.active.set(None);
        }
        let neighbor = entries[index..]
            .iter()
            .chain(entries[..index].iter().rev())
            .find(|tab| !tab.dormant())
            .map(|tab| tab.id());
        Some(RemovedTab {
            entry,
            was_active,
            neighbor,
        })
    }

    pub fn drain(&self) -> Vec<Rc<T>> {
        self.active.set(None);
        self.entries.take()
    }
}

/// Selecting a tab is not itself permission to start a native view. Blank
/// tabs require no restoration, and protected records stay dormant if the
/// authenticated catalog cannot authorize new sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreDemand {
    None,
    CatalogUnavailable,
    PinnedPage,
    SuspendedPage,
}

pub fn restore_demand(
    hibernated: bool,
    has_pin: bool,
    has_suspended: bool,
    catalog_available: bool,
) -> RestoreDemand {
    if !catalog_available && (hibernated || has_suspended) {
        RestoreDemand::CatalogUnavailable
    } else if hibernated && has_pin {
        RestoreDemand::PinnedPage
    } else if has_suspended {
        RestoreDemand::SuspendedPage
    } else {
        RestoreDemand::None
    }
}

#[cfg(test)]
mod tests;
