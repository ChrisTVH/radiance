//! Serialize access to the encrypted browser catalog without blocking Iced.
use super::{App, Message};
#[cfg(all(feature = "browser", target_os = "linux"))]
use super::{BrowserPanelMode, DownloadId, SettingsPage};
use crate::runtime::browser_issue::BrowserIssue;
#[cfg(all(feature = "browser", target_os = "linux"))]
use crate::ui::dialogs::settings::{BrowserSecurityAction as Action, BrowserSecurityState};
use iced::{Task, futures::channel::oneshot};
use radiance_browser::ProfileCatalog;
#[cfg(not(all(feature = "browser", target_os = "linux")))]
use radiance_browser::ProfileStore;
use std::path::PathBuf;

#[derive(Default, Clone, Copy, Eq, PartialEq)]
pub(super) enum Status {
    #[default]
    Unrequested,
    Ready,
    Failed(BrowserIssue),
}

impl Status {
    fn failure(self) -> Option<BrowserIssue> {
        match self {
            Self::Failed(issue) => Some(issue),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Intent {
    Settings,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Open,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Replacement(DownloadId),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Offer(DownloadId),
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Operation {
    Catalog,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Origin,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Offer,
}

struct Pending {
    serial: u64,
    operation: Operation,
    intent: Option<Intent>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    reset: bool,
}

#[derive(Default)]
pub(super) struct Access {
    serial: u64,
    pending: Option<Pending>,
    pub(super) status: Status,
    pub(super) root: Option<PathBuf>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    reset_failure: Option<BrowserIssue>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    missing_key_root: Option<PathBuf>,
}

impl Access {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    #[cfg(all(test, feature = "browser", target_os = "linux"))]
    pub(super) fn requested(&self) -> bool {
        self.busy() || self.status != Status::Unrequested
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    fn intent(&self) -> Option<Intent> {
        self.pending.as_ref().and_then(|pending| pending.intent)
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    fn cancel(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.intent = None;
        }
    }

    fn catalog_busy(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.operation == Operation::Catalog)
    }

    fn finish(&mut self, serial: u64, operation: Operation) -> Option<Option<Intent>> {
        let pending = self.pending.as_ref()?;
        if pending.serial != serial || pending.operation != operation {
            return None;
        }
        self.pending.take().map(|pending| pending.intent)
    }
}

#[derive(Clone, Default)]
pub struct LoadedCatalog {
    catalog: ProfileCatalog,
    root: PathBuf,
}

pub(super) type CatalogResult = Result<LoadedCatalog, (BrowserIssue, Option<PathBuf>)>;

pub(super) struct Job {
    serial: u64,
    root: PathBuf,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    reset: Option<PathBuf>,
}

impl Job {
    pub(super) fn execute(self) -> Message {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let checked = BrowserIssue::prerequisites();
        // Cargo's app test executable is not a packaged installation; the
        // actual connection independently validates the helper before spawning.
        #[cfg(all(feature = "browser", target_os = "linux", not(test)))]
        let checked = checked.and_then(|()| BrowserIssue::helper().map(|_| ()));
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        let checked = BrowserIssue::keyring();
        let storage_error = |error| (BrowserIssue::storage(&error), None);
        let result = checked.map_err(|issue| (issue, None)).and_then(|()| {
            use crate::profile::browser_recovery;
            #[cfg(all(feature = "browser", target_os = "linux"))]
            if let Some(expected) = self.reset {
                let (root, catalog) =
                    browser_recovery::reset(&self.root, &expected).map_err(storage_error)?;
                return Ok(LoadedCatalog { root, catalog });
            }
            let root = browser_recovery::active_root(&self.root).map_err(storage_error)?;
            #[cfg(all(feature = "browser", target_os = "linux"))]
            let catalog = {
                let _lease = browser_recovery::lease(&self.root, &root).map_err(storage_error)?;
                browser_recovery::check_catalog(&self.root, &root)
            };
            #[cfg(not(all(feature = "browser", target_os = "linux")))]
            let catalog = ProfileStore::new(&root).load();
            match catalog {
                Ok(catalog) => Ok(LoadedCatalog { root, catalog }),
                Err(error) => Err((BrowserIssue::storage(&error), Some(root))),
            }
        });
        Message::BrowserSecurityFinished(self.serial, Box::new(result))
    }

    pub(super) async fn run(self) -> Message {
        let serial = self.serial;
        let (send, receive) = oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("radiance-browser-security".into())
            .spawn(move || {
                let _ = send.send(self.execute());
            });
        receive.await.unwrap_or_else(|_| {
            Message::BrowserSecurityFinished(serial, Box::new(Err((BrowserIssue::Storage, None))))
        })
    }
}

impl App {
    /// An authenticated snapshot may remain available for displaying existing
    /// tabs after an access failure; it is not permission to create sessions.
    pub(crate) fn browser_catalog_available(&self) -> bool {
        self.browser_profiles.is_some()
            && self.browser_access.status.failure().is_none()
            && !self.browser_access.catalog_busy()
            && !self.browser_deletion.busy()
    }

    #[cfg(all(test, feature = "browser", target_os = "linux"))]
    pub(crate) fn install_test_browser_catalog(&mut self, catalog: ProfileCatalog) {
        self.browser_profiles = Some(catalog);
        self.browser_access.root = self
            .profile
            .as_ref()
            .map(|profile| profile.directory().to_owned());
        self.browser_access.status = Status::Ready;
        self.sync_browser_editor();
    }

    pub(super) fn sync_browser_editor(&mut self) {
        let available = self.browser_catalog_available();
        let writing = self.browser_deletion.writing();
        let busy = self.browser_deletion.busy();
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let security = self.browser_security_state();
        if let Some(editor) = &mut self.settings {
            editor.browser_profiles.catalog = if available {
                self.browser_profiles.clone()
            } else {
                None
            };
            if !available
                || editor
                    .browser_profiles
                    .upload_history
                    .as_ref()
                    .is_some_and(|(id, _)| {
                        editor
                            .browser_profiles
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.get(*id))
                            .is_none_or(|profile| {
                                profile.mode() != radiance_browser::ProfileMode::Persistent
                            })
                    })
            {
                editor.browser_profiles.upload_history = None;
                editor.browser_profiles.upload_clear_confirm = false;
            }
            editor.browser_profiles.busy = busy;
            editor.browser_profiles.writing = writing;
            #[cfg(all(feature = "browser", target_os = "linux"))]
            {
                editor.browser_profiles.security = security;
            }
        }
    }

    pub(super) fn start_browser_catalog_read(
        &mut self,
        intent: Intent,
        retry: bool,
    ) -> Option<Job> {
        if self.shutdown_requested
            || !self.preferences.browser_enabled
            || self.browser_deletion.busy()
        {
            return None;
        }
        if let Some(pending) = &mut self.browser_access.pending {
            // A distinct explicit user intent may reuse the same in-flight
            // read. No second I/O job is started.
            if pending.operation == Operation::Catalog {
                pending.intent = Some(intent);
            }
            return None;
        }
        if self.browser_access.status.failure().is_some() && !retry {
            return None;
        }
        let root = self.profile.as_ref()?.directory().to_owned();
        self.browser_access.serial = self.browser_access.serial.wrapping_add(1);
        let serial = self.browser_access.serial;
        self.browser_access.pending = Some(Pending {
            serial,
            operation: Operation::Catalog,
            intent: Some(intent),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            reset: false,
        });
        #[cfg(all(feature = "browser", target_os = "linux"))]
        {
            self.browser_access.reset_failure = None;
            if let Some(editor) = &mut self.settings {
                editor.browser_profiles.security.reset_confirming = false;
            }
        }
        self.sync_browser_editor();
        Some(Job {
            serial,
            root,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            reset: None,
        })
    }

    pub(super) fn request_browser_editor_catalog(&mut self) -> Task<Message> {
        if self
            .settings
            .as_ref()
            .is_some_and(|editor| editor.browser_profiles.catalog.is_some())
            && self.browser_catalog_available()
        {
            return Task::none();
        }
        let job = self.start_browser_catalog_read(Intent::Settings, false);
        if self.profile.is_none() && self.browser_profiles.is_none() {
            self.browser_access.status = Status::Failed(BrowserIssue::Storage);
        }
        self.sync_browser_editor();
        job.map_or_else(Task::none, |job| Task::future(job.run()))
    }

    pub(super) fn finish_browser_security(
        &mut self,
        serial: u64,
        result: CatalogResult,
    ) -> Task<Message> {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let resetting = self
            .browser_access
            .pending
            .as_ref()
            .is_some_and(|pending| pending.serial == serial && pending.reset);
        let Some(intent) = self.browser_access.finish(serial, Operation::Catalog) else {
            return Task::none();
        };
        let success = result.is_ok();
        match result {
            Ok(loaded) => {
                self.browser_access.root = Some(loaded.root);
                self.browser_profiles = Some(loaded.catalog);
                self.browser_access.status = Status::Ready;
                #[cfg(all(feature = "browser", target_os = "linux"))]
                {
                    self.browser_access.missing_key_root = None;
                    self.browser_host_failed = false;
                    if resetting {
                        // Old in-memory browser grants cannot cross generations.
                        self.browser_origins.clear();
                        self.browser_contexts.clear();
                        self.replacement_contexts.clear();
                        self.replacement_context = None;
                        self.replacement_waiting_origin = None;
                        self.browser_replacement_navigation = None;
                        self.browser_offer_pending = None;
                        self.browser_offer_unmatched = None;
                        if let Some(editor) = &mut self.settings {
                            editor.browser_profiles.draft = None;
                            editor.browser_profiles.pending_delete = None;
                            editor.browser_profiles.feedback = None;
                        }
                    }
                }
            }
            Err((issue, checked_root)) => {
                // Keep the previous authenticated snapshot for an existing host;
                // only its authorization is revoked.
                #[cfg(all(feature = "browser", target_os = "linux"))]
                if resetting {
                    // A failed reset never authorizes temporary use or revokes
                    // the original missing-key recovery choice.
                    self.browser_access.reset_failure = Some(issue);
                    self.sync_browser_editor();
                    return self.finish_shutdown();
                }
                #[cfg(all(feature = "browser", target_os = "linux"))]
                {
                    self.browser_access.missing_key_root =
                        Self::missing_key_root(issue, checked_root);
                }
                #[cfg(not(all(feature = "browser", target_os = "linux")))]
                let _ = checked_root;
                self.browser_access.status = Status::Failed(issue);
            }
        }
        self.sync_browser_editor();
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if !self.shutdown_requested && self.browser_enabled() {
            match intent {
                Some(Intent::Open)
                    if !self.has_modal() && self.browser_panel == BrowserPanelMode::Hidden =>
                {
                    if success {
                        self.browser_temporary_session = false;
                        self.browser_panel = BrowserPanelMode::Split;
                    } else {
                        return self
                            .update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
                    }
                }
                Some(Intent::Replacement(id)) => {
                    return self.finish_catalog_for_replacement(id, success);
                }
                _ => {}
            }
        }
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        let _ = (intent, success);
        self.finish_shutdown()
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
impl App {
    pub(super) fn record_write_issue(&mut self, issue: BrowserIssue) {
        // Profile writes pin their authenticated generation under a shared lease.
        self.browser_access.missing_key_root =
            Self::missing_key_root(issue, self.browser_access.root.clone());
    }

    fn missing_key_root(issue: BrowserIssue, checked_root: Option<PathBuf>) -> Option<PathBuf> {
        match issue {
            BrowserIssue::Keyring(radiance_platform::browser_storage::KeyringError::KeyMissing) => {
                checked_root
            }
            _ => None,
        }
    }

    pub(crate) fn browser_access_issue(&self) -> Option<BrowserIssue> {
        self.browser_access.status.failure()
    }

    pub(crate) fn block_browser_launch(&mut self, issue: BrowserIssue) {
        self.browser_access.missing_key_root = None;
        self.browser_access.status = Status::Failed(issue);
        self.sync_browser_editor();
    }

    pub(crate) fn browser_catalog_opening(&self) -> bool {
        self.browser_access.intent() == Some(Intent::Open)
    }

    pub(crate) fn browser_catalog_loading(&self) -> bool {
        self.browser_access.catalog_busy()
    }

    fn browser_reset_allowed(&self) -> bool {
        use radiance_platform::browser_storage::KeyringError;
        self.browser_access.status
            == Status::Failed(BrowserIssue::Keyring(KeyringError::KeyMissing))
            && self.browser_access.missing_key_root.is_some()
            && self.profile.is_some()
            && self.browser_panel == BrowserPanelMode::Hidden
            && !self.browser_has_protected_host
            && !self.browser_has_temporary_host
            && !self.browser_access.busy()
            && !self.browser_deletion.busy()
            && !self.active()
            && !self.source_action_pending()
            && self.native_admission.is_none()
            && self.native_active.is_empty()
            && self.native_recovering.is_empty()
            && self.schedule_running.is_empty()
            && self.replacement_waiting.is_none()
            && self.browser_offer_pending.is_none()
            && !self.shutdown_requested
    }

    pub(super) fn browser_security_state(&self) -> BrowserSecurityState {
        let reset_allowed = self.browser_reset_allowed();
        BrowserSecurityState {
            busy: self.browser_catalog_loading(),
            failed: self.browser_access.status.failure().is_some(),
            issue: self.browser_access.status.failure(),
            reset_allowed,
            reset_failure: self.browser_access.reset_failure,
            reset_confirming: reset_allowed
                && self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.browser_profiles.security.reset_confirming),
            temporary_allowed: self.browser_panel == BrowserPanelMode::Hidden
                && !self.browser_has_protected_host
                && self.profile.is_some()
                && self.browser_access.status == Status::Failed(BrowserIssue::Storage)
                && !self.browser_access.busy()
                && !self.browser_deletion.busy(),
        }
    }

    pub(super) fn update_browser_security(&mut self, action: Action) -> Option<Job> {
        if self.browser_access.busy()
            || self.browser_deletion.busy()
            || self.picker.is_some()
            || self.shutdown_requested
            || !self.browser_enabled()
        {
            return None;
        }
        let editor = self.settings.as_ref().filter(|editor| {
            editor.page == SettingsPage::BrowserProfiles
                && editor.browser_profiles.catalog.is_none()
        })?;
        if self.browser_catalog_available() {
            return None;
        }
        match action {
            Action::Temporary
                if editor.browser_profiles.security.temporary_allowed
                    && self.browser_security_state().temporary_allowed =>
            {
                self.settings = None;
                self.browser_temporary_session = true;
                self.browser_panel = BrowserPanelMode::Split;
                None
            }
            Action::Temporary => None,
            Action::Retry => {
                self.settings
                    .as_mut()?
                    .browser_profiles
                    .security
                    .reset_confirming = false;
                self.start_browser_catalog_read(Intent::Settings, true)
            }
            Action::RequestReset if self.browser_reset_allowed() => {
                self.settings
                    .as_mut()?
                    .browser_profiles
                    .security
                    .reset_confirming = true;
                self.sync_browser_editor();
                None
            }
            Action::KeepData if self.browser_reset_allowed() => {
                self.browser_access.reset_failure = None;
                self.settings = None;
                self.reset_notification_test();
                None
            }
            Action::ConfirmReset
                if editor.browser_profiles.security.reset_confirming
                    && self.browser_reset_allowed() =>
            {
                // Bind consent to the generation whose catalog actually failed.
                // A later switch by another manager must require a fresh check.
                let expected = self.browser_access.missing_key_root.clone()?;
                self.settings
                    .as_mut()?
                    .browser_profiles
                    .security
                    .reset_confirming = false;
                let mut job = self.start_browser_catalog_read(Intent::Settings, true)?;
                job.reset = Some(expected);
                self.browser_access.pending.as_mut()?.reset = true;
                Some(job)
            }
            Action::KeepData | Action::RequestReset | Action::ConfirmReset => None,
        }
    }

    pub(super) fn open_browser_catalog(&mut self) -> Task<Message> {
        // Reopen an existing helper without replacing its authenticated root.
        if self.browser_has_protected_host || self.browser_has_temporary_host {
            self.browser_temporary_session = self.browser_has_temporary_host;
            self.browser_panel = BrowserPanelMode::Split;
            return Task::none();
        }
        if self.profile.is_none() && self.browser_catalog_available() {
            self.browser_temporary_session = false;
            self.browser_panel = BrowserPanelMode::Split;
            return Task::none();
        }
        if self.browser_access.status.failure().is_some() && !self.browser_access.busy() {
            return self.update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
        }
        let job = self.start_browser_catalog_read(Intent::Open, false);
        if !self.browser_access.busy() {
            if self.profile.is_none() && self.browser_profiles.is_none() {
                self.browser_access.status = Status::Failed(BrowserIssue::Storage);
            }
            return self.update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
        }
        job.map_or_else(Task::none, |job| Task::future(job.run()))
    }

    pub(crate) fn cancel_browser_catalog_intents(&mut self) {
        self.browser_access.cancel();
        if let Some(prompt) = &mut self.replacement {
            prompt.browser_catalog_loading = false;
        }
    }

    pub(super) fn cancel_browser_read_for_message(&mut self, message: &Message) -> bool {
        let intent = self.browser_access.intent();
        if self.browser_catalog_opening()
            && matches!(
                message,
                Message::ToggleBrowser | Message::HideBrowser | Message::CloseAdd
            )
        {
            self.cancel_browser_catalog_intents();
            return true;
        }
        if matches!(intent, Some(Intent::Replacement(_)))
            && matches!(
                message,
                Message::ReplacementChanged(_) | Message::SubmitReplacement | Message::CloseAdd
            )
        {
            self.cancel_browser_catalog_intents();
        }
        false
    }

    pub(super) fn validate_browser_read_intent(&mut self) {
        if let Some(editor) = &mut self.settings
            && (editor.page != SettingsPage::BrowserProfiles || self.picker.is_some())
        {
            editor.browser_profiles.security.reset_confirming = false;
        }
        // Re-evaluate the visible recovery controls as transfers and sessions end.
        // No catalog clone or filesystem access is needed on ordinary updates.
        if self.browser_access.missing_key_root.is_some()
            && self
                .settings
                .as_ref()
                .is_some_and(|editor| editor.page == SettingsPage::BrowserProfiles)
        {
            let security = self.browser_security_state();
            if let Some(editor) = &mut self.settings {
                editor.browser_profiles.security = security;
            }
        }
        match self.browser_access.intent() {
            Some(Intent::Offer(id)) if !self.replacement_capture_allowed(id) => {
                self.browser_access.cancel();
            }
            Some(Intent::Open)
                if self.shutdown_requested
                    || !self.browser_enabled()
                    || self.has_modal()
                    || self.browser_panel != BrowserPanelMode::Hidden =>
            {
                self.browser_access.cancel();
            }
            Some(Intent::Replacement(id))
                if self.shutdown_requested
                    || !self.browser_enabled()
                    || self.replacement.as_ref().is_none_or(|prompt| {
                        prompt.id != id || !prompt.browser_catalog_loading
                    }) =>
            {
                self.browser_access.cancel();
                if let Some(prompt) = &mut self.replacement {
                    prompt.browser_catalog_loading = false;
                }
            }
            _ => {}
        }
    }
}

#[cfg(all(feature = "browser", target_os = "linux"))]
impl App {
    pub(super) fn start_browser_origin_read(&mut self, id: DownloadId) -> Task<Message> {
        self.start_browser_provenance_read(id, Operation::Origin, Intent::Replacement(id))
    }

    pub(super) fn start_browser_offer_read(
        &mut self,
        id: DownloadId,
        offer: radiance_desktop::browser_bridge::DownloadOffer,
    ) -> Option<Task<Message>> {
        if self.profile.is_none()
            || self.browser_access.busy()
            || self.browser_deletion.busy()
            || self.browser_offer_pending.is_some()
            || self.browser_offer_unmatched.is_some()
        {
            return None;
        }
        self.browser_offer_pending = Some(offer);
        Some(self.start_browser_provenance_read(id, Operation::Offer, Intent::Offer(id)))
    }

    pub(crate) fn browser_offer_checking(&self) -> bool {
        matches!(self.browser_access.intent(), Some(Intent::Offer(_)))
    }

    pub(crate) fn cancel_browser_offer_check(&mut self) {
        if self.browser_offer_checking() {
            self.browser_access.cancel();
        }
    }

    pub(super) fn finish_browser_offer_read(
        &mut self,
        serial: u64,
        result: Result<Option<radiance_desktop::browser_bridge::BrowserOrigin>, ()>,
    ) -> Task<Message> {
        let Some(intent) = self.browser_access.finish(serial, Operation::Offer) else {
            return Task::none();
        };
        if let Some(offer) = self.browser_offer_pending.take() {
            // A canceled capture or failed revalidation never loses an
            // ordinary offer, and can never reopen a stale replacement.
            let accepted = match intent {
                Some(Intent::Offer(id)) => {
                    self.accept_revalidated_browser_offer(id, &offer, result)
                }
                _ => false,
            };
            if !accepted {
                // Preserve it in the ordinary queue even during shutdown:
                // the user can cancel the pending shutdown.
                self.browser_offer_unmatched = Some(offer);
            }
        }
        self.sync_browser_editor();
        self.finish_shutdown()
    }

    fn start_browser_provenance_read(
        &mut self,
        id: DownloadId,
        operation: Operation,
        intent: Intent,
    ) -> Task<Message> {
        let Some(profile) = self.profile.clone() else {
            return Task::none();
        };
        if self.browser_access.busy() || self.browser_deletion.busy() {
            return Task::none();
        }
        self.browser_access.serial = self.browser_access.serial.wrapping_add(1);
        let serial = self.browser_access.serial;
        self.browser_access.pending = Some(Pending {
            serial,
            operation,
            intent: Some(intent),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            reset: false,
        });
        Task::future(async move {
            let (send, receive) = oneshot::channel();
            let _ = std::thread::Builder::new()
                .name("radiance-browser-origin".into())
                .spawn(move || {
                    let result =
                        crate::profile::sources::load_browser_origin(&profile, id).map_err(|_| ());
                    let _ = send.send(result);
                });
            let result = Box::new(receive.await.unwrap_or(Err(())));
            match operation {
                Operation::Origin => Message::BrowserReplacementOriginLoaded(serial, result),
                Operation::Offer => Message::BrowserReplacementOfferChecked(serial, result),
                Operation::Catalog => unreachable!("provenance worker"),
            }
        })
    }

    pub(super) fn finish_browser_origin_read(
        &mut self,
        serial: u64,
        result: Result<Option<radiance_desktop::browser_bridge::BrowserOrigin>, ()>,
    ) -> Task<Message> {
        let Some(intent) = self.browser_access.finish(serial, Operation::Origin) else {
            return Task::none();
        };
        if let Some(Intent::Replacement(id)) = intent {
            self.finish_replacement_origin(id, result);
        }
        self.sync_browser_editor();
        self.finish_shutdown()
    }
}

#[cfg(all(test, feature = "browser", target_os = "linux"))]
pub(super) fn drive_catalog_task(app: &mut App, task: Task<Message>) {
    use iced::futures::StreamExt;
    let Some(mut stream) = iced_runtime::task::into_stream(task) else {
        return;
    };
    while let Some(action) = crate::host::block_on(stream.next()) {
        if let iced_runtime::Action::Output(message) = action {
            let task = app.update(message);
            drive_catalog_task(app, task);
        }
    }
}

#[cfg(all(test, feature = "browser", target_os = "linux"))]
pub(super) fn drive_catalog_message(app: &mut App, message: Message) {
    let task = app.update(message);
    drive_catalog_task(app, task);
}
