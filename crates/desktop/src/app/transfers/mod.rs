mod events;
mod launch;

use super::*;

// Headers and a zero-offset checkpoint can precede a truncated body. A
// retained unverified partial is emitted only for a nonempty file; a valid
// zero-byte download is admitted once publication succeeds.
fn source_accepted(notice: &Notice) -> bool {
    match notice {
        Notice::RetainedPartial(_) | Notice::Event(Event::Published(_)) => true,
        Notice::NetworkProgress { received, .. }
        | Notice::DurableOffset { received, .. }
        | Notice::Checkpoint(received)
        | Notice::Event(Event::Progress { received, .. }) => *received > 0,
        _ => false,
    }
}

impl App {
    pub(super) fn start(&mut self) -> Task<Message> {
        if self.active() {
            return Task::none();
        }
        let Some(destination) = self
            .draft
            .as_ref()
            .filter(|draft| draft.valid_description() && draft.valid_url())
            .and_then(Draft::destination)
        else {
            return Task::none();
        };
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.schedule.is_some())
        {
            return self.queue_draft();
        }
        let Some(draft) = self.draft.take() else {
            return Task::none();
        };
        self.start_with_destination(draft, destination, true)
    }

    pub(in crate::app) fn start_with_destination(
        &mut self,
        draft: Draft,
        destination: Destination,
        remember_folder: bool,
    ) -> Task<Message> {
        let id = DownloadId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.start_with_id(id, draft, destination, remember_folder, true)
    }

    pub(in crate::app) fn start_with_id(
        &mut self,
        id: DownloadId,
        draft: Draft,
        destination: Destination,
        remember_folder: bool,
        show_progress: bool,
    ) -> Task<Message> {
        let mut transfer = Download::new(id);
        if transfer.command(Command::Start, SystemTime::now()).is_err() {
            return Task::none();
        }
        let Some(attempt) = transfer.active_attempt() else {
            return Task::none();
        };
        let preview = destination.preview();
        let category = draft
            .category
            .unwrap_or_else(|| self.preferences.classify(&preview));
        let provisional = self.engine == Engine::Real;
        if remember_folder
            && !provisional
            && let Some(folder) = preview.parent().filter(|candidate| candidate.is_dir())
        {
            self.note_folder(folder.to_owned());
            self.remember_destination(
                folder,
                draft.destination_user_set,
                draft.remember_category_folder.then_some(category),
            );
        }
        self.entries.push(Entry {
            transfer,
            name: filename(&preview),
            category,
            description: draft.description.clone(),
            path: Some(preview),
            retained: None,
            telemetry: Telemetry::default(),
            category_override: draft.category,
        });
        if !provisional {
            self.filter = StatusFilter::All;
            self.category = None;
        }
        if show_progress {
            self.selected = Some(id);
            self.selected_by_click = false;
        }
        let journal = self.profile.as_ref().map(|profile| profile.journal(id.0));
        self.remember_source(id, &draft.url);
        self.original_sources
            .insert(id, draft.url.trim().to_owned());
        let url = draft.url.trim().to_owned();
        if provisional {
            self.pending_source = Some(PendingSource {
                id,
                draft,
                remember_folder,
            });
            if show_progress {
                self.showing_progress = Some(id);
                self.show_progress_details = false;
            }
        }
        self.launch(
            id,
            attempt,
            Request::New {
                url,
                destination,
                journal,
            },
        )
    }

    pub(in crate::app) fn awaiting_source(&self, id: DownloadId) -> bool {
        self.pending_source
            .as_ref()
            .is_some_and(|pending| pending.id == id)
    }

    fn accept_initial_source(&mut self, id: DownloadId) {
        let Some(PendingSource {
            draft,
            remember_folder,
            ..
        }) = self.pending_source.take()
        else {
            return;
        };
        let folder = self
            .entries
            .iter()
            .find(|entry| entry.transfer.id() == id)
            .and_then(|entry| Some((entry.path.as_ref()?.parent()?.to_owned(), entry.category)));
        if remember_folder && let Some((folder, category)) = folder {
            self.note_folder(folder.clone());
            self.remember_destination(
                &folder,
                draft.destination_user_set,
                draft.remember_category_folder.then_some(category),
            );
        }
        if self.schedule_running != Some(id) {
            self.filter = StatusFilter::All;
            self.category = None;
        }
        *self.history_projection.borrow_mut() = Default::default();
    }

    fn reject_initial_source(
        &mut self,
        id: DownloadId,
        issue: Option<(Failure, Option<Diagnostic>)>,
    ) -> Task<Message> {
        let Some(PendingSource { mut draft, .. }) = self.pending_source.take() else {
            return Task::none();
        };
        let reopen = self.showing_progress == Some(id);
        self.showing_progress = self.showing_progress.filter(|open| *open != id);
        if self.selected == Some(id) {
            self.selected = None;
        }
        if self.recoverable.remove(&id)
            && let Some(profile) = &self.profile
            && let Some(target) = self
                .entries
                .iter()
                .find(|entry| entry.transfer.id() == id)
                .and_then(|entry| entry.path.clone())
        {
            let journal = profile.journal(id.0);
            // This branch is reached only after the worker terminates or while
            // waiting to retry. Never delete a nonempty or published download.
            let _cleanup = std::thread::Builder::new()
                .name("radiance-empty-checkpoint".into())
                .spawn(move || {
                    let _ = radiance_storage::discard_empty_checkpoint(&journal, &target);
                });
        }
        self.resuming_attempt = self.resuming_attempt.filter(|pending| *pending != id);
        self.entries.retain(|entry| entry.transfer.id() != id);
        self.worker = None;
        self.retry_at = None;
        self.retry_request = None;
        self.requested_stop = None;
        self.retries.remove(&id);
        self.sources.remove(&id);
        self.original_sources.remove(&id);
        self.finish_scheduled(id, false);
        if reopen && !self.other_modal() {
            draft.initial_issue = issue;
            self.draft = Some(draft);
            return Task::batch([
                self.refresh_draft_destination_preview(),
                iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD),
            ]);
        }
        Task::none()
    }

    pub(super) fn resume(&mut self, id: DownloadId) -> Task<Message> {
        let Some(profile) = &self.profile else {
            return Task::none();
        };
        let journal = profile.journal(id.0);
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id)
        else {
            return Task::none();
        };
        if entry
            .transfer
            .command(Command::Resume, SystemTime::now())
            .is_err()
        {
            return Task::none();
        }
        let Some(attempt) = entry.transfer.active_attempt() else {
            return Task::none();
        };
        let request = self
            .replacement_attempt
            .as_ref()
            .filter(|(origin, _)| *origin == id)
            .map(|(_, url)| Request::Replace {
                journal: journal.clone(),
                url: url.clone(),
            })
            .unwrap_or(Request::Resume(journal));
        self.launch(id, attempt, request)
    }

    pub(crate) fn retry_feedback(&self, id: DownloadId) -> Option<(u8, u64)> {
        let (_, when) = self.retry_at.filter(|(active, _)| *active == id)?;
        let remaining = when.saturating_duration_since(Instant::now());
        Some((
            *self.retries.get(&id)?,
            remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0),
        ))
    }

    pub(super) fn next_retry_request(&self, id: DownloadId) -> Option<Request> {
        let (owner, original) = self.retry_request.as_ref()?;
        if *owner != id {
            return None;
        }
        if self
            .replacement_attempt
            .as_ref()
            .is_some_and(|(pending, _)| *pending == id)
        {
            return Some(original.clone());
        }
        if self.recoverable.contains(&id) {
            return Some(Request::Resume(self.profile.as_ref()?.journal(id.0)));
        }
        if self.awaiting_source(id) {
            // A known Content-Length without any body data is not a partial
            // to restart. Repeat the original request, including its folder
            // and server-derived filename policy.
            return Some(original.clone());
        }
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.transfer.id() == id)?;
        if entry.retained.is_some()
            || entry.transfer.progress().total().is_some()
            || entry.transfer.progress().received() > 0
        {
            let url = match original {
                Request::New { url, .. }
                | Request::Restart { url, .. }
                | Request::Replace { url, .. } => url.clone(),
                Request::Resume(_) => return None,
            };
            return Some(Request::Restart {
                url,
                path: entry.path.clone()?,
                retained: entry.retained.clone(),
                journal: self.profile.as_ref().map(|profile| profile.journal(id.0)),
            });
        }
        Some(original.clone())
    }

    pub(super) fn retry(&mut self, id: DownloadId, previous: AttemptId) -> Task<Message> {
        let Some(request) = self.next_retry_request(id) else {
            return Task::none();
        };
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id)
        else {
            return Task::none();
        };
        if entry
            .transfer
            .event(Event::StartRetry(previous), SystemTime::now())
            .is_err()
        {
            return Task::none();
        }
        let Some(attempt) = entry.transfer.active_attempt() else {
            return Task::none();
        };
        if let Request::Restart { url, .. } = &request {
            self.replacement_attempt = Some((id, url.clone()));
        }
        self.launch(id, attempt, request)
    }

    pub(super) fn request_stop(&mut self, reason: PauseReason) -> Task<Message> {
        let Some(id) = self.selected else {
            return Task::none();
        };
        self.retries.remove(&id);
        if let Some((_, stop)) = self.worker.as_ref().filter(|(running, _)| *running == id) {
            self.requested_stop = Some((id, reason));
            stop.store(true, Ordering::Relaxed);
        } else if self.awaiting_source(id) {
            return self.reject_initial_source(id, None);
        } else if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id)
            && entry
                .transfer
                .command(stop_command(reason), SystemTime::now())
                .is_ok()
        {
            self.retry_at = None;
            self.retry_request = None;
            if self
                .replacement_attempt
                .as_ref()
                .is_some_and(|(pending, _)| *pending == id)
            {
                self.replacement_attempt = None;
            }
            persist_entry(self.profile.as_ref(), entry);
        }
        Task::none()
    }
}
