//! Explicit pin and manual hibernation actions. Only the saved page is restored.
use super::*;
use radiance_browser::{PinnedPage, PinnedStore};

impl Tab {
    pub(super) fn is_pinned(&self) -> bool {
        self.pin.borrow().is_some()
    }

    pub(super) fn show_pin(&self, scale: u16) {
        self.chrome_cache.take();
        let Some(native) = &self.strip_ui else { return };
        let pinned = self.is_pinned();
        native.title.set_visible(!pinned);
        native.close.set_visible(!pinned);
        // Center the icon-only child inside the button's minimum width
        // without requesting extra horizontal space from the tab strip.
        if let Some(content) = native.activate.child() {
            content.set_halign(if pinned {
                gtk::Align::Center
            } else {
                gtk::Align::Fill
            });
        }
        self.icon.scale(scale, pinned);
        if pinned {
            native.strip.add_css_class("pinned-tab");
        } else {
            native.strip.remove_css_class("pinned-tab");
        }
        if self.hibernated.get() {
            native.strip.add_css_class("hibernated-tab");
        } else {
            native.strip.remove_css_class("hibernated-tab");
        }
        if let Some(pin) = self.pin.borrow().as_ref() {
            native
                .activate
                .update_property(&[gtk::accessible::Property::Label(&labels::safe_label(
                    &pin.page.title,
                ))]);
        } else {
            native
                .activate
                .reset_property(gtk::AccessibleProperty::Label);
        }
    }

    fn snapshot_page(&self) -> Option<PinnedPage> {
        // Pinning saves only the committed main document URL and does not
        // suspend its view. Subresources, animation and ongoing media need
        // not finish. Never persist a pending navigation or a POST response.
        if !self.pin_committed_safe.get() {
            return None;
        }
        let browser = self.browser.borrow();
        let view = browser.as_ref()?.widget();
        // A committed HTTP page, not a pending navigation or download target.
        let item = view.back_forward_list()?.current_item()?;
        let url = view.uri()?.to_string();
        if item.uri()?.as_str() != url {
            return None;
        }
        let mut title = String::new();
        for ch in self.title.borrow().chars().filter(|c| !c.is_control()) {
            if title.len() + ch.len_utf8() > 512 {
                break;
            }
            title.push(ch);
        }
        let page = PinnedPage {
            profile: self.identity.id,
            mode: self.identity.mode,
            url,
            title,
            icon: self.icon.snapshot(),
        };
        page.valid().then_some(page)
    }

    pub(super) fn can_pin(&self) -> bool {
        self.identity.root.is_some() && self.snapshot_page().is_some()
    }

    pub(super) fn can_hibernate(&self) -> bool {
        // Manual hibernation restores only the verified pinned URL, never
        // the native history. Earlier POSTs still protect automatic discard.
        self.is_pinned()
            && !self.hibernated.get()
            && (self.pin_committed_safe.get() || self.suspended.borrow().is_some())
    }

    fn store(&self) -> Option<PinnedStore> {
        Some(PinnedStore::new(self.identity.root.as_ref()?))
    }
}

impl Inner {
    pub(super) fn reorder_tabs(&self) {
        let tabs = self.tabs.reorder_pins();
        self.chrome_changed();
        let Some(native) = &self.ui.controls else {
            return;
        };
        let mut previous: Option<&gtk::Box> = None;
        for tab in tabs.iter() {
            native
                .tabs
                .reorder_child_after(&tab.native().segment, previous);
            previous = Some(&tab.native().segment);
        }
        self.sync_tab_separators();
    }

    pub(super) fn sync_tab_separators(&self) {
        if self.ui.controls.is_none() {
            return;
        };
        let tabs = self.tabs.entries();
        for (index, tab) in tabs.iter().enumerate() {
            let between_pins =
                tab.is_pinned() && tabs.get(index + 1).is_some_and(|next| next.is_pinned());
            tab.native().separator.set_visible(!between_pins);
            tab.native()
                .separator
                .set_opacity(if self.tabs.active() == Some(tab.id) {
                    0.0
                } else {
                    1.0
                });
        }
    }

    fn pin_error(&self) {
        self.notice(|catalog| catalog.browser_ui_pin_save_failed.as_ref());
    }

    pub(super) fn toggle_pin(self: &Rc<Self>, id: u64) {
        let Some(tab) = self.tab(id) else { return };
        let Some(config) = self.current() else { return };
        tab.dismiss_menu();
        if !config.catalog_available {
            self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
            return;
        }
        if tab.is_pinned() {
            if !self.forget_pin(&tab) {
                return;
            }
            // Unpin a dormant page without losing the saved address. It
            // becomes an ordinary, unloaded tab with its address editable.
            tab.hibernated.set(false);
        } else {
            let Some(page) = tab.snapshot_page() else {
                self.notice(|catalog| catalog.browser_ui_pin_unsafe_page.as_ref());
                return;
            };
            if !page.matches_profile(&config.profiles) {
                self.pin_error();
                return;
            }
            let Some(store) = tab.store() else {
                self.pin_error();
                return;
            };
            let Ok(pin) = store.insert(page) else {
                self.pin_error();
                return;
            };
            tab.pin.replace(Some(pin));
        }
        tab.show_pin(config.text_scale_millis);
        self.reorder_tabs();
    }

    /// Explicit close/unpin is transactional. Retiring the browser does not
    /// call this and leaves the records available in the next host.
    pub(super) fn forget_pin(&self, tab: &Tab) -> bool {
        let Some(pin) = tab.pin.borrow().clone() else {
            return true;
        };
        if !self.catalog_available() {
            self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
            return false;
        }
        if tab.store().is_none_or(|store| store.remove(&pin).is_err()) {
            self.pin_error();
            return false;
        }
        tab.pin.take();
        true
    }

    fn update_pin(&self, tab: &Tab, page: PinnedPage) -> bool {
        let Some(previous) = tab.pin.borrow().clone() else {
            return false;
        };
        if previous.page == page {
            return true;
        }
        let Some(store) = tab.store() else {
            return false;
        };
        match store.replace(&previous, page) {
            Ok(pin) => {
                tab.pin.replace(Some(pin));
                true
            }
            Err(_) => false,
        }
    }

    /// Follow completed safe navigation in an explicitly pinned tab.
    /// Title and icon changes alone never write persistent data.
    pub(super) fn refresh_pin(&self, tab: &Tab) {
        if !tab.is_pinned() || !self.catalog_available() {
            return;
        }
        if let Some(page) = tab.snapshot_page() {
            if !self.update_pin(tab, page) {
                self.pin_error();
            }
            if let Some(config) = self.current() {
                tab.show_pin(config.text_scale_millis);
            }
        }
    }

    pub(super) fn hibernate_pin(self: &Rc<Self>, id: u64) {
        let Some(tab) = self.tab(id) else { return };
        if !self.catalog_available() {
            self.notice(|catalog| catalog.browser_ui_profile_unavailable.as_ref());
            return;
        }
        if !tab.can_hibernate() {
            return;
        }
        tab.dismiss_menu();
        // Suspend verifies native loading, recording, audio and transfer
        // safety. Drop this temporary state, the WebView and its session; do
        // not keep a suspended WebKit history in manually dormant pins.
        if let Some(browser) = tab.browser.borrow().clone() {
            if browser.suspend().is_none() {
                self.notice(|catalog| catalog.browser_ui_hibernate_busy.as_ref());
                return;
            }
            let Some(page) = tab.snapshot_page() else {
                self.notice(|catalog| catalog.browser_ui_hibernate_unsafe_page.as_ref());
                return;
            };
            if !self.update_pin(&tab, page) {
                self.pin_error();
                return;
            }
        } else if tab.suspended.borrow().is_none() {
            return;
        }
        let Some(pin) = tab.pin.borrow().clone() else {
            return;
        };
        let active = self.tabs.active() == Some(id);
        if active {
            let ordinary = self
                .tabs
                .entries()
                .iter()
                .find(|other| other.id != id && !other.is_pinned())
                .map(|other| other.id);
            if let Some(ordinary) = ordinary {
                self.select(ordinary);
            } else if let Some(c) = self.current() {
                self.add_tab(c.profiles.default_id());
            }
        }
        self.cancel_upload(Some(id));
        tab.ticket.set(tab.ticket.get().wrapping_add(1));
        tab.suspended.take();
        if let Some(browser) = tab.browser.take() {
            tab.page.remove(browser.widget());
        }
        tab.set_home_draft(&pin.page.url);
        tab.hibernated.set(true);
        // Explicit hibernation releases the native session when no other
        // loaded page needs it, even if the profile has a blank tab.
        self.park_idle_session(&tab.identity, false);
        tab.icon.set_loading(false);
        if let Some(c) = self.current() {
            tab.show_pin(c.text_scale_millis);
        }
        self.chrome_changed();
        self.sync_memory_timer();
        self.notice(|catalog| catalog.browser_ui_tab_hibernated.as_ref());
    }

    /// Called before adding the startup blank tab. Loading records never
    /// creates a WebView or selects/loads a dormant page.
    pub(in crate::panel) fn restore_pins(self: &Rc<Self>) {
        let Some(config) = self.current() else { return };
        if !config.catalog_available {
            return;
        }
        let Some(root) = config.profile_root.clone() else {
            return;
        };
        if self.pins_loaded_root.borrow().as_ref() == Some(&root) {
            return;
        }
        let store = PinnedStore::new(&root);
        self.pins_loaded_root.replace(Some(root.clone()));
        let Ok(pins) = store.load() else {
            self.pin_error();
            return;
        };
        for pin in pins {
            if !pin.page.matches_profile(&config.profiles) {
                continue;
            }
            let profile = pin.page.profile.and_then(|id| config.profiles.get(id));
            let identity = Identity {
                root: Some(root.clone()),
                id: pin.page.profile,
                mode: pin.page.mode,
            };
            let tab = self.make_tab(
                identity,
                profile.map(|p| (p.name(), p.color())),
                &config.language,
                false,
            );
            tab.set_title(&labels::safe_label(&pin.page.title));
            tab.set_home_draft(&pin.page.url);
            tab.icon.restore(pin.page.icon.as_deref());
            tab.pin.replace(Some(pin));
            tab.hibernated.set(true);
            tab.show_pin(config.text_scale_millis);
        }
        self.reorder_tabs();
    }
}
