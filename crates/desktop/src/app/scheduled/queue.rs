//! Persist scheduled jobs and admit due occurrences.
use super::*;
impl App {
    pub(in crate::app) fn queue_draft(&mut self) -> Task<Message> {
        let Some(draft) = &self.draft else {
            return Task::none();
        };
        if let Some(form) = &draft.schedule {
            let Some(when) = form.unix_seconds() else {
                if let Some(draft) = &mut self.draft {
                    draft.schedule_issue = Some(ScheduledIssue::InvalidTime);
                }
                return Task::none();
            };
            self.queue_draft_at(when, now_seconds())
        } else {
            self.queue_draft_at(0, now_seconds())
        }
    }

    pub(in crate::app) fn queue_draft_at(&mut self, when: u64, now: u64) -> Task<Message> {
        let Some(draft) = &self.draft else {
            return Task::none();
        };
        if draft.single_attempt || (when != 0 && when <= now) || !draft.valid_description() {
            return Task::none();
        }
        let urls: Vec<&str> = if draft.batch.is_some() {
            draft.batch_links().map(|(_, url)| url).collect()
        } else if draft.valid_url() {
            vec![draft.url.trim()]
        } else {
            Vec::new()
        };
        let Some(&first_url) = urls.first() else {
            return Task::none();
        };
        let recurrence = draft
            .schedule
            .as_ref()
            .map_or(Recurrence::Once, |form| form.recurrence());
        let folder_required = draft.requires_queue_folder();
        let can_write =
            self.schedule_queue.len().saturating_add(urls.len()) <= scheduled::MAX_SCHEDULED;
        let Some(next_id) = self
            .next_id
            .checked_add(urls.len() as u64)
            .filter(|_| can_write)
        else {
            if let Some(draft) = &mut self.draft {
                draft.schedule_issue = Some(ScheduledIssue::Storage);
            }
            return Task::none();
        };
        // A batch has one destination. Resolve its type once, not once per URL.
        if draft.destination.is_empty() {
            return Task::none();
        }
        let resolved_path = if folder_required || draft.configured_destination {
            format!("{}/", draft.destination.trim_end_matches('/'))
        } else {
            draft.destination.clone()
        };
        let Some(resolved) = resolve_destination(first_url, &resolved_path) else {
            return Task::none();
        };
        let folder = resolved.explicit_file().is_none();
        if folder_required && !folder {
            return Task::none();
        }
        let preview = resolved.preview();
        let remembered_folder = preview.parent().map(Path::to_owned);
        let remember_category = draft.remember_category_folder.then(|| {
            draft
                .category
                .unwrap_or_else(|| self.preferences.classify(&preview))
        });
        let free_choice = draft.destination_user_set;
        let browser = draft
            .browser_filename
            .as_ref()
            .map(|filename| scheduled::BrowserSource {
                filename: filename.clone(),
                #[cfg(all(feature = "browser", target_os = "linux"))]
                origin: draft.browser_origin.as_ref().map(|origin| {
                    serde_json::to_string(origin)
                        .expect("serializing a browser origin to a string cannot fail")
                }),
                #[cfg(not(all(feature = "browser", target_os = "linux")))]
                origin: None,
            });
        let mut next = self.schedule_queue.clone();
        for (id, url) in (self.next_id..next_id).zip(urls) {
            next.push(Scheduled {
                id,
                when,
                recurrence,
                url: url.to_owned(),
                destination: draft.destination.clone(),
                description: draft.description.clone(),
                category: draft.category,
                configured_destination: folder,
                launched: false,
                name_probe: browser.as_ref().map(|source| Some(source.filename.clone())),
                browser: browser.clone(),
            });
        }
        next.sort_unstable_by_key(|job| (job.when, job.id));
        let browser_context = draft.browser_context.clone();
        if !self.write_schedule(next) {
            if let Some(draft) = &mut self.draft {
                draft.schedule_issue = Some(ScheduledIssue::Storage);
            }
            return Task::none();
        }
        if let Some(folder) = remembered_folder {
            self.note_folder(folder.clone());
            self.remember_destination(&folder, free_choice, remember_category);
        }
        if let Some(context) = browser_context {
            self.browser_contexts
                .insert(DownloadId(self.next_id), context);
        }
        self.next_id = next_id;
        self.draft = None;
        self.open_scheduled()
    }

    pub(in crate::app) fn has_waiting_downloads(&self) -> bool {
        let now = now_seconds();
        !self.schedule_write_error
            && self
                .schedule_queue
                .iter()
                .any(|job| !job.launched && job.when <= now)
    }

    pub(in crate::app) fn schedule_timer(&self) -> Subscription<Message> {
        if self.shutdown_requested || self.schedule_owner.is_none() || self.schedule_write_error {
            return Subscription::none();
        }
        let Some(when) = self
            .schedule_queue
            .iter()
            .filter(|job| !job.launched)
            .map(|job| job.when)
            .min()
        else {
            return Subscription::none();
        };
        let seconds = if when.saturating_sub(now_seconds()) <= 30 {
            1
        } else {
            15
        };
        iced::time::every(Duration::from_secs(seconds)).map(|_| Message::ScheduleTick)
    }

    pub(in crate::app) fn run_scheduled_due_at(&mut self, now: u64) -> Task<Message> {
        if self.shutdown_requested
            || self.schedule_owner.is_none()
            || self.schedule_write_error
            || self.connection.check_quota().is_err()
        {
            return Task::none();
        }
        // The HEAD worker is independent of the transfer limit. Even when all
        // download slots are busy, it keeps resolving names for waiting rows.
        let mut starts = vec![self.probe_next_schedule_name()];
        // A queue slot remains reserved during automatic retries. Global and
        // host caps also include transfers started outside the queue.
        while self.schedule_running.len() < usize::from(self.preferences.max_active_queued)
            && let Some(job) = self
                .schedule_queue
                .iter()
                .filter(|job| !job.launched && job.when <= now && self.has_transfer_slot(&job.url))
                .min_by_key(|job| (if job.when == 0 { now } else { job.when }, job.id))
                .cloned()
        {
            let waiting_for_headers = self.schedule_name_in_flight == Some(job.id)
                || self.needs_schedule_name_probe(&job);
            let draft = Draft {
                url: job.url,
                destination: job.destination,
                description: job.description,
                category: job.category,
                configured_destination: job.configured_destination,
                browser_filename: job.browser.as_ref().map(|source| source.filename.clone()),
                #[cfg(all(feature = "browser", target_os = "linux"))]
                browser_origin: job
                    .browser
                    .as_ref()
                    .and_then(|source| source.origin.as_deref())
                    .and_then(|origin| serde_json::from_str(origin).ok()),
                browser_context: self.browser_contexts.get(&DownloadId(job.id)).cloned(),
                ..Draft::default()
            };
            // Do not reinterpret a missing folder as a filename.
            let destination = draft
                .destination()
                .filter(|choice| choice.explicit_file().is_none() == job.configured_destination);
            if destination.is_some() && waiting_for_headers {
                break;
            }

            let mut next = self.schedule_queue.clone();
            let Some(current) = next.iter_mut().find(|current| current.id == job.id) else {
                break;
            };
            current.launched = true;
            if !self.write_schedule(next) {
                break;
            }
            let Some(mut destination) = destination else {
                continue;
            };
            if let Some(filename) = job
                .name_probe
                .flatten()
                .as_deref()
                .or_else(|| job.browser.as_ref().map(|source| source.filename.as_str()))
            {
                destination = destination.with_filename_hint(filename);
            }
            if job.recurrence != Recurrence::Once {
                destination = destination.with_unique_name();
            }
            let id = DownloadId(job.id);
            self.schedule_running.insert(id);
            starts.push(self.start_with_id(id, draft, destination, false, false));
        }
        Task::batch(starts)
    }

    pub(in crate::app) fn change_scheduled(&mut self, id: u64, retry: bool) -> Task<Message> {
        if !self.showing_scheduled || self.schedule_running.contains(&DownloadId(id)) {
            return Task::none();
        }
        let mut next = self.schedule_queue.clone();
        let Some(index) = next.iter().position(|job| job.id == id) else {
            return Task::none();
        };
        if retry {
            if !next[index].launched {
                return Task::none();
            }
            // A new transfer ID avoids any empty journal from a prior attempt.
            if self.next_id == u64::MAX {
                return Task::none();
            }
            next[index].id = self.next_id;
            next[index].launched = false;
            next[index].name_probe = None;
        } else {
            next.remove(index);
        }
        if !self.write_schedule(next) {
            return Task::none();
        }
        let existing_label = self.schedule_labels.remove(&id);
        let context = self.browser_contexts.remove(&DownloadId(id));
        if retry && let Some(context) = context {
            self.browser_contexts
                .insert(DownloadId(self.next_id), context);
        }
        if retry {
            if let Some(label) = existing_label {
                self.schedule_labels.insert(self.next_id, label);
            }
            self.next_id = self.next_id.saturating_add(1);
            // A result requested before the ID change cannot supply its label.
            return self.refresh_schedule_labels();
        }
        Task::none()
    }

    pub(in crate::app) fn finish_scheduled(&mut self, id: DownloadId, admitted: bool) {
        if !self.schedule_running.remove(&id) || !admitted {
            return;
        }
        let Some(index) = self.schedule_queue.iter().position(|job| job.id == id.0) else {
            return;
        };
        let mut next = self.schedule_queue.clone();
        let mut next_id = self.next_id;
        complete_job(&mut next, index, &mut next_id, now_seconds());
        if self.write_schedule(next) {
            self.next_id = next_id;
            self.schedule_labels.remove(&id.0);
        }
    }

    pub(in crate::app) fn after_transfer_batch(&mut self, previous_id: u64) -> Task<Message> {
        if self.shutdown_requested {
            return self.finish_shutdown();
        }
        if self.showing_scheduled && previous_id != self.next_id {
            return self.refresh_schedule_labels();
        }
        Task::none()
    }

    pub(in crate::app) fn write_schedule(&mut self, next: Vec<Scheduled>) -> bool {
        if self.schedule_owner.is_none() {
            return false;
        }
        let Some(profile) = self.profile.as_ref() else {
            return false;
        };
        match scheduled::save(profile, &self.schedule_queue, &next) {
            Ok(()) => {
                self.schedule_queue = next;
                self.schedule_name_attempted
                    .retain(|id| self.schedule_queue.iter().any(|job| job.id == *id));
                self.schedule_write_error = false;
                true
            }
            Err(_) => {
                self.schedule_write_error = true;
                false
            }
        }
    }
}
