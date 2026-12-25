//! One opening lane per named profile. Keep no WebView in the registry.
use super::{Identity, Inner};
use radiance_browser::{Browser, BrowserSession, PreparedFilter, gtk::glib, webkit::prelude::*};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

#[derive(Default)]
pub(in crate::panel) struct NamedSessions(RefCell<HashMap<u64, (Identity, Rc<Lane>)>>);

#[derive(Default)]
pub(super) struct Lane {
    pub(super) gate: iced::futures::lock::Mutex<()>,
    session: RefCell<Option<BrowserSession>>,
    expiry: RefCell<Option<glib::SourceId>>,
}

impl Lane {
    pub(super) fn new_tab(&self) -> Option<Browser> {
        self.session.borrow().as_ref().map(BrowserSession::new_tab)
    }

    fn cancel_expiry(&self) {
        if let Some(expiry) = self.expiry.take() {
            expiry.remove();
        }
    }

    pub(super) fn remember(&self, browser: &Browser) {
        self.cancel_expiry();
        self.session.replace(Some(browser.session()));
    }

    fn park(self: &Rc<Self>) {
        if self.session.borrow().is_none() || self.expiry.borrow().is_some() {
            return;
        }
        // Bridge a rapid close/open without retaining an unused vault for
        // the life of the host. A transfer can still be joined by a new tab.
        let weak = Rc::downgrade(self);
        let expiry = glib::timeout_add_local(Duration::from_secs(2), move || {
            let Some(lane) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if lane
                .session
                .borrow()
                .as_ref()
                .is_some_and(BrowserSession::has_downloads)
            {
                return glib::ControlFlow::Continue;
            }
            lane.expiry.take();
            lane.session.take();
            glib::ControlFlow::Break
        });
        self.expiry.replace(Some(expiry));
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        if let Some(expiry) = self.expiry.take() {
            expiry.remove();
        }
    }
}

impl NamedSessions {
    pub(super) fn lane(&self, identity: &Identity) -> Option<Rc<Lane>> {
        let id = identity.id?;
        let mut lanes = self.0.borrow_mut();
        let entry = lanes
            .entry(id)
            .or_insert_with(|| (identity.clone(), Rc::default()));
        if entry.0 != *identity {
            *entry = (identity.clone(), Rc::default());
        }
        Some(Rc::clone(&entry.1))
    }

    pub(super) fn reuse_for_blank(&self, identity: &Identity) {
        if let Some(id) = identity.id
            && let Some((key, lane)) = self.0.borrow().get(&id)
            && key == identity
        {
            lane.cancel_expiry();
        }
    }

    pub(in crate::panel) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub(super) fn reconcile(&self, config: &crate::panel::PanelConfig) {
        self.0.borrow_mut().retain(|id, (identity, _)| {
            identity.root == config.profile_root
                && config
                    .profiles
                    .get(*id)
                    .is_some_and(|p| p.mode() == identity.mode)
        });
    }

    pub(in crate::panel) fn install(
        &self,
        filter: &PreparedFilter,
        installed: &mut HashSet<usize>,
    ) {
        for (_, lane) in self.0.borrow().values() {
            if let Some(session) = lane.session.borrow().as_ref()
                && installed.insert(session.content_manager().as_ptr() as usize)
            {
                session.activate_filters(filter.clone());
            }
        }
    }
}

impl Inner {
    pub(super) fn park_idle_session(&self, identity: &Identity, keep_blank: bool) {
        let Some(id) = identity.id else { return };
        if !self.tabs.entries().iter().any(|t| {
            t.identity == *identity
                && !t.hibernated.get()
                && (keep_blank || t.browser.borrow().is_some() || t.suspended.borrow().is_some())
        }) && let Some((key, lane)) = self.sessions.0.borrow().get(&id)
            && key == identity
        {
            lane.park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_browser::ProfileMode;

    #[test]
    fn named_acquisition_is_serial_only_within_one_identity() {
        let pool = NamedSessions::default();
        let identity = Identity {
            root: Some("synthetic".into()),
            id: Some(1),
            mode: ProfileMode::Persistent,
        };
        let first = pool.lane(&identity).unwrap();
        let _opening = first.gate.try_lock().unwrap();
        let sibling = pool.lane(&identity).unwrap();
        assert!(sibling.gate.try_lock().is_none());
        let other = pool
            .lane(&Identity {
                id: Some(2),
                ..identity.clone()
            })
            .unwrap();
        assert!(other.gate.try_lock().is_some());
        assert!(
            pool.lane(&Identity {
                id: None,
                ..identity.clone()
            })
            .is_none()
        );
        let changed = pool
            .lane(&Identity {
                root: Some("other-root".into()),
                ..identity
            })
            .unwrap();
        assert!(!Rc::ptr_eq(&changed, &first));
        pool.clear();
        assert!(pool.0.borrow().is_empty());
    }
}
