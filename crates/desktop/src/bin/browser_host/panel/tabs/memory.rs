//! Suspend inactive tabs without interrupting active or protected sessions.
use super::*;
impl Inner {
    pub(in crate::panel) fn sync_memory_timer(self: &Rc<Self>) {
        let should_run = self
            .current()
            .is_some_and(|c| c.enabled && c.catalog_available && c.memory_saver.is_some())
            && self
                .tabs
                .entries()
                .iter()
                .any(|tab| tab.browser.borrow().is_some());
        if !should_run {
            if let Some(timer) = self.memory_timer.borrow_mut().take() {
                timer.remove();
            }
            return;
        }
        if self.memory_timer.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let timer = gtk::glib::timeout_add_local(Duration::from_secs(30), move || {
                let Some(panel) = weak.upgrade() else {
                    return gtk::glib::ControlFlow::Break;
                };
                panel.sweep_memory(Instant::now());
                if !panel
                    .tabs
                    .entries()
                    .iter()
                    .any(|tab| tab.browser.borrow().is_some())
                {
                    panel.memory_timer.borrow_mut().take();
                    return gtk::glib::ControlFlow::Break;
                }
                gtk::glib::ControlFlow::Continue
            });
            self.memory_timer.replace(Some(timer));
        }
    }

    pub(super) fn restore_suspended(self: &Rc<Self>, tab: &Rc<Tab>) {
        if !self.enabled() || !self.catalog_available() || tab.pending_navigation.get().is_some() {
            return;
        }
        let Some(key) = self.filter_key() else {
            return;
        };
        let id = tab.id;
        let generation = self.generation.get();
        let epoch = self.catalog_epoch.get();
        let ticket = tab.ticket.get().wrapping_add(1);
        tab.ticket.set(ticket);
        let pending = external::PendingNavigation::new(self, tab, ticket);
        let weak = Rc::downgrade(self);
        self.spawn_work(async move {
            let _pending = pending;
            let Some(panel) = weak.upgrade() else {
                return;
            };
            let current = || {
                panel.enabled()
                    && panel.catalog_available()
                    && panel.catalog_epoch.get() == epoch
                    && panel.work_is_current(generation, &key)
                    && panel.tabs.active() == Some(id)
                    && panel.tab(id).is_some_and(|tab| tab.ticket.get() == ticket)
            };
            let _gate = panel.gate.lock().await;
            if !current() {
                return;
            }
            // The suspended session may still be protected by a previous
            // region. Install the authorized group before restoring history.
            if panel.protection(&key, generation).await.is_err() {
                if current() {
                    panel
                        .notice(|catalog| catalog.browser_ui_navigation_protection_failed.as_ref());
                }
                return;
            }
            if !current() {
                return;
            }
            let Some(tab) = panel.tab(id) else {
                return;
            };
            let restored = tab
                .suspended
                .borrow()
                .as_ref()
                .and_then(SuspendedTab::restore);
            if let Some(browser) = restored {
                tab.suspended.take();
                panel.attach(&tab, browser);
                if let Some(browser) = tab.browser.borrow().as_ref() {
                    browser.load_restored_page();
                }
            } else {
                panel.notice(|catalog| catalog.browser_ui_restore_tab_failed.as_ref());
            }
        });
    }

    pub(in crate::panel) fn sweep_memory(&self, now: Instant) -> usize {
        let Some(timeout) = self
            .current()
            .filter(|c| c.enabled && !c.blocked && c.catalog_available)
            .and_then(|c| c.memory_saver)
        else {
            return 0;
        };
        let mut count = 0;
        for tab in self.tabs.entries().clone() {
            if !idle_eligible(
                self.tabs.active() == Some(tab.id),
                tab.interacted.get() || tab.non_get_navigation.get(),
                now.saturating_duration_since(tab.last_activity.get()),
                timeout,
            ) {
                continue;
            }
            let Some(browser) = tab.browser.borrow().clone() else {
                continue;
            };
            let Some(snapshot) = browser.suspend() else {
                continue;
            };
            if let Some(uri) = browser.widget().uri() {
                tab.set_home_draft(&uri);
            }
            tab.suspended.replace(Some(snapshot));
            tab.browser.take();
            tab.chrome_cache.take();
            tab.icon.set_loading(false);
            tab.page.remove(browser.widget());
            count += 1;
        }
        if count != 0 {
            self.chrome_changed();
        }
        count
    }
}
pub(super) fn idle_eligible(
    active: bool,
    protected: bool,
    idle: Duration,
    timeout: Duration,
) -> bool {
    !active && !protected && idle >= timeout
}
