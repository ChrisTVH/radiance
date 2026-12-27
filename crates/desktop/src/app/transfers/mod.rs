mod events;
mod launch;

use super::*;

// Headers and a zero-offset checkpoint can precede a truncated body. A
// retained unverified partial is emitted only for a nonempty file; a valid
// zero-byte download is admitted once publication succeeds.
fn source_accepted(notice: &Notice) -> bool {
    match notice {
        Notice::RetainedPartial(_) | Notice::Event(Event::Published(_)) => true,
        Notice::NetworkProgress { received, .. } | Notice::Checkpoint(received) => *received > 0,
        Notice::DurableOffset { received, total } => *received > 0 && received <= total,
        Notice::Event(Event::Progress {
            received, total, ..
        }) => *received > 0 && total.is_none_or(|limit| *received <= limit),
        _ => false,
    }
}

impl App {
    pub(in crate::app) fn has_transfer_slot(&self, url: &str) -> bool {
        radiance_http::server_key(url).is_some_and(|host| self.has_capacity_for(Some(&host)))
    }

    pub(super) fn has_capacity_for(&self, host: Option<&str>) -> bool {
        self.has_capacity(host, true)
    }

    fn has_capacity(&self, host: Option<&str>, include_waiting: bool) -> bool {
        if self.shutdown_requested {
            return false;
        }
        let mut active = 0;
        let mut server = 0;
        for entry in &self.entries {
            let state = entry.transfer.state();
            if state != State::Downloading && !(include_waiting && state == State::WaitingToRetry) {
                continue;
            }
            active += 1;
            let id = entry.transfer.id();
            let reserved = self.transfer_hosts.get(&id).cloned().or_else(|| {
                // A launched request deliberately omits its host if an
                // encrypted checkpoint has not been authenticated by its worker.
                // Do not reconstruct this reservation from a stale URL cache.
                if self.retry_request.contains_key(&id) {
                    return None;
                }
                self.replacement_attempt
                    .get(&id)
                    .or_else(|| self.sources.get(&id))
                    .and_then(|source| radiance_http::server_key(source))
            });
            // An unresolved host could be any of the active servers.
            // Similarly, any unresolved active reservation could belong to
            // the concrete host being admitted.
            if host.is_none()
                || reserved
                    .as_deref()
                    .is_none_or(|actual| Some(actual) == host)
            {
                server += 1;
            }
        }
        active < self.preferences.max_active_downloads
            && server < self.preferences.max_active_per_host
    }

    pub(super) fn request_shutdown(&mut self) -> Task<Message> {
        self.shutdown_requested = true;
        let ids: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                matches!(
                    entry.transfer.state(),
                    State::Downloading | State::WaitingToRetry
                )
            })
            .map(|entry| entry.transfer.id())
            .collect();
        let mut tasks: Vec<_> = ids
            .into_iter()
            .map(|id| self.request_stop_id(id, PauseReason::Shutdown))
            .collect();
        tasks.push(self.finish_shutdown());
        Task::batch(tasks)
    }

    pub(super) fn finish_shutdown(&self) -> Task<Message> {
        // In a browser-enabled build the controller owns the native host.
        // Exiting from an App task here would race its retirement and reaping.
        if !cfg!(all(feature = "browser", target_os = "linux")) && self.shutdown_ready() {
            iced::exit()
        } else {
            Task::none()
        }
    }

    pub(crate) fn shutdown_ready(&self) -> bool {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if !self.native_recovering.is_empty() {
            return false;
        }
        self.shutdown_requested
            && !self.active()
            && self.worker.is_empty()
            && !self.browser_access.busy()
            && !self.browser_deletion.busy()
    }

    pub(super) fn start(&mut self) -> Task<Message> {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.native_offer.is_some())
        {
            return self.start_native();
        }
        if self.shutdown_requested {
            return Task::none();
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.batch.is_some() || draft.schedule.is_some())
        {
            return self.queue_draft();
        }
        let Some(draft) = self
            .draft
            .as_ref()
            .filter(|draft| draft.valid_description() && draft.valid_url())
        else {
            return Task::none();
        };
        let Some(destination) = draft.destination() else {
            return Task::none();
        };
        if !self.has_transfer_slot(draft.url.trim()) || self.has_waiting_downloads() {
            if draft.single_attempt {
                if let Some(draft) = &mut self.draft {
                    draft.direct_busy = true;
                }
                return Task::none();
            }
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
        if !self.has_transfer_slot(draft.url.trim()) {
            return Task::none();
        }
        if draft.single_attempt
            && (!draft.direct_available
                || draft.is_browser_offer()
                || draft.schedule.is_some()
                || draft.batch.is_some()
                || draft.browser_context.is_some()
                || self.profile.is_none())
        {
            return Task::none();
        }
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
        // A claimed one-shot source cannot return to an editable/retry draft.
        let single_attempt = draft.single_attempt;
        let provisional = self.engine == Engine::Real && !single_attempt;
        if remember_folder
            && !provisional
            && !draft.single_attempt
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
            single_attempt: draft.single_attempt,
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
        // Browser URLs have an authenticated store. Do not retain a second,
        // unscoped copy for history actions after the active generation changes.
        if !draft.single_attempt && !draft.is_browser_offer() && draft.browser_context.is_none() {
            self.remember_source(id, &draft.url);
            self.original_sources
                .insert(id, draft.url.trim().to_owned());
        }
        let url = draft.url.trim().to_owned();
        if let Some(context) = &draft.browser_context {
            self.browser_contexts.insert(id, context.clone());
        }
        if provisional {
            self.pending_source.insert(
                id,
                PendingSource {
                    id,
                    draft,
                    remember_folder,
                },
            );
            if show_progress {
                self.showing_progress = Some(id);
                self.show_progress_details = false;
            }
        }
        if single_attempt && show_progress {
            self.showing_progress = Some(id);
            self.show_progress_details = false;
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
        self.pending_source.contains_key(&id)
    }

    fn accept_initial_source(&mut self, id: DownloadId) {
        let Some(PendingSource {
            id: admitted,
            draft,
            remember_folder,
        }) = self.pending_source.remove(&id)
        else {
            return;
        };
        debug_assert_eq!(admitted, id);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if let Some(origin) = draft.browser_origin {
            self.browser_origins.insert(id, origin);
        }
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
        if !self.schedule_running.contains(&id) {
            self.filter = StatusFilter::All;
            self.category = None;
        }
        *self.history_projection.borrow_mut() = Default::default();
    }

    pub(super) fn remove_parked_site_download(&mut self, id: DownloadId) -> Task<Message> {
        if !self.waiting_site_credentials(id) {
            return Task::none();
        }
        self.discard_site_credentials(id);
        self.reject_initial_source(id, None)
    }

    fn reject_initial_source(
        &mut self,
        id: DownloadId,
        issue: Option<(Failure, Option<Diagnostic>)>,
    ) -> Task<Message> {
        self.discard_site_credentials(id);
        let Some(PendingSource { mut draft, .. }) = self.pending_source.remove(&id) else {
            return Task::none();
        };
        let reopen = !self.shutdown_requested
            && !self.schedule_running.contains(&id)
            && self.showing_progress == Some(id);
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
                    // A protected legacy record may still need migration.
                    // Never auto-delete anything when authentication fails.
                    match Profile::protected_journal(&journal) {
                        Ok(true) => {
                            if !matches!(
                                radiance_storage::authenticate_protected_checkpoint(&journal),
                                Ok(true)
                            ) {
                                return;
                            }
                        }
                        Ok(false) => {}
                        Err(_) => return,
                    }
                    let _ = radiance_storage::discard_empty_checkpoint(&journal, &target);
                });
        }
        self.resuming_attempt.remove(&id);
        self.entries.retain(|entry| entry.transfer.id() != id);
        self.worker.remove(&id);
        self.transfer_hosts.remove(&id);
        self.faulted_workers.remove(&id);
        self.retry_at.remove(&id);
        self.retry_request.remove(&id);
        self.requested_stop.remove(&id);
        self.retries.remove(&id);
        self.sources.remove(&id);
        self.browser_contexts.remove(&id);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        {
            self.browser_origins.remove(&id);
            self.replacement_contexts.remove(&id);
        }
        self.original_sources.remove(&id);
        self.finish_scheduled(id, false);
        // A network outage before the first byte still warrants its background
        // notice. It does not turn the rejected source into a history entry.
        if !self.shutdown_requested
            && issue.is_some_and(|(reason, diagnostic)| {
                super::notifications::transport_failure(reason, diagnostic)
            })
        {
            self.notify_background(crate::runtime::notifications::NotificationKind::NetworkFailed);
        }
        if reopen && !self.other_modal() {
            draft.initial_issue = issue;
            self.draft = Some(draft);
            // The form stayed mounted while checking. Do not reset focus or
            // selection when only the status message changes.
            return self.refresh_draft_destination_preview();
        }
        Task::none()
    }

    pub(super) fn resume(&mut self, id: DownloadId) -> Task<Message> {
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt)
        {
            return Task::none();
        }
        let unverified = self.protected_checkpoint_unverified(id) && self.recoverable.contains(&id);
        let url = (!unverified)
            .then(|| {
                self.replacement_attempt
                    .get(&id)
                    .cloned()
                    .or_else(|| self.source_for(id))
            })
            .flatten();
        let host = url.as_deref().and_then(radiance_http::server_key);
        if !self.has_capacity_for(host.as_deref()) {
            return Task::none();
        }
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
        let now = SystemTime::now();
        let resumed = if unverified && entry.transfer.state() == State::Failed(Failure::Storage) {
            entry.transfer.resume_after_storage_failure(now)
        } else {
            entry.transfer.command(Command::Resume, now)
        };
        if resumed.is_err() {
            return Task::none();
        }
        let Some(attempt) = entry.transfer.active_attempt() else {
            return Task::none();
        };
        if unverified {
            self.replacement_attempt.remove(&id);
        }
        let request = self
            .replacement_attempt
            .get(&id)
            .map(|url| Request::Replace {
                journal: journal.clone(),
                url: url.clone(),
            })
            .unwrap_or(Request::Resume(journal));
        self.launch(id, attempt, request)
    }

    pub(crate) fn retry_feedback(&self, id: DownloadId) -> Option<(u8, u64)> {
        let when = *self.retry_at.get(&id)?;
        let remaining = when.saturating_duration_since(Instant::now());
        Some((
            *self.retries.get(&id)?,
            remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0),
        ))
    }

    pub(super) fn next_retry_request(&self, id: DownloadId) -> Option<Request> {
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt)
        {
            return None;
        }
        let original = self.retry_request.get(&id)?;
        if self.protected_checkpoint_unverified(id) {
            // Authentication failures do not enter the automatic retry path.
            // A retained timer must not turn such a row into a new request.
            return None;
        }
        if self.replacement_attempt.contains_key(&id) {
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
        if self.shutdown_requested
            || !self.entries.iter().any(|entry| {
                entry.transfer.id() == id && entry.transfer.state() == State::WaitingToRetry
            })
        {
            return Task::none();
        }
        let host = match &request {
            Request::New { url, .. }
            | Request::Restart { url, .. }
            | Request::Replace { url, .. } => radiance_http::server_key(url),
            Request::Resume(_) => self
                .source_for(id)
                .as_deref()
                .and_then(radiance_http::server_key),
        };
        // Retry waits may have retained a reservation for a previously
        // known host. A protected resume cannot assume that old URL; recheck
        // against running attempts. Waiting rows do not hold one another
        // indefinitely, and the first admitted retry reserves synchronously.
        if !self.has_capacity(host.as_deref(), false) {
            let wait = Duration::from_secs(1);
            self.retry_at.insert(id, Instant::now() + wait);
            let (send, recv) = iced::futures::channel::oneshot::channel();
            let _timer = std::thread::Builder::new()
                .name("radiance-retry-capacity".into())
                .spawn(move || {
                    std::thread::sleep(wait);
                    let _ = send.send(());
                });
            return Task::perform(
                async move {
                    let _ = recv.await;
                },
                move |_| Message::Retry(id, previous),
            );
        }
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
            self.replacement_attempt.insert(id, url.clone());
        }
        self.launch(id, attempt, request)
    }

    pub(super) fn request_stop(&mut self, reason: PauseReason) -> Task<Message> {
        let Some(id) = self.selected else {
            return Task::none();
        };
        self.request_stop_id(id, reason)
    }

    pub(super) fn cancel_pending_source_form(&mut self) -> Option<Task<Message>> {
        let id = self
            .showing_progress
            .filter(|id| self.awaiting_source(*id))?;
        self.showing_progress = None;
        Some(self.request_stop_id(id, PauseReason::Cancelled))
    }

    fn request_stop_id(&mut self, id: DownloadId, reason: PauseReason) -> Task<Message> {
        self.retries.remove(&id);
        if let Some(stop) = self.worker.get(&id) {
            self.requested_stop.insert(id, reason);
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
            self.retry_at.remove(&id);
            self.retry_request.remove(&id);
            self.replacement_attempt.remove(&id);
            persist_entry(self.profile.as_ref(), entry);
            self.transfer_hosts.remove(&id);
            self.resuming_attempt.remove(&id);
            self.clear_active_site_credentials(id);
            self.finish_scheduled(id, true);
        }
        Task::none()
    }
}
