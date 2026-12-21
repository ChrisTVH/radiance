use super::*;
use crate::runtime::notifications::NotificationKind;

impl App {
    pub(in crate::app) fn on_transfer(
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
            Notice::Destination(path) => {
                entry.name = filename(&path);
                entry.category = entry
                    .category_override
                    .unwrap_or_else(|| self.preferences.classify(&path));
                entry.path = Some(path);
            }
            Notice::RetainedPartial(path) => entry.retained = Some(path),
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
                entry.telemetry.checkpoint = Some(received);
                entry.telemetry.sample(Instant::now(), received);
                if awaiting_source && received > 0 {
                    self.accept_initial_source(id);
                    self.notify_background(NotificationKind::Started);
                }
            }
            Notice::Recoverable => {
                self.recoverable.insert(id);
                entry.telemetry.checkpoint.get_or_insert(0);
            }
            Notice::Connections(active) => entry.telemetry.connections = active,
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
                    self.notify_restart(id, attempt);
                }
                return Task::none();
            }
            Notice::VerifiedNewLink => {
                entry.telemetry.verification = None;
                if let Some(url) = self.replacement_attempt.remove(&id) {
                    self.remember_source(id, &url);
                }
                return Task::none();
            }
            Notice::QuotaWarning => {
                if show_quota_warning {
                    entry.telemetry.diagnostic = Some(Diagnostic::QuotaWarning);
                }
            }
            Notice::Paused | Notice::QuotaReached => {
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
                if entry.transfer.command(stop_command(reason), now).is_ok() {
                    persist_entry(self.profile.as_ref(), entry);
                    self.finish_scheduled(id, true);
                }
            }
            Notice::Event(Event::Interrupted(_)) => {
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
                if awaiting_source && received > 0 {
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
