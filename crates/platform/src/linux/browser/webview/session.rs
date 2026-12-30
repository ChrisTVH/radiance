//! An isolated WebKit network session and its persistent or ephemeral storage.
use super::{
    Browser, BrowserError, Download, PreparedFilter, ProfileLease, SessionResources, create_view,
    downloads,
};
use std::{
    cell::{Cell, RefCell},
    io,
    rc::Rc,
    time::Duration,
};
use webkit6::gio::prelude::CancellableExt;
use webkit6::{
    NetworkSession, TLSErrorsPolicy, UserContentManager, WebContext, WebsiteDataTypes, gio, glib,
};

// Keep ordinary HTTP cache useful across launches. This is a high-water
// check, not a hard quota: WebKit owns eviction and reports the size.
const DISK_CACHE_HIGH_WATER: u64 = 256 * 1024 * 1024;
const CACHE_CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

pub(super) struct SharedSession {
    context: WebContext,
    network: NetworkSession,
    manager: UserContentManager,
    scriptlet: RefCell<Option<webkit6::UserScript>>,
    resources: Rc<SessionResources>,
    cache_timer: RefCell<Option<glib::SourceId>>,
    cache_cancel: RefCell<Option<gio::Cancellable>>,
}

impl Drop for SharedSession {
    fn drop(&mut self) {
        if let Some(timer) = self.cache_timer.take() {
            timer.remove();
        }
        if let Some(cancel) = self.cache_cancel.take() {
            cancel.cancel();
        }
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
            profile_lease: profile_lease.map(std::sync::Arc::new),
            active_downloads: Cell::new(0),
        });
        downloads::install(&session, &context, Rc::clone(&resources), on_download);
        let session = Rc::new(Self {
            context,
            network: session,
            manager,
            scriptlet: RefCell::new(scriptlet),
            resources,
            cache_timer: RefCell::new(None),
            cache_cancel: RefCell::new(None),
        });
        session.schedule_disk_cache_check();
        Ok(session)
    }

    fn schedule_disk_cache_check(self: &Rc<Self>) {
        if self.is_ephemeral() {
            return;
        }
        // Do not add work to startup or keep a session alive solely to
        // maintain its cache. Start only after the actual browser is open.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(20), move || {
            if let Some(session) = weak.upgrade() {
                session.check_disk_cache();
            }
        });
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local(CACHE_CHECK_INTERVAL, move || {
            let Some(session) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            session.check_disk_cache();
            glib::ControlFlow::Continue
        });
        self.cache_timer.replace(Some(timer));
    }

    fn check_disk_cache(self: &Rc<Self>) {
        if self.has_downloads() || self.is_ephemeral() || self.cache_cancel.borrow().is_some() {
            return;
        }
        let Some(manager) = self.network.website_data_manager() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let removal = manager.clone();
        let cancel = gio::Cancellable::new();
        let fetch_cancel = cancel.clone();
        self.cache_cancel.replace(Some(cancel.clone()));
        let resources = Rc::clone(&self.resources);
        manager.fetch(
            WebsiteDataTypes::DISK_CACHE,
            Some(&fetch_cancel),
            move |result| {
                // Retain only the native resource lease while WebKit completes;
                // never keep the whole session or its tabs alive for maintenance.
                let Some(session) = weak.upgrade() else {
                    return;
                };
                let should_trim = result.is_ok_and(|entries| {
                    over_cache_budget(
                        entries
                            .iter()
                            .map(|entry| entry.size(WebsiteDataTypes::DISK_CACHE)),
                    )
                });
                if session.has_downloads() || !should_trim || cancel.is_cancelled() {
                    session.cache_cancel.take();
                    return;
                }
                let (done, completion) = tokio::sync::oneshot::channel();
                clear_http_cache(&removal, &cancel, move |result| {
                    let _ = done.send(result);
                });
                glib::MainContext::ref_thread_default().spawn_local(async move {
                    let _lease = resources;
                    let _ = completion.await;
                    if let Some(session) = weak.upgrade() {
                        session.cache_cancel.take();
                    }
                });
            },
        );
    }
    pub(super) fn manager(&self) -> &UserContentManager {
        &self.manager
    }
    pub(super) fn persistent_data_lease(&self) -> Option<std::sync::Arc<ProfileLease>> {
        self.resources.profile_lease.clone()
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

pub(super) fn clear_http_cache(
    manager: &webkit6::WebsiteDataManager,
    cancel: &gio::Cancellable,
    callback: impl FnOnce(Result<(), glib::Error>) + Send + 'static,
) {
    // HTTP disk cache is regenerable. Never touch cookies, local
    // storage, service workers, DOM cache, credentials or icons.
    manager.clear(
        WebsiteDataTypes::DISK_CACHE,
        glib::TimeSpan::from_microseconds(0),
        Some(cancel),
        callback,
    );
}

fn over_cache_budget(sizes: impl IntoIterator<Item = u64>) -> bool {
    sizes.into_iter().fold(0_u64, u64::saturating_add) > DISK_CACHE_HIGH_WATER
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_budget_saturates_and_preserves_useful_cache() {
        assert!(!over_cache_budget([128 * 1024 * 1024, 128 * 1024 * 1024]));
        assert!(over_cache_budget([DISK_CACHE_HIGH_WATER, 1]));
        assert!(over_cache_budget([u64::MAX, 1]));
    }
}
