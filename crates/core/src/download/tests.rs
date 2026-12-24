use super::*;
use std::time::{Duration, UNIX_EPOCH};

fn started() -> (Download, AttemptId) {
    let mut download = Download::new(DownloadId(42));
    download.command(Command::Start, UNIX_EPOCH).unwrap();
    let attempt = download.active_attempt().unwrap();
    (download, attempt)
}

#[test]
fn manual_pause_blocks_retry_and_old_worker_events() {
    let (mut download, old) = started();
    download
        .event(
            Event::Progress {
                attempt: old,
                received: 8,
                total: Some(20),
            },
            UNIX_EPOCH,
        )
        .unwrap();
    download.command(Command::Pause, UNIX_EPOCH).unwrap();
    assert_eq!(download.state(), State::Paused(PauseReason::User));
    assert_eq!(
        download.event(Event::StartRetry(old), UNIX_EPOCH),
        Err(TransitionError::InvalidState)
    );
    let resumed_at = UNIX_EPOCH + Duration::from_secs(1);
    download.command(Command::Resume, resumed_at).unwrap();
    assert_eq!(download.progress().received(), 8);
    assert_eq!(download.last_attempt(), Some(resumed_at));
    assert_eq!(
        download.event(Event::Published(old), resumed_at),
        Err(TransitionError::StaleAttempt)
    );
}

#[test]
fn interrupted_transfer_can_retry_but_shutdown_is_a_distinct_pause() {
    let (mut download, old) = started();
    download.event(Event::Interrupted(old), UNIX_EPOCH).unwrap();
    assert_eq!(download.state(), State::WaitingToRetry);
    download.event(Event::StartRetry(old), UNIX_EPOCH).unwrap();
    assert_ne!(download.active_attempt(), Some(old));
    download.command(Command::Shutdown, UNIX_EPOCH).unwrap();
    assert_eq!(download.state(), State::Paused(PauseReason::Shutdown));
    assert_eq!(
        download.event(Event::StartRetry(old), UNIX_EPOCH),
        Err(TransitionError::InvalidState)
    );
}

#[test]
fn delayed_retry_does_not_restart_a_different_interruption() {
    let (mut download, first) = started();
    download
        .event(Event::Interrupted(first), UNIX_EPOCH)
        .unwrap();
    download
        .event(Event::StartRetry(first), UNIX_EPOCH)
        .unwrap();
    let second = download.active_attempt().unwrap();
    download
        .event(Event::Interrupted(second), UNIX_EPOCH)
        .unwrap();
    assert_eq!(
        download.event(Event::StartRetry(first), UNIX_EPOCH),
        Err(TransitionError::StaleAttempt)
    );
    assert_eq!(download.state(), State::WaitingToRetry);
    download
        .event(Event::StartRetry(second), UNIX_EPOCH)
        .unwrap();
}

#[test]
fn a_failed_transfer_preserves_progress_until_a_verified_resume_or_restart() {
    let state = State::Failed(Failure::SourceUnavailable);
    for restart in [false, true] {
        let mut download =
            Download::restore_history(DownloadId(42), 8, Some(20), None, state).unwrap();
        download.command(Command::Resume, UNIX_EPOCH).unwrap();
        let attempt = download.active_attempt().unwrap();
        assert_eq!(download.progress().received(), 8);
        if restart {
            download
                .event(Event::Restarted(attempt), UNIX_EPOCH)
                .unwrap();
            assert_eq!(download.progress(), Progress::default());
            download
                .event(
                    Event::Progress {
                        attempt,
                        received: 2,
                        total: Some(30),
                    },
                    UNIX_EPOCH,
                )
                .unwrap();
        } else {
            download
                .event(
                    Event::DurableOffset {
                        attempt,
                        received: 6,
                        total: 20,
                    },
                    UNIX_EPOCH,
                )
                .unwrap();
            assert_eq!(download.progress().received(), 6);
        }
        assert_eq!(
            download.event(Event::Restarted(attempt), UNIX_EPOCH),
            Err(TransitionError::InvalidProgress)
        );
    }
}

#[test]
fn resumed_progress_accepts_one_verified_offset_before_live_progress() {
    let (mut download, first) = started();
    download
        .event(
            Event::Progress {
                attempt: first,
                received: 10,
                total: Some(10),
            },
            UNIX_EPOCH,
        )
        .unwrap();
    download
        .event(Event::Interrupted(first), UNIX_EPOCH)
        .unwrap();
    download
        .event(Event::StartRetry(first), UNIX_EPOCH)
        .unwrap();
    let second = download.active_attempt().unwrap();
    let durable = |attempt, received, total| Event::DurableOffset {
        attempt,
        received,
        total,
    };
    assert_eq!(
        download.event(durable(first, 9, 10), UNIX_EPOCH),
        Err(TransitionError::StaleAttempt)
    );
    assert_eq!(
        download.event(durable(second, 9, 11), UNIX_EPOCH),
        Err(TransitionError::InvalidProgress)
    );
    download.event(durable(second, 9, 10), UNIX_EPOCH).unwrap();
    assert_eq!(download.progress().received(), 9);
    assert_eq!(
        download.event(durable(second, 8, 10), UNIX_EPOCH),
        Err(TransitionError::InvalidProgress)
    );
    download
        .event(
            Event::Progress {
                attempt: second,
                received: 10,
                total: Some(10),
            },
            UNIX_EPOCH,
        )
        .unwrap();
    download
        .event(Event::Published(second), UNIX_EPOCH)
        .unwrap();
}

#[test]
fn unknown_size_is_not_an_empty_file() {
    let (mut download, attempt) = started();
    assert_eq!(download.progress().total(), None);
    download
        .event(
            Event::Progress {
                attempt,
                received: 0,
                total: Some(0),
            },
            UNIX_EPOCH,
        )
        .unwrap();
    assert_eq!(download.progress().total(), Some(0));
    download
        .event(Event::Published(attempt), UNIX_EPOCH)
        .unwrap();
    assert_eq!(download.state(), State::Completed);
}

#[test]
fn rejects_conflicting_sizes_and_incomplete_publication() {
    let (mut download, attempt) = started();
    let update = |received, total| Event::Progress {
        attempt,
        received,
        total,
    };
    download.event(update(1, Some(2)), UNIX_EPOCH).unwrap();
    for update in [update(0, Some(2)), update(2, Some(3)), update(3, None)] {
        assert_eq!(
            download.event(update, UNIX_EPOCH),
            Err(TransitionError::InvalidProgress)
        );
    }
    assert_eq!(
        download.event(Event::Published(attempt), UNIX_EPOCH),
        Err(TransitionError::IncompleteTransfer)
    );
    assert_eq!(download.progress().received(), 1);
    download.event(update(2, None), UNIX_EPOCH).unwrap();
    download
        .event(Event::Published(attempt), UNIX_EPOCH)
        .unwrap();
    assert_eq!(download.state(), State::Completed);
}

#[test]
fn permanent_failure_does_not_enable_retry() {
    let (mut download, attempt) = started();
    download
        .event(
            Event::Failed {
                attempt,
                reason: Failure::SourceChanged,
            },
            UNIX_EPOCH,
        )
        .unwrap();
    assert_eq!(download.state(), State::Failed(Failure::SourceChanged));
    assert_eq!(
        download.event(Event::StartRetry(attempt), UNIX_EPOCH),
        Err(TransitionError::InvalidState)
    );
}

#[test]
fn recovery_can_explicitly_retry_storage_failure_without_enabling_ordinary_resume() {
    let now = std::time::SystemTime::now();
    let mut transfer = Download::restore_history(
        DownloadId(99),
        7,
        None,
        None,
        State::Failed(Failure::Storage),
    )
    .unwrap();
    assert!(transfer.command(Command::Resume, now).is_err());
    assert!(transfer.command(Command::Restart, now).is_err());
    transfer.resume_after_storage_failure(now).unwrap();
    let attempt = transfer.active_attempt().unwrap();
    assert!(transfer.resume_after_storage_failure(now).is_err());
    transfer
        .event(
            Event::DurableOffset {
                attempt,
                received: 3,
                total: 10,
            },
            now,
        )
        .unwrap();
    assert_eq!(transfer.progress().received(), 3);
}
