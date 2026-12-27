use super::*;
use crate::runtime::notifications::NotificationKind;

impl App {
    pub(in crate::app) fn on_transfer(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        notice: Notice,
    ) -> Task<Message> {
        // Native WebKit callbacks can bypass App::update; schedule the same
        // coalesced tray projection for both engines.
        self.invalidate_tray_summary();
        if matches!(notice, Notice::SingleAttemptAdmissionFailed) {
            if !self.entries.iter().any(|entry| {
                entry.transfer.id() == id
                    && entry.single_attempt
                    && entry.transfer.active_attempt() == Some(attempt)
            }) {
                return Task::none();
            }
            // The ID may belong to another instance. Never persist this
            // provisional row, delete the other source, or reopen its URL.
            let diagnostic = self
                .entries
                .iter()
                .find(|entry| entry.transfer.id() == id)
                .and_then(|entry| entry.telemetry.diagnostic)
                .unwrap_or(Diagnostic::LocalState);
            self.entries.retain(|entry| entry.transfer.id() != id);
            *self.history_projection.borrow_mut() = Default::default();
            self.worker.remove(&id);
            self.transfer_hosts.remove(&id);
            self.requested_stop.remove(&id);
            self.faulted_workers.remove(&id);
            if self
                .delete_prompt
                .as_ref()
                .is_some_and(|prompt| prompt.id == id)
            {
                self.delete_prompt = None;
            }
            if self.selected == Some(id) {
                self.selected = None;
            }
            if self.showing_progress == Some(id) {
                self.showing_progress = None;
                if !self.shutdown_requested && !self.has_modal() {
                    self.draft = Some(Draft {
                        direct_available: self.profile.is_some(),
                        single_attempt: true,
                        initial_issue: Some((Failure::Storage, Some(diagnostic))),
                        ..Draft::default()
                    });
                    return iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD);
                }
            }
            self.notify_background(NotificationKind::ActionRequired);
            return Task::none();
        }
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let current_replacement = self.replacement_contexts.contains_key(&id)
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == id && entry.transfer.active_attempt() == Some(attempt)
            });
        let current_site_attempt = self.using_site_credentials(id)
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == id && entry.transfer.active_attempt() == Some(attempt)
            });
        let faulted = self.faulted_workers.contains(&id);
        let valid_attempt = current_site_attempt && !faulted;
        let checking = current_site_attempt
            && !self.requested_stop.contains_key(&id)
            && self.site_check_needs_access(id);
        if checking {
            let failure = match &notice {
                Notice::QuotaReached => Some(SiteCredentialError::Capacity),
                Notice::Paused | Notice::Event(Event::Failed { .. }) => {
                    Some(SiteCredentialError::VerificationFailed)
                }
                Notice::BasicAuthenticationRequired(_) | Notice::Event(Event::Published(_))
                    if faulted =>
                {
                    Some(SiteCredentialError::VerificationFailed)
                }
                Notice::Event(Event::Interrupted(_))
                    if faulted
                        || self.retries.get(&id).copied().unwrap_or(0) >= MAX_AUTO_RETRIES =>
                {
                    Some(SiteCredentialError::VerificationFailed)
                }
                _ => None,
            };
            if let Some(failure) = failure {
                return self.fail_site_verification(id, attempt, failure);
            }
        }
        let authenticated = valid_attempt
            && !self.requested_stop.contains_key(&id)
            && matches!(&notice, Notice::SiteCredentialsVerified);
        if authenticated
            || (checking && !faulted && matches!(&notice, Notice::SiteDownloadAccessGranted))
        {
            self.confirm_site_access(id, attempt);
        }
        let remember = if authenticated {
            self.site_credential_accepted(id)
        } else {
            Task::none()
        };
        let published = checking && matches!(&notice, Notice::Event(Event::Published(_)));
        // Do not leave a prior authentication snapshot usable after a worker
        // has failed. Credential challenge parking is a distinct notice.
        if matches!(&notice, Notice::Event(Event::Failed { .. }))
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == id && entry.transfer.active_attempt() == Some(attempt)
            })
        {
            self.authenticated_checkpoint_sources.remove(&id);
        }
        let update = self.apply_transfer_notice(id, attempt, notice);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if current_replacement
            && self.entries.iter().all(|entry| {
                entry.transfer.id() != id
                    || !matches!(
                        entry.transfer.state(),
                        State::Downloading | State::WaitingToRetry
                    )
            })
            && !self
                .replacement
                .as_ref()
                .is_some_and(|prompt| prompt.id == id && prompt.restart_reason.is_some())
            && !(self.waiting_site_credentials(id) && self.replacement_attempt.contains_key(&id))
        {
            self.replacement_contexts.remove(&id);
        }
        if self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.transfer.state() == State::Completed)
        {
            self.browser_contexts.remove(&id);
            self.authenticated_checkpoint_sources.remove(&id);
            #[cfg(all(feature = "browser", target_os = "linux"))]
            self.replacement_contexts.remove(&id);
        }
        let state = valid_attempt
            .then(|| {
                self.entries
                    .iter()
                    .find(|entry| entry.transfer.id() == id)
                    .map(|entry| entry.transfer.state())
            })
            .flatten();
        if published && state == Some(State::Completed) {
            // A fully recovered local file can publish without another GET.
            self.confirm_site_access(id, attempt);
        }
        if valid_attempt && !matches!(state, Some(State::Downloading | State::WaitingToRetry)) {
            self.clear_active_site_credentials(id);
        }
        Task::batch([update, remember])
    }

    fn apply_transfer_notice(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        notice: Notice,
    ) -> Task<Message> {
        // A protocol-state mismatch requests cancellation. Keep the worker and
        // slot until its terminal notice confirms no more writes can occur.
        let notice = if self.faulted_workers.contains(&id)
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == id && entry.transfer.active_attempt() == Some(attempt)
            }) {
            match notice {
                Notice::Paused
                | Notice::QuotaReached
                | Notice::BasicAuthenticationRequired(_)
                | Notice::Event(
                    Event::Interrupted(_) | Event::Failed { .. } | Event::Published(_),
                ) => {
                    self.faulted_workers.remove(&id);
                    Notice::Event(Event::Failed {
                        attempt,
                        reason: Failure::InvalidResponse,
                    })
                }
                _ => return Task::none(),
            }
        } else {
            notice
        };
        let single_attempt = self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt);
        let notice = if single_attempt {
            match notice {
                Notice::BasicAuthenticationRequired(_) => Notice::Event(Event::Failed {
                    attempt,
                    reason: Failure::SourceUnavailable,
                }),
                Notice::Event(Event::Interrupted(_)) => Notice::Event(Event::Failed {
                    attempt,
                    reason: Failure::TransientNetwork,
                }),
                other => other,
            }
        } else {
            notice
        };
        let notice = match notice {
            Notice::BasicAuthenticationRequired(challenge) => {
                return self.park_site_credentials(id, attempt, challenge);
            }
            notice => notice,
        };
        let show_quota_warning =
            matches!(notice, Notice::QuotaWarning) && self.quota_warning_applies();
        let awaiting_source = self.awaiting_source(id);
        if awaiting_source {
            let Some(entry) = self.entries.iter().find(|entry| {
                entry.transfer.id() == id && entry.transfer.active_attempt() == Some(attempt)
            }) else {
                return Task::none();
            };
            let diagnostic = entry.telemetry.diagnostic;
            if source_accepted(&notice)
                && (!self.site_check_needs_access(id)
                    || matches!(notice, Notice::Event(Event::Published(_))))
                && !matches!(
                    notice,
                    Notice::DurableOffset { .. } | Notice::Event(Event::Progress { .. })
                )
            {
                self.accept_initial_source(id);
                // An accepted zero-byte publication is already complete. A
                // final retained-partial notice is evidence of data, not a
                // transfer that is still starting.
                if !matches!(
                    notice,
                    Notice::Event(Event::Published(_)) | Notice::RetainedPartial(_)
                ) {
                    self.notify_background(NotificationKind::Started);
                }
            } else {
                let cancelled = self.requested_stop.contains_key(&id);
                match notice {
                    Notice::Paused => return self.reject_initial_source(id, None),
                    Notice::QuotaReached => {
                        return self.reject_initial_source(
                            id,
                            Some((Failure::Storage, Some(Diagnostic::QuotaReached))),
                        );
                    }
                    Notice::Event(Event::Failed { reason, .. }) => {
                        return self.reject_initial_source(
                            id,
                            (!cancelled).then_some((reason, diagnostic)),
                        );
                    }
                    Notice::Event(Event::Interrupted(_))
                        if cancelled
                            || self.retries.get(&id).copied().unwrap_or(0) >= MAX_AUTO_RETRIES =>
                    {
                        return self.reject_initial_source(
                            id,
                            (!cancelled).then_some((Failure::TransientNetwork, diagnostic)),
                        );
                    }
                    _ => {}
                }
            }
        }
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id)
        else {
            return Task::none();
        };
        if entry.transfer.active_attempt() != Some(attempt) {
            return Task::none();
        }
        let now = SystemTime::now();
        match notice {
            Notice::SingleAttemptAdmissionFailed => {
                unreachable!("handled at the admission boundary")
            }
            Notice::SiteCredentialsVerified | Notice::SiteDownloadAccessGranted => {}
            Notice::BasicAuthenticationRequired(_) => unreachable!("challenge handled above"),
            Notice::AuthenticatedSource(url) => {
                // This trusted message is produced by the recovery worker only
                // after authenticating the protected journal. It never changes
                // source/history metadata or bypasses the worker's URL check.
                if self.resuming_attempt.contains(&id) && self.worker.contains_key(&id) {
                    // The request reserved an unknown host before recovery.
                    // The authenticated source can only narrow that reservation.
                    if let Some(host) = radiance_http::server_key(&url) {
                        self.transfer_hosts.insert(id, host);
                    }
                    self.authenticated_checkpoint_sources.insert(id, url);
                }
            }
            Notice::Destination(path) => {
                entry.name = filename(&path);
                entry.category = entry
                    .category_override
                    .unwrap_or_else(|| self.preferences.classify(&path));
                entry.path = Some(path);
            }
            Notice::RetainedPartial(partial) => {
                entry.telemetry.retained_without_validator = partial.missing_resume_validator;
                entry.retained = Some(partial.path);
            }
            Notice::DurableOffset { received, total } => {
                if entry
                    .transfer
                    .event(
                        Event::DurableOffset {
                            attempt,
                            received,
                            total,
                        },
                        now,
                    )
                    .is_err()
                {
                    if let Some(stop) = self.worker.get(&id) {
                        self.faulted_workers.insert(id);
                        stop.store(true, Ordering::Relaxed);
                        return Task::none();
                    }
                    return self.on_transfer(
                        id,
                        attempt,
                        Notice::Event(Event::Failed {
                            attempt,
                            reason: Failure::InvalidResponse,
                        }),
                    );
                }
                // This notice is emitted only after the resume worker has
                // authenticated/opened the durable checkpoint. The matching
                // attempt and Destination were checked above; never use a
                // destination notice alone to unlock file/source actions.
                if self.resuming_attempt.contains(&id)
                    && self.worker.contains_key(&id)
                    && entry.path.is_some()
                {
                    self.unverified_checkpoints.remove(&id);
                }
                entry.telemetry.checkpoint = Some(received);
                entry.telemetry.sample(Instant::now(), received);
                if awaiting_source && received > 0 && !self.site_check_needs_access(id) {
                    self.accept_initial_source(id);
                    self.notify_background(NotificationKind::Started);
                }
            }
            Notice::Recoverable => {
                entry.telemetry.retained_without_validator = false;
                self.recoverable.insert(id);
                entry.telemetry.checkpoint.get_or_insert(0);
            }
            Notice::PhysicalParts => entry.telemetry.segmented = true,
            Notice::Assembling => entry.telemetry.assembling = true,
            Notice::Connections(active) => entry.telemetry.set_connections(active),
            Notice::ConnectionProgress(lane) => {
                if entry
                    .transfer
                    .progress()
                    .total()
                    .is_none_or(|total| lane.end <= total)
                {
                    entry.telemetry.note_lane(lane);
                }
            }
            Notice::NetworkProgress {
                received,
                sampled_at,
            } => {
                entry.telemetry.note_network(
                    sampled_at,
                    received,
                    entry.transfer.progress().total(),
                );
            }
            Notice::Checkpoint(received) => {
                if entry
                    .telemetry
                    .checkpoint
                    .is_none_or(|offset| offset <= received)
                    && entry
                        .transfer
                        .progress()
                        .total()
                        .is_none_or(|total| received <= total)
                {
                    entry.telemetry.checkpoint = Some(received);
                }
            }
            Notice::Diagnostic(diagnostic) => entry.telemetry.diagnostic = Some(diagnostic),
            Notice::VerifyingPrefix { matched, total } => {
                entry.telemetry.verification = Some((matched, total));
            }

            Notice::Restarted => {
                if entry.transfer.event(Event::Restarted(attempt), now).is_ok() {
                    entry.telemetry.restart();
                    entry.retained = None;
                    self.recoverable.remove(&id);
                    persist_entry(self.profile.as_ref(), entry);
                    if let Some(url) = self.replacement_attempt.remove(&id) {
                        self.remember_source(id, &url);
                    }
                    #[cfg(all(feature = "browser", target_os = "linux"))]
                    self.commit_browser_replacement_context(id);
                    self.notify_restart(id, attempt);
                }
                return Task::none();
            }
            Notice::VerifiedNewLink => {
                entry.telemetry.retained_without_validator = false;
                entry.telemetry.verification = None;
                if let Some(url) = self.replacement_attempt.remove(&id) {
                    self.remember_source(id, &url);
                }
                #[cfg(all(feature = "browser", target_os = "linux"))]
                self.commit_browser_replacement_context(id);
                return Task::none();
            }
            Notice::QuotaWarning => {
                if show_quota_warning {
                    entry.telemetry.diagnostic = Some(Diagnostic::QuotaWarning);
                }
            }
            Notice::Paused | Notice::QuotaReached => {
                entry.telemetry.assembling = false;
                if matches!(notice, Notice::QuotaReached) && !self.requested_stop.contains_key(&id)
                {
                    entry.telemetry.diagnostic = Some(Diagnostic::QuotaReached);
                }
                self.worker.remove(&id);
                self.transfer_hosts.remove(&id);
                self.retry_at.remove(&id);
                self.retry_request.remove(&id);
                self.replacement_attempt.remove(&id);
                let reason = self.requested_stop.remove(&id).unwrap_or(PauseReason::User);
                let reason = if entry.single_attempt {
                    PauseReason::Cancelled
                } else {
                    reason
                };
                if entry.transfer.command(stop_command(reason), now).is_ok() {
                    persist_entry(self.profile.as_ref(), entry);
                    self.finish_scheduled(id, true);
                }
            }
            Notice::Event(Event::Interrupted(_)) => {
                entry.telemetry.assembling = false;
                self.worker.remove(&id);
                if let Some(reason) = self.requested_stop.remove(&id) {
                    self.transfer_hosts.remove(&id);
                    self.retry_at.remove(&id);
                    self.retry_request.remove(&id);
                    self.replacement_attempt.remove(&id);
                    let _ = entry.transfer.command(stop_command(reason), now);
                    persist_entry(self.profile.as_ref(), entry);
                    self.finish_scheduled(id, true);
                    return self.finish_delete_if_ready();
                }
                let retries = self.retries.entry(id).or_default();
                if *retries >= MAX_AUTO_RETRIES {
                    self.transfer_hosts.remove(&id);
                    self.retry_at.remove(&id);
                    self.retry_request.remove(&id);
                    if entry
                        .transfer
                        .event(
                            Event::Failed {
                                attempt,
                                reason: Failure::TransientNetwork,
                            },
                            now,
                        )
                        .is_ok()
                    {
                        persist_entry(self.profile.as_ref(), entry);
                        let offer_link =
                            self.engine == Engine::Real && should_offer_replacement(entry);
                        let network_failure = super::notifications::network_failure(entry);
                        self.finish_scheduled(id, true);
                        if network_failure {
                            self.notify_background(NotificationKind::NetworkFailed);
                        }
                        if offer_link {
                            return self.offer_replacement_after_failure(id);
                        }
                    }
                    return Task::none();
                }
                *retries += 1;
                let wait = Duration::from_secs(1 << (*retries - 1));
                self.retry_at.insert(id, Instant::now() + wait);
                if entry
                    .transfer
                    .event(Event::Interrupted(attempt), now)
                    .is_ok()
                {
                    if !awaiting_source {
                        persist_entry(self.profile.as_ref(), entry);
                    }
                    let (send, recv) = iced::futures::channel::oneshot::channel();
                    let _timer = std::thread::Builder::new()
                        .name("radiance-retry".into())
                        .spawn(move || {
                            std::thread::sleep(wait);
                            let _ = send.send(());
                        });
                    return Task::perform(
                        async move {
                            let _ = recv.await;
                        },
                        move |_| Message::Retry(id, attempt),
                    );
                }
            }
            Notice::Event(Event::Failed { .. }) if self.requested_stop.contains_key(&id) => {
                self.worker.remove(&id);
                self.transfer_hosts.remove(&id);
                self.retry_at.remove(&id);
                self.retry_request.remove(&id);
                self.replacement_attempt.remove(&id);
                if let Some(reason) = self.requested_stop.remove(&id) {
                    let reason = if entry.single_attempt {
                        PauseReason::Cancelled
                    } else {
                        reason
                    };
                    let _ = entry.transfer.command(stop_command(reason), now);
                    persist_entry(self.profile.as_ref(), entry);
                    self.finish_scheduled(id, true);
                }
            }
            Notice::Event(event @ Event::Progress { received, .. }) => {
                if entry.transfer.event(event, now).is_err() {
                    if let Some(stop) = self.worker.get(&id) {
                        self.faulted_workers.insert(id);
                        stop.store(true, Ordering::Relaxed);
                        return Task::none();
                    }
                    return self.on_transfer(
                        id,
                        attempt,
                        Notice::Event(Event::Failed {
                            attempt,
                            reason: Failure::InvalidResponse,
                        }),
                    );
                }
                if entry.telemetry.network_received.is_none() {
                    entry.telemetry.sample(Instant::now(), received);
                }
                if awaiting_source && received > 0 && !self.site_check_needs_access(id) {
                    self.accept_initial_source(id);
                    self.notify_background(NotificationKind::Started);
                }
            }
            Notice::Event(event) => {
                if entry.transfer.event(event, now).is_err() {
                    if let Some(stop) = self.worker.get(&id) {
                        stop.store(true, Ordering::Relaxed);
                    }
                    let _ = entry.transfer.event(
                        Event::Failed {
                            attempt,
                            reason: Failure::InvalidResponse,
                        },
                        now,
                    );
                }
                if entry.transfer.active_attempt().is_none() {
                    if entry.transfer.state() == State::Completed {
                        entry.telemetry.retained_without_validator = false;
                        if entry.telemetry.diagnostic == Some(Diagnostic::QuotaWarning) {
                            entry.telemetry.diagnostic = None;
                        }
                        entry.telemetry.checkpoint = Some(entry.transfer.progress().received());
                        self.replacement_attempt.remove(&id);
                    }
                    self.worker.remove(&id);
                    self.transfer_hosts.remove(&id);
                    self.retry_at.remove(&id);
                    self.retry_request.remove(&id);
                    self.requested_stop.remove(&id);
                    persist_entry(self.profile.as_ref(), entry);
                    let event = if matches!(event, Event::Published(_))
                        && entry.transfer.state() == State::Completed
                    {
                        Some(NotificationKind::Completed)
                    } else if super::notifications::network_failure(entry) {
                        Some(NotificationKind::NetworkFailed)
                    } else {
                        None
                    };
                    let offer_link = self.engine == Engine::Real && should_offer_replacement(entry);
                    let source_changed = self.resuming_attempt.remove(&id)
                        && entry.transfer.state() == State::Failed(Failure::SourceChanged);
                    self.finish_scheduled(id, true);
                    if self
                        .delete_prompt
                        .as_ref()
                        .is_some_and(|prompt| prompt.busy && prompt.id == id)
                    {
                        return self.finish_delete_if_ready();
                    }
                    if let Some(kind) = event {
                        self.notify_background(kind);
                    }
                    if offer_link {
                        return self.offer_replacement_after_failure(id);
                    }
                    if source_changed {
                        let candidate = self
                            .replacement_attempt
                            .remove(&id)
                            .or_else(|| self.source_for(id));
                        return if let Some(url) = candidate {
                            self.confirm_restart_from_zero(id, url)
                        } else {
                            self.open_replacement(id)
                        };
                    }
                }
            }
        }
        self.finish_delete_if_ready()
    }
}
