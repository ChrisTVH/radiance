//! Build public filter lists off the GTK thread and activate only verified updates.
use super::Inner;
use radiance_browser::{
    BlockingRules, FilterCatalog, FilterContentKey, FilterCoverage, FilterLanguage, PopupRules,
    PreparedFilter,
    gtk::{gio, glib},
    prepare_protection_cached,
    webkit::prelude::*,
};
use radiance_desktop::browser_bridge::FilterRegion;
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Key(pub FilterRegion, pub Option<PathBuf>);
impl Key {
    fn filter_language(&self) -> FilterLanguage {
        match self.0 {
            FilterRegion::English => FilterLanguage::English,
            FilterRegion::Spanish => FilterLanguage::Spanish,
        }
    }

    fn directory(&self) -> Option<PathBuf> {
        self.1.as_ref().map(|p| p.join("browser-filters"))
    }
}
pub(super) struct Ready {
    pub key: Key,
    pub filter: PreparedFilter,
    popup: Arc<PopupRules>,
    content: FilterContentKey,
    coverage: FilterCoverage,
    rejected: Option<FilterContentKey>,
    next_check: Option<Instant>,
}
impl Inner {
    pub(super) fn filter_key(&self) -> Option<Key> {
        if !self.enabled() || self.tabs.entries().is_empty() {
            return None;
        }
        self.config
            .borrow()
            .as_ref()
            .map(|c| Key(c.filter_region, c.profile_root.clone()))
    }

    pub(super) fn work_is_current(&self, generation: u64, key: &Key) -> bool {
        self.generation.get() == generation && self.filter_key().as_ref() == Some(key)
    }

    fn start_refresh_timer(self: &Rc<Self>) {
        if self.refresh_timer.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local(Duration::from_secs(60), move || {
            let Some(panel) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            panel.refresh_subscriptions();
            glib::ControlFlow::Continue
        });
        self.refresh_timer.replace(Some(timer));
    }

    // The caller serializes session initialization and filter switches with gate.
    pub(super) async fn protection(
        self: &Rc<Self>,
        key: &Key,
        generation: u64,
    ) -> Result<PreparedFilter, ()> {
        if !self.work_is_current(generation, key) {
            return Err(());
        }
        let cached = self
            .ready
            .borrow()
            .as_ref()
            .filter(|r| &r.key == key)
            .map(|r| r.filter.clone());
        if let Some(filter) = cached {
            self.refresh_subscriptions();
            return Ok(filter);
        }
        let language = key.filter_language();
        let directory = key.directory();
        let has_cache = directory.is_some();
        let native_directory = directory.clone();
        let cancel = self.filter_cancel.borrow().clone();
        let worker_cancel = cancel.clone();
        let (mut content, mut coverage, mut rejected, rules, bundled_key, bundled_coverage) =
            gio::spawn_blocking(move || {
                if worker_cancel.load(Ordering::Relaxed) {
                    return Err(());
                }
                let bundled = FilterCatalog::bundled_content_key(language);
                let bundled_coverage = FilterCatalog::bundled_coverage(language);
                if let Some(directory) = directory {
                    let catalog = FilterCatalog::load(&directory, language);
                    let key = catalog.content_key();
                    if worker_cancel.load(Ordering::Relaxed) {
                        return Err(());
                    }
                    if let Ok(rules) = catalog.cached_rules() {
                        return Ok((
                            key,
                            catalog.coverage(),
                            None,
                            rules,
                            bundled,
                            bundled_coverage,
                        ));
                    }
                    return BlockingRules::bundled(language)
                        .map(|rules| {
                            (
                                bundled,
                                bundled_coverage,
                                Some(key),
                                rules,
                                bundled,
                                bundled_coverage,
                            )
                        })
                        .map_err(|_| ());
                }
                BlockingRules::bundled(language)
                    .map(|rules| {
                        (
                            bundled,
                            bundled_coverage,
                            None,
                            rules,
                            bundled,
                            bundled_coverage,
                        )
                    })
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| ())??;
        let current = || self.work_is_current(generation, key) && !cancel.load(Ordering::Relaxed);
        if !current() {
            return Err(());
        }
        let (filter, popup) =
            match prepare_protection_cached(&rules, native_directory.as_deref()).await {
                Ok(filter) => (filter, rules.popup_rules()),
                Err(_) if has_cache && current() && content != bundled_key => {
                    rejected = Some(content);
                    content = bundled_key;
                    coverage = bundled_coverage;
                    let bundled = gio::spawn_blocking(move || BlockingRules::bundled(language))
                        .await
                        .map_err(|_| ())?
                        .map_err(|_| ())?;
                    if !current() {
                        return Err(());
                    }
                    let filter = prepare_protection_cached(&bundled, native_directory.as_deref())
                        .await
                        .map_err(|_| ())?;
                    (filter, bundled.popup_rules())
                }
                Err(_) => return Err(()),
            };
        if !current() {
            return Err(());
        }
        self.install(&filter);
        self.ready.replace(Some(Ready {
            key: key.clone(),
            filter: filter.clone(),
            popup,
            content,
            coverage,
            rejected,
            next_check: None,
        }));
        if let Some(config) = self.current() {
            for tab in self.tabs.entries().iter() {
                tab.labels(&config.language, true);
            }
        }
        self.start_refresh_timer();
        self.refresh_subscriptions();
        Ok(filter)
    }

    pub(super) fn blocks_popup(&self, opener: &str, target: &str, method: &str) -> bool {
        self.ready
            .borrow()
            .as_ref()
            .is_some_and(|ready| ready.popup.blocks(opener, target, method))
    }

    fn install(&self, filter: &PreparedFilter) {
        let mut installed = std::collections::HashSet::new();
        self.sessions.install(filter, &mut installed);
        for tab in self.tabs.entries().iter() {
            if let Some(browser) = tab.browser.borrow().as_ref()
                && browser
                    .widget()
                    .user_content_manager()
                    .is_none_or(|m| installed.insert(m.as_ptr() as usize))
            {
                browser.activate_filters(filter.clone());
            } else if let Some(suspended) = tab.suspended.borrow().as_ref()
                && installed.insert(suspended.content_manager().as_ptr() as usize)
            {
                suspended.activate_filters(filter.clone());
            }
        }
    }

    #[cfg(test)]
    pub(super) fn refresh_filters_for_test(self: &Rc<Self>) {
        if let Some(active) = self.ready.borrow_mut().as_mut() {
            active.next_check = None;
        }
        self.refresh_subscriptions();
    }

    #[cfg(test)]
    pub(super) fn installed_content_for_test(&self) -> Option<FilterContentKey> {
        self.ready.borrow().as_ref().map(|ready| ready.content)
    }

    pub(super) fn refresh_subscriptions(self: &Rc<Self>) {
        if !self.enabled() {
            return;
        }
        let generation = self.generation.get();
        let (key, installed, installed_coverage, rejected) = {
            let mut active = self.ready.borrow_mut();
            let Some(active) = active.as_mut() else {
                return;
            };
            if active.key.1.is_none() || active.next_check.is_some_and(|time| Instant::now() < time)
            {
                return;
            }
            active.next_check = Some(Instant::now() + FilterCatalog::REFRESH_INTERVAL);
            (
                active.key.clone(),
                active.content,
                active.coverage,
                active.rejected,
            )
        };
        let weak = Rc::downgrade(self);
        let cancel = self.filter_cancel.borrow().clone();
        self.spawn_work(async move {
            let Some(directory) = key.directory() else {
                return;
            };
            let language = key.filter_language();
            let native_directory = directory.clone();
            let worker_cancel = cancel.clone();
            let Ok(Some((mut catalog, update, content, coverage, disk_rules))) =
                gio::spawn_blocking(move || {
                    if worker_cancel.load(Ordering::Relaxed) {
                        return None;
                    }
                    let catalog = FilterCatalog::load(&directory, language);
                    let update = catalog
                        .prepare_update_cancellable(false, &worker_cancel)
                        .ok()
                        .flatten();
                    if worker_cancel.load(Ordering::Relaxed) {
                        return None;
                    }
                    let content = update
                        .as_ref()
                        .map_or_else(|| catalog.content_key(), |u| u.content_key());
                    let coverage = update
                        .as_ref()
                        .map_or_else(|| catalog.coverage(), |u| u.coverage());
                    if !coverage.covers(installed_coverage) {
                        // An incomplete recovery may be usable at startup, but
                        // cannot replace the last verified active subscriptions.
                        return None;
                    }
                    let needs_native = content != installed && rejected != Some(content);
                    if needs_native
                        && !catalog.has_snapshot()
                        && update.as_ref().and_then(|u| u.rules()).is_none()
                    {
                        // Missing/corrupt disk state is not a previously verified
                        // publication. Retain the live filter instead of downgrading.
                        return None;
                    }
                    // A metadata-only refresh or another instance's publication may
                    // have no candidate rules even though this panel is out of date.
                    let disk_rules =
                        if needs_native && update.as_ref().and_then(|u| u.rules()).is_none() {
                            catalog.cached_rules().ok()
                        } else {
                            None
                        };
                    Some((catalog, update, content, coverage, disk_rules))
                })
                .await
            else {
                return;
            };
            let Some(panel) = weak.upgrade() else {
                return;
            };
            let _guard = panel.gate.lock().await;
            let current =
                || panel.work_is_current(generation, &key) && !cancel.load(Ordering::Relaxed);
            if !current() {
                return;
            }
            let needs_native = content != installed && rejected != Some(content);
            let replacement = if needs_native {
                let candidate = update
                    .as_ref()
                    .and_then(|u| u.rules())
                    .or(disk_rules.as_ref());
                let prepared = if let Some(rules) = candidate {
                    prepare_protection_cached(rules, Some(&native_directory))
                        .await
                        .ok()
                        .map(|filter| (filter, rules.popup_rules()))
                } else {
                    None
                };
                if !current() {
                    return;
                }
                let Some(filter) = prepared else {
                    if let Some(active) = panel.ready.borrow_mut().as_mut().filter(|r| r.key == key)
                    {
                        active.rejected = Some(content);
                    }
                    return;
                };
                Some(filter)
            } else {
                // Never publish a previously rejected candidate simply
                // because its content was seen before.
                if content != installed && update.as_ref().is_some_and(|u| u.rules().is_some()) {
                    return;
                }
                None
            };
            if !current() {
                return;
            }
            let delay = update
                .as_ref()
                .map_or_else(|| catalog.refresh_delay(), |u| u.refresh_delay());
            // An unavailable source may remain due; avoid continuously retrying
            // failed providers while the browser remains open.
            let delay = if delay.is_zero() {
                FilterCatalog::REFRESH_INTERVAL
            } else {
                delay
            };
            let deadline = Instant::now() + delay;
            if let Some(update) = update {
                let worker_cancel = cancel.clone();
                let Ok(true) = gio::spawn_blocking(move || {
                    !worker_cancel.load(Ordering::Relaxed)
                        && catalog.commit_verified(update).is_ok()
                })
                .await
                else {
                    // A concurrent publication is harmless; pick it up on the
                    // next navigation or timer rather than activating a stale candidate.
                    if let Some(active) = panel.ready.borrow_mut().as_mut().filter(|r| r.key == key)
                    {
                        active.next_check = None;
                    }
                    return;
                };
            }
            if let Some((filter, popup)) = replacement
                && current()
            {
                panel.install(&filter);
                panel.ready.replace(Some(Ready {
                    key,
                    filter,
                    popup,
                    content,
                    coverage,
                    rejected: None,
                    next_check: Some(deadline),
                }));
            } else if current()
                && let Some(active) = panel.ready.borrow_mut().as_mut().filter(|r| r.key == key)
            {
                active.next_check = Some(deadline);
            }
        });
    }
}
