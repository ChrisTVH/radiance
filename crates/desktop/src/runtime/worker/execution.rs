//! Drive an individual transfer and publish its lifecycle notices.
use super::demo::simulate;
use super::diagnostics::{diagnostic, failure};
use super::{
    AttemptId, Demo, Diagnostic, Engine, Event, Failure, Notice, Request, RetainedPartial, finish,
    progress,
};
use radiance_desktop::{
    TransferOptions, TransferUpdate, download_with_options, restart_with_options,
    resume::{continue_link_with_options, continue_with_options},
};
use std::{
    ffi::OsStr,
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
// Header validation alone does not prove that this particular download can
// proceed: a resume can still reject its representation, and a new transfer
// can fail to reserve its destination. These notices are emitted only after
// the transfer has admitted its source and prepared to write or publish.
fn is_download_admission(notice: &Notice) -> bool {
    matches!(
        notice,
        Notice::Connections(_)
            | Notice::ConnectionProgress(_)
            | Notice::NetworkProgress { .. }
            | Notice::Event(Event::Progress { .. } | Event::Published(_))
    )
}

impl Engine {
    pub fn parse(argument: Option<&OsStr>) -> Option<Self> {
        match argument {
            None => Some(Self::Real),
            Some(arg) if arg == "--demo" => Some(Self::Demo(Demo::Complete)),
            Some(arg) if arg == "--demo=unknown" => Some(Self::Demo(Demo::UnknownSize)),
            Some(arg) if arg == "--demo=error" => Some(Self::Demo(Demo::Fail)),
            Some(_) => None,
        }
    }

    #[cfg(test)]
    pub fn run(
        self,
        request: Request,
        attempt: AttemptId,
        stop: &AtomicBool,
        options: &TransferOptions,
        notify: impl FnMut(Notice),
    ) {
        self.run_with_restart_preflight(request, attempt, stop, options, || Ok(()), notify);
    }

    /// The source-store preflight runs on the worker immediately before
    /// discarding a previous partial, after validating the new response.
    pub fn run_with_restart_preflight(
        self,
        request: Request,
        attempt: AttemptId,
        stop: &AtomicBool,
        options: &TransferOptions,
        prepare_restart: impl FnOnce() -> io::Result<()>,
        mut notify: impl FnMut(Notice),
    ) {
        // A fresh acceptance tracker is shared by just this attempt's
        // full, resumed and parallel requests; session clones are untouched.
        let attempt_options = options
            .credentials
            .as_ref()
            .filter(|_| self == Self::Real && !options.single_attempt)
            .map(|credentials| TransferOptions {
                credentials: Some(credentials.for_attempt()),
                ..options.clone()
            });
        let options = attempt_options.as_ref().unwrap_or(options);
        let attempt_credentials = attempt_options
            .as_ref()
            .and_then(|attempt| attempt.credentials.as_ref());
        let mut reported_access = false;
        let mut reported_credentials = false;
        let mut notify = |notice| {
            if is_download_admission(&notice)
                && !stop.load(Ordering::Relaxed)
                && let Some(credentials) = attempt_credentials
            {
                if !reported_credentials && credentials.was_accepted() {
                    reported_credentials = true;
                    reported_access = true;
                    notify(Notice::SiteCredentialsVerified);
                } else if !reported_access && credentials.has_download_access() {
                    reported_access = true;
                    notify(Notice::SiteDownloadAccessGranted);
                }
            }
            notify(notice);
        };
        let result = if self == Self::Real {
            let mut missing_resume_validator = false;
            let update = |update: TransferUpdate<'_>| {
                notify(match update {
                    TransferUpdate::Destination(path) => Notice::Destination(path.to_owned()),
                    TransferUpdate::AuthenticatedSource(url) => {
                        Notice::AuthenticatedSource(url.to_owned())
                    }
                    TransferUpdate::Recoverable => Notice::Recoverable,
                    TransferUpdate::PhysicalParts => Notice::PhysicalParts,
                    TransferUpdate::Assembling => Notice::Assembling,
                    TransferUpdate::MissingResumeValidator => {
                        missing_resume_validator = true;
                        return;
                    }
                    TransferUpdate::QuotaWarning(_) => Notice::QuotaWarning,
                    TransferUpdate::Restarted => Notice::Restarted,
                    TransferUpdate::VerifiedNewLink => Notice::VerifiedNewLink,
                    TransferUpdate::VerifyingPrefix { matched, total } => {
                        Notice::VerifyingPrefix { matched, total }
                    }
                    TransferUpdate::Connections(active) => Notice::Connections(active),
                    TransferUpdate::ConnectionProgress(progress) => {
                        Notice::ConnectionProgress(progress)
                    }
                    TransferUpdate::NetworkProgress(received) => Notice::NetworkProgress {
                        received,
                        sampled_at: Instant::now(),
                    },
                    TransferUpdate::DurableOffset { received, total } => {
                        Notice::DurableOffset { received, total }
                    }
                    TransferUpdate::Checkpoint { received } => Notice::Checkpoint(received),
                    TransferUpdate::RetainedPartial(path) => {
                        Notice::RetainedPartial(RetainedPartial {
                            path: path.to_owned(),
                            missing_resume_validator,
                        })
                    }
                    TransferUpdate::Progress { received, total } => {
                        progress(attempt, received, total)
                    }
                })
            };
            match request {
                Request::New {
                    url,
                    destination,
                    journal,
                } => {
                    download_with_options(
                        url.trim(),
                        destination,
                        journal.as_deref(),
                        stop,
                        options,
                        update,
                    )
                    .1
                }
                Request::Restart {
                    url,
                    path,
                    retained,
                    journal,
                } => restart_with_options(
                    &url,
                    &path,
                    journal.as_deref(),
                    stop,
                    options,
                    || {
                        prepare_restart()?;
                        // Preparation can block on the wallet. A pause while
                        // it runs must not allow the old data to be discarded.
                        if stop.load(Ordering::Relaxed) {
                            return Err(io::Error::new(
                                io::ErrorKind::ConnectionAborted,
                                "transfer paused",
                            ));
                        }
                        crate::runtime::files::discard_data(
                            journal.as_deref(),
                            &path,
                            retained.as_deref(),
                            false,
                            None,
                        )
                    },
                    update,
                ),
                Request::Resume(journal) => continue_with_options(&journal, stop, options, update),
                Request::Replace { journal, url } => {
                    continue_link_with_options(&journal, url.trim(), stop, options, update)
                }
            }
        } else if let (Self::Demo(scenario), Request::New { destination, .. }) = (self, request) {
            notify(Notice::Destination(destination.preview()));
            simulate(scenario, attempt, Duration::from_millis(380), stop, notify);
            return;
        } else {
            notify(Notice::Diagnostic(Diagnostic::Storage));
            finish(attempt, Err(Failure::Storage), notify);
            return;
        };

        match result {
            Ok(received) => finish(attempt, Ok(received), notify),
            Err(error) => {
                if error.kind() == io::ErrorKind::ConnectionAborted && stop.load(Ordering::Relaxed)
                {
                    notify(Notice::Paused);
                    return;
                }
                if radiance_desktop::is_quota_error(&error) {
                    notify(Notice::QuotaReached);
                    return;
                }
                if !options.single_attempt
                    && let Some(radiance_http::Error::BasicAuthenticationRequired(challenge)) =
                        error
                            .get_ref()
                            .and_then(|source| source.downcast_ref::<radiance_http::Error>())
                {
                    if stop.load(Ordering::Relaxed) {
                        notify(Notice::Paused);
                    } else {
                        notify(Notice::BasicAuthenticationRequired(challenge.clone()));
                    }
                    return;
                }
                let reason = failure(&error);
                notify(Notice::Diagnostic(diagnostic(&error, reason)));
                // All transient failures share the same bounded retry budget.
                // The app retains the exact pending request until it is verified.
                if reason == Failure::TransientNetwork && !options.single_attempt {
                    notify(Notice::Event(Event::Interrupted(attempt)));
                } else {
                    finish(attempt, Err(reason), notify);
                }
            }
        }
    }
}
