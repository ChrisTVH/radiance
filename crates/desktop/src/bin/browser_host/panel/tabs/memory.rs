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
            tab.suspended.replace(Some(snapshot));
            tab.browser.take();
            tab.icon.set_loading(false);
            tab.page.remove(browser.widget());
            count += 1;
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
