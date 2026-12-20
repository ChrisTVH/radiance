use super::{Download, DownloadId, PauseReason, Progress, State, TransitionError};
use std::time::SystemTime;

impl Download {
    /// Restore progress from durable storage, never from a running worker.
    pub fn restore(
        id: DownloadId,
        received: u64,
        total: u64,
        last_attempt: Option<SystemTime>,
        completed: bool,
    ) -> Result<Self, TransitionError> {
        Self::restore_checkpoint(
            id,
            received,
            total,
            last_attempt,
            completed,
            PauseReason::Shutdown,
        )
    }

    /// Restore a verified checkpoint with its recorded pause reason.
    pub fn restore_checkpoint(
        id: DownloadId,
        received: u64,
        total: u64,
        last_attempt: Option<SystemTime>,
        completed: bool,
        pause: PauseReason,
    ) -> Result<Self, TransitionError> {
        if received > total || (completed && received != total) {
            return Err(TransitionError::InvalidProgress);
        }
        Ok(Self {
            id,
            state: if completed {
                State::Completed
            } else {
                State::Paused(pause)
            },
            progress: Progress {
                received,
                total: Some(total),
            },
            attempts: 0,
            last_attempt,
            accept_durable_offset: false,
        })
    }

    /// Restore a terminal history row that is not tied to a resumable partial.
    pub fn restore_history(
        id: DownloadId,
        received: u64,
        total: Option<u64>,
        last_attempt: Option<SystemTime>,
        state: State,
    ) -> Result<Self, TransitionError> {
        if total.is_some_and(|total| received > total)
            || !matches!(
                state,
                State::Completed | State::Failed(_) | State::Paused(_)
            )
            || (state == State::Completed && total != Some(received))
        {
            return Err(TransitionError::InvalidProgress);
        }
        Ok(Self {
            id,
            state,
            progress: Progress { received, total },
            attempts: 0,
            last_attempt,
            accept_durable_offset: false,
        })
    }
}
