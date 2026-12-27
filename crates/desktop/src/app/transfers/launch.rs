use super::*;
use crate::runtime::browser_issue::BrowserIssue;

impl App {
    pub(in crate::app) fn launch(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        request: Request,
    ) -> Task<Message> {
        let single_attempt = self
            .entries
            .iter()
            .any(|entry| entry.transfer.id() == id && entry.single_attempt);
        if single_attempt && self.worker.contains_key(&id) {
            return Task::none();
        }
        if single_attempt && !matches!(&request, Request::New { .. }) {
            return Task::done(Message::Transfer(
                id,
                attempt,
                Notice::Event(Event::Failed {
                    attempt,
                    reason: Failure::SourceUnavailable,
                }),
            ));
        }
        let host = match &request {
            Request::New { url, .. }
            | Request::Replace { url, .. }
            | Request::Restart { url, .. } => radiance_http::server_key(url),
            Request::Resume(_) => self
                .source_for(id)
                .as_deref()
                .and_then(radiance_http::server_key),
        };
        if let Some(host) = host {
            self.transfer_hosts.insert(id, host);
        } else {
            self.transfer_hosts.remove(&id);
        }
        if !matches!(&request, Request::Resume(_)) {
            self.authenticated_checkpoint_sources.remove(&id);
        }
        self.faulted_workers.remove(&id);
        let (send, receive) = mpsc::unbounded();
        let engine = self.engine;
        let limit = self
            .preferences
            .max_connections
            .after_failures(self.retries.get(&id).copied().unwrap_or(0));
        let proxy_settings = self.preferences.proxy.clone();
        let proxy_credentials = self.proxy_credentials.clone();
        let mut options = radiance_desktop::TransferOptions {
            limit,
            single_attempt,
            connection: self.connection.clone(),
            partial_directory: self.preferences.partial_directory.clone(),
            storage_mode: self.preferences.storage_mode,
            preserve_remote_modified: self.preferences.preserve_remote_modified,
            user_agent: radiance_http::UserAgent::parse(&self.preferences.user_agent)
                .unwrap_or_default(),
            credentials: if single_attempt {
                None
            } else {
                self.site_transfer_credentials(id, &request)
            },
            credential_source: None,
            browser_context: if single_attempt {
                None
            } else {
                self.browser_contexts.get(&id).cloned()
            },
            protected_source: false,
            proxy: radiance_http::ProxyPolicy::default(),
        };
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if let Request::Replace { url, .. } | Request::Restart { url, .. } = &request
            && let Some(context) = self
                .replacement_contexts
                .get(&id)
                .filter(|ctx| ctx.matches(url))
        {
            options.browser_context = Some(context.clone());
        }
        if options.credentials.is_some() {
            options.credential_source = self
                .site_request_url(&request, id)
                .map(radiance_desktop::transfer::CredentialSource::new);
            self.track_site_attempt(id, attempt);
        }
        // A previously authenticated checkpoint may now be locked or changed.
        // Revoke filesystem authority until the active worker validates it again.
        if let Request::Resume(journal) | Request::Replace { journal, .. } = &request
            && (options.browser_context.is_some()
                || Profile::protected_journal(journal).unwrap_or(true))
        {
            self.unverified_checkpoints.insert(id);
        }
        let stop: Arc<AtomicBool> = Arc::default();
        self.requested_stop.remove(&id);
        if matches!(&request, Request::Resume(_) | Request::Replace { .. }) {
            self.resuming_attempt.insert(id);
        } else {
            self.resuming_attempt.remove(&id);
        }
        self.retry_at.remove(&id);
        if !single_attempt {
            self.retry_request.insert(id, request.clone());
        }
        let history = self
            .entries
            .iter_mut()
            .find(|entry| entry.transfer.id() == id)
            .map(|entry| {
                entry.telemetry.start_attempt();
                crate::profile::history::encode_for_save(
                    &entry.transfer,
                    &entry.name,
                    &entry.description,
                    entry.retained.as_deref(),
                    entry.path.as_deref(),
                    crate::profile::history::Details {
                        category_override: entry.category_override,
                        diagnostic: entry.telemetry.diagnostic,
                        single_attempt,
                    },
                )
            });
        let source = if single_attempt {
            None
        } else {
            match &request {
                Request::New { url, .. }
                | Request::Restart { url, .. }
                | Request::Replace { url, .. } => Some(url.trim().to_owned()),
                Request::Resume(_) => self
                    .pending_source
                    .get(&id)
                    .map(|pending| pending.draft.url.trim().to_owned()),
            }
        };
        let fresh = matches!(&request, Request::New { .. });
        let awaiting_source = self.awaiting_source(id);
        let profile = self.profile.clone();
        // Browser offers without a landing-page origin and browser-renewed
        // links are sensitive too. Protection is checked before running HTTP.
        let browser_derived = options.browser_context.is_some()
            || self
                .pending_source
                .get(&id)
                .is_some_and(|pending| pending.draft.is_browser_offer());
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let browser_origin = self
            .pending_source
            .get(&id)
            .and_then(|pending| pending.draft.browser_origin.clone());
        self.worker.insert(id, stop.clone());
        let direct_admitted = Arc::new(AtomicBool::new(false));
        let worker_admitted = direct_admitted.clone();
        let _worker = std::thread::Builder::new()
            .name("radiance-download".into())
            .spawn(move || {
                if engine == Engine::Real && !stop.load(Ordering::Relaxed) {
                    options.proxy = crate::app::proxy::resolve(&proxy_settings, &proxy_credentials);
                }
                let storage_failure = |diagnostic| {
                    let _ = send.unbounded_send(vec![
                        Notice::Diagnostic(diagnostic),
                        Notice::Event(Event::Failed {
                            attempt,
                            reason: Failure::Storage,
                        }),
                    ]);
                };
                let protected_failure = |error: &std::io::Error| {
                    Diagnostic::BrowserStorage(BrowserIssue::storage(error))
                };
                let protected_source = if single_attempt {
                    let admit = || -> std::io::Result<()> {
                        let profile = profile
                            .as_ref()
                            .ok_or_else(|| std::io::Error::other("missing profile"))?;
                        let record = history
                            .as_ref()
                            .ok_or_else(|| std::io::Error::other("missing history"))?;
                        if stop.load(Ordering::Relaxed) {
                            return Err(std::io::Error::other("stopped before admission"));
                        }
                        crate::profile::sources::claim_single_attempt(profile, id, record)
                    };
                    if let Err(error) = admit() {
                        let diagnostic = match BrowserIssue::storage(&error) {
                            issue @ BrowserIssue::Keyring(_) => Diagnostic::BrowserStorage(issue),
                            _ => Diagnostic::LocalState,
                        };
                        let _ = send.unbounded_send(vec![
                            Notice::Diagnostic(diagnostic),
                            Notice::SingleAttemptAdmissionFailed,
                        ]);
                        return;
                    }
                    worker_admitted.store(true, Ordering::Release);
                    true
                } else {
                    match &profile {
                        Some(profile) => {
                            if crate::profile::sources::verify_replay_allowed(profile, id).is_err()
                            {
                                storage_failure(Diagnostic::LocalState);
                                return;
                            }
                            // The checkpoint or its anti-downgrade marker can be
                            // durable even if source marker publication was interrupted.
                            let durable = match Profile::protected_journal(&profile.journal(id.0)) {
                                Ok(protected) => protected,
                                Err(_) => {
                                    storage_failure(Diagnostic::LocalState);
                                    return;
                                }
                            };
                            let sensitive = browser_derived || durable;
                            if sensitive {
                                let journal = profile.journal(id.0);
                                if fresh {
                                    // A new attempt must never overwrite an old
                                    // protected checkpoint or its source.
                                    if !matches!(
                                        journal.symlink_metadata(),
                                        Err(error) if error.kind() == std::io::ErrorKind::NotFound
                                    ) {
                                        storage_failure(Diagnostic::LocalState);
                                        return;
                                    }
                                } else {
                                    // Authenticate first, before touching the
                                    // source bundle or sending any HTTP request.
                                    // Legacy protected checkpoints are migrated
                                    // under the recovery lock without truncation.
                                    match radiance_storage::authenticate_protected_checkpoint(
                                        &journal,
                                    ) {
                                        Ok(true) => {}
                                        Ok(false)
                                            if matches!(&request, Request::Restart { .. }) => {}
                                        Err(error) => {
                                            storage_failure(protected_failure(&error));
                                            return;
                                        }
                                        Ok(false) => {
                                            storage_failure(Diagnostic::BrowserStorage(
                                                BrowserIssue::Storage,
                                            ));
                                            return;
                                        }
                                    }
                                }
                            }
                            match crate::profile::sources::prepare_protection(
                                profile, id, sensitive,
                            ) {
                                Ok(protected) => protected,
                                Err(error) => {
                                    storage_failure(if sensitive {
                                        protected_failure(&error)
                                    } else {
                                        Diagnostic::LocalState
                                    });
                                    return;
                                }
                            }
                        }
                        None if browser_derived => {
                            storage_failure(Diagnostic::BrowserStorage(BrowserIssue::Storage));
                            return;
                        }
                        None => false,
                    }
                };
                options.protected_source = protected_source;
                let persist_source = |profile: &_, url: &str| {
                    #[cfg(all(feature = "browser", target_os = "linux"))]
                    if browser_derived {
                        return crate::profile::sources::save_browser(
                            profile,
                            id,
                            url,
                            browser_origin.as_ref(),
                        );
                    }
                    crate::profile::sources::save(profile, id, url)
                };
                let restart_source_prepared = std::cell::Cell::new(false);
                let write_start = || {
                    if let Some(profile) = &profile {
                        if !restart_source_prepared.get()
                            && (fresh || awaiting_source)
                            && let Some(url) = &source
                            && let Err(error) = persist_source(profile, url)
                            && protected_source
                        {
                            return Err(protected_failure(&error));
                        }
                        if let Some(history) = &history {
                            let _ = crate::profile::history::write_encoded(profile, id, history);
                        }
                    }
                    Ok(())
                };
                if !single_attempt
                    && !awaiting_source
                    && let Err(diagnostic) = write_start()
                {
                    storage_failure(diagnostic);
                    return;
                }
                let mut awaiting_source = awaiting_source;
                let mut batcher = NoticeBatcher::default();
                let mut quota = crate::profile::quota::Writer::new(profile.as_ref());
                let mut sent_terminal = false;
                let mut source_failed = None;
                let restart_preflight = || {
                    if protected_source {
                        let (Some(profile), Some(url)) = (&profile, &source) else {
                            return Err(std::io::Error::other("missing protected restart source"));
                        };
                        persist_source(profile, url).map_err(|error| {
                            if matches!(BrowserIssue::storage(&error), BrowserIssue::Keyring(_)) {
                                error
                            } else {
                                std::io::Error::other("could not protect restart source")
                            }
                        })?;
                        restart_source_prepared.set(true);
                    }
                    Ok(())
                };
                engine.run_with_restart_preflight(
                    request,
                    attempt,
                    &stop,
                    &options,
                    restart_preflight,
                    |notice| {
                        let published = matches!(&notice, Notice::Event(Event::Published(_)));
                        if source_failed.is_none() && awaiting_source && source_accepted(&notice) {
                            awaiting_source = false;
                            source_failed = write_start().err();
                        }
                        if source_failed.is_none()
                            && (matches!(&notice, Notice::VerifiedNewLink)
                                || (!protected_source && matches!(&notice, Notice::Restarted)))
                            && let (Some(profile), Some(url)) = (&profile, &source)
                            && let Err(error) = persist_source(profile, url)
                            && protected_source
                        {
                            source_failed = Some(protected_failure(&error));
                        }
                        if source_failed.is_some() && !published {
                            stop.store(true, Ordering::Relaxed);
                        }
                        if source_failed.is_some() && !records_file_state(&notice) {
                            return;
                        }
                        if published && let Some(diagnostic) = source_failed.take() {
                            // An admitted zero-byte file (or a final publication
                            // racing cancellation) already exists. Never hide its
                            // successful publication behind a source-metadata error.
                            if let Some(batch) =
                                batcher.push(Notice::Diagnostic(diagnostic), Instant::now())
                            {
                                let _ = send.unbounded_send(batch);
                            }
                        }
                        let now = Instant::now();
                        let terminal = matches!(
                            notice,
                            Notice::QuotaReached
                                | Notice::Paused
                                | Notice::BasicAuthenticationRequired(_)
                                | Notice::Event(
                                    Event::Published(_)
                                        | Event::Failed { .. }
                                        | Event::Interrupted(_)
                                )
                        );
                        quota.update(
                            &options.connection,
                            now,
                            terminal || matches!(notice, Notice::QuotaWarning),
                        );
                        sent_terminal |= terminal;
                        if let Some(batch) = batcher.push(notice, now) {
                            let _ = send.unbounded_send(batch);
                        }
                    },
                );
                if !sent_terminal {
                    quota.update(&options.connection, Instant::now(), true);
                }
                if let Some(batch) = batcher.flush(Instant::now()) {
                    let _ = send.unbounded_send(batch);
                }
                if let Some(diagnostic) = source_failed {
                    storage_failure(diagnostic);
                }
            });
        // If a worker stops without a terminal event, do not leave the row active.
        // A normal terminal event clears the attempt before the fallback arrives.
        let fallback = stream::once(async move {
            if single_attempt && !direct_admitted.load(Ordering::Acquire) {
                vec![Notice::SingleAttemptAdmissionFailed]
            } else {
                vec![Notice::Event(Event::Failed {
                    attempt,
                    reason: Failure::Storage,
                })]
            }
        });
        Task::run(receive.chain(fallback).ready_chunks(16), move |batches| {
            let mut notices: Vec<_> = batches.into_iter().flatten().collect();
            if notices.len() == 1 {
                Message::Transfer(id, attempt, notices.pop().unwrap())
            } else {
                Message::TransferBatch(id, attempt, notices)
            }
        })
    }
}

// The source record and the destination have different lifetimes. If saving
// the former fails, still report every committed file change while stopping;
// otherwise a retained partial can become unreachable or a published file
// can be reported incomplete because its last progress event went missing.
fn records_file_state(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::RetainedPartial(_)
            | Notice::Checkpoint(_)
            | Notice::DurableOffset { .. }
            | Notice::Restarted
            | Notice::VerifiedNewLink
            | Notice::Event(Event::Progress { .. } | Event::Published(_))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_failure_keeps_written_bytes_but_not_a_spurious_terminal_notice() {
        let mut transfer = Download::new(DownloadId(1));
        transfer
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        let attempt = transfer.active_attempt().unwrap();
        assert!(records_file_state(&Notice::RetainedPartial(
            crate::runtime::worker::RetainedPartial {
                path: "partial.bin".into(),
                missing_resume_validator: true,
            }
        )));
        assert!(records_file_state(&Notice::Checkpoint(1)));
        assert!(records_file_state(&Notice::Event(Event::Progress {
            attempt,
            received: 1,
            total: Some(1),
        })));
        for bytes in [0, 9] {
            let mut transfer = Download::new(DownloadId(2));
            let now = SystemTime::UNIX_EPOCH;
            transfer.command(Command::Start, now).unwrap();
            let attempt = transfer.active_attempt().unwrap();
            for notice in [
                Notice::Event(Event::Progress {
                    attempt,
                    received: 0,
                    total: Some(bytes),
                }),
                Notice::Event(Event::Progress {
                    attempt,
                    received: bytes,
                    total: Some(bytes),
                }),
                Notice::Event(Event::Published(attempt)),
            ]
            .into_iter()
            .filter(records_file_state)
            {
                if let Notice::Event(event) = notice {
                    transfer.event(event, now).unwrap();
                }
            }
            assert_eq!(transfer.state(), State::Completed);
            assert_eq!(transfer.progress().received(), bytes);
        }
        assert!(!records_file_state(&Notice::Paused));
        assert!(!records_file_state(&Notice::Event(Event::Interrupted(
            attempt
        ))));
    }
}
