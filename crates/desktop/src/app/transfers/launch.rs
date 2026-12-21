use super::*;

impl App {
    pub(in crate::app) fn launch(
        &mut self,
        id: DownloadId,
        attempt: AttemptId,
        request: Request,
    ) -> Task<Message> {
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
            connection: self.connection.clone(),
            partial_directory: self.preferences.partial_directory.clone(),
            preserve_remote_modified: self.preferences.preserve_remote_modified,
            user_agent: radiance_http::UserAgent::parse(&self.preferences.user_agent)
                .unwrap_or_default(),
            credentials: self.site_transfer_credentials(id, &request),
            proxy: radiance_http::ProxyPolicy::default(),
        };
        if options.credentials.is_some() {
            self.track_site_attempt(id, attempt);
        }
        let stop: Arc<AtomicBool> = Arc::default();
        self.requested_stop.remove(&id);
        if matches!(&request, Request::Resume(_) | Request::Replace { .. }) {
            self.resuming_attempt.insert(id);
        } else {
            self.resuming_attempt.remove(&id);
        }
        self.retry_at.remove(&id);
        self.retry_request.insert(id, request.clone());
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
                    },
                )
            });
        let source = match &request {
            Request::New { url, .. }
            | Request::Restart { url, .. }
            | Request::Replace { url, .. } => Some(url.trim().to_owned()),
            Request::Resume(_) => self
                .pending_source
                .get(&id)
                .map(|pending| pending.draft.url.trim().to_owned()),
        };
        let fresh = matches!(&request, Request::New { .. });
        let awaiting_source = self.awaiting_source(id);
        let profile = self.profile.clone();
        self.worker.insert(id, stop.clone());
        let _worker = std::thread::Builder::new()
            .name("radiance-download".into())
            .spawn(move || {
                if engine == Engine::Real && !stop.load(Ordering::Relaxed) {
                    options.proxy = crate::app::proxy::resolve(&proxy_settings, &proxy_credentials);
                }
                let write_start = || {
                    if let Some(profile) = &profile {
                        if (fresh || awaiting_source)
                            && let Some(url) = &source
                        {
                            let _ = crate::profile::sources::save(profile, id, url);
                        }
                        if let Some(history) = &history {
                            let _ = crate::profile::history::write_encoded(profile, id, history);
                        }
                    }
                };
                if !awaiting_source {
                    write_start();
                }
                let mut awaiting_source = awaiting_source;
                let mut batcher = NoticeBatcher::default();
                let mut quota = crate::profile::quota::Writer::new(profile.as_ref());
                let mut sent_terminal = false;
                engine.run(request, attempt, &stop, &options, |notice| {
                    if awaiting_source && source_accepted(&notice) {
                        awaiting_source = false;
                        write_start();
                    }
                    if matches!(&notice, Notice::Restarted | Notice::VerifiedNewLink)
                        && let (Some(profile), Some(url)) = (&profile, &source)
                    {
                        let _ = crate::profile::sources::save(profile, id, url);
                    }
                    let now = Instant::now();
                    let terminal = matches!(
                        notice,
                        Notice::QuotaReached
                            | Notice::Paused
                            | Notice::BasicAuthenticationRequired(_)
                            | Notice::Event(
                                Event::Published(_) | Event::Failed { .. } | Event::Interrupted(_)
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
                });
                if !sent_terminal {
                    quota.update(&options.connection, Instant::now(), true);
                }
                if let Some(batch) = batcher.flush(Instant::now()) {
                    let _ = send.unbounded_send(batch);
                }
            });
        // If a worker stops without a terminal event, do not leave the row active.
        // A normal terminal event clears the attempt before the fallback arrives.
        let fallback = stream::once(async move {
            vec![Notice::Event(Event::Failed {
                attempt,
                reason: Failure::Storage,
            })]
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
