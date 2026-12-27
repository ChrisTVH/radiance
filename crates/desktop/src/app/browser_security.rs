//! Serialize access to the encrypted browser catalog without blocking Iced.
use super::{App, Message};
#[cfg(all(feature = "browser", target_os = "linux"))]
use super::{BrowserPanelMode, DownloadId, SettingsPage};
#[cfg(all(feature = "browser", target_os = "linux"))]
use crate::ui::dialogs::settings::{BrowserSecurityAction as Action, BrowserSecurityState};
use iced::{Task, futures::channel::oneshot};
use radiance_browser::{ProfileCatalog, ProfileStore};
use std::path::PathBuf;

#[derive(Default, Clone, Copy, Eq, PartialEq)]
pub(super) enum Status {
    #[default]
    Unrequested,
    Ready,
    Failed,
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
}

#[derive(Default)]
pub(super) struct Access {
    serial: u64,
    pending: Option<Pending>,
    pub(super) status: Status,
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

pub(super) struct Job {
    serial: u64,
    root: PathBuf,
}

impl Job {
    pub(super) fn execute(self) -> Message {
        let result = ProfileStore::new(&self.root).load().map_err(|_| ());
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
        receive
            .await
            .unwrap_or_else(|_| Message::BrowserSecurityFinished(serial, Box::new(Err(()))))
    }
}

impl App {
    /// An authenticated snapshot may remain available for displaying existing
    /// tabs after an access failure; it is not permission to create sessions.
    pub(crate) fn browser_catalog_available(&self) -> bool {
        self.browser_profiles.is_some()
            && self.browser_access.status != Status::Failed
            && !self.browser_access.catalog_busy()
            && !self.browser_deletion.busy()
    }

    #[cfg(all(test, feature = "browser", target_os = "linux"))]
    pub(crate) fn install_test_browser_catalog(&mut self, catalog: ProfileCatalog) {
        self.browser_profiles = Some(catalog);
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
        if self.browser_access.status == Status::Failed && !retry {
            return None;
        }
        let root = self.profile.as_ref()?.directory().to_owned();
        self.browser_access.serial = self.browser_access.serial.wrapping_add(1);
        let serial = self.browser_access.serial;
        self.browser_access.pending = Some(Pending {
            serial,
            operation: Operation::Catalog,
            intent: Some(intent),
        });
        self.sync_browser_editor();
        Some(Job { serial, root })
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
            self.browser_access.status = Status::Failed;
        }
        self.sync_browser_editor();
        job.map_or_else(Task::none, |job| Task::future(job.run()))
    }

    pub(super) fn finish_browser_security(
        &mut self,
        serial: u64,
        result: Result<ProfileCatalog, ()>,
    ) -> Task<Message> {
        let Some(intent) = self.browser_access.finish(serial, Operation::Catalog) else {
            return Task::none();
        };
        let success = result.is_ok();
        if let Ok(catalog) = result {
            self.browser_profiles = Some(catalog);
            self.browser_access.status = Status::Ready;
        } else {
            // Keep the previous authenticated snapshot for an existing host;
            // only its authorization is revoked. Never substitute an empty
            // account catalog for active protected pages.
            self.browser_access.status = Status::Failed;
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
    pub(crate) fn browser_catalog_opening(&self) -> bool {
        self.browser_access.intent() == Some(Intent::Open)
    }

    pub(crate) fn browser_catalog_loading(&self) -> bool {
        self.browser_access.catalog_busy()
    }

    pub(super) fn browser_security_state(&self) -> BrowserSecurityState {
        BrowserSecurityState {
            busy: self.browser_catalog_loading(),
            failed: self.browser_access.status == Status::Failed,
            temporary_allowed: self.browser_panel == BrowserPanelMode::Hidden
                && !self.browser_has_protected_host
                && self.browser_access.status == Status::Failed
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
            Action::Retry => self.start_browser_catalog_read(Intent::Settings, true),
        }
    }

    pub(super) fn open_browser_catalog(&mut self) -> Task<Message> {
        // Reopen an existing helper without replacing its authenticated root.
        if self.browser_has_protected_host || self.browser_has_temporary_host {
            self.browser_temporary_session = self.browser_has_temporary_host;
            self.browser_panel = BrowserPanelMode::Split;
            return Task::none();
        }
        if self.browser_catalog_available() {
            self.browser_temporary_session = false;
            self.browser_panel = BrowserPanelMode::Split;
            return Task::none();
        }
        if self.browser_access.status == Status::Failed && !self.browser_access.busy() {
            return self.update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
        }
        let job = self.start_browser_catalog_read(Intent::Open, false);
        if !self.browser_access.busy() {
            if self.profile.is_none() && self.browser_profiles.is_none() {
                self.browser_access.status = Status::Failed;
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
