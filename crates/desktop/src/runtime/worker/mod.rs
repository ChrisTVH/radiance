//! Work requests and notices exchanged between the application and its transfer engine.
mod batching;
mod demo;
mod diagnostics;
mod execution;
#[cfg(test)]
mod tests;
pub(crate) use batching::NoticeBatcher;

use super::Diagnostic;
use radiance_core::download::{AttemptId, Event, Failure};
use radiance_desktop::{ConnectionProgress, Destination};
use std::{path::PathBuf, time::Instant};

#[derive(Clone)]
pub enum Request {
    New {
        url: String,
        destination: Destination,
        journal: Option<PathBuf>,
    },
    Restart {
        url: String,
        path: PathBuf,
        retained: Option<PathBuf>,
        journal: Option<PathBuf>,
    },
    Resume(PathBuf),
    Replace {
        journal: PathBuf,
        url: String,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Engine {
    #[default]
    Real,
    Demo(Demo),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Demo {
    Complete,
    UnknownSize,
    Fail,
}

#[derive(Clone)]
pub struct RetainedPartial {
    pub path: PathBuf,
    pub missing_resume_validator: bool,
}

#[derive(Clone)]
pub enum Notice {
    Destination(PathBuf),
    /// The single-use authorization could not be claimed. No HTTP I/O occurred.
    SingleAttemptAdmissionFailed,
    /// Authenticated protected checkpoint URL, never persisted or displayed.
    AuthenticatedSource(String),
    Recoverable,
    PhysicalParts,
    Assembling,
    Connections(u8),
    ConnectionProgress(ConnectionProgress),
    NetworkProgress {
        received: u64,
        sampled_at: Instant,
    },
    VerifiedNewLink,
    VerifyingPrefix {
        matched: u64,
        total: u64,
    },
    Restarted,
    DurableOffset {
        received: u64,
        total: u64,
    },
    Checkpoint(u64),
    Diagnostic(Diagnostic),
    RetainedPartial(RetainedPartial),
    /// Terminal: retry requires an explicit, scoped credential decision.
    BasicAuthenticationRequired(radiance_http::BasicChallenge),
    /// Evidence that the exact candidate was used and accepted over HTTPS.
    SiteCredentialsVerified,
    /// A validated file response was received, without proof of login.
    SiteDownloadAccessGranted,
    Paused,
    QuotaWarning,
    QuotaReached,
    Event(Event),
}

fn progress(attempt: AttemptId, received: u64, total: Option<u64>) -> Notice {
    Notice::Event(Event::Progress {
        attempt,
        received,
        total,
    })
}

fn finish(attempt: AttemptId, result: Result<u64, Failure>, mut notify: impl FnMut(Notice)) {
    if let Ok(received) = result {
        notify(progress(attempt, received, Some(received)));
    }
    notify(Notice::Event(match result {
        Ok(_) => Event::Published(attempt),
        Err(reason) => Event::Failed { attempt, reason },
    }));
}
