//! Deterministic download scenarios for previews and tests.
use super::{AttemptId, Demo, Diagnostic, Failure, Notice, finish, progress};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
pub(super) fn simulate(
    scenario: Demo,
    attempt: AttemptId,
    tick: Duration,
    stop: &AtomicBool,
    mut notify: impl FnMut(Notice),
) {
    const STEP: u64 = 1024 * 1024;
    const STEPS: u64 = 5;
    let total = (scenario != Demo::UnknownSize).then_some(STEP * STEPS);
    if stop.load(Ordering::Relaxed) {
        notify(Notice::Paused);
        return;
    }
    notify(progress(attempt, 0, total));
    for step in 1..=STEPS {
        std::thread::sleep(tick);
        if stop.load(Ordering::Relaxed) {
            notify(Notice::Paused);
            return;
        }
        notify(progress(attempt, STEP * step, total));
        if scenario == Demo::Fail && step == 2 {
            notify(Notice::Diagnostic(Diagnostic::ConnectionInterrupted));
            finish(attempt, Err(Failure::TransientNetwork), notify);
            return;
        }
    }
    finish(attempt, Ok(STEP * STEPS), notify);
}
