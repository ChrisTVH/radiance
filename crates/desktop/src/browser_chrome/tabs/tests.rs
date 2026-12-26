use super::*;

struct Entry {
    id: u64,
    pin: Cell<Option<u64>>,
    dormant: Cell<bool>,
}

impl TabEntry for Entry {
    fn id(&self) -> u64 {
        self.id
    }
    fn pin_id(&self) -> Option<u64> {
        self.pin.get()
    }
    fn dormant(&self) -> bool {
        self.dormant.get()
    }
}

fn add(tabs: &TabInventory<Entry>, pin: Option<u64>, dormant: bool) -> Rc<Entry> {
    let reservation = tabs.reserve();
    let entry = Rc::new(Entry {
        id: reservation.id(),
        pin: Cell::new(pin),
        dormant: Cell::new(dormant),
    });
    reservation.insert(entry.clone());
    entry
}

fn ids(entries: &[Rc<Entry>]) -> Vec<u64> {
    entries.iter().map(|tab| tab.id).collect()
}

#[test]
fn dormant_pins_load_without_selection_and_keep_stable_order() {
    let tabs = TabInventory::default();
    let second = add(&tabs, Some(2), true);
    let first = add(&tabs, Some(1), true);
    let blank = add(&tabs, None, false);
    assert_eq!(ids(&tabs.reorder_pins()), [first.id, second.id, blank.id]);
    assert_eq!(tabs.active(), None);
    assert_eq!(tabs.activate(blank.id), Some(true));
    assert_eq!(tabs.activate(blank.id), Some(false));
    assert_eq!(tabs.active(), Some(blank.id));
    first.pin.set(None);
    first.dormant.set(false);
    assert_eq!(ids(&tabs.reorder_pins()), [second.id, first.id, blank.id]);
    assert_eq!(tabs.active(), Some(blank.id));
}

#[test]
fn closing_active_invalidates_selection_before_teardown_and_skips_dormant_pins() {
    let tabs = TabInventory::default();
    let left = add(&tabs, None, false);
    let sleeping = add(&tabs, Some(1), true);
    let active = add(&tabs, None, false);
    let right = add(&tabs, None, false);
    assert_eq!(tabs.activate(active.id), Some(true));
    let removed = tabs.remove(active.id).unwrap();
    assert_eq!(removed.entry.id, active.id);
    assert!(removed.was_active);
    assert_eq!(removed.neighbor, Some(right.id));
    assert_eq!(tabs.active(), None);
    assert_eq!(tabs.activate(active.id), None);
    assert_eq!(tabs.activate(right.id), Some(true));
    let removed = tabs.remove(right.id).unwrap();
    assert_eq!(removed.neighbor, Some(left.id));
    assert_eq!(tabs.activate(left.id), Some(true));
    let removed = tabs.remove(left.id).unwrap();
    assert!(removed.was_active);
    assert_eq!(removed.neighbor, None);
    assert_eq!(tabs.active(), None);
    assert_eq!(ids(&tabs.entries()), [sleeping.id]);
}

#[test]
fn background_removal_and_retirement_preserve_owned_ids_and_never_reuse_them() {
    let tabs = TabInventory::default();
    let background = add(&tabs, None, false);
    let active = add(&tabs, None, false);
    assert_eq!(tabs.activate(active.id), Some(true));
    assert!(!tabs.remove(background.id).unwrap().was_active);
    assert_eq!(tabs.active(), Some(active.id));
    assert!(tabs.remove(background.id).is_none());
    assert_eq!(ids(&tabs.drain()), [active.id]);
    assert_eq!(tabs.active(), None);
    assert_eq!(tabs.activate(active.id), None);
    let new = add(&tabs, None, false);
    assert!(new.id > active.id);
}

#[test]
fn reservation_cannot_reinsert_retired_identity_or_hold_entries_borrow() {
    let tabs = TabInventory::default();
    let retired = add(&tabs, None, false);
    tabs.remove(retired.id).unwrap();

    let pending = tabs.reserve();
    // Nested construction can reserve and insert without borrowing conflict.
    let nested = add(&tabs, None, false);
    assert!(nested.id > pending.id());

    let rejected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pending.insert(retired.clone());
    }));
    assert!(rejected.is_err());
    assert_eq!(ids(&tabs.entries()), [nested.id]);
    assert_eq!(tabs.activate(retired.id), None);

    let gap = tabs.reserve().id();
    assert!(add(&tabs, None, false).id > gap);
}

#[test]
fn restoration_is_demand_driven_and_fails_closed_without_catalog() {
    use RestoreDemand::*;
    assert_eq!(restore_demand(false, false, false, true), None);
    assert_eq!(restore_demand(false, true, false, false), None);
    assert_eq!(restore_demand(true, true, false, false), CatalogUnavailable);
    assert_eq!(
        restore_demand(false, false, true, false),
        CatalogUnavailable
    );
    assert_eq!(restore_demand(true, true, false, true), PinnedPage);
    assert_eq!(restore_demand(false, true, true, true), SuspendedPage);
    assert_eq!(restore_demand(true, false, false, true), None);
}

#[test]
fn bootstrap_uses_exact_reordered_ids_and_consumes_the_whole_high_water() {
    let tabs = TabInventory::<Entry>::default();
    for (ids, next) in [
        (&[0, 1][..], 4),
        (&[1, 1], 3),
        (&[4, 2], 4),
        (&[1, 2], u64::MAX),
    ] {
        assert!(tabs.bootstrap_reservations(ids, next).is_none());
    }
    let reservations = tabs.bootstrap_reservations(&[11, 3, 8], 23).unwrap();
    assert_eq!(
        reservations.iter().map(|r| r.id()).collect::<Vec<_>>(),
        [11, 3, 8]
    );
    for r in reservations {
        if r.id() == 3 {
            continue;
        }
        let entry = Rc::new(Entry {
            id: r.id(),
            pin: Cell::new(None),
            dormant: Cell::new(false),
        });
        r.insert(entry);
    }
    assert_eq!(ids(&tabs.drain()), [11, 8]);
    assert!(tabs.bootstrap_reservations(&[2], 3).is_none());
    assert_eq!(tabs.reserve().id(), 23);
    let empty = TabInventory::<Entry>::default();
    assert!(empty.bootstrap_reservations(&[], 1).unwrap().is_empty());
    assert!(empty.bootstrap_reservations(&[], 1).is_none());
    assert_eq!(empty.reserve().id(), 1);
}
