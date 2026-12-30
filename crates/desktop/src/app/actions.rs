use super::*;
use crate::runtime::{files::discard_data, notifications::NotificationKind};

impl App {
    pub(super) fn remember_source(&mut self, id: DownloadId, url: &str) {
        let url = url.trim();
        self.sources.insert(id, url.to_owned());
    }

    pub(super) fn source_for(&self, id: DownloadId) -> Option<String> {
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt)
            || self.protected_checkpoint_unverified(id)
        {
            return None;
        }
        let Some(profile) = self.profile.as_ref() else {
            return self.sources.get(&id).cloned();
        };
        // Protected journals are authenticated only by the explicit recovery
        // worker. Public checkpoint hints and cached links are not a
        // substitute for their current authenticated request metadata.
        if Profile::protected_journal(&profile.journal(id.0)).ok()? {
            return None;
        }
        if self.recoverable.contains(&id) {
            // The journal is authoritative: an intervening replacement may
            // have committed before the separate source record was updated.
            // Do not fall through when its state cannot be read or verified.
            return profile
                .restart_source_unprotected(id.0)
                .ok()?
                .map(|(url, _)| url);
        }
        // Check protection under the source directory lock, even when
        // there is an older in-memory source. No keyring on Iced's thread.
        let saved = crate::profile::sources::load_unprotected(profile, id).ok()?;
        self.sources.get(&id).cloned().or(saved)
    }

    pub(super) fn offer_replacement_after_failure(&mut self, id: DownloadId) -> Task<Message> {
        self.replacement_attempt.remove(&id);
        self.open_replacement(id)
    }

    pub(super) fn open_replacement(&mut self, id: DownloadId) -> Task<Message> {
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt)
            || self.protected_checkpoint_unverified(id)
        {
            return Task::none();
        }
        if let Some(entry) = self.entries.iter().find(|entry| entry.transfer.id() == id) {
            // One notification for actual network failure, not a second alert
            // for its optional replacement prompt.
            let new_intervention = !super::notifications::network_failure(entry)
                && self
                    .replacement
                    .as_ref()
                    .is_none_or(|prompt| prompt.id != id);
            if self.shutdown_requested
                || (self.has_modal()
                    && self.showing_progress != Some(id)
                    && self
                        .replacement
                        .as_ref()
                        .is_none_or(|prompt| prompt.id != id))
            {
                if new_intervention && !self.shutdown_requested {
                    self.notify_background(NotificationKind::ActionRequired);
                }
                return Task::none();
            }
            let prompt = ReplacementPrompt {
                id,
                name: entry.name.clone(),
                url: String::new(),
                invalid: false,
                connection_problem: entry.transfer.state()
                    == State::Failed(Failure::TransientNetwork),
                restart_reason: None,
                browser_suggested: None,
                #[cfg(all(feature = "browser", target_os = "linux"))]
                browser_catalog_unavailable: false,
                #[cfg(all(feature = "browser", target_os = "linux"))]
                browser_catalog_loading: false,
            };
            self.selected = Some(id);
            self.selected_by_click = false;
            #[cfg(all(feature = "browser", target_os = "linux"))]
            {
                self.discard_replacement_context();
                self.replacement_contexts.remove(&id);
            }
            self.replacement = Some(prompt);
            if new_intervention {
                self.notify_background(NotificationKind::ActionRequired);
            }
            return iced::widget::operation::focus(
                crate::ui::dialogs::management::REPLACEMENT_FIELD,
            );
        }
        Task::none()
    }

    pub(super) fn submit_replacement(&mut self) -> Task<Message> {
        let Some(prompt) = &self.replacement else {
            return Task::none();
        };
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == prompt.id && entry.single_attempt)
            || self.protected_checkpoint_unverified(prompt.id)
        {
            return Task::none();
        }
        if !crate::profile::sources::valid_url(prompt.url.trim()) {
            if let Some(prompt) = &mut self.replacement {
                prompt.invalid = true;
            }
            return Task::none();
        }
        if !self.entries.iter().any(|entry| {
            entry.transfer.id() == prompt.id && is_manually_resumable(entry.transfer.state())
        }) {
            return Task::none();
        }
        if !self.has_transfer_slot(prompt.url.trim()) {
            return Task::none();
        }
        let (id, url, confirmed_restart) = (
            prompt.id,
            prompt.url.trim().to_owned(),
            prompt.restart_reason.is_some(),
        );
        #[cfg(all(feature = "browser", target_os = "linux"))]
        self.use_replacement_context(id);
        self.replacement = None;
        self.selected = Some(id);
        self.selected_by_click = false;
        self.showing_progress = Some(id);
        self.showing_properties = false;
        self.retries.remove(&id);
        if confirmed_restart {
            self.restart_from_zero(id, url)
        } else if self.recoverable.contains(&id) {
            self.replacement_attempt.insert(id, url);
            self.resume(id)
        } else {
            self.confirm_restart_from_zero(id, url)
        }
    }

    pub(super) fn confirm_restart_from_zero(
        &mut self,
        id: DownloadId,
        url: String,
    ) -> Task<Message> {
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt)
        {
            return Task::none();
        }

        if self.protected_checkpoint_unverified(id) {
            return Task::none();
        }
        let Some(entry) = self.entries.iter().find(|entry| entry.transfer.id() == id) else {
            return Task::none();
        };
        if self.engine != Engine::Real
            || (entry.transfer.progress().received() == 0 && entry.retained.is_none())
        {
            return self.restart_from_zero(id, url);
        }
        if self.shutdown_requested
            || (self.has_modal()
                && self.showing_progress != Some(id)
                && self
                    .replacement
                    .as_ref()
                    .is_none_or(|prompt| prompt.id != id))
        {
            return Task::none();
        }
        let reason = if entry.retained.is_some()
            && entry.telemetry.retained_without_validator
            && !self.recoverable.contains(&id)
            && self.source_for(id).as_deref() == Some(url.as_str())
        {
            RestartReason::MissingVersionValidator
        } else {
            RestartReason::UnverifiedPartial
        };
        self.selected = Some(id);
        self.selected_by_click = false;
        self.replacement = Some(ReplacementPrompt {
            id,
            name: entry.name.clone(),
            url,
            invalid: false,
            connection_problem: false,
            restart_reason: Some(reason),
            browser_suggested: None,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_catalog_unavailable: false,
            #[cfg(all(feature = "browser", target_os = "linux"))]
            browser_catalog_loading: false,
        });
        Task::none()
    }

    pub(super) fn restart_from_zero(&mut self, id: DownloadId, url: String) -> Task<Message> {
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt)
        {
            return Task::none();
        }

        if self.protected_checkpoint_unverified(id) || !self.has_transfer_slot(&url) {
            return Task::none();
        }
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id)
        else {
            return Task::none();
        };
        if !is_manually_resumable(entry.transfer.state()) {
            return Task::none();
        }
        let Some(path) = &entry.path else {
            return Task::none();
        };
        let Some(destination) = path
            .to_str()
            .and_then(|path| resolve_destination(&url, path))
            .filter(|choice| choice.explicit_file().is_some())
        else {
            return Task::none();
        };
        let journal = self.profile.as_ref().map(|profile| profile.journal(id.0));
        let real = self.engine == Engine::Real;
        let command = if real {
            Command::Resume
        } else {
            Command::Restart
        };
        if entry.transfer.command(command, SystemTime::now()).is_err() {
            return Task::none();
        }
        let Some(attempt) = entry.transfer.active_attempt() else {
            return Task::none();
        };
        let request = if real {
            // Keep the old source, partial, and progress until the worker can get
            // a full response and safely replace the matching partial.
            self.replacement_attempt.insert(id, url.clone());
            Request::Restart {
                url,
                path: path.clone(),
                retained: entry.retained.clone(),
                journal,
            }
        } else {
            entry.telemetry.restart();
            Request::New {
                url,
                destination,
                journal,
            }
        };
        self.launch(id, attempt, request)
    }

    pub(super) fn finish_delete_if_ready(&mut self) -> Task<Message> {
        let Some(prompt) = &self.delete_prompt else {
            return Task::none();
        };
        if !prompt.busy || prompt.capture_failed {
            return Task::none();
        }
        let id = prompt.id;
        let unverified = self.protected_checkpoint_unverified(id);
        let Some(entry) = self.entries.iter().find(|entry| entry.transfer.id() == id) else {
            self.delete_prompt = None;
            return Task::none();
        };
        if unverified
            && (self.engine != Engine::Real
                || self.profile.is_none()
                || entry.transfer.state() != State::Completed
                || entry.path.is_none()
                || entry.path != prompt.path)
        {
            // A restored protected row has a destination only if conventional
            // history independently records its completion. Incomplete hints
            // never grant deletion authority. An explicit completed deletion
            // still needs an authenticated checkpoint and either the same
            // confirmed published file or verified absence of all its data.
            let prompt = self.delete_prompt.as_mut().expect("checked above");
            prompt.error = true;
            prompt.busy = false;
            return Task::none();
        }
        if entry.transfer.active_attempt().is_some() {
            return Task::none();
        }
        if !unverified && self.awaiting_source(id) && self.waiting_site_credentials(id) {
            // A preview path is not evidence of ownership. Discard only the
            // in-memory job and any verified empty checkpoint for this ID.
            self.delete_prompt = None;
            self.showing_progress = self.showing_progress.filter(|open| *open != id);
            return self.remove_parked_site_download(id);
        }
        let superseded = self.completed_destination_is_superseded(entry);
        let prompt = self.delete_prompt.as_mut().expect("checked above");
        if superseded {
            prompt.error = true;
            prompt.busy = false;
            return Task::none();
        }
        let journal = self.profile.as_ref().map(|profile| profile.journal(id.0));
        let result = (|| -> std::io::Result<()> {
            if let Some(profile) = &self.profile {
                crate::profile::sources::check_removal(profile, id)?;
            }
            if self.engine == Engine::Real {
                if entry.path != prompt.path {
                    return Err(std::io::Error::other("download path changed"));
                }
                let published = entry.transfer.state() == State::Completed;
                if published
                    && entry.path.is_some()
                    && prompt.final_file.is_none()
                    && !prompt.missing_file
                {
                    return Err(std::io::Error::other("file requires fresh confirmation"));
                }
                if prompt.missing_file {
                    let path = entry
                        .path
                        .as_deref()
                        .ok_or_else(|| std::io::Error::other("missing download path changed"))?;
                    if !published {
                        return Err(std::io::Error::other("download is no longer completed"));
                    }
                    crate::runtime::files::require_absent(path)?;
                    if let Some(retained) = entry.retained.as_deref() {
                        crate::runtime::files::require_absent(retained)?;
                    }
                }
                #[cfg(all(feature = "browser", target_os = "linux"))]
                if entry.single_attempt
                    && let Some(profile) = &self.profile
                {
                    super::native_download::discard_native_data(
                        profile,
                        id,
                        entry.path.as_deref(),
                        published,
                        prompt.missing_file,
                    )?;
                }
                if let Some(path) = &entry.path {
                    if unverified {
                        let journal = journal.as_deref().ok_or_else(|| {
                            std::io::Error::other("protected checkpoint unavailable")
                        })?;
                        let discarded = if let Some(confirmed) = prompt.final_file.as_ref() {
                            radiance_storage::discard_confirmed_protected_publication(
                                journal, path, confirmed,
                            )?
                        } else {
                            radiance_storage::discard_missing_protected_publication(journal, path)?
                        };
                        if !discarded {
                            return Err(std::io::Error::other("protected checkpoint unavailable"));
                        }
                    } else if let Some(journal) = &journal
                        && Profile::requires_protected_checkpoint(journal)?
                    {
                        // A missing protected checkpoint is not authority to
                        // fall back to a retained path or a final-file hint.
                        // The discard itself authenticates the same locked
                        // manifest and enforces the confirmed identity.
                        let discarded = if published {
                            radiance_storage::discard_confirmed_checkpoint(
                                journal,
                                path,
                                prompt.final_file.as_ref(),
                            )?
                        } else {
                            radiance_storage::discard_checkpoint(journal, path, false)?
                        };
                        if !discarded {
                            return Err(std::io::Error::other("protected checkpoint unavailable"));
                        }
                    } else {
                        discard_data(
                            journal.as_deref(),
                            path,
                            entry.retained.as_deref(),
                            published,
                            prompt.final_file.take(),
                        )?;
                    }
                }
            }
            if let Some(profile) = &self.profile {
                crate::profile::sources::remove(profile, id)?;
                crate::profile::history::hide(profile, id)?;
                crate::profile::history::purge(profile, id)?;
            }
            Ok(())
        })();
        if result.is_err() {
            prompt.error = true;
            prompt.busy = false;
            return Task::none();
        }
        self.delete_prompt = None;
        self.replacement = self.replacement.take().filter(|new| new.id != id);
        self.showing_progress = self.showing_progress.filter(|&open| open != id);
        if self.selected == Some(id) {
            self.selected = None;
            self.selected_by_click = false;
        }
        self.discard_site_credentials(id);
        self.entries.retain(|entry| entry.transfer.id() != id);
        self.recoverable.remove(&id);
        self.unverified_checkpoints.remove(&id);
        self.authenticated_checkpoint_sources.remove(&id);
        self.completed_files.remove(&id);
        self.retries.remove(&id);
        self.sources.remove(&id);
        self.browser_contexts.remove(&id);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        {
            self.browser_origins.remove(&id);
            self.replacement_contexts.remove(&id);
        }
        self.original_sources.remove(&id);
        self.replacement_attempt.remove(&id);
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    const ID: DownloadId = DownloadId(73);

    fn protected_fixture() -> (Profile, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "radiance-action-protected-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let profile = Profile::open(&root).unwrap();
        // Deliberately create an old ordinary source before the protected
        // manifest. A malformed protected journal must not downgrade to it.
        crate::profile::sources::save(&profile, ID, "https://stored.example.test/file.zip")
            .unwrap();
        let mut journal =
            radiance_platform::fs::create_new_private(&profile.journal(ID.0)).unwrap();
        journal.write_all(b"invalid protected checkpoint").unwrap();
        journal.sync_all().unwrap();
        radiance_platform::fs::create_new_private(
            &profile.journal(ID.0).with_extension("resume-protected"),
        )
        .unwrap()
        .sync_all()
        .unwrap();
        (profile, root)
    }

    #[test]
    fn protected_checkpoint_never_falls_back_to_plaintext_or_cached_source() {
        let (profile, root) = protected_fixture();
        let mut app = App::with_profile(Engine::Real, Some(profile));
        app.remember_source(ID, "https://cached.example.test/file.zip");
        assert!(app.protected_checkpoint_unverified(ID));
        assert!(app.source_for(ID).is_none());

        // Even after clearing the discovery flag, the durable protection
        // marker prevents the ordinary recoverable-source path.
        app.unverified_checkpoints.remove(&ID);
        assert!(app.source_for(ID).is_none());
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unverified_checkpoint_cannot_restart_or_delete_from_a_path_hint() {
        let (profile, root) = protected_fixture();
        let target = root.join("user-file.zip");
        fs::write(&target, b"keep").unwrap();
        let mut app = App::with_profile(Engine::Real, Some(profile));
        app.selected = Some(ID);
        assert!(app.protected_checkpoint_unverified(ID));
        assert!(!app.active());
        let source = "https://replacement.example.test/file.zip".to_owned();
        assert_eq!(app.open_replacement(ID).units(), 0);
        assert_eq!(app.confirm_restart_from_zero(ID, source.clone()).units(), 0);
        assert_eq!(app.restart_from_zero(ID, source).units(), 0);
        assert!(app.replacement.is_none() && !app.active());

        // Exercise the command boundary even if an outdated prompt exists.
        let entry = app
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == ID)
            .unwrap();
        entry.path = Some(target.clone());
        app.delete_prompt = Some(DeletePrompt {
            id: ID,
            name: "unverified".into(),
            path: Some(target.clone()),
            error: false,
            busy: true,
            missing_file: false,
            capture_failed: false,
            final_file: None,
        });
        let _ = app.finish_delete_if_ready();
        let prompt = app.delete_prompt.as_ref().unwrap();
        assert!(prompt.error && !prompt.busy);
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(app.protected_checkpoint_unverified(ID));
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_sealed_checkpoint_never_deletes_a_retained_path_by_fallback() {
        let (profile, root) = protected_fixture();
        let journal = profile.journal(ID.0);
        let mut app = App::with_profile(Engine::Real, Some(profile));
        // Model a previously verified live row whose protected journal then
        // disappeared. Its durable marker still forbids the ordinary fallback.
        app.unverified_checkpoints.remove(&ID);
        fs::remove_file(&journal).unwrap();
        let target = root.join("user-file.zip");
        let retained = root.join(".radiance-retained.part");
        radiance_platform::fs::create_new_private(&retained)
            .unwrap()
            .write_all(b"keep")
            .unwrap();
        let entry = app
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == ID)
            .unwrap();
        entry.path = Some(target.clone());
        entry.retained = Some(retained.clone());
        app.delete_prompt = Some(DeletePrompt {
            id: ID,
            name: "verified".into(),
            path: Some(target),
            error: false,
            busy: true,
            missing_file: false,
            capture_failed: false,
            final_file: None,
        });
        let _ = app.finish_delete_if_ready();
        let prompt = app.delete_prompt.as_ref().unwrap();
        assert!(prompt.error && !prompt.busy);
        assert_eq!(fs::read(&retained).unwrap(), b"keep");
        assert!(journal.with_extension("resume-protected").is_file());
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }

    fn record_completed(profile: &Profile, target: &Path) {
        let entry = Entry {
            transfer: Download::restore_history(ID, 4, Some(4), None, State::Completed).unwrap(),
            name: "completed.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: Some(target.to_owned()),
            retained: None,
            telemetry: Telemetry::default(),
            single_attempt: false,
            category_override: None,
        };
        persist_entry(Some(profile), &entry);
    }

    #[test]
    fn completed_history_does_not_authorize_delete_when_protected_checkpoint_is_unreadable() {
        let (profile, root) = protected_fixture();
        let journal = profile.journal(ID.0);
        let target = root.join("completed.zip");
        fs::write(&target, b"keep").unwrap();
        record_completed(&profile, &target);
        let mut app = App::with_profile(Engine::Real, Some(profile));
        app.selected = Some(ID);
        assert!(app.protected_checkpoint_unverified(ID));
        assert_eq!(
            app.selected_entry().unwrap().transfer.state(),
            State::Completed
        );
        assert_eq!(app.selected_entry().unwrap().path.as_ref(), Some(&target));
        assert!(app.can_delete());
        let before = fs::read(&journal).unwrap();
        let _ = app.update(Message::ShowDelete);
        assert!(app.delete_prompt.as_ref().unwrap().final_file.is_some());
        let _ = app.update(Message::DeleteConfirmed);
        assert!(app.delete_prompt.as_ref().unwrap().error);
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert_eq!(fs::read(&journal).unwrap(), before);

        // Losing the required protected manifest after restore also cannot
        // turn a confirmed completed delete into a local-file-only delete.
        let _ = app.update(Message::CloseAdd);
        fs::remove_file(&journal).unwrap();
        let _ = app.update(Message::ShowDelete);
        let _ = app.update(Message::DeleteConfirmed);
        assert!(app.delete_prompt.as_ref().unwrap().error);
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(app.protected_checkpoint_unverified(ID));

        // Actual absence does not authorize discarding an unreadable or
        // missing protected checkpoint.
        fs::remove_file(&target).unwrap();
        let _ = app.update(Message::CloseAdd);
        let _ = app.update(Message::ShowDelete);
        let _ = app.update(Message::DeleteConfirmed);
        assert!(app.delete_prompt.as_ref().unwrap().error);
        assert!(!app.entries.is_empty());
        assert!(!crate::profile::history::is_hidden(
            app.profile.as_ref().unwrap(),
            ID
        ));
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
    fn completed_protected_delete_authenticates_publication_and_confirmation() {
        assert!(
            std::process::Command::new("/usr/bin/dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus.NameHasOwner",
                    "string:org.radiance.TestKeyring",
                ])
                .output()
                .is_ok_and(|output| output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
            "Use tools/bash/verification/test-browser-vault.sh",
        );
        let root = std::env::temp_dir().join(format!(
            "radiance-action-sealed-publication-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let profile = Profile::open(&root).unwrap();
        let journal = profile.journal(ID.0);
        let target = root.join("completed.zip");
        let url = "https://example.test/file.zip?token=synthetic";
        crate::profile::sources::prepare_protection(&profile, ID, true).unwrap();
        crate::profile::sources::save(&profile, ID, url).unwrap();
        let mut part = radiance_storage::PartialFile::create(&target)
            .unwrap()
            .enroll_protected(&journal, url, r#""etag""#, 4)
            .unwrap();
        part.write_all(b"done").unwrap();
        part.publish().unwrap();
        record_completed(&profile, &target);

        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        app.selected = Some(ID);
        assert!(app.protected_checkpoint_unverified(ID));
        assert!(app.can_delete());
        let _ = app.update(Message::ShowDelete);
        assert!(app.delete_prompt.as_ref().unwrap().final_file.is_some());
        // A subsequent change invalidates the confirmation; the authenticated
        // publication must not be removed by the stale dialog.
        fs::write(&target, b"edit").unwrap();
        let _ = app.update(Message::DeleteConfirmed);
        assert!(app.delete_prompt.as_ref().unwrap().error);
        assert_eq!(fs::read(&target).unwrap(), b"edit");
        assert!(journal.exists());
        let _ = app.update(Message::CloseAdd);
        let _ = app.update(Message::ShowDelete);
        let _ = app.update(Message::DeleteConfirmed);
        assert!(!target.exists());
        assert!(!journal.exists());
        assert!(app.entries.is_empty());
        assert!(crate::profile::history::is_hidden(&profile, ID));
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
    fn missing_completed_protected_download_can_be_removed_from_history() {
        assert!(
            std::process::Command::new("/usr/bin/dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus.NameHasOwner",
                    "string:org.radiance.TestKeyring",
                ])
                .output()
                .is_ok_and(|output| output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
            "Use tools/bash/verification/test-browser-vault.sh",
        );
        for (legacy, missing_directory) in [(false, false), (true, false), (false, true)] {
            let root = std::env::temp_dir().join(format!(
                "radiance-action-missing-publication-{}-{legacy}-{missing_directory}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
            ));
            let profile = Profile::open(&root).unwrap();
            let journal = profile.journal(ID.0);
            let destination_dir = root.join("downloads");
            fs::create_dir(&destination_dir).unwrap();
            let target = destination_dir.join("completed.zip");
            let url = "https://example.test/file.zip?token=synthetic";
            let part = radiance_storage::PartialFile::create(&target).unwrap();
            let mut part = if legacy {
                part.enroll(&journal, url, r#""etag""#, 4)
            } else {
                part.enroll_protected(&journal, url, r#""etag""#, 4)
            }
            .unwrap();
            part.write_all(b"done").unwrap();
            part.publish().unwrap();
            crate::profile::sources::prepare_protection(&profile, ID, true).unwrap();
            crate::profile::sources::save(&profile, ID, url).unwrap();
            record_completed(&profile, &target);
            let moved = root.join("moved.zip");
            fs::rename(&target, &moved).unwrap();

            let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
            app.selected = Some(ID);
            assert!(app.protected_checkpoint_unverified(ID));
            assert!(app.can_delete());
            let _ = app.update(Message::ShowDelete);
            assert!(app.delete_prompt.as_ref().unwrap().final_file.is_none());
            // A new occupant after opening the dialog is never authorized.
            fs::write(&target, b"new!").unwrap();
            let _ = app.update(Message::DeleteConfirmed);
            assert!(app.delete_prompt.as_ref().unwrap().error);
            assert_eq!(fs::read(&target).unwrap(), b"new!");
            assert!(journal.exists());
            fs::remove_file(&target).unwrap();
            if missing_directory {
                fs::remove_dir(&destination_dir).unwrap();
            }
            let _ = app.update(Message::DeleteConfirmed);
            assert!(app.delete_prompt.is_none());
            assert!(app.entries.is_empty());
            assert!(!journal.exists());
            assert!(crate::profile::history::is_hidden(&profile, ID));
            assert!(crate::profile::history::read_all(&profile).is_empty());
            assert_eq!(fs::read(&moved).unwrap(), b"done");
            drop(app);
            let restored = App::with_profile(Engine::Real, Some(profile));
            assert!(restored.entries.is_empty());
            drop(restored);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    #[test]
    fn resume_of_unverified_checkpoint_dispatches_worker_without_using_stored_source() {
        use iced::futures::StreamExt;
        let (profile, root) = protected_fixture();
        let journal = profile.journal(ID.0);
        let before = fs::read(&journal).unwrap();
        let mut app = App::with_profile(Engine::Real, Some(profile));
        app.selected = Some(ID);
        assert!(app.can_resume());
        assert!(app.source_for(ID).is_none());
        let task = app.update(Message::Resume);
        assert!(
            matches!(app.retry_request.get(&ID), Some(Request::Resume(path)) if *path == journal)
        );
        // The fixture is malformed, so the worker rejects it before consulting
        // the keyring or HTTP. Drain its terminal event before cleanup.
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        crate::host::block_on(async {
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    let _ = app.update(message);
                }
            }
        });
        assert_eq!(
            app.selected_entry().unwrap().transfer.state(),
            State::Failed(Failure::Storage)
        );
        assert!(app.protected_checkpoint_unverified(ID));
        assert_eq!(fs::read(&journal).unwrap(), before);
        assert!(app.replacement.is_none());
        assert!(app.can_resume()); // A key/storage failure must remain recoverable.
        let retry = app.update(Message::Resume);
        assert!(
            matches!(app.retry_request.get(&ID), Some(Request::Resume(path)) if *path == journal)
        );
        let mut retry_stream = iced_runtime::task::into_stream(retry).unwrap();
        crate::host::block_on(async {
            while let Some(action) = retry_stream.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    let _ = app.update(message);
                }
            }
        });
        assert_eq!(
            app.selected_entry().unwrap().transfer.state(),
            State::Failed(Failure::Storage)
        );
        assert_eq!(fs::read(&journal).unwrap(), before);
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }
}
