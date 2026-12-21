use super::*;
use crate::profile::scheduled::{self, Scheduled};
use schedule_time::Recurrence;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScheduledIssue {
    InvalidTime,
    Storage,
}

pub(super) fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

impl App {
    pub(crate) fn scheduled_name(&self, job: &Scheduled) -> String {
        if job.launched
            && let Some(name) = self
                .entries
                .iter()
                .find(|entry| entry.transfer.id() == DownloadId(job.id))
                .and_then(|entry| entry.path.as_deref())
                .and_then(Path::file_name)
        {
            return crate::ui::picker::display(name);
        }
        crate::ui::dialogs::schedule::queue_name(job, self.language)
    }

    pub(crate) fn scheduled_category(&self, job: &Scheduled) -> Category {
        job.category.unwrap_or_else(|| {
            let name = self.scheduled_name(job);
            self.preferences.classify(Path::new(&name))
        })
    }

    pub(crate) fn scheduled_rows(&self) -> Vec<&Scheduled> {
        if self.schedule_queue.is_empty() || self.filter == StatusFilter::Finished {
            return Vec::new();
        }
        let query = self.query.trim().to_lowercase();
        self.schedule_queue
            .iter()
            .filter(|job| {
                let id = DownloadId(job.id);
                // Provisional transfers are deliberately hidden. Keep their scheduled
                // row visible until the normal history row is admitted.
                (!job.launched
                    || self.awaiting_source(id)
                    || !self.entries.iter().any(|entry| entry.transfer.id() == id))
                    && self
                        .category
                        .is_none_or(|category| category == self.scheduled_category(job))
                    && (query.is_empty()
                        || self.scheduled_name(job).to_lowercase().contains(&query)
                        || job.description.to_lowercase().contains(&query))
            })
            .collect()
    }

    fn needs_schedule_name_probe(&self, job: &Scheduled) -> bool {
        job.configured_destination
            && !job.launched
            && job.name_probe.is_none()
            && !self.schedule_name_attempted.contains(&job.id)
    }

    pub(super) fn probe_next_schedule_name(&mut self) -> Task<Message> {
        if self.shutdown_requested
            || self.schedule_owner.is_none()
            || self.schedule_name_in_flight.is_some()
        {
            return Task::none();
        }
        let now = now_seconds();
        let Some(job) = self
            .schedule_queue
            .iter()
            .filter(|job| self.needs_schedule_name_probe(job))
            .min_by_key(|job| (if job.when == 0 { now } else { job.when }, job.id))
        else {
            return Task::none();
        };
        let id = job.id;
        let url = job.url.clone();
        let proxy_settings = self.preferences.proxy.clone();
        let proxy_credentials = self.proxy_credentials.clone();
        let agent =
            radiance_http::UserAgent::parse(&self.preferences.user_agent).unwrap_or_default();
        self.schedule_name_in_flight = Some(id);
        self.schedule_name_attempted.insert(id);
        let (sender, receiver) = iced::futures::channel::oneshot::channel();
        let _thread = std::thread::Builder::new()
            .name("radiance-schedule-filename".into())
            .spawn(move || {
                let proxy = super::proxy::resolve(&proxy_settings, &proxy_credentials);
                let result = radiance_http::probe_filename_with_proxy(&url, &agent, None, &proxy)
                    .ok()
                    .flatten();
                let _ = sender.send(result);
            });
        Task::perform(
            async move { receiver.await.unwrap_or_default() },
            move |name| Message::ScheduleNameChecked(id, name),
        )
    }

    pub(super) fn finish_schedule_name_probe(
        &mut self,
        id: u64,
        name: Option<String>,
    ) -> Task<Message> {
        if self.schedule_name_in_flight != Some(id) {
            return Task::none();
        }
        self.schedule_name_in_flight = None;
        if !self.schedule_write_error
            && let Some(profile) = &self.profile
            && let Some(index) = self
                .schedule_queue
                .iter()
                .position(|job| job.id == id && !job.launched)
        {
            let mut next = self.schedule_queue.clone();
            next[index].name_probe = Some(name);
            // Filename lookup is optional; a persistence error must never
            // stop the scheduler or retry a URL in a tight loop.
            if scheduled::save(profile, &self.schedule_queue, &next).is_ok() {
                self.schedule_queue = next;
                self.schedule_name_attempted.remove(&id);
            }
        }
        Task::batch([
            self.run_scheduled_due_at(now_seconds()),
            self.probe_next_schedule_name(),
        ])
    }

    pub(super) fn open_scheduled(&mut self) -> Task<Message> {
        self.showing_scheduled = true;
        self.schedule_labels.clear();
        Task::batch([
            self.refresh_schedule_labels(),
            self.probe_next_schedule_name(),
        ])
    }

    pub(super) fn refresh_schedule_labels(&mut self) -> Task<Message> {
        self.schedule_label_generation = self.schedule_label_generation.wrapping_add(1);
        let generation = self.schedule_label_generation;
        let times = self
            .schedule_queue
            .iter()
            .filter(|job| job.when != 0)
            .map(|job| (job.id, job.when))
            .collect();
        let format = self.preferences.clock_format;
        let (sender, receiver) = iced::futures::channel::oneshot::channel();
        let _thread = std::thread::Builder::new()
            .name("radiance-schedule-labels".into())
            .spawn(move || {
                let _ = sender.send(schedule_time::queue_labels(times, format));
            });
        Task::perform(
            async move { receiver.await.unwrap_or_default() },
            move |labels| Message::ScheduleLabels(generation, labels),
        )
    }

    pub(super) fn toggle_schedule(&mut self) -> Task<Message> {
        if self.picker.is_some() || self.schedule_editor.is_some() {
            return Task::none();
        }
        let Some(draft) = self.draft.as_mut().filter(|draft| draft.schedule_available) else {
            return Task::none();
        };
        if draft.schedule.take().is_some() {
            draft.schedule_issue = None;
            Task::none()
        } else {
            self.open_schedule_editor()
        }
    }

    pub(super) fn open_schedule_editor(&mut self) -> Task<Message> {
        if self.picker.is_some() || self.schedule_editor.is_some() {
            return Task::none();
        }
        let Some(draft) = self.draft.as_mut().filter(|draft| draft.schedule_available) else {
            return Task::none();
        };
        draft.clipboard_request = None;
        draft.cancel_batch_paste();
        let format = self.preferences.clock_format;
        self.schedule_editor = Some(if let Some(mut form) = draft.schedule.clone() {
            form.reformat(format);
            form
        } else {
            schedule_time::ScheduleForm::new(format)
        });
        self.schedule_editor_invalid = false;
        if let Some(form) = &mut self.schedule_editor {
            form.normalize_clock();
        }
        let field = crate::ui::dialogs::schedule::HOURS_FIELD;
        iced::widget::operation::focus(field)
            .chain(iced::widget::operation::select_range(field, 3, 5))
    }

    pub(super) fn edit_schedule(&mut self, change: impl FnOnce(&mut schedule_time::ScheduleForm)) {
        if let Some(form) = &mut self.schedule_editor {
            change(form);
            self.schedule_editor_invalid = false;
        }
    }

    pub(super) fn apply_schedule_editor(&mut self) -> Task<Message> {
        let Some(form) = &self.schedule_editor else {
            return Task::none();
        };
        if form.unix_seconds().is_none() {
            self.schedule_editor_invalid = true;
            return Task::none();
        }
        if let Some(draft) = &mut self.draft {
            let mut accepted = self.schedule_editor.take();
            if let Some(form) = &mut accepted {
                form.normalize_clock();
            }
            draft.schedule = accepted;
            draft.schedule_issue = None;
        }
        self.close_schedule_editor()
    }

    pub(super) fn close_schedule_editor(&mut self) -> Task<Message> {
        self.schedule_editor = None;
        self.schedule_editor_invalid = false;
        if let Some(draft) = &self.draft {
            let field = if draft.batch.is_some() {
                crate::ui::dialogs::BATCH_LINK_FIELD
            } else {
                crate::ui::dialogs::URL_FIELD
            };
            iced::widget::operation::focus(field)
        } else {
            Task::none()
        }
    }

    pub(super) fn queue_draft(&mut self) -> Task<Message> {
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

    pub(super) fn queue_draft_at(&mut self, when: u64, now: u64) -> Task<Message> {
        let Some(draft) = &self.draft else {
            return Task::none();
        };
        if (when != 0 && when <= now) || !draft.valid_description() {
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
                name_probe: None,
            });
        }
        next.sort_unstable_by_key(|job| (job.when, job.id));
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
        self.next_id = next_id;
        self.draft = None;
        self.open_scheduled()
    }

    pub(super) fn has_waiting_downloads(&self) -> bool {
        let now = now_seconds();
        !self.schedule_write_error
            && self
                .schedule_queue
                .iter()
                .any(|job| !job.launched && job.when <= now)
    }

    pub(super) fn schedule_timer(&self) -> Subscription<Message> {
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

    pub(super) fn run_scheduled_due_at(&mut self, now: u64) -> Task<Message> {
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
            if let Some(Some(filename)) = job.name_probe {
                destination = destination.with_filename_hint(&filename);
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

    pub(super) fn change_scheduled(&mut self, id: u64, retry: bool) -> Task<Message> {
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

    pub(super) fn after_transfer_batch(&mut self, previous_id: u64) -> Task<Message> {
        if self.shutdown_requested {
            return self.finish_shutdown();
        }
        if self.showing_scheduled && previous_id != self.next_id {
            return self.refresh_schedule_labels();
        }
        Task::none()
    }

    pub(super) fn write_schedule(&mut self, next: Vec<Scheduled>) -> bool {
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

/// Reconcile admitted rows on restart without replaying a completed occurrence.
pub(super) fn reconcile_scheduled(
    items: &mut Vec<Scheduled>,
    entries: &[Entry],
    next_id: &mut u64,
) {
    let now = now_seconds();
    for index in (0..items.len()).rev() {
        let item = &items[index];
        if item.launched && entries.iter().any(|entry| entry.transfer.id().0 == item.id) {
            complete_job(items, index, next_id, now);
        }
    }
    items.sort_unstable_by_key(|job| (job.when, job.id));
}

fn complete_job(items: &mut Vec<Scheduled>, index: usize, next_id: &mut u64, now: u64) {
    let job = &mut items[index];
    if job.recurrence == Recurrence::Once {
        items.remove(index);
    } else if *next_id != u64::MAX
        && let Some(when) = schedule_time::next_occurrence(job.when, now, job.recurrence)
    {
        job.id = *next_id;
        job.when = when;
        job.launched = false;
        // A recurring URL may serve a different filename for its next edition.
        job.name_probe = None;
        *next_id += 1;
    }
    // An unresolvable recurrence remains visible as needing intervention.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self(std::env::temp_dir().join(format!(
                "radiance-scheduled-{name}-{}-{nanos}",
                std::process::id()
            )))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn batch_is_explicit_and_pending_members_survive_reopening() {
        let root = Scratch::new("batch");
        let profile = Profile::open(&root.0).unwrap();
        let output = root.0.join("output");
        fs::create_dir(&output).unwrap();
        {
            let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
            let _ = app.update(Message::ShowAdd);
            let _ = app.update(Message::DestinationChanged(
                output.to_string_lossy().into_owned(),
            ));
            let _ = app.update(Message::ToggleBatch);
            let _ = app.update(Message::BatchChanged("http://127.0.0.1:9/a.zip".into()));
            let _ = app.update(Message::BatchAddLink);
            let remove = app.draft.as_ref().unwrap().batch_links().next().unwrap().0;
            let _ = app.update(Message::RemoveBatchLink(remove));
            let _ = app.update(Message::BatchChanged("http://127.0.0.1:9/a.zip".into()));
            let _ = app.update(Message::BatchAddLink);
            let _ = app.update(Message::BatchChanged("http://127.0.0.1:9/b.zip".into()));
            let _ = app.update(Message::BatchAddLink);
            assert!(app.schedule_queue.is_empty() && !app.active());
            assert_eq!(app.draft.as_ref().unwrap().batch_summary().valid, 2);
            let _ = app.update(Message::RememberDraftCategoryFolder);
            let _ = app.update(Message::Start);
            assert!(app.draft.is_none());
            assert_eq!(app.schedule_queue.len(), 2);
            assert_eq!(app.schedule_name_in_flight, Some(app.schedule_queue[0].id));
            let _ = app.run_scheduled_due_at(now_seconds());
            assert!(!app.active(), "the first GET must wait for its HEAD result");
            assert!(
                app.schedule_queue
                    .iter()
                    .all(|job| job.when == 0 && !job.launched)
            );
        }
        let app = App::with_profile(Engine::Real, Some(profile));
        assert_eq!(app.scheduled_rows().len(), 2);
        assert_eq!(
            Path::new(&app.preferences.rule(Category::Archive).folder),
            output
        );
        assert_eq!(app.schedule_queue[0].url, "http://127.0.0.1:9/a.zip");
        assert_eq!(app.schedule_queue[1].url, "http://127.0.0.1:9/b.zip");
    }

    #[test]
    fn queue_skips_a_saturated_host_without_exceeding_the_global_limit() {
        let root = Scratch::new("slots");
        let profile = Profile::open(&root.0).unwrap();
        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let same = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = TcpListener::bind("127.0.0.2:0").unwrap();
        let last = TcpListener::bind("127.0.0.3:0").unwrap();
        let mut app = App::with_profile(Engine::Real, Some(profile));
        app.preferences.max_active_downloads = 2;
        app.preferences.max_active_per_host = 1;
        let jobs: Vec<_> = [&first, &same, &other, &last]
            .into_iter()
            .enumerate()
            .map(|(offset, origin)| Scheduled {
                id: (offset + 1) as u64,
                when: 0,
                recurrence: Recurrence::Once,
                url: format!("http://{}/file-{offset}", origin.local_addr().unwrap()),
                destination: root
                    .0
                    .join(format!("file-{offset}"))
                    .to_string_lossy()
                    .into_owned(),
                description: String::new(),
                category: None,
                configured_destination: false,
                launched: false,
                name_probe: None,
            })
            .collect();
        assert!(app.write_schedule(jobs));
        app.next_id = 5;
        let _ = app.run_scheduled_due_at(now_seconds());
        let _ = app.run_scheduled_due_at(now_seconds());
        assert_eq!(app.schedule_running, HashSet::from([DownloadId(1)]));
        assert!(app.schedule_queue.iter().skip(1).all(|job| !job.launched));
        app.preferences.max_active_queued = 2;
        let _ = app.run_scheduled_due_at(now_seconds());
        assert_eq!(
            app.schedule_running,
            HashSet::from([DownloadId(1), DownloadId(3)])
        );
        assert!(!app.schedule_queue[1].launched);
        assert!(!app.schedule_queue[3].launched);
        drop(first);
        drop(other);
    }

    #[test]
    fn a_recurring_occurrence_keeps_the_rule_but_reserves_a_fresh_id() {
        let root = Scratch::new("recur");
        let profile = Profile::open(&root.0).unwrap();
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        let due = now_seconds().saturating_sub(120);
        let id = DownloadId(41);
        app.next_id = 42;
        assert!(app.write_schedule(vec![Scheduled {
            id: id.0,
            when: due,
            recurrence: Recurrence::Daily,
            url: "http://127.0.0.1:9/a.zip".to_owned(),
            destination: root.0.to_string_lossy().into_owned(),
            description: String::new(),
            category: None,
            configured_destination: true,
            launched: true,
            name_probe: Some(Some("a.zip".to_owned())),
        }]));
        app.schedule_running.insert(id);
        app.finish_scheduled(id, true);
        assert!(app.schedule_running.is_empty());
        assert_eq!(app.schedule_queue.len(), 1);
        let next = &app.schedule_queue[0];
        assert_eq!(next.id, 42);
        assert_eq!(next.recurrence, Recurrence::Daily);
        assert!(next.when > now_seconds() && !next.launched);
        assert!(next.name_probe.is_none());
        assert!(scheduled::load(&profile).unwrap() == app.schedule_queue);
    }

    #[test]
    fn scheduled_download_waits_until_due_and_survives_a_restart() {
        let root = Scratch::new("restart");
        let profile = Profile::open(&root.0).unwrap();
        let output = root.0.join("document.bin");
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}/document.bin", server.local_addr().unwrap());
        let when;
        let id;
        {
            let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
            let _ = app.update(Message::ShowAdd);
            let _ = app.update(Message::UrlChanged(url));
            let _ = app.update(Message::DestinationChanged(output.to_str().unwrap().into()));
            let _ = app.update(Message::ToggleSchedule);
            assert!(app.draft.as_ref().unwrap().schedule.is_none());
            assert!(app.schedule_editor.is_some());
            let _ = app.update(Message::Start);
            assert!(app.schedule_queue.is_empty());
            let _ = app.update(Message::ApplyScheduleTime);
            assert!(app.schedule_editor.is_none());
            assert!(app.draft.as_ref().unwrap().schedule.is_some());
            let _ = app.update(Message::Start);
            assert!(!app.active());
            assert!(app.draft.is_none());
            assert_eq!(app.schedule_queue.len(), 1);
            when = app.schedule_queue[0].when;
            id = DownloadId(app.schedule_queue[0].id);
            assert!(!app.schedule_queue[0].launched);
            assert!(app.history_order().is_empty());
        }
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        assert_eq!(app.schedule_queue[0].id, id.0);
        let _ = app.run_scheduled_due_at(when - 1);
        assert!(!app.active());
        assert_eq!(
            server.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        let worker = std::thread::spawn(move || {
            let limit = Instant::now() + Duration::from_secs(3);
            let stream = loop {
                match server.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < limit =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("scheduled fixture: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /document.bin HTTP/"));
            while !line.is_empty() && line != "\r\n" {
                line.clear();
                stream.read_line(&mut line).unwrap();
            }
            stream
                .get_mut()
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                )
                .unwrap();
        });
        app.selected = Some(DownloadId(900));
        let _task = app.run_scheduled_due_at(when);
        assert_eq!(app.selected, Some(DownloadId(900)));
        assert!(app.schedule_running.contains(&id));
        assert!(app.schedule_queue[0].launched);
        assert!(app.showing_progress.is_none());
        worker.join().unwrap();
        let limit = Instant::now() + Duration::from_secs(3);
        while !output.exists() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fs::read(&output).unwrap(), b"hello");
        // Simulate a close before the UI drains the worker's completion notice.
        // The launch marker must not let a reopening send the same URL again.
        drop(app);
        let mut reopened = App::with_profile(Engine::Real, Some(profile));
        let _ = reopened.run_scheduled_due_at(when + 1);
        assert!(!reopened.active());
        assert!(reopened.schedule_queue.iter().all(|job| job.launched));
    }

    #[test]
    fn scheduled_download_does_not_reinterpret_a_destination_that_changed_type() {
        for was_folder in [false, true] {
            let root = Scratch::new("type");
            let profile = Profile::open(&root.0).unwrap();
            let path = root.0.join("target");
            if was_folder {
                fs::create_dir(&path).unwrap();
            }
            let mut app = App::with_profile(Engine::Real, Some(profile));
            app.draft = Some(Draft {
                url: "http://127.0.0.1:9/file".into(),
                destination: path.to_str().unwrap().into(),
                ..Draft::default()
            });
            let _ = app.queue_draft_at(51, 50);
            assert_eq!(app.schedule_queue[0].configured_destination, was_folder);
            if was_folder {
                fs::remove_dir(&path).unwrap();
            } else {
                fs::create_dir(&path).unwrap();
            }
            let _ = app.run_scheduled_due_at(51);
            assert!(!app.active());
            assert!(app.schedule_queue[0].launched);
            let id = app.schedule_queue[0].id;
            let generation = app.schedule_label_generation;
            app.schedule_labels.insert(id, "local".into());
            let _ = app.update(Message::RetryScheduled(id));
            let retry_id = app.schedule_queue[0].id;
            assert_ne!(retry_id, id);
            assert_eq!(
                app.schedule_labels.get(&retry_id).map(String::as_str),
                Some("local")
            );
            let _ = app.update(Message::ScheduleLabels(
                generation,
                vec![(id, "stale".into())],
            ));
            assert!(!app.schedule_labels.contains_key(&id));
            assert_eq!(app.schedule_labels[&retry_id], "local");
            let _ = app.change_scheduled(retry_id, false);
            assert!(app.schedule_queue.is_empty());
        }
    }
}

#[cfg(test)]
mod editor_tests {
    use super::*;
    use crate::app::schedule_time::ClockFormat;

    #[test]
    fn reopening_the_queue_ignores_an_older_clock_label_batch() {
        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.open_scheduled();
        let stale = app.schedule_label_generation;
        let _ = app.update(Message::CloseScheduled);
        let _ = app.open_scheduled();
        let current = app.schedule_label_generation;
        let _ = app.update(Message::ScheduleLabels(
            current,
            vec![(42, "current".into())],
        ));
        let _ = app.update(Message::ScheduleLabels(stale, vec![(42, "stale".into())]));
        assert_eq!(app.schedule_labels[&42], "current");
    }

    #[test]
    fn floating_editor_does_not_change_the_draft_before_apply() {
        let mut app = App::with_profile(Engine::Real, None);
        app.draft = Some(Draft {
            url: "https://example.test/download.zip".into(),
            schedule_available: true,
            ..Draft::default()
        });
        let _ = app.update(Message::ToggleSchedule);
        assert!(app.schedule_editor.is_some());
        assert!(app.draft.as_ref().unwrap().schedule.is_none());
        let _ = app.update(Message::CloseAdd);
        assert!(app.schedule_editor.is_none());
        let draft = app.draft.as_ref().unwrap();
        assert_eq!(draft.url, "https://example.test/download.zip");
        assert!(draft.schedule.is_none());

        let _ = app.update(Message::ToggleSchedule);
        let _ = app.update(Message::ApplyScheduleTime);
        assert!(app.schedule_editor.is_none());
        let original = app.draft.as_ref().unwrap().schedule.clone().unwrap();
        let _ = app.update(Message::EditScheduleTime);
        let _ = app.update(Message::ScheduleClock("09:".into()));
        assert!(!app.schedule_editor.as_ref().unwrap().valid_fields());
        let _ = app.update(Message::ApplyScheduleTime);
        assert!(app.schedule_editor_invalid);
        assert_eq!(
            app.draft.as_ref().unwrap().schedule.as_ref(),
            Some(&original)
        );
        let _ = app.update(Message::ScheduleMonth(1));
        assert_ne!(
            app.schedule_editor.as_ref().unwrap().month(),
            original.month()
        );
        let _ = app.update(Message::CancelScheduleTime);
        assert_eq!(
            app.draft.as_ref().unwrap().schedule.as_ref(),
            Some(&original)
        );
        assert!(app.schedule_queue.is_empty());
    }

    #[test]
    fn general_clock_override_applies_when_opening_the_schedule_editor() {
        let mut app = App::with_profile(Engine::Real, None);
        for (format, uses_twelve) in [(ClockFormat::H12, true), (ClockFormat::H24, false)] {
            let _ = app.update(Message::Preferences);
            let _ = app.update(Message::SettingsClockFormat(format));
            let _ = app.update(Message::CloseAdd);
            app.draft = Some(Draft {
                schedule_available: true,
                ..Draft::default()
            });
            let _ = app.update(Message::ToggleSchedule);
            assert_eq!(
                app.schedule_editor.as_ref().unwrap().is_12_hour(),
                uses_twelve
            );
            let _ = app.update(Message::CancelScheduleTime);
            let _ = app.update(Message::CloseAdd);
        }
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    #[test]
    fn scheduled_row_stays_visible_until_the_normal_history_row_is_admitted() {
        let mut app = App::with_profile(Engine::Real, None);
        let id = DownloadId(41);
        app.schedule_queue.push(Scheduled {
            recurrence: Recurrence::Once,
            id: id.0,
            when: 123,
            url: "https://example.test/manual.pdf".into(),
            destination: "/downloads".into(),
            description: "Reference".into(),
            category: Some(Category::Document),
            configured_destination: true,
            launched: false,
            name_probe: Some(Some("manual.pdf".into())),
        });
        assert_eq!(app.scheduled_rows().len(), 1);
        assert!(app.history_order().is_empty());
        app.category = Some(Category::Music);
        assert!(app.scheduled_rows().is_empty());
        app.category = Some(Category::Document);
        app.query = "MANUAL".into();
        assert_eq!(app.scheduled_rows().len(), 1);
        app.query = "reference".into();
        assert_eq!(app.scheduled_rows().len(), 1);
        app.filter = StatusFilter::Finished;
        assert!(app.scheduled_rows().is_empty());
        app.filter = StatusFilter::Unfinished;

        app.schedule_queue[0].launched = true;
        app.schedule_running.insert(id);
        app.pending_source.insert(
            id,
            PendingSource {
                id,
                draft: Draft::default(),
                remember_folder: false,
            },
        );
        let mut transfer = Download::new(id);
        transfer.command(Command::Start, SystemTime::now()).unwrap();
        let attempt = transfer.active_attempt().unwrap();
        app.entries.push(Entry {
            transfer,
            name: "manual.pdf".into(),
            category: Category::Document,
            description: "Reference".into(),
            path: None,
            retained: None,
            telemetry: Telemetry::default(),
            category_override: Some(Category::Document),
        });
        assert_eq!(app.scheduled_rows().len(), 1);
        assert!(app.history_order().is_empty());
        assert_eq!(app.scheduled_name(app.scheduled_rows()[0]), "manual.pdf");
        let _ = app.on_transfer(
            id,
            attempt,
            Notice::Destination(PathBuf::from("/downloads/chosen (2).pdf")),
        );
        app.query = "chosen".into();
        assert_eq!(app.scheduled_rows().len(), 1);
        assert_eq!(
            app.scheduled_name(app.scheduled_rows()[0]),
            "chosen (2).pdf"
        );
        assert!(app.history_order().is_empty());
        app.query = "reference".into();
        let _ = app.on_transfer(
            id,
            attempt,
            Notice::Event(Event::Progress {
                attempt,
                received: 1,
                total: Some(2),
            }),
        );
        assert!(app.scheduled_rows().is_empty());
        assert_eq!(app.history_order().len(), 1);
        assert_eq!(app.filter, StatusFilter::Unfinished);
        assert_eq!(app.category, Some(Category::Document));
    }
}

#[cfg(test)]
mod name_probe_tests {
    use super::*;
    use std::{
        fs,
        io::{self, BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn pending_job_checks_headers_without_starting_the_transfer() {
        check_pending_filename(false, false);
    }

    #[test]
    fn pending_filename_probe_uses_the_configured_proxy() {
        check_pending_filename(true, false);
    }

    #[test]
    fn pending_filename_probe_uses_the_proxy_session_credentials() {
        check_pending_filename(true, true);
    }

    fn check_pending_filename(proxied: bool, authenticated: bool) {
        let suffix = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("radiance-filename-{}-{suffix}", std::process::id()));
        let profile = Profile::open(&root).unwrap();
        let output = root.join("destination");
        fs::create_dir(&output).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let authority = listener.local_addr().unwrap();
        let endpoint = format!("http://{authority}");
        let direct = proxied.then(|| {
            let origin = TcpListener::bind("127.0.0.1:0").unwrap();
            origin.set_nonblocking(true).unwrap();
            origin
        });
        let origin_address = direct
            .as_ref()
            .map_or(authority, |origin| origin.local_addr().unwrap());
        let url = format!("http://{origin_address}/jkol9vclf9bu");
        let request_target = if proxied {
            url.clone()
        } else {
            "/jkol9vclf9bu".into()
        };
        let origin = std::thread::spawn(move || {
            let limit = Instant::now() + Duration::from_secs(5);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < limit =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("filename fixture: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            assert!(line.starts_with(&format!("HEAD {request_target} HTTP/")));
            let mut proxy_auth = None;
            while !line.is_empty() && line != "\r\n" {
                line.clear();
                stream.read_line(&mut line).unwrap();
                if let Some((name, value)) = line.split_once(':') {
                    assert!(!name.eq_ignore_ascii_case("authorization"));
                    if name.eq_ignore_ascii_case("proxy-authorization") {
                        proxy_auth = Some(value.trim().to_owned());
                    }
                }
            }
            assert_eq!(
                proxy_auth.as_deref(),
                authenticated.then_some("Basic dXNlcjpwYXNz")
            );
            stream.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nContent-Disposition: attachment; filename=\"guide.pdf\"\r\nConnection: close\r\n\r\n").unwrap();
        });
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        if proxied {
            app.preferences.proxy =
                crate::profile::proxy::ProxySettings::Manual(crate::profile::proxy::ManualProxy {
                    endpoint,
                    http: true,
                    https: true,
                    requires_auth: authenticated,
                });
            if authenticated {
                app.proxy_credentials.shared =
                    Some(radiance_http::ProxyCredentials::new("user", "pass").unwrap());
            }
        }
        app.draft = Some(Draft {
            url,
            destination: output.to_str().unwrap().into(),
            configured_destination: true,
            ..Draft::default()
        });
        let now = now_seconds();
        let _task = app.queue_draft_at(now + 120, now);
        let id = app.schedule_queue[0].id;
        assert_eq!(app.schedule_name_in_flight, Some(id));
        assert!(app.schedule_queue[0].name_probe.is_none());
        assert!(!app.active());
        origin.join().unwrap();
        if let Some(direct) = direct {
            assert_eq!(
                direct.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
        assert!(fs::read_dir(&output).unwrap().next().is_none());

        // Feed the worker's result through the actual app message handler.
        let _ = app.update(Message::ScheduleNameChecked(id, Some("guide.pdf".into())));
        assert_eq!(
            crate::ui::dialogs::schedule::queue_name(app.scheduled_rows()[0], Language::Spanish),
            "guide.pdf",
        );
        assert_eq!(app.schedule_queue[0].when, now + 120);
        assert!(!app.schedule_queue[0].launched);
        drop(app);
        let mut app = App::with_profile(Engine::Real, Some(profile));
        assert_eq!(
            app.schedule_queue[0].name_probe,
            Some(Some("guide.pdf".into()))
        );
        assert_eq!(app.probe_next_schedule_name().units(), 0);
        drop(app);
        fs::remove_dir_all(root).unwrap();
    }
}
