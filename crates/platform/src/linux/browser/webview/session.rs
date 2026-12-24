//! An isolated WebKit network session and its persistent or ephemeral storage.
use super::{
    Browser, BrowserError, Download, PreparedFilter, ProfileLease, SessionResources, create_view,
    downloads,
};
use std::{
    cell::{Cell, RefCell},
    io,
    rc::Rc,
};
use webkit6::{NetworkSession, TLSErrorsPolicy, UserContentManager, WebContext};

pub(super) struct SharedSession {
    context: WebContext,
    network: NetworkSession,
    manager: UserContentManager,
    scriptlet: RefCell<Option<webkit6::UserScript>>,
    resources: Rc<SessionResources>,
}

impl Drop for SharedSession {
    fn drop(&mut self) {
        // Close the native favicon database before releasing the lease.
        // Existing icons stay stored; ordinary unmount remains mandatory.
        if let Some(manager) = self.network.website_data_manager() {
            manager.set_favicons_enabled(false);
        }
    }
}

impl SharedSession {
    pub(super) fn new(
        prepared: PreparedFilter,
        profile_lease: Option<ProfileLease>,
        on_download: impl Fn(&Download, &str) + 'static,
    ) -> Result<Rc<Self>, BrowserError> {
        let PreparedFilter {
            store: filter_store,
            filters,
            scriptlet,
        } = prepared;
        // Avoid the process-wide default WebContext: its process pool can outlive tabs.
        let context = WebContext::new();
        let manager = UserContentManager::new();
        for filter in filters {
            manager.add_filter(&filter);
        }
        if let Some(script) = scriptlet.as_ref() {
            manager.add_script(script);
        }

        let session = if let Some(lease) = &profile_lease {
            let invalid_path = || {
                BrowserError::ProfileStorage(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "browser profile is not valid UTF-8",
                ))
            };
            let data = lease.data.to_str().ok_or_else(invalid_path)?;
            let cache = lease.cache.to_str().ok_or_else(invalid_path)?;
            let cookies = lease.cookies.to_str().ok_or_else(invalid_path)?;
            let session = NetworkSession::new(Some(data), Some(cache));
            let manager = session.cookie_manager().ok_or_else(|| {
                BrowserError::ProfileStorage(io::Error::other("no native cookie manager"))
            })?;
            manager.set_persistent_storage(cookies, webkit6::CookiePersistentStorage::Sqlite);
            session
        } else {
            NetworkSession::new_ephemeral()
        };
        // WebKit resolves and caches page icons within this network session;
        // an ephemeral data manager keeps its new icons in memory only.
        if let Some(manager) = session.website_data_manager() {
            manager.set_favicons_enabled(true);
        }
        session.set_tls_errors_policy(TLSErrorsPolicy::Fail);
        session.set_persistent_credential_storage_enabled(false);
        let resources = Rc::new(SessionResources {
            filter_store: RefCell::new(filter_store),
            _profile_lease: profile_lease,
            active_downloads: Cell::new(0),
        });
        downloads::install(&session, &context, Rc::clone(&resources), on_download);
        Ok(Rc::new(Self {
            context,
            network: session,
            manager,
            scriptlet: RefCell::new(scriptlet),
            resources,
        }))
    }
    pub(super) fn manager(&self) -> &UserContentManager {
        &self.manager
    }
    pub(super) fn is_ephemeral(&self) -> bool {
        self.network.is_ephemeral()
    }
    pub(super) fn has_downloads(&self) -> bool {
        self.resources.active_downloads.get() != 0
    }
    pub(super) fn new_tab(self: &Rc<Self>) -> Browser {
        Browser {
            view: create_view(&self.context, &self.network, &self.manager),
            session: Rc::clone(self),
        }
    }

    pub(super) fn activate_filters(&self, prepared: PreparedFilter) {
        self.manager.remove_all_filters();
        for filter in prepared.filters {
            self.manager.add_filter(&filter);
        }
        // Remove only our script; other session content must remain untouched.
        if let Some(old) = self.scriptlet.replace(prepared.scriptlet) {
            self.manager.remove_script(&old);
        }
        if let Some(script) = self.scriptlet.borrow().as_ref() {
            self.manager.add_script(script);
        }
        *self.resources.filter_store.borrow_mut() = prepared.store;
    }
}
