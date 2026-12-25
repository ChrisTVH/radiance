use super::*;

fn whole_second_after(started: Instant, now: Instant) -> Option<Instant> {
    let second = now.saturating_duration_since(started).as_secs() + 1;
    started.checked_add(Duration::from_secs(second))
}

fn retry_boundary(when: Instant, now: Instant) -> Option<Instant> {
    let remaining = when.checked_duration_since(now)?;
    let seconds = remaining.as_secs();
    if remaining.is_zero() {
        return None;
    }
    let preceding = seconds.saturating_sub(u64::from(remaining.subsec_nanos() == 0));
    when.checked_sub(Duration::from_secs(preceding))
}

impl App {
    fn visual_progress_deadline(&self, now: Instant) -> Option<Instant> {
        let front = if self.delete_prompt.is_none()
            && self.replacement.is_none()
            && self.picker.is_none()
            && self.draft.is_none()
        {
            self.progress_entry()
        } else {
            None
        };
        let dialog_deadline = front.and_then(|entry| {
            let id = entry.transfer.id();
            match entry.transfer.state() {
                State::WaitingToRetry => {
                    let when = *self.retry_at.get(&id)?;
                    retry_boundary(when, now)
                }
                State::Downloading
                    if !self.cancel_in_progress(id)
                        && (self.verifying_replacement(id) || entry.telemetry.connections == 0) =>
                {
                    whole_second_after(entry.telemetry.started?, now)
                }
                _ => None,
            }
        });
        // Settings replaces the history; other dialogs are translucent, so do
        // not suppress the expiry of speeds/estimates that can still be seen.
        let query = self.query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|entry| {
                entry.transfer.state() == State::Downloading
                    && !self.cancel_in_progress(entry.transfer.id())
                    && !self.verifying_replacement(entry.transfer.id())
                    && (front.is_some_and(|active| active.transfer.id() == entry.transfer.id())
                        || (self.settings.is_none()
                            && self.matches_history(entry, &query)
                            && entry.transfer.progress().total().is_some_and(|total| {
                                total
                                    > entry.telemetry.display_received(
                                        entry.transfer.progress().received(),
                                        true,
                                    )
                            })))
            })
            .filter_map(|entry| entry.telemetry.speed_expires_at(now))
            .chain(dialog_deadline)
            .min()
    }

    pub(super) fn visual_clock(&self, now: Instant) -> Subscription<Message> {
        let Some(deadline) = self.visual_progress_deadline(now) else {
            return Subscription::none();
        };
        Subscription::run_with(deadline, |deadline| {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            clock_ticks(remaining)
                .take(1)
                .map(|_| Message::ProgressRefresh)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::worker::Demo;

    #[test]
    fn clock_targets_actual_second_boundaries() {
        let start = Instant::now();
        assert_eq!(
            whole_second_after(start, start + Duration::from_millis(1_420)),
            Some(start + Duration::from_secs(2))
        );
        let retry = start + Duration::from_secs(5);
        assert_eq!(
            retry_boundary(retry, start + Duration::from_millis(1_250)),
            Some(start + Duration::from_secs(2))
        );
        assert_eq!(retry_boundary(retry, retry), None);
    }

    #[test]
    fn a_connection_clock_runs_only_when_its_progress_is_displayed() {
        let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
        let now = Instant::now();
        assert_eq!(app.visual_progress_deadline(now), None);
        let mut transfer = Download::new(DownloadId(7));
        transfer
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        let mut telemetry = Telemetry::default();
        telemetry.started = Some(now);
        let id = transfer.id();
        app.entries.push(Entry {
            transfer,
            name: "test.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: None,
            retained: None,
            telemetry,
            single_attempt: false,
            category_override: None,
        });
        assert_eq!(app.visual_progress_deadline(now), None);
        app.showing_progress = Some(id);
        assert_eq!(
            app.visual_progress_deadline(now),
            Some(now + Duration::from_secs(1))
        );
    }

    #[test]
    fn history_speed_expires_once_and_does_not_refresh_settings() {
        let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
        let now = Instant::now();
        let mut transfer = Download::new(DownloadId(8));
        transfer
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        transfer
            .event(
                Event::Progress {
                    attempt: transfer.active_attempt().unwrap(),
                    received: 1_024,
                    total: Some(2_048),
                },
                SystemTime::UNIX_EPOCH,
            )
            .unwrap();
        let mut telemetry = Telemetry::default();
        telemetry.sample(now - Duration::from_secs(1), 0);
        telemetry.sample(now, 1_024);
        app.entries.push(Entry {
            transfer,
            name: "test.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: None,
            retained: None,
            telemetry,
            single_attempt: false,
            category_override: None,
        });
        let expiry = now + Duration::from_secs(2);
        assert_eq!(app.visual_progress_deadline(now), Some(expiry));
        assert_eq!(app.visual_progress_deadline(expiry), None);
        app.filter = StatusFilter::Finished;
        assert_eq!(app.visual_progress_deadline(now), None);
        app.filter = StatusFilter::All;
        let _ = app.update(Message::Preferences);
        assert!(app.settings.is_some());
        assert_eq!(app.visual_progress_deadline(now), None);
    }
}
