use super::*;
use crate::runtime::{files::discard_data, notifications::NotificationKind};

impl App {
    pub(super) fn remember_source(&mut self, id: DownloadId, url: &str) {
        let url = url.trim();
        self.sources.insert(id, url.to_owned());
    }

    pub(super) fn source_for(&self, id: DownloadId) -> Option<String> {
        // The journal is authoritative if replacement validation committed before
        // the process could also update the private source record.
        if self.recoverable.contains(&id)
            && let Some((url, _)) = self
                .profile
                .as_ref()
                .and_then(|profile| profile.restart_source(id.0).ok().flatten())
        {
            return Some(url);
        }
        self.sources.get(&id).cloned().or_else(|| {
            crate::profile::sources::load(self.profile.as_ref()?, id)
                .ok()
                .flatten()
        })
    }

    pub(super) fn offer_replacement_after_failure(&mut self, id: DownloadId) -> Task<Message> {
        self.replacement_attempt.remove(&id);
        self.open_replacement(id)
    }

    pub(super) fn open_replacement(&mut self, id: DownloadId) -> Task<Message> {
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
        });
        Task::none()
    }

    pub(super) fn restart_from_zero(&mut self, id: DownloadId, url: String) -> Task<Message> {
        if !self.has_transfer_slot(&url) {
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
        if !prompt.busy {
            return Task::none();
        }
        let id = prompt.id;
        let Some(entry) = self.entries.iter().find(|entry| entry.transfer.id() == id) else {
            self.delete_prompt = None;
            return Task::none();
        };
        if entry.transfer.active_attempt().is_some() {
            return Task::none();
        }
        if self.awaiting_source(id) && self.waiting_site_credentials(id) {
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
                if let Some(path) = &entry.path {
                    discard_data(
                        journal.as_deref(),
                        path,
                        entry.retained.as_deref(),
                        entry.transfer.state() == State::Completed,
                        prompt.final_file.take(),
                    )?;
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
