mod events;
mod launch;

use super::*;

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
        if remember_folder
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
            description: draft.description,
            path: Some(preview),
            retained: None,
            telemetry: Telemetry::default(),
            category_override: draft.category,
        });
        self.filter = StatusFilter::All;
        self.category = None;
        self.selected = Some(id);
        self.selected_by_click = false;
        let journal = self.profile.as_ref().map(|profile| profile.journal(id.0));
        self.remember_source(id, &draft.url);
        self.original_sources
            .insert(id, draft.url.trim().to_owned());
        self.launch(
            id,
            attempt,
            Request::New {
                url: draft.url.trim().to_owned(),
                destination,
                journal,
            },
        )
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

    pub(super) fn request_stop(&mut self, reason: PauseReason) {
        let Some(id) = self.selected else {
            return;
        };
        self.retries.remove(&id);
        if let Some((_, stop)) = self.worker.as_ref().filter(|(running, _)| *running == id) {
            self.requested_stop = Some((id, reason));
            stop.store(true, Ordering::Relaxed);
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
    }
}
