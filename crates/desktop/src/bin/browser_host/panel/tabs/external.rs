//! Authorize the single inventory hand-off and route exact-ID chrome actions.
mod state;
use super::*;
use crate::panel::{BrowserPanel, PanelEvent};
use radiance_browser::{PinnedStore, PinnedTab};
use radiance_desktop::browser_bridge::{
    BrowserOrigin, CHROME_TAB_LIMIT, ChromeAction, ChromeActionRequest, ChromeBootstrap,
};
pub(super) use state::PendingNavigation;
pub(in crate::panel) use state::Publisher;
use std::collections::HashMap;
impl BrowserPanel {
    pub(crate) fn external(&self) -> bool {
        self.0.ui.controls.is_none()
    }

    /// Seeds are presentation identities, never authority to restore a URL. Resolve
    /// persisted pages from authenticated storage before reserving even one ID.
    pub(crate) fn bootstrap(&self, seed: ChromeBootstrap, failed: impl FnOnce() + 'static) -> bool {
        let p = &self.0;
        if !self.external()
            || p.chrome_state.ready()
            || p.chrome_state.loading.get()
            || p.retiring.get()
            || !seed.valid()
        {
            return false;
        }
        let Some(config) = p
            .current()
            .filter(|c| c.enabled && c.visible && c.catalog_available)
        else {
            return false;
        };
        if !seed.tabs.iter().any(|s| s.pin_id.is_some()) {
            return Self::finish_bootstrap(p, seed, Vec::new());
        }
        let Some(root) = config.profile_root else {
            return false;
        };
        let epoch = p.catalog_epoch.get();
        let weak = Rc::downgrade(p);
        p.chrome_state.loading.set(true);
        // The helper may need its own keyring authorization. Keep GTK and
        // retirement responsive while authenticating the inventory off-thread.
        let activity = radiance_platform::browser_storage::begin_vault_operation();
        gtk::glib::spawn_future_local(async move {
            let pins = gio::spawn_blocking(move || {
                let _activity = activity;
                PinnedStore::new(&root).load()
            })
            .await;
            let Some(p) = weak.upgrade() else { return };
            p.chrome_state.loading.set(false);
            if p.retiring.get() || p.owner_gone.get() {
                return;
            }
            let applied = p.catalog_epoch.get() == epoch
                && pins
                    .ok()
                    .and_then(Result::ok)
                    .is_some_and(|records| Self::finish_bootstrap(&p, seed, records));
            if !applied {
                failed();
            }
        });
        true
    }

    // Keep this completion non-owning: dropping BrowserPanel shuts down
    // its live inventory, while the async task only borrows the owner.
    fn finish_bootstrap(p: &Rc<Inner>, seed: ChromeBootstrap, records: Vec<PinnedTab>) -> bool {
        let Some(c) = p
            .current()
            .filter(|c| c.enabled && c.visible && c.catalog_available)
        else {
            return false;
        };
        let mut pins: HashMap<_, _> = records.into_iter().map(|r| (r.id, r)).collect();
        if seed.tabs.iter().any(|s| {
            let bad_profile = s
                .profile_id
                .is_some_and(|id| c.profiles.get(id).is_none_or(|r| r.mode() != s.mode));
            bad_profile
                || s.pin_id.is_some_and(|id| {
                    pins.get(&id).is_none_or(|pin| {
                        pin.page.profile != s.profile_id
                            || pin.page.mode != s.mode
                            || !pin.page.matches_profile(&c.profiles)
                    })
                })
        }) {
            return false;
        }
        let ids: Vec<_> = seed.tabs.iter().map(|s| s.id).collect();
        let Some(reservations) = p.tabs.bootstrap_reservations(&ids, seed.next_id) else {
            return false;
        };
        for (s, reservation) in seed.tabs.into_iter().zip(reservations) {
            let identity = Identity {
                root: c.profile_root.clone(),
                id: s.profile_id,
                mode: s.mode,
            };
            let tab = p.make_reserved_tab(reservation, identity, None, &c.language, false);
            if let Some(pin) = s.pin_id.and_then(|id| pins.remove(&id)) {
                tab.set_title(&labels::safe_label(&pin.page.title));
                tab.set_home_draft(&pin.page.url);
                tab.icon.restore(pin.page.icon.as_deref());
                tab.pin.replace(Some(pin));
                tab.hibernated.set(true);
            }
        }
        if let Some(id) = seed.active.and_then(|id| p.tab(id)) {
            p.tabs.activate(id.id);
            p.ui.content.set_visible_child(&id.page);
        }
        p.chrome_state.initialized.set(true);
        p.publish_chrome();
        p.publish_chrome_notice();
        true
    }

    /// The IPC queue is ordered and reliable for one host generation. Advance
    /// the acknowledgement even when an authorized request has become stale or
    /// been denied by a modal, but never replay a serial or skip a request.
    pub(crate) fn chrome_action(&self, request: ChromeActionRequest) -> bool {
        self.acknowledge_action(request.serial, || self.apply_chrome_action(request.action))
    }

    pub(crate) fn chrome_replacement(&self, serial: u64, origin: BrowserOrigin) -> bool {
        let p = &self.0;
        self.acknowledge_action(serial, || {
            if !p.chrome_action_allowed() || !p.open_replacement(origin) {
                // Unlike ordinary denied actions, the owner has a pending
                // replacement transaction to resolve; report that rejection
                // before its cumulative chrome acknowledgement.
                (p.on_event)(PanelEvent::ChromeReplacementRejected { serial });
            }
        })
    }

    fn acknowledge_action(&self, serial: u64, apply: impl FnOnce()) -> bool {
        let p = &self.0;
        let state = &p.chrome_state;
        if !state.initialized.get() || serial == 0 {
            return false;
        }
        let last = state.last_action_serial.get();
        if serial <= last {
            return true;
        }
        if last.checked_add(1) != Some(serial) {
            return false;
        }
        apply();
        state.last_action_serial.set(serial);
        p.publish_chrome();
        true
    }

    fn apply_chrome_action(&self, action: ChromeAction) {
        let p = &self.0;
        if !action.valid() || !p.chrome_action_allowed() || !p.catalog_available() {
            return;
        }
        match action {
            ChromeAction::Add(profile) => {
                p.add_tab(profile);
            }
            ChromeAction::Select(id) => p.select(id),
            ChromeAction::Close(id) => p.close(id, true),
            ChromeAction::CloseOthers(id) if p.tab(id).is_some() => {
                for other in p.other_tab_ids(id) {
                    p.close(other, true);
                }
            }
            ChromeAction::Pin(id)
                if p.tab(id)
                    .is_some_and(|tab| !tab.is_pinned() && tab.can_pin()) =>
            {
                p.toggle_pin(id)
            }
            ChromeAction::Unpin(id) if p.tab(id).is_some_and(|tab| tab.is_pinned()) => {
                p.toggle_pin(id)
            }
            ChromeAction::Hibernate(id) => p.hibernate_pin(id),
            ChromeAction::Navigate { id, text } if p.tabs.active() == Some(id) => {
                p.navigate(id, &text)
            }
            ChromeAction::Back(id) if p.tabs.active() == Some(id) => p.web_action(WebAction::Back),
            ChromeAction::Forward(id) if p.tabs.active() == Some(id) => {
                p.web_action(WebAction::Forward)
            }
            ChromeAction::Reload(id) if p.tabs.active() == Some(id) => {
                p.web_action(WebAction::Reload)
            }
            ChromeAction::ZoomIn(id) if p.tabs.active() == Some(id) => {
                p.web_action(WebAction::ZoomIn)
            }
            ChromeAction::ZoomOut(id) if p.tabs.active() == Some(id) => {
                p.web_action(WebAction::ZoomOut)
            }
            ChromeAction::ZoomReset(id) if p.tabs.active() == Some(id) => {
                p.web_action(WebAction::ZoomReset)
            }
            ChromeAction::Stop(id) if p.tabs.active() == Some(id) => {
                if let Some(tab) = p.tab(id) {
                    tab.ticket.set(tab.ticket.get().wrapping_add(1));
                    tab.chrome_cache.take();
                    if tab.pending_navigation.take().is_some() {
                        p.ui.hide_status();
                    }
                    if let Some(browser) = tab.browser.borrow().as_ref() {
                        browser.widget().stop_loading();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Inner {
    fn chrome_action_allowed(&self) -> bool {
        self.enabled()
            && !self.retiring.get()
            && !self.owner_gone.get()
            && !self.page_dialog.get()
            && self.upload.borrow().is_none()
            && !shortcuts::menu_owns_input(self.ui.root.upcast_ref())
    }

    pub(in crate::panel) fn room_for_tab(&self) -> bool {
        self.ui.controls.is_some()
            || (self.chrome_state.initialized.get() && self.tabs.entries().len() < CHROME_TAB_LIMIT)
    }
}
