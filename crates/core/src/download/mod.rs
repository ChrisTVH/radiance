mod protocol;
mod restore;
#[cfg(test)]
mod tests;

pub use protocol::{Command, Event, Failure, PauseReason, State, TransitionError};
use std::time::SystemTime;

/// The caller assigns this value and retains it when a download is reopened.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DownloadId(pub u64);

/// Identifies callbacks from a particular execution of one download.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttemptId(u64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Progress {
    received: u64,
    total: Option<u64>,
}

impl Progress {
    pub fn received(self) -> u64 {
        self.received
    }

    /// Unknown and a known empty response are represented distinctly.
    pub fn total(self) -> Option<u64> {
        self.total
    }
}

#[derive(Debug)]
pub struct Download {
    id: DownloadId,
    state: State,
    progress: Progress,
    attempts: u64,
    last_attempt: Option<SystemTime>,
    accept_durable_offset: bool,
}

impl Download {
    pub fn new(id: DownloadId) -> Self {
        Self {
            id,
            state: State::Pending,
            progress: Progress::default(),
            attempts: 0,
            last_attempt: None,
            accept_durable_offset: false,
        }
    }

    pub fn id(&self) -> DownloadId {
        self.id
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn progress(&self) -> Progress {
        self.progress
    }

    pub fn last_attempt(&self) -> Option<SystemTime> {
        self.last_attempt
    }

    pub fn active_attempt(&self) -> Option<AttemptId> {
        (self.state == State::Downloading).then_some(AttemptId(self.attempts))
    }

    /// Begin an explicit checkpoint recovery attempt after storage access
    /// failed. The caller must already know that a durable checkpoint exists,
    /// and the recovery worker must authenticate it before touching any data.
    /// Ordinary Resume and Restart continue rejecting storage failures.
    pub fn resume_after_storage_failure(&mut self, now: SystemTime) -> Result<(), TransitionError> {
        if self.state != State::Failed(Failure::Storage) {
            return Err(TransitionError::InvalidState);
        }
        self.begin_attempt(now)
    }

    pub fn command(&mut self, command: Command, now: SystemTime) -> Result<(), TransitionError> {
        match (command, self.state) {
            (Command::Start, State::Pending)
            | (Command::Resume, State::Paused(_) | State::WaitingToRetry)
            | (
                Command::Resume,
                State::Failed(
                    Failure::SourceUnavailable
                    | Failure::TransientNetwork
                    | Failure::SourceChanged
                    | Failure::InvalidResponse,
                ),
            ) => self.begin_attempt(now),
            (
                Command::Restart,
                State::Paused(_)
                | State::Failed(
                    Failure::SourceUnavailable
                    | Failure::TransientNetwork
                    | Failure::SourceChanged
                    | Failure::InvalidResponse,
                ),
            ) => {
                self.begin_attempt(now)?;
                self.progress = Progress::default();
                self.accept_durable_offset = false;
                Ok(())
            }
            (Command::Cancel, State::Downloading | State::WaitingToRetry | State::Paused(_)) => {
                self.state = State::Paused(PauseReason::Cancelled);
                Ok(())
            }
            (Command::Pause, State::Downloading | State::WaitingToRetry) => {
                self.state = State::Paused(PauseReason::User);
                Ok(())
            }
            (Command::Shutdown, State::Downloading | State::WaitingToRetry) => {
                self.state = State::Paused(PauseReason::Shutdown);
                Ok(())
            }
            (Command::Shutdown, _) => Ok(()),
            _ => Err(TransitionError::InvalidState),
        }
    }

    pub fn event(&mut self, event: Event, now: SystemTime) -> Result<(), TransitionError> {
        match event {
            Event::StartRetry(attempt) if self.state == State::WaitingToRetry => {
                if attempt != AttemptId(self.attempts) {
                    return Err(TransitionError::StaleAttempt);
                }
                self.begin_attempt(now)
            }
            Event::StartRetry(_) => Err(TransitionError::InvalidState),
            Event::DurableOffset {
                attempt,
                received,
                total,
            } => {
                self.ensure_active(attempt)?;
                if !self.accept_durable_offset
                    || received > total
                    || self.progress.total.is_some_and(|prior| prior != total)
                {
                    return Err(TransitionError::InvalidProgress);
                }
                self.accept_durable_offset = false;
                self.progress = Progress {
                    received,
                    total: Some(total),
                };
                Ok(())
            }
            Event::Restarted(attempt) => {
                self.ensure_active(attempt)?;
                if !self.accept_durable_offset {
                    return Err(TransitionError::InvalidProgress);
                }
                self.accept_durable_offset = false;
                self.progress = Progress::default();
                Ok(())
            }
            Event::Progress {
                attempt,
                received,
                total,
            } => {
                self.ensure_active(attempt)?;
                if received < self.progress.received
                    || matches!((self.progress.total, total), (Some(old), Some(new)) if old != new)
                {
                    return Err(TransitionError::InvalidProgress);
                }
                let total = total.or(self.progress.total);
                if total.is_some_and(|size| received > size) {
                    return Err(TransitionError::InvalidProgress);
                }
                self.progress = Progress { received, total };
                self.accept_durable_offset = false;
                Ok(())
            }
            Event::Interrupted(attempt) => {
                self.ensure_active(attempt)?;
                self.state = State::WaitingToRetry;
                Ok(())
            }
            Event::Failed { attempt, reason } => {
                self.ensure_active(attempt)?;
                self.state = State::Failed(reason);
                Ok(())
            }
            Event::Published(attempt) => {
                self.ensure_active(attempt)?;
                if self
                    .progress
                    .total
                    .is_some_and(|total| total != self.progress.received)
                {
                    return Err(TransitionError::IncompleteTransfer);
                }
                self.progress.total = Some(self.progress.received);
                self.state = State::Completed;
                Ok(())
            }
        }
    }

    fn begin_attempt(&mut self, now: SystemTime) -> Result<(), TransitionError> {
        self.attempts = self
            .attempts
            .checked_add(1)
            .ok_or(TransitionError::AttemptsExhausted)?;
        self.accept_durable_offset = self.state != State::Pending;
        self.state = State::Downloading;
        self.last_attempt = Some(now);
        Ok(())
    }

    fn ensure_active(&self, attempt: AttemptId) -> Result<(), TransitionError> {
        if self.active_attempt() == Some(attempt) {
            Ok(())
        } else {
            Err(TransitionError::StaleAttempt)
        }
    }
}
