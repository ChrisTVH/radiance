//! Retire only the terminated WebKit document. No URL is automatically replayed.
use super::*;
use radiance_desktop::browser_bridge::{CHROME_ADDRESS_LIMIT, WebProcessExit};

impl Inner {
    pub(super) fn web_process_terminated(
        self: &Rc<Self>,
        id: u64,
        view: &webkit::WebView,
        reason: webkit::WebProcessTerminationReason,
    ) {
        let Some(tab) = self.tab(id).filter(|_| self.owns_view(id, view)) else {
            return;
        };
        tab.revoke_source_document(view);
        let active = self.tabs.active() == Some(id);
        if active {
            self.source_invalidated();
            self.invalidate_selection();
        }
        self.cancel_upload(Some(id));
        if self.retiring.get() || self.owner_gone.get() {
            return;
        }
        let reason = match reason {
            webkit::WebProcessTerminationReason::Crashed => WebProcessExit::Crash,
            webkit::WebProcessTerminationReason::ExceededMemoryLimit => WebProcessExit::MemoryLimit,
            webkit::WebProcessTerminationReason::TerminatedByApi => WebProcessExit::Requested,
            _ => WebProcessExit::Other,
        };
        (self.on_event)(crate::panel::PanelEvent::WebProcessTerminated { tab: id, reason });

        // Keep only an already authenticated saved pin, or a safe committed
        // address as an editable draft. Never save a new URL from a dead view.
        let pin = tab.pin.borrow().clone();
        let draft = pin.as_ref().map_or_else(
            || {
                view.uri()
                    .filter(|url| {
                        tab.pin_committed_safe.get()
                            && url.len() <= CHROME_ADDRESS_LIMIT
                            && !url.chars().any(char::is_control)
                            && (url.starts_with("https://") || url.starts_with("http://"))
                    })
                    .map_or_else(String::new, |url| url.to_string())
            },
            |pin| pin.page.url.clone(),
        );
        tab.dismiss_menu();
        tab.ticket.set(tab.ticket.get().wrapping_add(1));
        tab.pending_navigation.take();
        tab.suspended.take();
        tab.pin_committed_safe.set(false);
        tab.pin_main_response.set(None);
        tab.interacted.set(false);
        tab.non_get_navigation.set(false);
        tab.popup_opener.take();
        // Relinquish document ownership before widget destruction can emit
        // reentrant signals. Native download offers retain their own leases.
        let detached = tab.browser.take();
        if let Some(browser) = detached {
            tab.page.remove(browser.widget());
        }
        tab.set_home_draft(&draft);
        tab.hibernated.set(pin.is_some());
        if let Some(pin) = pin.as_ref() {
            tab.set_title(&pin.page.title);
            tab.icon.restore(pin.page.icon.as_deref());
        } else {
            tab.set_title("");
            tab.icon.update(None, false);
        }
        tab.icon.set_loading(false);
        if let Some(config) = self.current() {
            tab.show_pin(config.text_scale_millis);
        }
        let _ = self.ensure_home(&tab);
        // A failed pin is dormant. Prefer an existing local blank without
        // waking another suspended page; otherwise keep this dormant tab as
        // Home until the user deliberately selects or navigates.
        if active && pin.is_some() {
            let blank = self
                .tabs
                .entries()
                .iter()
                .find(|other| {
                    other.id != id
                        && !other.is_pinned()
                        && other.browser.borrow().is_none()
                        && other.suspended.borrow().is_none()
                        && other.pending_navigation.get().is_none()
                })
                .map(|other| other.id);
            if let Some(blank) = blank {
                self.select(blank);
            } else if let Some(config) = self.current() {
                let _ = self.add_tab(config.profiles.default_id());
            }
        }
        self.park_idle_session(&tab.identity, false);
        self.update_view(&tab, true);
        self.chrome_changed();
        self.sync_memory_timer();
        if active {
            self.notice(|catalog| catalog.browser_web_process_terminated.as_ref());
        }
    }
}
