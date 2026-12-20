use super::AttemptId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseReason {
    User,
    Shutdown,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    TransientNetwork,
    SourceUnavailable,
    SourceChanged,
    InvalidResponse,
    DestinationExists,
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Pending,
    Downloading,
    WaitingToRetry,
    Paused(PauseReason),
    Completed,
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Start,
    Pause,
    Cancel,
    Restart,
    Resume,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    StartRetry(AttemptId),
    /// Establish the verified local offset before the first progress of a resumed attempt.
    DurableOffset {
        attempt: AttemptId,
        received: u64,
        total: u64,
    },
    /// The new full response was accepted and the old partial was discarded.
    Restarted(AttemptId),
    Progress {
        attempt: AttemptId,
        received: u64,
        total: Option<u64>,
    },
    Interrupted(AttemptId),
    Failed {
        attempt: AttemptId,
        reason: Failure,
    },
    /// Only emit after the destination is successfully published.
    Published(AttemptId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransitionError {
    InvalidState,
    StaleAttempt,
    InvalidProgress,
    IncompleteTransfer,
    AttemptsExhausted,
}
