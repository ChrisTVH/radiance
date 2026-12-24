//! Retry access to encrypted browser profiles without blocking the desktop.
use super::{App, BrowserPanelMode, Message, SettingsPage};
use crate::ui::dialogs::settings::{BrowserSecurityAction as Action, BrowserSecurityState};
use iced::futures::channel::oneshot;
use radiance_browser::{ProfileCatalog, ProfileStore};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Access {
    serial: u64,
    pending: Option<u64>,
}

impl Access {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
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
    pub(super) fn browser_security_state(&self) -> BrowserSecurityState {
        BrowserSecurityState {
            busy: self.browser_access.busy(),
            failed: false,
        }
    }

    pub(super) fn update_browser_security(&mut self, action: Action) -> Option<Job> {
        if self.browser_access.busy() || self.browser_deletion.busy() || self.picker.is_some() {
            return None;
        }
        let editor = self.settings.as_mut().filter(|editor| {
            editor.page == SettingsPage::Browser && editor.browser_profiles.catalog.is_none()
        })?;
        if self.browser_profiles.is_some() || !self.preferences.browser_enabled {
            return None;
        }
        match action {
            Action::Temporary => {
                self.settings = None;
                self.browser_panel = BrowserPanelMode::Split;
                None
            }
            Action::Retry => {
                let root = self.profile.as_ref()?.directory().to_owned();
                editor.browser_profiles.security.busy = true;
                editor.browser_profiles.security.failed = false;
                self.browser_access.serial = self.browser_access.serial.wrapping_add(1);
                let serial = self.browser_access.serial;
                self.browser_access.pending = Some(serial);
                Some(Job { serial, root })
            }
        }
    }

    pub(super) fn finish_browser_security(
        &mut self,
        serial: u64,
        result: Result<ProfileCatalog, ()>,
    ) {
        if self.browser_access.pending != Some(serial) {
            return;
        }
        self.browser_access.pending = None;
        let failed = result.is_err();
        if let Ok(catalog) = result {
            self.browser_profiles = Some(catalog);
        }
        if let Some(editor) = &mut self.settings {
            editor.browser_profiles.security = BrowserSecurityState {
                busy: false,
                failed,
            };
            editor.browser_profiles.catalog = self.browser_profiles.clone();
        }
    }
}
