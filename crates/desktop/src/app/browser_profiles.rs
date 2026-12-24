//! Apply browsing profile edits to the private catalog.

use super::{App, Message, SettingsPage};
use crate::ui::dialogs::settings::{ProfileAction, ProfileFeedback};
use iced::futures::channel::oneshot;
use radiance_browser::{ProfileCatalog, ProfileDraft, ProfileStore};
use std::path::PathBuf;

type WriteResult = Result<ProfileCatalog, Option<ProfileCatalog>>;

pub(super) struct DeleteJob {
    serial: u64,
    id: u64,
    root: PathBuf,
    previous: ProfileCatalog,
}

impl DeleteJob {
    pub(super) fn execute(self) -> Message {
        let store = ProfileStore::new(&self.root);
        let result = store
            .delete(&self.previous, self.id)
            .map_err(|_| store.load().ok());
        Message::BrowserProfileDeleted(self.serial, Box::new(result))
    }

    pub(super) async fn run(self) -> Message {
        let serial = self.serial;
        let (send, receive) = oneshot::channel();
        // Profile data can include a large WebKit cache; never walk it on Iced's thread.
        let _ = std::thread::Builder::new()
            .name("radiance-profile-delete".into())
            .spawn(move || {
                let _ = send.send(self.execute());
            });
        receive
            .await
            .unwrap_or_else(|_| Message::BrowserProfileDeleted(serial, Box::new(Err(None))))
    }
}

#[derive(Default)]
pub(super) struct Deletion {
    serial: u64,
    pending: Option<u64>,
}

impl Deletion {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

pub(super) enum CatalogRequest {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Ensure,
    Refresh,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Retry,
}

impl App {
    /// Load only for a requested browser operation. A failed access remains
    /// closed until an explicit retry, rather than prompting twice when the
    /// browser button opens its security settings.
    pub(super) fn request_browser_catalog(&mut self, request: CatalogRequest) {
        if self.browser_deletion.busy()
            || match request {
                #[cfg(all(feature = "browser", target_os = "linux"))]
                CatalogRequest::Ensure => self.browser_catalog_requested,
                CatalogRequest::Refresh => {
                    self.browser_catalog_requested && self.browser_profiles.is_none()
                }
                #[cfg(all(feature = "browser", target_os = "linux"))]
                CatalogRequest::Retry => self.browser_profiles.is_some(),
            }
        {
            return;
        }
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if self.browser_access.busy() || !self.browser_enabled() {
            return;
        }
        let Some(profile) = &self.profile else {
            return;
        };
        self.browser_catalog_requested = true;
        self.browser_profiles = ProfileStore::new(profile.directory()).load().ok();
    }

    pub(super) fn update_browser_profiles(&mut self, action: ProfileAction) -> Option<DeleteJob> {
        if self.browser_deletion.busy() {
            return None;
        }
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if self.browser_access.busy() {
            return None;
        }
        let editor = self
            .settings
            .as_mut()
            .filter(|editor| editor.page == SettingsPage::Browser && self.picker.is_none())?;
        let previous = self.browser_profiles.as_ref()?;
        let state = &mut editor.browser_profiles;
        let finish_edit = matches!(
            &action,
            ProfileAction::Save | ProfileAction::ConfirmDelete(_)
        );
        let mut next;
        match action {
            ProfileAction::New => {
                state.pending_delete = None;
                state.feedback = None;
                state.draft = Some((None, ProfileDraft::default()));
                return None;
            }
            ProfileAction::Edit(id) => {
                if let Some(profile) = previous.get(id) {
                    state.pending_delete = None;
                    state.feedback = None;
                    state.draft = Some((Some(id), profile.draft()));
                }
                return None;
            }
            ProfileAction::Name(name) => {
                if let Some((_, draft)) = &mut state.draft {
                    draft.name = name;
                }
                return None;
            }
            ProfileAction::Mode(mode) => {
                if let Some((_, draft)) = &mut state.draft {
                    draft.mode = mode;
                }
                return None;
            }
            ProfileAction::Color(color) => {
                if let Some((_, draft)) = &mut state.draft {
                    draft.color = color;
                }
                return None;
            }
            ProfileAction::Cancel => {
                state.draft = None;
                state.feedback = None;
                return None;
            }
            ProfileAction::Save => {
                let (id, draft) = state.draft.as_ref()?;
                next = previous.clone();
                next.upsert(*id, draft.clone())?;
            }
            ProfileAction::Default(id) => {
                if id == previous.default_id() {
                    return None;
                }
                next = previous.clone();
                if !next.set_default(id) {
                    return None;
                }
            }
            ProfileAction::Delete(id) => {
                if previous.get(id).is_some() {
                    state.draft = None;
                    state.feedback = None;
                    state.pending_delete = Some(id);
                }
                return None;
            }
            ProfileAction::CancelDelete => {
                state.pending_delete = None;
                state.feedback = None;
                return None;
            }
            ProfileAction::ConfirmDelete(id) => {
                if state.pending_delete != Some(id) || previous.get(id).is_none() {
                    return None;
                }
                if let Some(profile) = &self.profile {
                    self.browser_deletion.serial = self.browser_deletion.serial.wrapping_add(1);
                    let serial = self.browser_deletion.serial;
                    self.browser_deletion.pending = Some(serial);
                    state.busy = true;
                    return Some(DeleteJob {
                        serial,
                        id,
                        root: profile.directory().to_owned(),
                        previous: previous.clone(),
                    });
                }
                next = previous.clone();
                next.remove(id);
            }
        }
        let result = if let Some(profile) = &self.profile {
            let store = ProfileStore::new(profile.directory());
            store
                .replace(previous, &next)
                .map(|()| next)
                .map_err(|_| store.load().ok())
        } else {
            Ok(next)
        };
        self.finish_profile_write(result, finish_edit);
        None
    }

    pub(super) fn finish_browser_delete(&mut self, serial: u64, result: WriteResult) {
        if self.browser_deletion.pending != Some(serial) {
            return;
        }
        self.browser_deletion.pending = None;
        if let Some(editor) = self.settings.as_mut() {
            editor.browser_profiles.busy = false;
        }
        self.finish_profile_write(result, true);
    }

    fn finish_profile_write(&mut self, result: WriteResult, finish_edit: bool) {
        let saved = result.is_ok();
        let latest = match result {
            Ok(catalog) | Err(Some(catalog)) => catalog,
            Err(None) => {
                if let Some(editor) = self.settings.as_mut() {
                    editor.browser_profiles.feedback = Some(ProfileFeedback::WriteFailed);
                }
                return;
            }
        };
        let changed = self.browser_profiles.as_ref() != Some(&latest);
        if let Some(editor) = self.settings.as_mut() {
            let state = &mut editor.browser_profiles;
            state.feedback = if saved {
                None
            } else if changed {
                Some(ProfileFeedback::Changed)
            } else {
                Some(ProfileFeedback::WriteFailed)
            };
            if saved && finish_edit {
                state.draft = None;
                state.pending_delete = None;
            } else if !saved && changed {
                // Never reuse a confirmation for a changed/deleted target. Preserve typed edits,
                // but refresh fields the user did not change from the concurrently saved profile.
                if let Some(previous) = self.browser_profiles.as_ref() {
                    if state
                        .pending_delete
                        .is_some_and(|id| previous.get(id) != latest.get(id))
                    {
                        state.pending_delete = None;
                    }
                    if let Some((id @ Some(_), draft)) = &mut state.draft
                        && let Some(before) = id.and_then(|id| previous.get(id))
                    {
                        if let Some(after) = latest.get(before.id()) {
                            if draft.name == before.name() {
                                draft.name = after.name().into();
                            }
                            if draft.mode == before.mode() {
                                draft.mode = after.mode();
                            }
                            if draft.color == before.color() {
                                draft.color = after.color();
                            }
                        } else {
                            *id = None;
                            state.feedback = Some(ProfileFeedback::RemovedDraft);
                        }
                    }
                }
            }
            state.catalog = Some(latest.clone());
        }
        self.browser_profiles = Some(latest);
    }
}
