//! Compute scheduled rows, display labels and name probes.
use super::*;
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
        crate::ui::dialogs::schedule::queue_name(job, &self.language)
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

    pub(super) fn needs_schedule_name_probe(&self, job: &Scheduled) -> bool {
        job.configured_destination
            && !job.launched
            && job.browser.is_none()
            && job.name_probe.is_none()
            && !self.schedule_name_attempted.contains(&job.id)
    }

    pub(in crate::app) fn probe_next_schedule_name(&mut self) -> Task<Message> {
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
                let proxy = crate::app::proxy::resolve(&proxy_settings, &proxy_credentials);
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

    pub(in crate::app) fn finish_schedule_name_probe(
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

    pub(in crate::app) fn open_scheduled(&mut self) -> Task<Message> {
        self.showing_scheduled = true;
        self.schedule_labels.clear();
        Task::batch([
            self.refresh_schedule_labels(),
            self.probe_next_schedule_name(),
        ])
    }

    pub(in crate::app) fn refresh_schedule_labels(&mut self) -> Task<Message> {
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
}
