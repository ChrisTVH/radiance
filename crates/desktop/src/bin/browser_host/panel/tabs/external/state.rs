//! Bounded metadata from WebKit to the Iced chrome; publishing never navigates.
use super::super::*;
use crate::panel::PanelEvent;
use radiance_desktop::browser_bridge::{
    CHROME_ADDRESS_LIMIT, CHROME_TITLE_LIMIT, ChromeSnapshot, ChromeTab,
};
use std::rc::Weak;
pub(in crate::panel) struct Publisher {
    panel: Weak<Inner>,
    pub(super) initialized: Cell<bool>,
    pub(super) last_action_serial: Cell<u64>,
    queued: Cell<bool>,
    previous: RefCell<Option<ChromeSnapshot>>,
}

impl Publisher {
    pub(in crate::panel) fn ready(&self) -> bool {
        self.initialized.get()
    }
    pub(in crate::panel) fn new(panel: Weak<Inner>) -> Self {
        Self {
            panel,
            initialized: Cell::new(false),
            last_action_serial: Cell::new(0),
            queued: Cell::new(false),
            previous: Default::default(),
        }
    }
}

impl Inner {
    /// Coalesce WebKit's signals for the same navigation turn. Do not poll;
    /// the thumbnail is sampled lazily, once per newly supplied texture.
    pub(in crate::panel) fn chrome_changed(&self) {
        let state = &self.chrome_state;
        if !state.initialized.get() || self.retiring.get() || state.queued.replace(true) {
            return;
        }
        let weak = state.panel.clone();
        gtk::glib::idle_add_local_once(move || {
            if let Some(p) = weak.upgrade() {
                p.chrome_state.queued.set(false);
                p.publish_chrome();
            }
        });
    }

    pub(super) fn publish_chrome(&self) {
        if self.retiring.get() || self.owner_gone.get() || self.closing_last.get() {
            return;
        }
        let active = self.tabs.active();
        let tabs = self
            .tabs
            .entries()
            .iter()
            .map(|tab| {
                let mut row = tab.chrome_row();
                row.has_page |= Some(tab.id) == active && self.ui.status.is_visible();
                row.restorable &= !row.has_page;
                row
            })
            .collect::<Vec<_>>();
        if active.is_none() != tabs.is_empty() {
            return;
        }
        let mut previous = self.chrome_state.previous.borrow_mut();
        let revision = previous
            .as_ref()
            .map_or(1, |s| s.revision.saturating_add(1));
        let mut state = ChromeSnapshot {
            revision,
            last_action_serial: self.chrome_state.last_action_serial.get(),
            tabs,
            active,
        };
        if !state.fit_wire_budget() {
            return;
        }
        if previous.as_ref().is_some_and(|old| {
            old.last_action_serial == state.last_action_serial
                && old.active == state.active
                && old.tabs == state.tabs
        }) {
            return;
        }
        debug_assert!(state.valid());
        *previous = Some(state.clone());
        drop(previous);
        (self.on_event)(PanelEvent::ChromeState(state));
    }
}

impl Tab {
    /// Keep unchanged background tabs out of the WebKit property/thumbnail path
    /// when only the current page emits a new title, favicon or loading state.
    fn chrome_row(&self) -> ChromeTab {
        if let Some(row) = &*self.chrome_cache.borrow() {
            return row.clone();
        }
        let browser = self.browser.borrow();
        let view = browser.as_ref().map(|browser| browser.widget());
        let pending = self.pending_navigation.get().is_some();
        let displayed = view.and_then(|view| view.uri());
        let draft = self.home_draft.borrow();
        let uri = displayed.as_deref().unwrap_or(&draft);
        // Never make a truncated signed URL editable/submittable.
        let uri = if uri.len() <= CHROME_ADDRESS_LIMIT && !uri.chars().any(char::is_control) {
            uri.to_owned()
        } else {
            String::new()
        };
        let title = self.title.borrow();
        let mut length = title.len().min(CHROME_TITLE_LIMIT);
        while !title.is_char_boundary(length) {
            length -= 1;
        }
        let row = ChromeTab {
            id: self.id,
            profile_id: self.identity.id,
            mode: self.identity.mode,
            pin_id: self.pin_id(),
            title: title[..length]
                .chars()
                .filter(|c| !c.is_control())
                .collect(),
            uri,
            icon: self.icon.snapshot(),
            loading: pending || view.is_some_and(|v| v.is_loading()),
            has_page: pending || view.is_some(),
            restorable: !pending
                && view.is_none()
                && !self.hibernated.get()
                && self.suspended.borrow().is_some(),
            dormant: self.hibernated.get(),
            can_back: view.is_some_and(|v| v.can_go_back()),
            can_forward: view.is_some_and(|v| v.can_go_forward()),
            can_pin: !self.is_pinned() && self.can_pin(),
            can_hibernate: self.can_hibernate(),
        };
        self.chrome_cache.replace(Some(row.clone()));
        row
    }
}
/// A second navigation, cancellation or removal cannot clear another ticket's
/// pending state. Filter/vault failures still leave their own localized notice.
pub(in crate::panel::tabs) struct PendingNavigation {
    panel: Weak<Inner>,
    tab: Weak<Tab>,
    ticket: u64,
}
impl PendingNavigation {
    pub fn new(p: &Rc<Inner>, tab: &Rc<Tab>, ticket: u64) -> Self {
        tab.pending_navigation.set(Some(ticket));
        tab.chrome_cache.take();
        p.chrome_changed();
        Self {
            panel: Rc::downgrade(p),
            tab: Rc::downgrade(tab),
            ticket,
        }
    }
}
impl Drop for PendingNavigation {
    fn drop(&mut self) {
        if let Some(tab) = self.tab.upgrade()
            && tab.pending_navigation.get() == Some(self.ticket)
        {
            tab.pending_navigation.set(None);
            tab.chrome_cache.take();
            if let Some(p) = self.panel.upgrade() {
                p.chrome_changed();
            }
        }
    }
}
