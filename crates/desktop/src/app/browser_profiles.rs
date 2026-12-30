//! Apply browsing profile edits to the private catalog.

use super::{App, Message, SettingsPage};
use crate::runtime::browser_issue::BrowserIssue;
use crate::ui::dialogs::settings::{ProfileAction, ProfileFeedback};
use iced::futures::channel::oneshot;
use radiance_browser::{ProfileCatalog, ProfileDraft, ProfileStore};
use std::path::PathBuf;

pub(super) type WriteResult = Result<ProfileCatalog, (Option<ProfileCatalog>, BrowserIssue)>;
pub(super) type UploadResult = Result<Vec<radiance_browser::UploadSelection>, BrowserIssue>;

enum Mutation {
    Delete(u64),
    Replace(ProfileCatalog),
    ReadUploads(u64),
    ClearUploads(u64),
}

impl Mutation {
    fn upload_profile(&self) -> Option<u64> {
        match self {
            Self::ReadUploads(id) | Self::ClearUploads(id) => Some(*id),
            _ => None,
        }
    }
}

pub(super) struct WriteJob {
    serial: u64,
    mutation: Mutation,
    root: PathBuf,
    base: PathBuf,
    previous: ProfileCatalog,
}

impl WriteJob {
    fn failed(&self, issue: BrowserIssue) -> Message {
        if let Some(id) = self.mutation.upload_profile() {
            Message::BrowserUploadHistoryRead(self.serial, id, Box::new(Err(issue)))
        } else {
            Message::BrowserProfileWritten(self.serial, Box::new(Err((None, issue))))
        }
    }

    pub(super) fn execute(self) -> Message {
        let store = ProfileStore::new(&self.root);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let _lease = match crate::profile::browser_recovery::lease(&self.base, &self.root) {
            Ok(lease) => lease,
            Err(error) => {
                return self.failed(BrowserIssue::storage(&error));
            }
        };
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        if crate::profile::browser_recovery::active_root(&self.base)
            .ok()
            .as_ref()
            != Some(&self.root)
        {
            return self.failed(BrowserIssue::Storage);
        }
        let result = match self.mutation {
            Mutation::ReadUploads(id) => {
                let result = store
                    .upload_selections(id)
                    .map_err(|error| BrowserIssue::storage(&error));
                return Message::BrowserUploadHistoryRead(self.serial, id, Box::new(result));
            }
            Mutation::ClearUploads(id) => {
                let result = store
                    .clear_upload_selections(id)
                    .map(|()| Vec::new())
                    .map_err(|error| BrowserIssue::storage(&error));
                return Message::BrowserUploadHistoryRead(self.serial, id, Box::new(result));
            }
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
        let fallback = self.failed(BrowserIssue::Storage);
        let (send, receive) = oneshot::channel();
        // Keyring I/O and recursive profile deletion are both worker-only.
        let _ = std::thread::Builder::new()
            .name("radiance-profile-write".into())
            .spawn(move || {
                let _ = send.send(self.execute());
            });
        receive.await.unwrap_or(fallback)
    }
}

struct WritePending {
    serial: u64,
    finish_edit: bool,
    writing: bool,
    upload_profile: Option<u64>,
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
        let upload_profile = mutation.upload_profile();
        let writing = !matches!(&mutation, Mutation::Delete(_));
        self.pending = Some(WritePending {
            serial,
            finish_edit,
            writing,
            upload_profile,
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
        if !matches!(
            &action,
            ProfileAction::ShowUploads(_)
                | ProfileAction::CloseUploads
                | ProfileAction::ConfirmClearUploads(_)
                | ProfileAction::AskClearUploads(_)
                | ProfileAction::CancelClearUploads
        ) {
            state.upload_history = None;
            state.upload_clear_confirm = false;
        }
        match action {
            ProfileAction::CloseUploads => {
                state.upload_request = None;
                state.upload_history = None;
                state.upload_clear_confirm = false;
                return None;
            }
            ProfileAction::AskClearUploads(id) => {
                if state
                    .upload_history
                    .as_ref()
                    .is_some_and(|(selected, result)| {
                        *selected == id && result.as_ref().is_ok_and(|rows| !rows.is_empty())
                    })
                {
                    state.upload_clear_confirm = true;
                }
                return None;
            }
            ProfileAction::CancelClearUploads => {
                state.upload_clear_confirm = false;
                return None;
            }
            ProfileAction::ShowUploads(id) | ProfileAction::ConfirmClearUploads(id) => {
                if previous
                    .get(id)
                    .is_none_or(|p| p.mode() != radiance_browser::ProfileMode::Persistent)
                {
                    return None;
                }
                let clear = matches!(&action, ProfileAction::ConfirmClearUploads(_));
                if clear
                    && !(state.upload_clear_confirm
                        && state
                            .upload_history
                            .as_ref()
                            .is_some_and(|(selected, result)| {
                                *selected == id
                                    && result.as_ref().is_ok_and(|rows| !rows.is_empty())
                            }))
                {
                    return None;
                }
                state.upload_clear_confirm = false;
                state.draft = None;
                state.pending_delete = None;
                #[cfg(all(feature = "browser", target_os = "linux"))]
                if self.browser_panel != super::BrowserPanelMode::Hidden {
                    state.upload_history = Some((id, Err(BrowserIssue::Storage)));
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
                        if clear {
                            Mutation::ClearUploads(id)
                        } else {
                            Mutation::ReadUploads(id)
                        },
                        false,
                    );
                    state.upload_history = None;
                    state.upload_request = Some((job.serial, id));
                    state.busy = true;
                    state.writing = true;
                    return Some(job);
                }
                state.upload_history = Some((id, Err(BrowserIssue::Storage)));
                return None;
            }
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
            .is_none_or(|job| job.serial != serial || job.upload_profile.is_some())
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

    pub(super) fn finish_upload_history(&mut self, serial: u64, id: u64, result: UploadResult) {
        if self
            .browser_deletion
            .pending
            .as_ref()
            .is_none_or(|job| job.serial != serial || job.upload_profile != Some(id))
        {
            return;
        }
        self.browser_deletion.pending.take();
        if let Some(editor) = self
            .settings
            .as_mut()
            .filter(|editor| editor.page == SettingsPage::BrowserProfiles && !editor.compact_index)
            && editor.browser_profiles.upload_request.take() == Some((serial, id))
            && self
                .browser_profiles
                .as_ref()
                .and_then(|catalog| catalog.get(id))
                .is_some_and(|p| p.mode() == radiance_browser::ProfileMode::Persistent)
        {
            editor.browser_profiles.upload_history = Some((id, result));
            editor.browser_profiles.upload_clear_confirm = false;
        }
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

#[cfg(all(test, feature = "browser", target_os = "linux"))]
mod upload_intent_tests {
    use super::*;
    use crate::profile::formats::Category;
    use crate::runtime::worker::{Demo, Engine};
    use crate::ui::dialogs::settings::Editor;
    use radiance_browser::{ProfileDraft, ProfileMode, UploadSelection};
    use radiance_desktop::resume::Profile;

    #[test]
    fn upload_history_result_requires_the_requesting_editor_and_page() {
        let root = std::env::temp_dir().join(format!(
            "radiance-upload-view-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile = Profile::open(&root).unwrap();
        let mut app = App::with_profile(Engine::Demo(Demo::Complete), Some(profile));
        let mut catalog = ProfileCatalog::default();
        let id = catalog
            .upsert(
                None,
                ProfileDraft {
                    name: "Synthetic".into(),
                    mode: ProfileMode::Persistent,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut editor = Editor::new(app.preferences.clone(), app.graphics, Category::Archive);
        editor.page = SettingsPage::BrowserProfiles;
        app.settings = Some(editor);
        app.install_test_browser_catalog(catalog);

        let begin = |app: &mut App| {
            let job = app
                .update_browser_profiles(ProfileAction::ShowUploads(id))
                .expect("history request");
            let serial = job.serial;
            assert_eq!(
                app.settings
                    .as_ref()
                    .unwrap()
                    .browser_profiles
                    .upload_request,
                Some((serial, id))
            );
            // Simulate a delayed worker receipt without mounting a vault or
            // accessing Secret Service. The exclusive pending job remains live.
            serial
        };
        let result = |serial| {
            Message::BrowserUploadHistoryRead(
                serial,
                id,
                Box::new(Ok(vec![UploadSelection {
                    name: "synthetic.txt".into(),
                    selected_at: 1,
                }])),
            )
        };
        let serial = begin(&mut app);
        let _ = app.update(result(serial));
        assert_eq!(
            app.settings
                .as_ref()
                .unwrap()
                .browser_profiles
                .upload_history
                .as_ref()
                .unwrap()
                .1
                .as_ref()
                .unwrap()[0]
                .name,
            "synthetic.txt"
        );
        assert!(!app.browser_deletion.busy());

        let serial = begin(&mut app);
        let _ = app.update(Message::SettingsPage(SettingsPage::Browser));
        let _ = app.update(Message::SettingsPage(SettingsPage::BrowserProfiles));
        assert!(app.browser_deletion.busy());
        let _ = app.update(result(serial));
        assert!(
            app.settings
                .as_ref()
                .unwrap()
                .browser_profiles
                .upload_history
                .is_none()
        );
        assert!(!app.browser_deletion.busy());

        let serial = begin(&mut app);
        let _ = app.update(Message::CloseAdd);
        assert!(app.settings.is_none());
        let _ = app.update(Message::PreferencesPage(SettingsPage::BrowserProfiles));
        assert!(app.browser_deletion.busy());
        let _ = app.update(result(serial));
        assert!(
            app.settings
                .as_ref()
                .unwrap()
                .browser_profiles
                .upload_history
                .is_none()
        );
        assert!(!app.browser_deletion.busy());

        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }
}
