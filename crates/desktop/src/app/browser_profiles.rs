//! Apply browsing profile edits to the private catalog.

use super::{App, Message, SettingsPage};
use crate::runtime::browser_issue::BrowserIssue;
use crate::ui::dialogs::settings::{ProfileAction, ProfileFeedback};
use iced::futures::channel::oneshot;
use radiance_browser::{ProfileCatalog, ProfileDraft, ProfileStore};
use std::path::PathBuf;

pub(super) type WriteResult = Result<ProfileCatalog, (Option<ProfileCatalog>, BrowserIssue)>;

enum Mutation {
    Delete(u64),
    Replace(ProfileCatalog),
}

pub(super) struct WriteJob {
    serial: u64,
    mutation: Mutation,
    root: PathBuf,
    base: PathBuf,
    previous: ProfileCatalog,
}

impl WriteJob {
    pub(super) fn execute(self) -> Message {
        let store = ProfileStore::new(&self.root);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let _lease = match crate::profile::browser_recovery::lease(&self.base, &self.root) {
            Ok(lease) => lease,
            Err(error) => {
                return Message::BrowserProfileWritten(
                    self.serial,
                    Box::new(Err((None, BrowserIssue::storage(&error)))),
                );
            }
        };
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        if crate::profile::browser_recovery::active_root(&self.base)
            .ok()
            .as_ref()
            != Some(&self.root)
        {
            return Message::BrowserProfileWritten(
                self.serial,
                Box::new(Err((None, BrowserIssue::Storage))),
            );
        }
        let result = match self.mutation {
            Mutation::Delete(id) => store.delete(&self.previous, id),
            Mutation::Replace(next) => store.replace(&self.previous, &next).map(|()| next),
        }
        .map_err(|error| {
            let issue = BrowserIssue::storage(&error);
            // Never ask for access again immediately after a rejected keyring
            // operation. A fresh user-initiated retry reauthenticates the catalog.
            if matches!(issue, BrowserIssue::Keyring(_)) {
                return (None, issue);
            }
            match store.load() {
                Ok(latest) => (Some(latest), issue),
                Err(read_error) => (None, BrowserIssue::storage(&read_error)),
            }
        });
        Message::BrowserProfileWritten(self.serial, Box::new(result))
    }

    pub(super) async fn run(self) -> Message {
        let serial = self.serial;
        let (send, receive) = oneshot::channel();
        // Keyring I/O and recursive profile deletion are both worker-only.
        let _ = std::thread::Builder::new()
            .name("radiance-profile-write".into())
            .spawn(move || {
                let _ = send.send(self.execute());
            });
        receive.await.unwrap_or_else(|_| {
            Message::BrowserProfileWritten(serial, Box::new(Err((None, BrowserIssue::Storage))))
        })
    }
}

struct WritePending {
    serial: u64,
    finish_edit: bool,
    writing: bool,
}

#[derive(Default)]
pub(super) struct Deletion {
    serial: u64,
    pending: Option<WritePending>,
}

impl Deletion {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn writing(&self) -> bool {
        self.pending.as_ref().is_some_and(|job| job.writing)
    }

    fn start(
        &mut self,
        root: PathBuf,
        base: PathBuf,
        previous: ProfileCatalog,
        mutation: Mutation,
        finish_edit: bool,
    ) -> WriteJob {
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let writing = matches!(&mutation, Mutation::Replace(_));
        self.pending = Some(WritePending {
            serial,
            finish_edit,
            writing,
        });
        WriteJob {
            serial,
            mutation,
            root,
            base,
            previous,
        }
    }
}

impl App {
    pub(super) fn update_browser_profiles(&mut self, action: ProfileAction) -> Option<WriteJob> {
        if !self.browser_catalog_available()
            || self.browser_access.busy()
            || self.shutdown_requested
            || !self.preferences.browser_enabled
        {
            return None;
        }
        let editor = self.settings.as_mut().filter(|editor| {
            editor.page == SettingsPage::BrowserProfiles && self.picker.is_none()
        })?;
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
                    let job = self.browser_deletion.start(
                        self.browser_access
                            .root
                            .clone()
                            .unwrap_or_else(|| profile.directory().to_owned()),
                        profile.directory().to_owned(),
                        previous.clone(),
                        Mutation::Delete(id),
                        true,
                    );
                    state.busy = true;
                    state.writing = false;
                    return Some(job);
                }
                next = previous.clone();
                next.remove(id);
            }
        }
        if let Some(profile) = &self.profile {
            let job = self.browser_deletion.start(
                self.browser_access
                    .root
                    .clone()
                    .unwrap_or_else(|| profile.directory().to_owned()),
                profile.directory().to_owned(),
                previous.clone(),
                Mutation::Replace(next),
                finish_edit,
            );
            state.busy = true;
            state.writing = true;
            return Some(job);
        }
        self.finish_profile_write(Ok(next), finish_edit);
        None
    }

    pub(super) fn finish_browser_write(&mut self, serial: u64, result: WriteResult) {
        if self
            .browser_deletion
            .pending
            .as_ref()
            .is_none_or(|job| job.serial != serial)
        {
            return;
        }
        let pending = self
            .browser_deletion
            .pending
            .take()
            .expect("matching write");
        self.finish_profile_write(result, pending.finish_edit);
        self.sync_browser_editor();
    }

    fn finish_profile_write(&mut self, result: WriteResult, finish_edit: bool) {
        let saved = result.is_ok();
        let issue = result.as_ref().err().map(|(_, issue)| *issue);
        let latest = match result {
            Ok(catalog) | Err((Some(catalog), _)) => catalog,
            Err((None, issue)) => {
                #[cfg(all(feature = "browser", target_os = "linux"))]
                self.record_write_issue(issue);
                self.browser_access.status = super::browser_security::Status::Failed(issue);
                if let Some(editor) = self.settings.as_mut() {
                    editor.browser_profiles.feedback = Some(ProfileFeedback::WriteFailed(issue));
                    // A fresh authentication is required before any subsequent
                    // mutation. Do not carry an old confirmation or draft onto
                    // an unknown catalog.
                    editor.browser_profiles.pending_delete = None;
                    editor.browser_profiles.draft = None;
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
                Some(ProfileFeedback::WriteFailed(
                    issue.unwrap_or(BrowserIssue::Storage),
                ))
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
        self.browser_access.status = super::browser_security::Status::Ready;
    }
}
