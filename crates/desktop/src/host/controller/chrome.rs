//! The Iced chrome owns the empty workspace. A native helper takes the
//! inventory exactly once, only after a user action needs a page.
use super::*;
use crate::host::chrome as ui_chrome;
use radiance_browser::{PinnedStore, PinnedTab, ProfileCatalog};
use radiance_desktop::{
    browser_bridge::{
        ChromeAction, ChromeActionRequest, ChromeBootstrap, ChromeSequence, ChromeSnapshot,
    },
    browser_chrome::cold::{ColdEffect, ColdWorkspace},
};
use std::path::PathBuf;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    root: Option<PathBuf>,
    catalog: ProfileCatalog,
    temporary: bool,
}

struct PinEdit {
    serial: u64,
    source: Source,
    tab: u64,
    expected: PinnedTab,
    close: bool,
}

pub(super) struct Chrome {
    pub state: ui_chrome::State,
    pub snapshot: ChromeSnapshot,
    pub empty_catalog: ProfileCatalog,
    cold: Option<ColdWorkspace>,
    source: Option<Source>,
    loading: Option<(u64, Source)>,
    failed: Option<Source>,
    refresh: bool,
    editing: Option<PinEdit>,
    serial: u64,
    pub pending: Option<ChromeAction>,
    pending_source: Option<Source>,
    bootstrap: Option<ChromeBootstrap>,
    pub acknowledged: bool,
    pub page_pending: Option<(u64, u64)>,
    pub replacement_pending: Option<u64>,
    pub last_sent_action: u64,
    pub measured_page: bool,
    sequence: Option<ChromeSequence>,
    pub notice: Option<Notice>,
    pub host_notice: Option<String>,
    pub crashed_tab: Option<u64>,
}

#[derive(Clone, Copy)]
pub(super) enum Notice {
    Pins,
    Profile,
}

impl Default for Chrome {
    fn default() -> Self {
        Self {
            state: Default::default(),
            snapshot: ChromeSnapshot {
                revision: 1,
                last_action_serial: 0,
                tabs: Vec::new(),
                active: None,
            },
            empty_catalog: Default::default(),
            cold: None,
            source: None,
            loading: None,
            failed: None,
            refresh: false,
            editing: None,
            serial: 0,
            pending: None,
            pending_source: None,
            bootstrap: None,
            acknowledged: false,
            page_pending: None,
            replacement_pending: None,
            last_sent_action: 0,
            measured_page: false,
            sequence: None,
            notice: None,
            host_notice: None,
            crashed_tab: None,
        }
    }
}

impl Chrome {
    fn serial(&mut self) -> u64 {
        self.serial = self
            .serial
            .checked_add(1)
            .expect("chrome operation sequence");
        self.serial
    }

    fn publish_cold(&mut self) {
        if let Some(cold) = &self.cold {
            self.snapshot = cold.snapshot();
        } else {
            self.snapshot = ChromeSnapshot {
                revision: 1,
                last_action_serial: 0,
                tabs: Vec::new(),
                active: None,
            };
        }
        self.state.sync(&self.snapshot);
    }

    pub fn active_page(&self) -> bool {
        self.snapshot.tabs.iter().any(|tab| {
            Some(tab.id) == self.snapshot.active && self.crashed_tab != Some(tab.id) && tab.has_page
        })
    }

    pub fn page_expected(&self) -> bool {
        self.active_page()
            || self
                .snapshot
                .tabs
                .iter()
                .any(|tab| Some(tab.id) == self.snapshot.active && tab.loading)
            || self.page_pending.is_some()
            || self.pending.is_some()
            || self.replacement_pending.is_some()
    }

    pub fn cold_load_failed(&self) -> bool {
        self.failed.is_some()
    }
    pub fn cold_ready(&self) -> bool {
        self.cold.is_some()
            && self.loading.is_none()
            && self.failed.is_none()
            && !self.refresh
            && self.editing.is_none()
    }

    fn reset(&mut self) {
        self.cold = None;
        self.source = None;
        self.loading = None;
        self.failed = None;
        self.refresh = false;
        // An in-flight explicit removal may finish durably. Its completion
        // cannot mutate a new workspace; reload on the next opening instead.
        self.pending = None;
        self.pending_source = None;
        self.bootstrap = None;
        self.acknowledged = false;
        self.page_pending = None;
        self.replacement_pending = None;
        self.last_sent_action = 0;
        self.measured_page = false;
        self.sequence = None;
        self.notice = None;
        self.host_notice = None;
        self.crashed_tab = None;
        self.state.reset();
        self.publish_cold();
    }
}

impl Desktop {
    pub(super) fn chrome_catalog(&self) -> &ProfileCatalog {
        if self.temporary_host || self.app.browser_temporary_session {
            &self.chrome.empty_catalog
        } else {
            self.app
                .browser_profiles
                .as_ref()
                .unwrap_or(&self.chrome.empty_catalog)
        }
    }

    fn chrome_source(&self) -> Option<Source> {
        if self.app.browser_temporary_session {
            return Some(Source {
                root: None,
                catalog: Default::default(),
                temporary: true,
            });
        }
        self.app.browser_catalog_available().then(|| Source {
            root: self.app.browser_profile_root(),
            catalog: self.chrome_catalog().clone(),
            temporary: false,
        })
    }

    fn source_is_current(&self, source: &Source) -> bool {
        if self.app.browser_temporary_session {
            source.temporary && source.root.is_none()
        } else {
            !source.temporary
                && self.app.browser_catalog_available()
                && source.root == self.app.browser_profile_root()
                && self.chrome_catalog() == &source.catalog
        }
    }

    pub(super) fn chrome_catalog_available(&self) -> bool {
        self.temporary_host
            || self.app.browser_temporary_session
            || self.app.browser_catalog_available()
    }

    pub(super) fn chrome_ready(&self) -> bool {
        match self.phase {
            Phase::Light => self.chrome_can_launch(),
            Phase::Native => {
                self.chrome.acknowledged
                    && self.chrome.crashed_tab.is_none()
                    && self
                        .last_config
                        .as_ref()
                        .is_some_and(|c| c.visible && !c.blocked)
            }
            _ => false,
        }
    }

    pub(super) fn chrome_can_launch(&self) -> bool {
        self.chrome.cold_ready()
            && self
                .chrome
                .source
                .as_ref()
                .is_some_and(|source| self.source_is_current(source))
    }

    pub(super) fn cancel_cold_demand(&mut self) {
        self.chrome.pending = None;
        self.chrome.pending_source = None;
        if !self.chrome.page_expected() {
            self.chrome.measured_page = false;
        }
    }

    pub(super) fn invalidate_pending_chrome(&mut self) {
        if self.chrome.pending.is_some()
            && self
                .chrome
                .pending_source
                .as_ref()
                .is_none_or(|source| !self.source_is_current(source))
        {
            self.cancel_cold_demand();
        }
    }

    pub(super) fn chrome_needs_page(&self) -> bool {
        if self.chrome.crashed_tab.is_some()
            && self.chrome.crashed_tab == self.chrome.snapshot.active
        {
            return false;
        }
        self.chrome.page_expected() || self.replacement_navigation.is_some()
    }

    pub(super) fn chrome_notice(&self) -> Option<&str> {
        let catalog = self.app.language.catalog();
        if matches!(
            self.phase,
            Phase::Retiring | Phase::Draining | Phase::Reaping
        ) {
            return Some(catalog.browser_waiting_for_exit.as_ref());
        }
        match self.chrome.notice {
            Some(Notice::Pins) => Some(catalog.browser_ui_pin_save_failed.as_ref()),
            Some(Notice::Profile) => Some(catalog.browser_ui_profile_unavailable.as_ref()),
            None if !self.chrome_needs_page() => self.chrome.host_notice.as_deref(),
            None => None,
        }
    }

    pub(super) fn sync_cold_chrome(&mut self) -> Task<Msg> {
        if !self.app.browser_enabled() || self.app.shutdown_requested {
            if self.phase == Phase::Light {
                self.chrome.reset();
            }
            return Task::none();
        }
        if self.phase != Phase::Light || !self.panel_visible() || self.chrome.editing.is_some() {
            return Task::none();
        }
        if self.chrome.cold_ready()
            && self
                .chrome
                .source
                .as_ref()
                .is_some_and(|source| self.source_is_current(source))
        {
            return Task::none();
        }
        let Some(source) = self.chrome_source() else {
            self.chrome.pending = None;
            self.chrome.notice = Some(Notice::Profile);
            return Task::none();
        };
        if (!self.chrome.refresh
            && self.chrome.source.as_ref() == Some(&source)
            && self.chrome.cold.is_some())
            || self
                .chrome
                .loading
                .as_ref()
                .is_some_and(|(_, s)| s == &source)
            || self.chrome.failed.as_ref() == Some(&source)
        {
            return Task::none();
        }
        let root_changed = self
            .chrome
            .source
            .as_ref()
            .is_some_and(|old| old.root != source.root || old.temporary != source.temporary);
        if root_changed {
            self.chrome.reset();
        }
        // A catalog or storage authority change invalidates a gesture that
        // has not reached a native host. Do not revive it on a later refresh.
        if self.chrome.source.is_some() && self.chrome.source.as_ref() != Some(&source) {
            self.chrome.pending = None;
        }
        let serial = self.chrome.serial();
        self.chrome.loading = Some((serial, source.clone()));
        self.chrome.refresh = false;
        self.chrome.notice = None;
        let Some(root) = source.root.clone() else {
            return self.finish_chrome_load(serial, Ok(Vec::new()));
        };
        let Some((base, expected)) = self.app.browser_generation_paths() else {
            return self.finish_chrome_load(serial, Err(()));
        };
        if root != expected {
            return self.finish_chrome_load(serial, Err(()));
        }
        Task::future(async move {
            let result = tokio::task::spawn_blocking(move || {
                let _lease =
                    crate::profile::browser_recovery::lease(&base, &root).map_err(|_| ())?;
                PinnedStore::new(&root).load().map_err(|_| ())
            })
            .await
            .unwrap_or(Err(()));
            Msg::ChromeLoaded(serial, result)
        })
    }

    pub(super) fn finish_chrome_load(
        &mut self,
        serial: u64,
        result: Result<Vec<PinnedTab>, ()>,
    ) -> Task<Msg> {
        if self
            .chrome
            .loading
            .as_ref()
            .is_none_or(|(s, _)| *s != serial)
        {
            return Task::none();
        }
        let (_, source) = self.chrome.loading.take().expect("checked load");
        if self.phase != Phase::Light
            || !self.app.browser_enabled()
            || self.app.shutdown_requested
            || self.chrome_source().as_ref() != Some(&source)
        {
            return self.reconcile();
        }
        let first_open = self.chrome.cold.is_none();
        let updated = match result {
            Ok(pins) => {
                if let Some(cold) = &mut self.chrome.cold {
                    let effect = cold.reconcile_catalog(&source.catalog);
                    effect != ColdEffect::Closed
                        && cold.reconcile_pins(&source.catalog, pins).is_some()
                } else {
                    self.chrome.cold = ColdWorkspace::new(&source.catalog, pins);
                    self.chrome.cold.is_some()
                }
            }
            Err(()) => false,
        };
        if updated {
            self.chrome.source = Some(source);
            self.chrome.failed = None;
            self.chrome.notice = None;
            self.chrome.publish_cold();
        } else {
            self.chrome.failed = Some(source);
            self.chrome.pending = None;
            self.chrome.notice = Some(Notice::Pins);
        }
        let focus = if first_open
            && updated
            && self.panel_visible()
            && self.replacement_navigation.is_none()
        {
            ui_chrome::State::focus_address(&self.chrome.snapshot).map(Msg::Chrome)
        } else {
            Task::none()
        };
        Task::batch([focus, self.measure_chrome_history(), self.reconcile()])
    }

    pub(super) fn retry_chrome_load(&mut self) -> Task<Msg> {
        self.chrome.failed = None;
        self.chrome.refresh = true;
        self.sync_cold_chrome()
    }

    pub(super) fn chrome_event(&mut self, event: ui_chrome::Event) -> Task<Msg> {
        if !self.panel_visible() {
            return Task::none();
        }
        let catalog = if self.temporary_host || self.app.browser_temporary_session {
            &self.chrome.empty_catalog
        } else {
            self.app
                .browser_profiles
                .as_ref()
                .unwrap_or(&self.chrome.empty_catalog)
        };
        let menu = self.chrome.state.menu_open();
        let (effect, task) = self.chrome.state.update(
            event,
            &self.chrome.snapshot,
            catalog,
            self.connection
                .as_ref()
                .and_then(|connection| connection.memory_source.clone()),
        );
        let menu_changed = menu != self.chrome.state.menu_open();
        let revoke = if menu_changed && self.chrome.state.menu_open() {
            self.revoke_page_input()
        } else {
            Task::none()
        };
        let effect = effect.map_or_else(Task::none, |effect| self.chrome_effect(effect));
        let reconcile = if menu_changed {
            self.reconcile()
        } else {
            Task::none()
        };
        Task::batch([task.map(Msg::Chrome), revoke, effect, reconcile])
    }

    pub(super) fn chrome_shortcut(
        &mut self,
        action: radiance_browser::ShortcutAction,
    ) -> Task<Msg> {
        if !self.panel_visible() {
            return Task::none();
        }
        let catalog = if self.temporary_host || self.app.browser_temporary_session {
            &self.chrome.empty_catalog
        } else {
            self.app
                .browser_profiles
                .as_ref()
                .unwrap_or(&self.chrome.empty_catalog)
        };
        let (effect, task) = self
            .chrome
            .state
            .shortcut(action, &self.chrome.snapshot, catalog);
        let effect = effect.map_or_else(Task::none, |effect| self.chrome_effect(effect));
        Task::batch([task.map(Msg::Chrome), effect])
    }

    fn chrome_effect(&mut self, effect: ui_chrome::Effect) -> Task<Msg> {
        match effect {
            ui_chrome::Effect::ToggleExpanded => self.message(Message::ExpandBrowser),
            ui_chrome::Effect::ToggleNativeMode => self.toggle_native_mode(),
            ui_chrome::Effect::Hide => self.message(Message::HideBrowser),
            ui_chrome::Effect::ManageProfiles => self.message(Message::PreferencesPage(
                crate::ui::dialogs::settings::Page::BrowserProfiles,
            )),
            ui_chrome::Effect::Action(action) => self.chrome_action(action),
        }
    }

    fn chrome_action(&mut self, action: ChromeAction) -> Task<Msg> {
        if !self.chrome_ready() || !action.valid() || !self.panel_visible() {
            return Task::none();
        }
        self.chrome.notice = None;
        if self.phase == Phase::Native {
            // A newer deliberate chrome action supersedes an earlier gesture
            // which was waiting for layout. It does not replay that gesture.
            self.cancel_cold_demand();
            let revoke = self.revoke_page_input();
            let demand_id = match &action {
                ChromeAction::Navigate { id, .. } if self.chrome.snapshot.active == Some(*id) => {
                    Some(*id)
                }
                ChromeAction::Select(id)
                    if self
                        .chrome
                        .snapshot
                        .tabs
                        .iter()
                        .any(|tab| tab.id == *id && (tab.dormant || tab.restorable)) =>
                {
                    Some(*id)
                }
                _ => None,
            };
            if matches!(
                action,
                ChromeAction::Add(_) | ChromeAction::Close(_) | ChromeAction::Select(_)
            ) {
                self.chrome.page_pending = None;
            }
            if demand_id.is_some() && !self.chrome.active_page() && !self.chrome.measured_page {
                let Some(source) = self.chrome_source() else {
                    return revoke;
                };
                self.chrome.pending_source = Some(source);
                self.chrome.pending = Some(action);
                // A pending intent provides the slot itself. page_pending
                // must identify only an action actually sent to the child.
                return Task::batch([revoke, self.reconcile()]);
            }
            let task = if self.send_chrome_action(action, demand_id) {
                if self.chrome_needs_page() {
                    self.new_frame_generation(true)
                } else {
                    Task::none()
                }
            } else {
                self.transport_failure()
            };
            return Task::batch([revoke, task, self.reconcile()]);
        }
        self.cancel_cold_demand();
        let Some(source) = self.chrome.source.clone() else {
            return Task::none();
        };
        if self.chrome_source().as_ref() != Some(&source) {
            return self.reconcile();
        }
        let Some(cold) = &mut self.chrome.cold else {
            return Task::none();
        };
        let effect = cold.apply(action, &source.catalog);
        self.cold_effect(effect, source)
    }

    fn cold_effect(&mut self, effect: ColdEffect, source: Source) -> Task<Msg> {
        match effect {
            ColdEffect::Ignored => Task::none(),
            ColdEffect::Changed => {
                let old_active = self.chrome.snapshot.active;
                self.chrome.publish_cold();
                if old_active != self.chrome.snapshot.active {
                    ui_chrome::State::focus_address(&self.chrome.snapshot).map(Msg::Chrome)
                } else {
                    Task::none()
                }
            }
            ColdEffect::Closed => {
                self.chrome.reset();
                self.message(Message::HideBrowser)
            }
            ColdEffect::Demand(action) => {
                self.chrome.pending_source = Some(source);
                self.chrome.pending = Some(action);
                self.reconcile()
            }
            ColdEffect::RemovePin {
                tab,
                expected,
                close,
            } => {
                let (Some(root), Some((base, expected_root))) =
                    (source.root.clone(), self.app.browser_generation_paths())
                else {
                    return Task::none();
                };
                if root != expected_root {
                    return self.reconcile();
                }
                let serial = self.chrome.serial();
                let record = expected.clone();
                self.chrome.editing = Some(PinEdit {
                    serial,
                    source,
                    tab,
                    expected,
                    close,
                });
                Task::future(async move {
                    let ok = tokio::task::spawn_blocking(move || {
                        // A stale cold workspace must never edit an archived generation.
                        crate::profile::browser_recovery::lease(&base, &root)
                            .and_then(|_lease| PinnedStore::new(&root).remove(&record))
                            .is_ok()
                    })
                    .await
                    .unwrap_or(false);
                    Msg::ChromePinRemoved(serial, ok)
                })
            }
        }
    }

    pub(super) fn finish_chrome_pin(&mut self, serial: u64, ok: bool) -> Task<Msg> {
        if self
            .chrome
            .editing
            .as_ref()
            .is_none_or(|edit| edit.serial != serial)
        {
            return Task::none();
        }
        let edit = self.chrome.editing.take().expect("checked edit");
        if self.phase != Phase::Light
            || self.chrome.source.as_ref() != Some(&edit.source)
            || self.chrome_source().as_ref() != Some(&edit.source)
        {
            // A durable write can finish after catalog changes; refresh rather
            // than project the old record into the newly authorized root.
            self.chrome.refresh = true;
            return self.reconcile();
        }
        if !ok {
            self.chrome.notice = Some(Notice::Pins);
            self.chrome.refresh = true;
            return self.reconcile();
        }
        let Some(cold) = &mut self.chrome.cold else {
            return Task::none();
        };
        let effect = cold.confirm_pin_removal(edit.tab, &edit.expected, edit.close);
        self.cold_effect(effect, edit.source)
    }

    pub(super) fn send_chrome_bootstrap(&mut self) -> Task<Msg> {
        let Some(cold) = &self.chrome.cold else {
            return self.transport_failure();
        };
        let bootstrap = cold.bootstrap();
        if !bootstrap.valid() || !self.send(HostCommand::ChromeBootstrap(bootstrap.clone())) {
            return self.transport_failure();
        }
        let has_pins = bootstrap.tabs.iter().any(|tab| tab.pin_id.is_some());
        self.chrome.bootstrap = Some(bootstrap);
        let generation = self.gen_id;
        // Reading protected pins may need this helper's own keyring prompt.
        let seconds = if has_pins { 300 } else { 20 };
        self.watch_startup(
            std::time::Duration::from_secs(seconds),
            Msg::InventoryDeadline(generation),
        )
    }

    pub(super) fn accept_chrome_snapshot(&mut self, snapshot: ChromeSnapshot) -> Task<Msg> {
        if self.phase != Phase::Native {
            return Task::none();
        }
        if snapshot.last_action_serial > self.chrome.last_sent_action {
            return self.transport_failure();
        }
        let first_snapshot = !self.chrome.acknowledged;
        if first_snapshot {
            let Some(bootstrap) = self.chrome.bootstrap.take() else {
                return self.transport_failure();
            };
            let Some(sequence) = ChromeSequence::start(&bootstrap, &snapshot) else {
                return self.transport_failure();
            };
            self.chrome.sequence = Some(sequence);
            if let Some(ChromeAction::Select(id)) = self.chrome.pending.as_ref() {
                let old = self.chrome.snapshot.tabs.iter().find(|tab| tab.id == *id);
                let current = snapshot.tabs.iter().find(|tab| tab.id == *id);
                if !matches!((old, current), (Some(a), Some(b)) if !a.uri.is_empty() && a.uri == b.uri)
                {
                    self.cancel_cold_demand();
                    self.chrome.notice = Some(Notice::Pins);
                }
            }
            self.chrome.acknowledged = true;
        } else if snapshot.revision <= self.chrome.snapshot.revision {
            return Task::none();
        } else if !self
            .chrome
            .sequence
            .as_mut()
            .is_some_and(|sequence| sequence.accept(&snapshot))
        {
            return self.transport_failure();
        }
        let old_active = self.chrome.snapshot.active;
        let old_page = self.chrome.active_page();
        let old_expected = self.chrome_needs_page();
        if self
            .chrome
            .page_pending
            .is_some_and(|(serial, _)| serial <= snapshot.last_action_serial)
        {
            self.chrome.page_pending = None;
        }
        let replacement_handled = self
            .chrome
            .replacement_pending
            .is_some_and(|serial| serial <= snapshot.last_action_serial);
        if replacement_handled {
            self.chrome.replacement_pending = None;
        }
        let recovered = self.chrome.crashed_tab.is_some_and(|id| {
            snapshot.active != Some(id)
                || !snapshot.tabs.iter().any(|tab| tab.id == id && tab.has_page)
        });
        if recovered {
            self.chrome.crashed_tab = None;
        }
        self.chrome.snapshot = snapshot;
        self.chrome.state.sync(&self.chrome.snapshot);
        let changed_page = recovered
            || old_active != self.chrome.snapshot.active
            || old_page != self.chrome.active_page()
            || (old_expected && !self.chrome_needs_page());
        let mut tasks = Vec::new();
        if first_snapshot {
            // The initial user gesture may still need filter preparation and
            // profile authorization. Bound a lost worker without misclassifying
            // the operation as a GPU failure or starting the paint timer early.
            let profile = match self.replacement_navigation.as_ref() {
                Some(origin) => origin.profile_id,
                None => self.chrome.pending.as_ref().and_then(|action| {
                    let (ChromeAction::Select(id) | ChromeAction::Navigate { id, .. }) = action
                    else {
                        return None;
                    };
                    self.chrome
                        .snapshot
                        .tabs
                        .iter()
                        .find(|tab| tab.id == *id)?
                        .profile_id
                }),
            };
            let seconds = profile.map_or(20, |id| {
                // A named ephemeral profile still authenticates its catalog.
                // Only a persistent profile also opens a protected vault.
                if self
                    .chrome_catalog()
                    .get(id)
                    .is_some_and(|p| p.mode() == radiance_browser::ProfileMode::Persistent)
                {
                    600
                } else {
                    300
                }
            });
            let generation = self.gen_id;
            tasks.push(self.watch_startup(
                std::time::Duration::from_secs(seconds),
                Msg::ProfilePreparationDeadline(generation),
            ));
        }
        if replacement_handled && !self.chrome.page_expected() {
            tasks.push(self.app.cancel_browser_replacement().map(Msg::App));
        }
        if changed_page {
            tasks.push(self.revoke_page_input());
            if self.chrome.active_page() {
                tasks.push(self.new_frame_generation(true));
                // A profile mount or pin inventory may be awaiting keyring
                // authorization. Start the paint deadline only for a real page.
                if !self.first_frame_watch_started
                    && let Some(tab) = self.chrome.snapshot.active
                {
                    self.first_frame_watch_started = true;
                    let generation = self.gen_id;
                    tasks.push(self.watch_startup(
                        std::time::Duration::from_secs(20),
                        Msg::FirstFrameDeadline(generation, tab),
                    ));
                }
            } else if self.chrome.pending.is_none() && self.replacement_navigation.is_none() {
                self.presentation.clear();
                self.last_viewport = None;
                self.resume_geometry = None;
                self.chrome.measured_page = false;
                if !self.chrome_needs_page()
                    && self.panel_visible()
                    && self.chrome.snapshot.active.is_some()
                {
                    tasks.push(
                        ui_chrome::State::focus_address(&self.chrome.snapshot).map(Msg::Chrome),
                    );
                    tasks.push(self.measure_chrome_history());
                }
            }
        }
        tasks.push(self.reconcile());
        tasks.push(self.flush_chrome_demand());
        tasks.push(self.flush_replacement_navigation());
        Task::batch(tasks)
    }

    pub(super) fn flush_chrome_demand(&mut self) -> Task<Msg> {
        if self.phase != Phase::Native
            || !self.chrome.acknowledged
            || !self.panel_visible()
            || self.resume_geometry.is_some()
            || !self.chrome.measured_page
            || self
                .last_config
                .as_ref()
                .is_none_or(|cfg| cfg.blocked || !cfg.visible)
        {
            return Task::none();
        }
        if self.chrome.pending.is_some()
            && self
                .chrome
                .pending_source
                .as_ref()
                .is_none_or(|source| !self.source_is_current(source))
        {
            self.cancel_cold_demand();
        }
        if let Some(action) = self.chrome.pending.take() {
            self.chrome.pending_source = None;
            let id = match &action {
                ChromeAction::Navigate { id, .. } | ChromeAction::Select(id) => *id,
                _ => return Task::none(),
            };
            let allowed = self.chrome.snapshot.tabs.iter().any(|tab| tab.id == id)
                && (!matches!(action, ChromeAction::Navigate { .. })
                    || self.chrome.snapshot.active == Some(id));
            if !allowed {
                return Task::none();
            }
            // Take before dispatch: even an ambiguous transport failure must
            // not replay a potentially consumed document or signed URL.
            if !self.send_chrome_action(action, Some(id)) {
                return self.transport_failure();
            }
        }
        if self.chrome.acknowledged && self.chrome.pending.is_none() {
            // The helper now owns the inventory. Keep only its projection.
            self.chrome.cold = None;
        }
        Task::none()
    }

    fn send_chrome_action(&mut self, action: ChromeAction, demand_id: Option<u64>) -> bool {
        let Some(serial) = self.chrome.last_sent_action.checked_add(1) else {
            return false;
        };
        if !self.send(HostCommand::ChromeAction(ChromeActionRequest {
            serial,
            action,
        })) {
            return false;
        }
        self.chrome.last_sent_action = serial;
        if let Some(id) = demand_id {
            self.chrome.page_pending = Some((serial, id));
        }
        true
    }

    pub(super) fn reject_chrome_replacement(&mut self, serial: u64) -> Task<Msg> {
        if serial > self.chrome.last_sent_action {
            return self.transport_failure();
        }
        if self.chrome.replacement_pending != Some(serial) {
            return Task::none();
        }
        self.chrome.replacement_pending = None;
        self.replacement_navigation = None;
        if !self.chrome_needs_page() {
            self.presentation.clear();
            self.last_viewport = None;
            self.resume_geometry = None;
            self.chrome.measured_page = false;
        }
        let cancel = self.app.cancel_browser_replacement().map(Msg::App);
        Task::batch([cancel, self.reconcile()])
    }

    pub(super) fn revoke_page_input(&mut self) -> Task<Msg> {
        self.revoke_source_view();
        let cancel = self.cancel_selection(true);
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
        self.keymap_probe.cancel();
        self.browser_focused = false;
        self.focus_after_transition = false;
        self.ime = None;
        if self.connection.is_some() && !self.send(HostCommand::Input(BrowserInput::Focus(false))) {
            return self.transport_failure();
        }
        cancel
    }

    pub(super) fn reset_chrome_host(&mut self, fallback: bool) {
        self.chrome.acknowledged = false;
        self.chrome.host_notice = None;
        self.chrome.crashed_tab = None;
        self.chrome.bootstrap = None;
        self.chrome.page_pending = None;
        self.chrome.replacement_pending = None;
        self.chrome.last_sent_action = 0;
        self.chrome.measured_page = false;
        self.chrome.sequence = None;
        // A native bootstrap not yet followed by a sent action can be
        // retried on the software fallback. A dispatched action never is.
        if !fallback || self.chrome.cold.is_none() {
            self.chrome.reset();
        } else {
            self.chrome.publish_cold();
        }
    }
}
