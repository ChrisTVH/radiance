use crate::{
    app::{App, Entry},
    runtime::Diagnostic,
    ui::dialogs::progress::{Mode, Snapshot},
};
use radiance_core::download::{Failure, State};
use radiance_desktop::i18n::{Catalog, Language};

pub(in crate::ui) fn status_label(state: State, catalog: &'static Catalog) -> &'static str {
    match state {
        State::Downloading => catalog.downloading,
        State::Completed => catalog.completed,
        State::Failed(Failure::DestinationExists) => catalog.exists,
        State::Failed(Failure::SourceUnavailable) => catalog.source_unavailable,
        State::Failed(Failure::SourceChanged) => catalog.source_changed,
        State::Failed(Failure::InvalidResponse) => catalog.invalid_response,
        State::Failed(Failure::TransientNetwork) => catalog.network_interrupted,
        State::Failed(_) => catalog.failed,
        State::Pending => catalog.pending,
        State::Paused(radiance_core::download::PauseReason::Cancelled) => {
            catalog.cancelled_download
        }
        State::Paused(_) => catalog.paused,
        State::WaitingToRetry => catalog.waiting_to_retry,
    }
}

fn diagnostic_text(diagnostic: Diagnostic, language: Language) -> String {
    let label = |en, es| {
        if language == Language::Spanish {
            es
        } else {
            en
        }
    };
    match diagnostic {
        Diagnostic::HttpStatus(407) => label("The proxy requires authentication", "El proxy requiere autenticación").into(),
        Diagnostic::HttpStatus(code) => format!("HTTP {code}"),
        Diagnostic::Timeout => label(
            "The request timed out",
            "La solicitud agotó el tiempo de espera",
        )
        .into(),
        Diagnostic::ConnectionInterrupted => {
            label("Connection interrupted", "Conexión interrumpida").into()
        }
        Diagnostic::RequestFailed => label(
            "The request could not be completed",
            "No se pudo completar la solicitud",
        )
        .into(),
        Diagnostic::MissingProxyCredentials => label(
            "Enter the proxy credentials for this session in Settings → Connection.",
            "Introduce las credenciales del proxy para esta sesión en Ajustes → Conexión.",
        )
        .into(),
        Diagnostic::ProxyConfiguration => label(
            "The proxy settings are unavailable or unsupported. Check Settings → Connection.",
            "La configuración del proxy no está disponible o no es compatible. Revisa Ajustes → Conexión.",
        )
        .into(),
        Diagnostic::SourceChanged => label(
            "The source returned different content",
            "La fuente devolvió contenido diferente",
        )
        .into(),
        Diagnostic::InvalidResponse => label(
            "The server response was invalid",
            "La respuesta del servidor no era válida",
        )
        .into(),
        value @ (Diagnostic::QuotaWarning | Diagnostic::QuotaReached) => {
            quota_label(value, language).unwrap_or_default().into()
        }
        Diagnostic::Storage => label(
            "Could not write the download",
            "No se pudo escribir la descarga",
        )
        .into(),
    }
}

pub(in crate::ui) fn quota_label(value: Diagnostic, language: Language) -> Option<&'static str> {
    let catalog = language.catalog();
    match value {
        Diagnostic::QuotaWarning => Some(catalog.connection_quota_near),
        Diagnostic::QuotaReached => Some(catalog.connection_quota_reached),
        _ => None,
    }
}

pub(in crate::ui) fn progress_snapshot<'a>(app: &'a App, entry: &'a Entry) -> Snapshot<'a> {
    let state = entry.transfer.state();
    let id = entry.transfer.id();
    let progress = entry.transfer.progress();
    let received = if matches!(state, State::Paused(_)) && app.has_checkpoint(id) {
        // A paused, resumable transfer shows its verified on-disk prefix.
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
    let status = if app.cancel_in_progress(id) {
        if app.language == Language::Spanish {
            "Deteniendo para eliminar…"
        } else {
            "Stopping to delete…"
        }
    } else if let Some(credentials) = credentials {
        credentials.label(app.language)
    } else if checking {
        if app.language == Language::Spanish {
            "Comprobando la fuente…"
        } else {
            "Checking the source…"
        }
    } else if state == State::Downloading && entry.telemetry.connections == 0 {
        if app.language == Language::Spanish {
            "Conectando…"
        } else {
            "Connecting…"
        }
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
    let quota_notice = transfer_diagnostic.and_then(|value| quota_label(value, app.language));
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
        } else if let Some(quota) = quota_notice {
            Some(quota.into())
        } else if let Some(feedback) = transfer_feedback(app, entry, checking) {
            Some(feedback)
        } else {
            let diagnostic = transfer_diagnostic
                .map(|value| diagnostic_text(value, app.language))
                .or_else(|| {
                    (matches!(state, State::Paused(_) | State::Failed(_))
                        && entry.retained.is_some()
                        && entry.telemetry.retained_without_validator
                        && !app.has_checkpoint(id))
                    .then(|| {
                        if app.language == Language::Spanish {
                            "No hay un ETag fuerte utilizable para reanudar este enlace.".into()
                        } else {
                            "No usable strong ETag is available to resume this link.".into()
                        }
                    })
                });
            if entry.telemetry.restarted {
                let label = if app.language == Language::Spanish {
                    "Reiniciada desde cero"
                } else {
                    "Restarted from zero"
                };
                Some(diagnostic.map_or_else(|| label.into(), |value| format!("{label} · {value}")))
            } else {
                diagnostic
            }
        },
        diagnostic_is_warning: quota_notice.is_some(),
        show_details: app.show_progress_details,
        connections,
        lanes: (app.show_progress_details && connections > 1)
            .then(|| entry.telemetry.display_lanes()),
        mode,
        can_pause: app.can_pause(),
        can_resume: app.can_resume(),
        can_change_link: app.can_offer_replacement(),
        can_cancel: app.can_delete(),
        show_redownload: app.is_missing_completed(entry),
        can_redownload: app.can_redownload_completed(entry),
    }
}

fn transfer_feedback(app: &App, entry: &Entry, checking: bool) -> Option<String> {
    use crate::app::MAX_AUTO_RETRIES;

    let spanish = app.language == Language::Spanish;
    if entry.transfer.state() == State::WaitingToRetry {
        let (attempt, seconds) = app.retry_feedback(entry.transfer.id())?;
        return Some(if spanish {
            format!("Reintento {attempt} de {MAX_AUTO_RETRIES} en {seconds} s.")
        } else {
            format!("Retry {attempt} of {MAX_AUTO_RETRIES} in {seconds} s.")
        });
    }
    if entry.transfer.state() != State::Downloading
        || app.cancel_in_progress(entry.transfer.id())
        || (!checking && entry.telemetry.connections > 0)
    {
        return None;
    }
    let elapsed = entry.telemetry.started?.elapsed().as_secs();
    if let Some((matched, total)) = entry.telemetry.verification.filter(|(_, total)| *total > 0) {
        let percent = (u128::from(matched.min(total)) * 100) / u128::from(total);
        return Some(if spanish {
            format!("Datos guardados verificados: {percent} % · {elapsed} s")
        } else {
            format!("Saved data verified: {percent}% · {elapsed} s")
        });
    }
    Some(if spanish {
        format!("Esperando respuesta del servidor · {elapsed} s")
    } else {
        format!("Waiting for the server · {elapsed} s")
    })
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
    {
        return (None, None);
    }
    let progress = entry.transfer.progress();
    let received = entry.telemetry.display_received(progress.received(), true);
    entry.telemetry.estimates(now, received, progress.total())
}
