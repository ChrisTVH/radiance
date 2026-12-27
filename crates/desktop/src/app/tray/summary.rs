//! A bounded, privacy-preserving projection of the current transfer state.
use super::super::{App, Diagnostic, Entry, Failure, PauseReason, SiteCredentialStatus, State};
use radiance_desktop::i18n::{Catalog, Language, render};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

const UPDATE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Summary {
    pub(super) text: String,
    last_refresh: Option<Instant>,
    dirty: bool,
    timed: bool,
    completed: u64,
    restarted: u64,
    intervention: bool,
    network_notice: bool,
}

impl Summary {
    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn record(&mut self, kind: super::NotificationKind, focused: bool) {
        use super::NotificationKind::*;
        match kind {
            Completed => self.completed = self.completed.saturating_add(1),
            Restarted => self.restarted = self.restarted.saturating_add(1),
            ActionRequired if !focused => self.intervention = true,
            NetworkFailed if !focused => self.network_notice = true,
            _ => return,
        }
        self.invalidate();
    }

    pub(super) fn acknowledge(&mut self) {
        self.intervention = false;
        self.network_notice = false;
        self.invalidate();
    }

    pub(super) fn deadline(&self, now: Instant) -> Option<Instant> {
        (self.dirty || self.timed)
            .then(|| self.last_refresh.map_or(now, |last| last + UPDATE_INTERVAL))
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.last_refresh.is_none() || self.deadline(now).is_some_and(|at| at <= now)
    }

    pub(super) fn refresh(&mut self, text: String, timed: bool, now: Instant) -> bool {
        self.last_refresh = Some(now);
        self.dirty = false;
        self.timed = timed;
        if self.text == text {
            false
        } else {
            self.text = text;
            true
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Receiving,
    Connecting,
    Verifying,
    Assembling,
    Publishing,
    Retry,
    Stopping,
    Deleting,
    Credentials,
    CheckingCredentials,
    LinkRequired,
    RestartConsent,
    Queue,
    Scheduled,
    ScheduleBlocked,
    Paused,
    Quota,
    Cancelled,
    Network,
    SourceUnavailable,
    SourceChanged,
    InvalidResponse,
    DestinationExists,
    Storage,
    Proxy,
    Completed,
}

impl Phase {
    const ALL: [Self; 25] = [
        Self::Receiving,
        Self::Connecting,
        Self::Verifying,
        Self::Assembling,
        Self::Publishing,
        Self::Retry,
        Self::Stopping,
        Self::Deleting,
        Self::Credentials,
        Self::CheckingCredentials,
        Self::LinkRequired,
        Self::RestartConsent,
        Self::Queue,
        Self::Scheduled,
        Self::ScheduleBlocked,
        Self::Paused,
        Self::Quota,
        Self::Cancelled,
        Self::Network,
        Self::SourceUnavailable,
        Self::SourceChanged,
        Self::InvalidResponse,
        Self::DestinationExists,
        Self::Storage,
        Self::Proxy,
    ];

    fn label(self, c: &Catalog) -> &str {
        match self {
            Self::Receiving => &c.desktop_tray_receiving,
            Self::Connecting => &c.desktop_tray_connecting,
            Self::Verifying => &c.desktop_tray_verifying,
            Self::Assembling => &c.desktop_tray_assembling,
            Self::Publishing => &c.desktop_tray_publishing,
            Self::Retry => &c.desktop_tray_retry,
            Self::Stopping => &c.desktop_tray_stopping,
            Self::Deleting => &c.desktop_tray_deleting,
            Self::Credentials => &c.desktop_tray_credentials,
            Self::CheckingCredentials => &c.desktop_tray_checking_credentials,
            Self::LinkRequired => &c.desktop_tray_link_required,
            Self::RestartConsent => &c.desktop_tray_restart_consent,
            Self::Queue => &c.desktop_tray_queued,
            Self::Scheduled => &c.desktop_tray_scheduled,
            Self::ScheduleBlocked => &c.desktop_tray_schedule_blocked,
            Self::Paused => &c.desktop_tray_paused,
            Self::Quota => &c.desktop_tray_quota,
            Self::Cancelled => &c.desktop_tray_cancelled,
            Self::Network => &c.desktop_tray_network,
            Self::SourceUnavailable => &c.desktop_tray_source_unavailable,
            Self::SourceChanged => &c.desktop_tray_source_changed,
            Self::InvalidResponse => &c.desktop_tray_invalid_response,
            Self::DestinationExists => &c.desktop_tray_destination_exists,
            Self::Storage => &c.desktop_tray_storage,
            Self::Proxy => &c.desktop_tray_proxy,
            Self::Completed => &c.desktop_tray_completed,
        }
    }
}

fn failure_phase(failure: Failure, diagnostic: Option<Diagnostic>) -> Phase {
    match diagnostic {
        Some(Diagnostic::QuotaReached) => return Phase::Quota,
        Some(
            Diagnostic::MissingProxyCredentials
            | Diagnostic::ProxyConfiguration
            | Diagnostic::HttpStatus(407),
        ) => return Phase::Proxy,
        _ => {}
    }
    match failure {
        Failure::TransientNetwork => Phase::Network,
        Failure::SourceUnavailable => Phase::SourceUnavailable,
        Failure::SourceChanged => Phase::SourceChanged,
        Failure::InvalidResponse => Phase::InvalidResponse,
        Failure::DestinationExists => Phase::DestinationExists,
        Failure::Storage => Phase::Storage,
    }
}

fn phase(app: &App, entry: &Entry) -> Phase {
    let id = entry.transfer.id();
    let state = entry.transfer.state();
    if app
        .delete_prompt
        .as_ref()
        .is_some_and(|p| p.id == id && p.busy)
    {
        return Phase::Deleting;
    }
    if app.requested_stop.contains_key(&id) {
        return Phase::Stopping;
    }
    if let Some(credentials) = app.site_credential_status(id) {
        return match credentials {
            SiteCredentialStatus::Required => Phase::Credentials,
            SiteCredentialStatus::Checking => Phase::CheckingCredentials,
        };
    }
    if let Some(prompt) = app.replacement.as_ref().filter(|p| p.id == id) {
        return if prompt.restart_reason.is_some() {
            Phase::RestartConsent
        } else if prompt.connection_problem {
            Phase::Network
        } else {
            Phase::LinkRequired
        };
    }
    #[cfg(all(feature = "browser", target_os = "linux"))]
    if app.replacement_waiting.as_ref().is_some_and(|p| p.id == id) {
        return Phase::LinkRequired;
    }
    match state {
        State::Pending => Phase::Queue,
        State::Downloading => {
            if entry.telemetry.assembling {
                if entry.single_attempt {
                    Phase::Publishing
                } else {
                    Phase::Assembling
                }
            } else if app.replacement_attempt.contains_key(&id)
                || entry.telemetry.verification.is_some()
            {
                Phase::Verifying
            } else if entry.telemetry.connections != 0
                || (entry.single_attempt && entry.transfer.progress().total().is_some())
            {
                Phase::Receiving
            } else {
                Phase::Connecting
            }
        }
        State::WaitingToRetry => Phase::Retry,
        State::Paused(PauseReason::Cancelled) => Phase::Cancelled,
        State::Paused(_) if entry.telemetry.diagnostic == Some(Diagnostic::QuotaReached) => {
            Phase::Quota
        }
        State::Paused(_) => Phase::Paused,
        State::Failed(failure) => failure_phase(failure, entry.telemetry.diagnostic),
        State::Completed => Phase::Completed,
    }
}

#[derive(Default)]
struct TransferTotals {
    received: u128,
    total: u128,
    speed: u128,
    eta: Duration,
    unknown_size: bool,
    unknown_speed: bool,
    unknown_eta: bool,
}

impl TransferTotals {
    fn add(&mut self, entry: &Entry, now: Instant) {
        let progress = entry.transfer.progress();
        let received = entry.telemetry.display_received(progress.received(), true);
        self.received += u128::from(received);
        match progress.total() {
            Some(total) if received <= total => self.total += u128::from(total),
            _ => self.unknown_size = true,
        }
        let (speed, eta) = entry.telemetry.estimates(now, received, progress.total());
        if let Some(speed) = speed {
            self.speed += u128::from(speed);
        } else {
            self.unknown_speed = true;
        }
        if let Some(eta) = eta {
            // Simultaneous transfers finish when the slowest one finishes.
            self.eta = self.eta.max(eta);
        } else {
            self.unknown_eta = true;
        }
    }

    fn detail(&self, language: &Language, units: radiance_desktop::i18n::ByteUnits) -> String {
        if !self.unknown_size && self.total > 0 {
            format!(
                "{} %",
                language.format_number((self.received * 100 / self.total).min(100) as u64)
            )
        } else {
            render(
                &language.catalog().desktop_tray_received,
                &[(
                    "bytes",
                    &language
                        .format_byte_size(u64::try_from(self.received).unwrap_or(u64::MAX), units),
                )],
            )
        }
    }

    fn rate(
        &self,
        language: &Language,
        units: radiance_desktop::i18n::ByteUnits,
    ) -> Option<String> {
        if self.unknown_speed || self.speed == 0 {
            return None;
        }
        let rate = language.format_byte_rate(u64::try_from(self.speed).unwrap_or(u64::MAX), units);
        let mut result = render(&language.catalog().desktop_tray_speed, &[("rate", &rate)]);
        if !self.unknown_eta && !self.eta.is_zero() {
            result.push_str(" · ");
            result.push_str(&render(
                &language.catalog().desktop_tray_remaining,
                &[("time", &language.format_history_duration(self.eta))],
            ));
        }
        Some(result)
    }
}

fn count_line(language: &Language, label: &str, count: u64) -> String {
    render(
        &language.catalog().desktop_tray_count,
        &[("label", label), ("count", &language.format_number(count))],
    )
}

/// No filenames, URLs, destinations, or secret inputs cross the tray boundary.
pub(super) fn describe(app: &App, summary: &Summary, now: Instant, wall: u64) -> (String, bool) {
    let language = &app.language;
    let c = language.catalog();
    if app.shutdown_requested {
        return (c.desktop_tray_shutdown.to_string(), false);
    }
    let mut counts = [0u64; Phase::ALL.len() + 1];
    let mut totals = TransferTotals::default();
    let mut verified = (0u128, 0u128);
    let mut unknown_verification = false;
    let mut retry = None::<Duration>;
    for entry in &app.entries {
        let phase = phase(app, entry);
        if phase == Phase::Completed {
            continue;
        }
        counts[phase as usize] += 1;
        match phase {
            Phase::Receiving => totals.add(entry, now),
            Phase::Verifying => match entry.telemetry.verification {
                Some((matched, total)) if matched <= total && total > 0 => {
                    verified.0 += u128::from(matched);
                    verified.1 += u128::from(total);
                }
                _ => unknown_verification = true,
            },
            Phase::Retry => {
                if let Some(at) = app.retry_at.get(&entry.transfer.id()) {
                    let remaining = at.saturating_duration_since(now);
                    retry = Some(retry.map_or(remaining, |old| old.min(remaining)));
                }
            }
            _ => {}
        }
    }
    // A scheduled occurrence already represented by a live history row
    // is not another queued transfer. Unadmitted jobs remain visible.
    let mut next = None::<u64>;
    for job in &app.schedule_queue {
        if job.launched {
            if !app
                .entries
                .iter()
                .any(|entry| entry.transfer.id().0 == job.id)
            {
                counts[Phase::ScheduleBlocked as usize] += 1;
            }
        } else if app.schedule_write_error {
            counts[Phase::ScheduleBlocked as usize] += 1;
        } else if job.when <= wall {
            counts[Phase::Queue as usize] += 1;
        } else {
            counts[Phase::Scheduled as usize] += 1;
            next = Some(next.map_or(job.when, |old| old.min(job.when)));
        }
    }
    if let Some((failure, diagnostic)) = app.draft.as_ref().and_then(|draft| draft.initial_issue) {
        counts[failure_phase(failure, diagnostic) as usize] += 1;
    }
    let mut lines = Vec::with_capacity(Phase::ALL.len() + 4);
    for phase in Phase::ALL {
        let count = counts[phase as usize];
        if count == 0 {
            continue;
        }
        let mut line = count_line(language, phase.label(c), count);
        let details = match phase {
            Phase::Receiving => Some(totals.detail(language, app.preferences.units)),
            Phase::Verifying if !unknown_verification && verified.1 > 0 => Some(format!(
                "{} %",
                language.format_number((verified.0 * 100 / verified.1) as u64)
            )),
            Phase::Retry => retry.map(|time| {
                render(
                    &c.desktop_tray_next_retry,
                    &[("time", &language.format_history_duration(time))],
                )
            }),
            Phase::Scheduled => next.map(|time| {
                render(
                    &c.desktop_tray_next_scheduled,
                    &[(
                        "time",
                        &language.format_history_duration(Duration::from_secs(time - wall)),
                    )],
                )
            }),
            _ => None,
        };
        if let Some(details) = details {
            line.push_str(" · ");
            line.push_str(&details);
        }
        lines.push(line);
        if phase == Phase::Receiving
            && let Some(rate) = totals.rate(language, app.preferences.units)
        {
            lines.push(rate);
        }
    }
    if summary.completed != 0 {
        lines.push(count_line(
            language,
            Phase::Completed.label(c),
            summary.completed,
        ));
    }
    if summary.restarted != 0 {
        lines.push(count_line(
            language,
            &c.desktop_tray_restarted,
            summary.restarted,
        ));
    }
    if summary.intervention
        && counts[Phase::LinkRequired as usize] == 0
        && counts[Phase::Credentials as usize] == 0
        && counts[Phase::RestartConsent as usize] == 0
    {
        lines.push(c.desktop_tray_intervention.to_string());
    }
    if summary.network_notice && counts[Phase::Network as usize] == 0 {
        lines.push(c.desktop_tray_network_notice.to_string());
    }
    if let Some(diagnostic) = app.connection_notice() {
        match diagnostic {
            Diagnostic::QuotaReached => lines.push(c.connection_quota_reached.to_string()),
            Diagnostic::QuotaWarning => lines.push(c.connection_quota_near.to_string()),
            _ => {}
        }
    }
    if lines.is_empty() {
        lines.push(c.desktop_tray_idle.to_string());
    }
    // Only retry countdowns and speed expiry require an independent clock.
    // The existing scheduler drives scheduled-job countdowns.
    let timed = retry.is_some_and(|time| !time.is_zero())
        || (counts[Phase::Receiving as usize] != 0 && !totals.unknown_speed && totals.speed > 0);
    (lines.join("\n"), timed)
}
