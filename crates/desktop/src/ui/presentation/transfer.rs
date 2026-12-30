use crate::{
    app::{App, Entry},
    runtime::Diagnostic,
    ui::dialogs::progress::{Mode, Snapshot},
};
use radiance_core::download::{Failure, State};
use radiance_desktop::i18n::{Catalog, Language};

pub(in crate::ui) fn status_label(state: State, catalog: &Catalog) -> &str {
    match state {
        State::Downloading => catalog.downloading.as_ref(),
        State::Completed => catalog.completed.as_ref(),
        State::Failed(Failure::DestinationExists) => catalog.exists.as_ref(),
        State::Failed(Failure::SourceUnavailable) => catalog.source_unavailable.as_ref(),
        State::Failed(Failure::SourceChanged) => catalog.source_changed.as_ref(),
        State::Failed(Failure::InvalidResponse) => catalog.invalid_response.as_ref(),
        State::Failed(Failure::TransientNetwork) => catalog.network_interrupted.as_ref(),
        State::Failed(_) => catalog.failed.as_ref(),
        State::Pending => catalog.pending.as_ref(),
        State::Paused(radiance_core::download::PauseReason::Cancelled) => {
            catalog.cancelled_download.as_ref()
        }
        State::Paused(_) => catalog.paused.as_ref(),
        State::WaitingToRetry => catalog.waiting_to_retry.as_ref(),
    }
}

fn diagnostic_text(diagnostic: Diagnostic, language: &Language) -> String {
    let catalog = language.catalog();
    match diagnostic {
        Diagnostic::HttpStatus(407) => catalog.ui_transfer_proxy_authentication.to_string(),
        Diagnostic::HttpStatus(code) => radiance_desktop::i18n::render(
            catalog.ui_transfer_http_status.as_ref(),
            &[("code", code.to_string().as_str())],
        ),
        Diagnostic::Timeout => catalog.ui_transfer_timeout.to_string(),
        Diagnostic::ConnectionInterrupted => catalog.ui_transfer_connection_interrupted.to_string(),
        Diagnostic::RequestFailed => catalog.ui_transfer_request_failed.to_string(),
        Diagnostic::MissingProxyCredentials => {
            catalog.ui_transfer_missing_proxy_credentials.to_string()
        }
        Diagnostic::ProxyConfiguration => catalog.ui_transfer_proxy_configuration.to_string(),
        Diagnostic::SourceChanged => catalog.ui_transfer_source_changed.to_string(),
        Diagnostic::InvalidResponse => catalog.ui_transfer_invalid_response.to_string(),
        value @ (Diagnostic::QuotaWarning | Diagnostic::QuotaReached) => {
            quota_label(value, language).unwrap_or_default().into()
        }
        Diagnostic::Storage => catalog.ui_transfer_storage_failed.to_string(),
        Diagnostic::LocalState => catalog.dialog_add_local_state_error.to_string(),
        Diagnostic::BrowserStorage(issue) => issue.label(catalog).to_owned(),
    }
}

pub(in crate::ui) fn quota_label(value: Diagnostic, language: &Language) -> Option<&str> {
    let catalog = language.catalog();
    match value {
        Diagnostic::QuotaWarning => Some(catalog.connection_quota_near.as_ref()),
        Diagnostic::QuotaReached => Some(catalog.connection_quota_reached.as_ref()),
        _ => None,
    }
}

pub(in crate::ui) fn progress_snapshot<'a>(app: &'a App, entry: &'a Entry) -> Snapshot<'a> {
    let state = entry.transfer.state();
    let id = entry.transfer.id();
    let progress = entry.transfer.progress();
    let received = if matches!(state, State::Paused(_)) && app.has_checkpoint(id) {
        // A paused, resumable transfer shows its verified on-disk byte count.
        entry.telemetry.checkpoint.unwrap_or(progress.received())
    } else {
        entry
            .telemetry
            .display_received(progress.received(), state == State::Downloading)
    };
    let checking = app.verifying_replacement(id);
    let credentials = app.site_credential_status(id);
    let mode = match state {
        _ if credentials == Some(crate::app::SiteCredentialStatus::Checking) => Mode::Waiting,
        _ if credentials.is_some() => Mode::Stopped,
        State::Downloading if entry.telemetry.assembling => Mode::Waiting,
        State::Downloading if !checking && entry.telemetry.connections > 0 => Mode::Receiving,
        State::Downloading | State::WaitingToRetry | State::Pending => Mode::Waiting,
        State::Completed => Mode::Completed,
        _ => Mode::Stopped,
    };
    let (speed, remaining) = if credentials.is_some() {
        (None, None)
    } else {
        transfer_estimates(app, entry, std::time::Instant::now())
    };
    let catalog = app.language.catalog();
    let status = if app.cancel_in_progress(id) {
        catalog.ui_transfer_stopping_to_delete.as_ref()
    } else if let Some(credentials) = credentials {
        credentials.label(&app.language)
    } else if state == State::Downloading && entry.telemetry.assembling {
        if entry.single_attempt {
            catalog.ui_transfer_publishing.as_ref()
        } else {
            catalog.ui_transfer_assembling.as_ref()
        }
    } else if checking {
        catalog.ui_transfer_checking_source.as_ref()
    } else if state == State::Downloading && entry.telemetry.connections == 0 {
        catalog.ui_transfer_connecting.as_ref()
    } else {
        status_label(state, app.language.catalog())
    };
    let connections = if credentials.is_some() {
        0
    } else {
        entry.telemetry.display_connections()
    };
    let transfer_diagnostic = entry.telemetry.diagnostic.filter(|diagnostic| {
        *diagnostic != Diagnostic::QuotaWarning || app.quota_warning_applies()
    });
    let quota_notice = transfer_diagnostic.and_then(|value| quota_label(value, &app.language));
    Snapshot {
        name: &entry.name,
        status,
        received,
        total: progress.total(),
        checkpoint: entry.telemetry.checkpoint,
        units: app.preferences.units,
        speed,
        remaining,
        diagnostic: if let Some(warning) = app.completed_file_warning(entry) {
            Some(warning.into())
        } else if entry.single_attempt && mode == Mode::Stopped {
            let hint = if entry.path.is_none() {
                catalog.ui_transfer_single_attempt_uncertain.as_ref()
            } else {
                catalog.ui_transfer_single_attempt_ended.as_ref()
            };
            Some(transfer_diagnostic.map_or_else(
                || hint.to_owned(),
                |reason| format!("{}\n{hint}", diagnostic_text(reason, &app.language)),
            ))
        } else if let Some(quota) = quota_notice {
            Some(quota.into())
        } else if let Some(feedback) = transfer_feedback(app, entry, checking) {
            Some(feedback)
        } else {
            let diagnostic = transfer_diagnostic
                .map(|value| diagnostic_text(value, &app.language))
                .or_else(|| {
                    (matches!(state, State::Paused(_) | State::Failed(_))
                        && entry.retained.is_some()
                        && entry.telemetry.retained_without_validator
                        && !app.has_checkpoint(id))
                    .then(|| catalog.ui_transfer_missing_strong_etag.to_string())
                });
            if entry.telemetry.restarted {
                let label = catalog.ui_transfer_restarted.as_ref();
                Some(diagnostic.map_or_else(
                    || label.into(),
                    |value| {
                        radiance_desktop::i18n::render(
                            catalog.ui_transfer_diagnostic_detail.as_ref(),
                            &[("label", label), ("value", value.as_str())],
                        )
                    },
                ))
            } else {
                diagnostic
            }
        },
        diagnostic_is_warning: quota_notice.is_some(),
        show_details: app.show_progress_details,
        segmented: entry.telemetry.segmented,
        connections,
        lanes: (app.show_progress_details && connections > 1)
            .then(|| entry.telemetry.display_lanes()),
        mode,
        can_pause: app.can_pause(),
        cancel_only: entry.single_attempt,
        can_resume: app.can_resume(),
        can_change_link: app.can_offer_replacement(),
        can_cancel: app.can_delete(),
        show_redownload: app.is_missing_completed(entry),
        can_redownload: app.can_redownload_completed(entry),
        show_location: state == State::Completed && entry.path.is_some(),
        can_location: app.can_open_download_location(entry),
        location_feedback: app.location_feedback(),
    }
}

fn transfer_feedback(app: &App, entry: &Entry, checking: bool) -> Option<String> {
    use crate::app::MAX_AUTO_RETRIES;

    let catalog = app.language.catalog();
    if entry.transfer.state() == State::WaitingToRetry {
        let (attempt, seconds) = app.retry_feedback(entry.transfer.id())?;
        return Some(radiance_desktop::i18n::render(
            catalog.ui_transfer_retry_feedback.as_ref(),
            &[
                ("attempt", attempt.to_string().as_str()),
                ("max_retries", MAX_AUTO_RETRIES.to_string().as_str()),
                ("seconds", seconds.to_string().as_str()),
            ],
        ));
    }
    if entry.transfer.state() != State::Downloading
        || app.cancel_in_progress(entry.transfer.id())
        || entry.telemetry.assembling
        || (!checking && entry.telemetry.connections > 0)
    {
        return None;
    }
    let elapsed = entry.telemetry.started?.elapsed().as_secs();
    if let Some((matched, total)) = entry.telemetry.verification.filter(|(_, total)| *total > 0) {
        let percent = (u128::from(matched.min(total)) * 100) / u128::from(total);
        return Some(radiance_desktop::i18n::render(
            catalog.ui_transfer_verification_feedback.as_ref(),
            &[
                ("percent", percent.to_string().as_str()),
                ("elapsed", elapsed.to_string().as_str()),
            ],
        ));
    }
    Some(radiance_desktop::i18n::render(
        catalog.ui_transfer_waiting_for_server.as_ref(),
        &[("elapsed", elapsed.to_string().as_str())],
    ))
}

pub(in crate::ui) fn transfer_estimates(
    app: &App,
    entry: &Entry,
    now: std::time::Instant,
) -> (Option<u64>, Option<std::time::Duration>) {
    let id = entry.transfer.id();
    if entry.transfer.state() != State::Downloading
        || app.cancel_in_progress(id)
        || app.verifying_replacement(id)
        || entry.telemetry.assembling
    {
        return (None, None);
    }
    let progress = entry.transfer.progress();
    let received = entry.telemetry.display_received(progress.received(), true);
    entry.telemetry.estimates(now, received, progress.total())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_use_requested_catalog_and_preserve_http_status() {
        assert_eq!(
            diagnostic_text(Diagnostic::Timeout, &Language::English),
            "The request timed out",
        );
        assert_eq!(
            diagnostic_text(Diagnostic::Timeout, &Language::Spanish),
            "La solicitud agotó el tiempo de espera",
        );
        for language in [Language::English, Language::Spanish] {
            assert_eq!(
                diagnostic_text(Diagnostic::HttpStatus(404), &language),
                "HTTP 404",
            );
        }
    }
}
