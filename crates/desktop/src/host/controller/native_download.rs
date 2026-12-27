//! Bind live native offers to a single private host generation, reserve a
//! manager transfer before granting an encrypted spool, then publish locally.
use super::*;
use crate::{
    app::native_download::Admission,
    runtime::{Diagnostic, browser_issue::BrowserIssue},
};
use radiance_core::download::Failure;
use radiance_desktop::browser_bridge::{
    MAX_NATIVE_OFFERS, NativeDownloadGrant, NativeDownloadOffer,
};
use radiance_platform::browser_storage::NativeSpool;
use radiance_storage::NativePublication;
use std::{collections::HashMap, sync::atomic::Ordering};

#[derive(Default)]
pub(super) struct NativeDownloads {
    pub requested: bool,
    queue: VecDeque<NativeDownloadOffer>,
    jobs: HashMap<(u64, u64), Job>,
}

struct Job {
    generation: u64,
    admission: Admission,
    stage: Stage,
    cancel_sent: bool,
}

enum Stage {
    Preparing,
    Writing(NativeSpool),
    Publishing,
    EndedBeforeGrant,
}

pub(super) enum Prepared {
    Ready(NativeSpool),
    ClaimFailed(Option<BrowserIssue>),
    StorageFailed(Option<BrowserIssue>),
}

pub(super) struct Published {
    spool: NativeSpool,
    result: Result<NativePublication, Failure>,
}

fn retire_ungranted(spool: NativeSpool) -> Task<Msg> {
    // No native writer was given this destination. Its known empty body can
    // be retired off the UI thread even if the admission was cancelled.
    Task::future(async move {
        let _ = tokio::task::spawn_blocking(move || {
            if spool.discard_body().is_ok() {
                let _ = spool.finish_retired();
            }
        })
        .await;
        Msg::NativeCleanup
    })
}

impl Desktop {
    pub(super) fn sync_native_download_policy(&mut self) -> bool {
        if !self.app.native_allowed() {
            self.native_downloads.requested = false;
        }
        let wanted = self.phase == Phase::Native
            && self.native_downloads.requested
            && self.app.native_allowed()
            && self.app.replacement_waiting.is_none();
        let Some(connection) = self.connection.as_mut() else {
            return true;
        };
        let enabled = wanted && connection.native_metadata_available();
        if wanted && !enabled {
            self.native_downloads.requested = false;
        }
        if connection.native_policy_sent == Some(enabled) {
            return true;
        }
        if !connection.send(HostCommand::NativeDownloadPolicy(enabled)) {
            return false;
        }
        connection.native_policy_sent = Some(enabled);
        true
    }

    pub(super) fn native_mode_available(&self) -> bool {
        self.app.native_allowed()
            && self.app.replacement_waiting.is_none()
            && matches!(self.phase, Phase::Light | Phase::Native)
            && self
                .connection
                .as_ref()
                .is_none_or(|c| c.native_metadata_supported())
    }

    pub(super) fn toggle_native_mode(&mut self) -> Task<Msg> {
        if !self.native_mode_available() || !self.panel_visible() {
            return Task::none();
        }
        self.native_downloads.requested = !self.native_downloads.requested;
        self.reconcile()
    }

    pub(super) fn native_offer(&mut self, offer: NativeDownloadOffer) -> Task<Msg> {
        let Some(connection) = self.connection.as_mut() else {
            return Task::none();
        };
        if !offer.valid() || offer.ticket <= connection.last_native_offer {
            return self.transport_failure();
        }
        connection.last_native_offer = offer.ticket;
        let count = self.native_downloads.queue.len()
            + self.native_downloads.jobs.len()
            + usize::from(self.app.native_draft_ticket().is_some());
        if self.phase != Phase::Native
            || connection.native_policy_sent != Some(true)
            || !self.app.native_allowed()
            || count >= MAX_NATIVE_OFFERS
        {
            let _ = self.send(HostCommand::NativeDownloadCancel(offer.ticket));
            return Task::none();
        }
        self.native_downloads.queue.push_back(offer);
        self.maybe_show_native()
    }

    pub(super) fn maybe_show_native(&mut self) -> Task<Msg> {
        if !self.app.native_allowed() || self.phase != Phase::Native {
            let tickets = self
                .native_downloads
                .queue
                .drain(..)
                .map(|offer| offer.ticket)
                .collect::<Vec<_>>();
            for ticket in tickets {
                let _ = self.send(HostCommand::NativeDownloadCancel(ticket));
            }
            return Task::none();
        }
        if self.app.has_modal() || self.app.presentation_window().is_none() {
            return Task::none();
        }
        if let Some(offer) = self.native_downloads.queue.pop_front() {
            let task = self.app.open_native_offer(offer).map(Msg::App);
            return Task::batch([task, self.reconcile()]);
        }
        Task::none()
    }

    /// After App handles a form action, capture its provisional admission or
    /// reject an offer whose form was dismissed without authorizing a transfer.
    pub(super) fn native_after_message(&mut self, before: Option<u64>) -> Task<Msg> {
        if let Some(admission) = self.app.take_native_admission() {
            let ticket = admission.offer.ticket;
            if self.phase != Phase::Native
                || !self.app.native_allowed()
                || self
                    .connection
                    .as_ref()
                    .is_none_or(|connection| connection.native_policy_sent != Some(true))
            {
                let _ = self.send(HostCommand::NativeDownloadCancel(ticket));
                return self
                    .app
                    .native_admission_failed(&admission, None)
                    .map(Msg::App);
            }
            let generation = self.gen_id;
            let reserved = self.native_downloads.jobs.values().fold(0_u64, |sum, job| {
                sum.saturating_add(job.admission.offer.total)
            });
            self.native_downloads.jobs.insert(
                (generation, ticket),
                Job {
                    generation,
                    admission: admission.clone(),
                    stage: Stage::Preparing,
                    cancel_sent: false,
                },
            );
            return Task::future(async move {
                let result = tokio::task::spawn_blocking(move || {
                    if admission.stop.load(Ordering::Acquire) {
                        return Prepared::ClaimFailed(None);
                    }
                    if let Err(error) = crate::profile::sources::claim_single_attempt(
                        &admission.profile,
                        admission.id,
                        &admission.history,
                    ) {
                        let issue = match BrowserIssue::storage(&error) {
                            issue @ BrowserIssue::Keyring(_) => Some(issue),
                            _ => None,
                        };
                        return Prepared::ClaimFailed(issue);
                    }
                    if !radiance_platform::browser_storage::native_spool_has_space(
                        admission.profile.directory(),
                        &admission.destination,
                        admission.offer.total,
                        reserved,
                    )
                    .unwrap_or(false)
                    {
                        return Prepared::StorageFailed(None);
                    }
                    match NativeSpool::create(admission.profile.directory(), admission.id.0) {
                        Ok(spool) => Prepared::Ready(spool),
                        Err(error) => Prepared::StorageFailed(Some(BrowserIssue::storage(&error))),
                    }
                })
                .await
                .unwrap_or(Prepared::StorageFailed(None));
                Msg::NativePrepared(generation, ticket, result)
            });
        }
        if let Some(ticket) = before
            && self.app.native_draft_ticket() != Some(ticket)
        {
            let _ = self.send(HostCommand::NativeDownloadCancel(ticket));
        }
        let tickets = self
            .native_downloads
            .jobs
            .iter_mut()
            .filter_map(|(&(_, ticket), job)| {
                (job.generation == self.gen_id
                    && job.admission.stop.load(Ordering::Acquire)
                    && !job.cancel_sent
                    && matches!(job.stage, Stage::Preparing | Stage::Writing(_)))
                .then(|| {
                    job.cancel_sent = true;
                    ticket
                })
            })
            .collect::<Vec<_>>();
        for ticket in tickets {
            let _ = self.send(HostCommand::NativeDownloadCancel(ticket));
        }
        self.maybe_show_native()
    }

    pub(super) fn native_prepared(
        &mut self,
        generation: u64,
        ticket: u64,
        result: Prepared,
    ) -> Task<Msg> {
        let Some(job) = self.native_downloads.jobs.get_mut(&(generation, ticket)) else {
            return match result {
                Prepared::Ready(spool) => retire_ungranted(spool),
                _ => Task::none(),
            };
        };
        let allowed = generation == self.gen_id
            && self.phase == Phase::Native
            && self.app.native_allowed()
            && self
                .connection
                .as_ref()
                .is_some_and(|c| c.native_policy_sent == Some(true))
            && !job.admission.stop.load(Ordering::Acquire)
            && matches!(job.stage, Stage::Preparing);
        match result {
            Prepared::Ready(spool) if allowed => {
                let grant = NativeDownloadGrant {
                    ticket,
                    id: job.admission.id.0,
                    path: radiance_platform::process::ipc::path_bytes(spool.path()),
                };
                job.stage = Stage::Writing(spool);
                if !self.send(HostCommand::NativeDownloadGrant(grant)) {
                    return self.transport_failure();
                }
                Task::none()
            }
            result => {
                let job = self
                    .native_downloads
                    .jobs
                    .remove(&(generation, ticket))
                    .expect("checked job");
                if generation == self.gen_id {
                    let _ = self.send(HostCommand::NativeDownloadCancel(ticket));
                }
                match result {
                    Prepared::ClaimFailed(issue) => self
                        .app
                        .native_admission_failed(&job.admission, issue)
                        .map(Msg::App),
                    Prepared::Ready(spool) => Task::batch([
                        self.app
                            .native_fail(&job.admission, Failure::Storage)
                            .map(Msg::App),
                        retire_ungranted(spool),
                    ]),
                    Prepared::StorageFailed(issue) => {
                        if let Some(issue) = issue {
                            self.app.native_diagnostic(
                                &job.admission,
                                Diagnostic::BrowserStorage(issue),
                            );
                        }
                        self.app
                            .native_fail(&job.admission, Failure::Storage)
                            .map(Msg::App)
                    }
                }
            }
        }
    }

    pub(super) fn native_received(&mut self, ticket: u64, received: u64) -> Task<Msg> {
        let Some(job) = self.native_downloads.jobs.get(&(self.gen_id, ticket)) else {
            return Task::none();
        };
        if job.generation != self.gen_id || !matches!(job.stage, Stage::Writing(_)) {
            return Task::none();
        }
        if received > job.admission.offer.total {
            job.admission.stop.store(true, Ordering::Release);
            let _ = self.send(HostCommand::NativeDownloadCancel(ticket));
            return Task::none();
        }
        self.app
            .native_progress(&job.admission, received)
            .map(Msg::App)
    }

    pub(super) fn native_finished(&mut self, ticket: u64, success: bool) -> Task<Msg> {
        self.native_downloads
            .queue
            .retain(|offer| offer.ticket != ticket);
        self.app.dismiss_native_offer(ticket);
        let Some(job) = self.native_downloads.jobs.get_mut(&(self.gen_id, ticket)) else {
            return self.maybe_show_native();
        };
        if job.generation != self.gen_id {
            return Task::none();
        }
        let stage = std::mem::replace(&mut job.stage, Stage::Publishing);
        let Stage::Writing(spool) = stage else {
            job.stage = if matches!(stage, Stage::Preparing) {
                Stage::EndedBeforeGrant
            } else {
                stage
            };
            return Task::none();
        };
        let admission = job.admission.clone();
        let generation = job.generation;
        let status = if success && !admission.stop.load(Ordering::Acquire) {
            self.app.native_publishing(&admission).map(Msg::App)
        } else {
            Task::none()
        };
        let publication = Task::future(async move {
            let result = tokio::task::spawn_blocking(move || {
                let result = if success && !admission.stop.load(Ordering::Acquire) {
                    spool
                        .seal(admission.offer.total)
                        .and_then(|source| {
                            radiance_storage::publish_native_response(
                                source,
                                &admission.destination,
                                &admission.journal(),
                                admission.offer.total,
                                &admission.stop,
                            )
                        })
                        .map_err(|_| Failure::Storage)
                } else {
                    // Terminal confirmed. No replay and no partial publication.
                    let _ = spool.discard_body();
                    Err(Failure::SourceUnavailable)
                };
                // A stop during the local copy may have left a tracked
                // stage. Discard only authenticated partial data; if the
                // final link already exists, preserve the recovery receipt.
                if result.is_err()
                    && admission.stop.load(Ordering::Acquire)
                    && radiance_storage::discard_native_publication(
                        &admission.journal(),
                        Some(&admission.destination),
                        false,
                    )
                    .is_ok()
                {
                    let _ = spool.discard_body();
                }
                Published { spool, result }
            })
            .await;
            Msg::NativePublished(generation, ticket, result.ok())
        });
        Task::batch([status, publication])
    }

    pub(super) fn native_published(
        &mut self,
        generation: u64,
        ticket: u64,
        result: Option<Published>,
    ) -> Task<Msg> {
        let Some(job) = self.native_downloads.jobs.remove(&(generation, ticket)) else {
            return Task::none();
        };
        let Some(Published { spool, result }) = result else {
            return self
                .app
                .native_fail(&job.admission, Failure::Storage)
                .map(Msg::App);
        };
        match result {
            Ok(publication) => {
                let (task, saved) = self.app.native_complete(&job.admission, &publication);
                let cleanup = if saved {
                    let journal = job.admission.journal();
                    Task::future(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            // Preserve the receipt if spool cleanup or history
                            // acknowledgement is uncertain.
                            if spool.discard_body().is_ok()
                                && publication.acknowledge(&journal).is_ok()
                            {
                                let _ = spool.finish_retired();
                            }
                        })
                        .await;
                        Msg::NativeCleanup
                    })
                } else {
                    drop(spool);
                    Task::none()
                };
                Task::batch([task.map(Msg::App), cleanup, self.maybe_show_native()])
            }
            Err(reason) => {
                // A failed local publication retains encrypted response bytes
                // and any sealed receipt. Never turn failure into HTTP retry.
                // Terminal cancellation may already have recorded an empty
                // spool; any response still recoverable has no such intent.
                let cleanup = Task::future(async move {
                    let _ = tokio::task::spawn_blocking(move || spool.finish_retired()).await;
                    Msg::NativeCleanup
                });
                Task::batch([
                    cleanup,
                    self.app.native_fail(&job.admission, reason).map(Msg::App),
                ])
            }
        }
    }

    pub(super) fn native_host_gone(&mut self) -> Task<Msg> {
        self.native_downloads.queue.clear();
        if let Some(ticket) = self.app.native_draft_ticket() {
            self.app.dismiss_native_offer(ticket);
        }
        // Only after the helper is reaped can an unacknowledged writer lose
        // its lease. Publishing jobs are independent of the native process.
        let tickets = self
            .native_downloads
            .jobs
            .iter()
            .filter_map(|(&key, job)| {
                (key.0 == self.gen_id && matches!(job.stage, Stage::Writing(_))).then_some(key)
            })
            .collect::<Vec<_>>();
        let mut tasks = Vec::new();
        for ticket in tickets {
            let job = self
                .native_downloads
                .jobs
                .remove(&ticket)
                .expect("checked job");
            tasks.push(
                self.app
                    .native_fail(&job.admission, Failure::Storage)
                    .map(Msg::App),
            );
            drop(job);
        }
        for job in self.native_downloads.jobs.values_mut() {
            if job.generation == self.gen_id && matches!(job.stage, Stage::Preparing) {
                job.stage = Stage::EndedBeforeGrant;
                job.admission.stop.store(true, Ordering::Release);
            }
        }
        Task::batch(tasks)
    }
}
