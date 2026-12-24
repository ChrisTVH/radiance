use crate::{
    app::{App, Entry},
    profile::{formats::Category, scheduled::Scheduled},
    ui::{
        dialogs,
        presentation::transfer::{status_label, transfer_estimates},
    },
};
use radiance_core::download::{DownloadId, Failure, State};
use radiance_desktop::i18n::{ByteUnits, Language};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub(super) fn scheduled_labels(app: &App, job: &Scheduled) -> RowLabels {
    let language = &app.language;
    let catalog = language.catalog();
    let status = if let Some(credentials) = app.site_credential_status(DownloadId(job.id)) {
        credentials.label(language)
    } else {
        match (
            app.schedule_running.contains(&DownloadId(job.id)),
            job.launched,
        ) {
            (true, _) => catalog.ui_views_schedule_starting.as_ref(),
            (false, true) => catalog.ui_views_schedule_attention.as_ref(),
            (false, false) if job.when == 0 => catalog.ui_views_schedule_queued.as_ref(),
            (false, false) => catalog.ui_views_schedule_scheduled.as_ref(),
        }
    };
    let category = language.catalog().categories[app.scheduled_category(job).index() + 1].as_ref();
    let description = if job.description.is_empty() {
        "—"
    } else {
        &job.description
    };
    [
        Arc::from(app.scheduled_name(job)),
        Arc::from(category),
        Arc::from("—"),
        Arc::from(status),
        Arc::from("—"),
        Arc::from("—"),
        Arc::from(description),
    ]
}

#[derive(Default)]
pub(crate) struct HistoryLabels {
    pub(super) generation: u64,
    pub(super) rows: HashMap<DownloadId, CachedRow>,
}

#[derive(Default)]
pub(super) struct CachedRow {
    pub(super) generation: u64,
    name: CellLabel<String>,
    description: CellLabel<String>,
    category: CellLabel<(Language, Category)>,
    size: CellLabel<(Language, ByteUnits, Option<u64>)>,
    date: CellLabel<(Language, Option<SystemTime>)>,
    status: CellLabel<(Language, ByteUnits, String, StatusDetail)>,
    eta: CellLabel<(Language, Option<u64>)>,
}

pub(super) type RowLabels = [Arc<str>; 7];

struct CellLabel<Key> {
    key: Option<Key>,
    text: Arc<str>,
}

impl<Key> Default for CellLabel<Key> {
    fn default() -> Self {
        Self {
            key: None,
            text: Arc::from(""),
        }
    }
}

impl<Key: Eq> CellLabel<Key> {
    fn label(&mut self, key: Key, format: impl FnOnce(&Key) -> String) -> Arc<str> {
        if self.key.as_ref() != Some(&key) {
            self.text = Arc::from(format(&key));
            self.key = Some(key);
        }
        Arc::clone(&self.text)
    }
}

impl CellLabel<String> {
    fn text_label(&mut self, raw: &str) -> Arc<str> {
        if self.key.as_deref() != Some(raw) {
            self.text = dialogs::marquee::history_cell_text(raw);
            self.key = Some(raw.to_owned());
        }
        Arc::clone(&self.text)
    }
}

// Compare status by reference on the hot path; localized labels may be owned
// by a custom catalog and must not be copied on every progress redraw.
impl CellLabel<(Language, ByteUnits, String, StatusDetail)> {
    fn status_label(
        &mut self,
        language: &Language,
        units: ByteUnits,
        status: &str,
        detail: StatusDetail,
    ) -> Arc<str> {
        if !self
            .key
            .as_ref()
            .is_some_and(|(lang, size_units, text, extra)| {
                lang == language && *size_units == units && text == status && *extra == detail
            })
        {
            self.key = Some((language.clone(), units, status.to_owned(), detail));
            self.text = Arc::from(detail.format(status, language, units));
        }
        Arc::clone(&self.text)
    }
}

pub(super) fn compact_eta(duration: Duration) -> u64 {
    let seconds = duration
        .as_secs()
        .saturating_add(u64::from(duration.subsec_nanos() > 0));
    // The compact formatter shows only the top two magnitudes. Do not
    // reformat due to changes below the smallest printed magnitude.
    let precision = if seconds >= 86_400 {
        3_600
    } else if seconds >= 3_600 {
        60
    } else {
        1
    };
    seconds / precision * precision
}

impl CachedRow {
    pub(super) fn labels(&mut self, app: &App, entry: &Entry, now: Instant) -> RowLabels {
        let language = &app.language;
        let units = app.preferences.units;
        let total = entry.transfer.progress().total();
        let last = entry.transfer.last_attempt();
        let eta = transfer_estimates(app, entry, now).1.map(compact_eta);
        let (status, detail) = if let Some(warning) = app.completed_file_warning(entry) {
            (warning, StatusDetail::None)
        } else if app.cancel_in_progress(entry.transfer.id()) {
            (
                language.catalog().ui_transfer_stopping_to_delete.as_ref(),
                StatusDetail::None,
            )
        } else {
            status_parts(entry, language)
        };
        [
            self.name.text_label(&entry.name),
            self.category
                .label((language.clone(), entry.category), |(lang, kind)| {
                    category_label(*kind, lang).to_owned()
                }),
            self.size.label(
                (language.clone(), units, total),
                |(language, units, total)| {
                    total.map_or_else(no_history_value, |size| {
                        language.format_byte_size(size, *units)
                    })
                },
            ),
            self.status.status_label(language, units, status, detail),
            self.eta.label((language.clone(), eta), |(language, eta)| {
                eta.map_or_else(no_history_value, |seconds| {
                    language.format_history_duration(Duration::from_secs(seconds))
                })
            }),
            self.date
                .label((language.clone(), last), |(language, last)| {
                    last.and_then(|time| language.format_history_date(time))
                        .unwrap_or_else(no_history_value)
                }),
            self.description.text_label(&entry.description),
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StatusDetail {
    None,
    Percent(u64),
    Bytes(u64),
}

impl StatusDetail {
    fn format(self, status: &str, language: &Language, units: ByteUnits) -> String {
        let catalog = language.catalog();
        match self {
            Self::None => status.to_owned(),
            Self::Percent(percent) => radiance_desktop::i18n::render(
                catalog.ui_views_status_percent.as_ref(),
                &[
                    ("status", status),
                    ("percent", language.format_number(percent).as_str()),
                ],
            ),
            Self::Bytes(bytes) => radiance_desktop::i18n::render(
                catalog.ui_views_status_bytes.as_ref(),
                &[
                    ("status", status),
                    ("bytes", language.format_byte_size(bytes, units).as_str()),
                ],
            ),
        }
    }
}

fn status_parts<'a>(entry: &Entry, language: &'a Language) -> (&'a str, StatusDetail) {
    let state = entry.transfer.state();
    let progress = entry.transfer.progress();
    let received = entry
        .telemetry
        .display_received(progress.received(), state == State::Downloading);
    let detail = if matches!(
        state,
        State::Downloading
            | State::WaitingToRetry
            | State::Paused(_)
            | State::Failed(Failure::TransientNetwork | Failure::SourceUnavailable)
    ) && received > 0
    {
        if let Some(total) = progress.total().filter(|&total| total > 0) {
            StatusDetail::Percent((u128::from(received) * 100 / u128::from(total)) as u64)
        } else {
            StatusDetail::Bytes(received)
        }
    } else {
        StatusDetail::None
    };
    (status_label(state, language.catalog()), detail)
}

fn category_label(kind: Category, language: &Language) -> &str {
    let category = Category::ALL
        .iter()
        .position(|category| *category == kind)
        .map_or(6, |index| index + 1);
    language.catalog().categories[category].as_ref()
}

fn no_history_value() -> String {
    "—".into()
}

pub(crate) fn cells(entry: &Entry, language: &Language, units: ByteUnits) -> [String; 7] {
    let (status, detail) = status_parts(entry, language);
    [
        entry.name.clone(),
        category_label(entry.category, language).to_owned(),
        entry
            .transfer
            .progress()
            .total()
            .map_or_else(no_history_value, |size| {
                language.format_byte_size(size, units)
            }),
        detail.format(status, language, units),
        no_history_value(),
        entry
            .transfer
            .last_attempt()
            .and_then(|time| language.format_date(time))
            .unwrap_or_else(no_history_value),
        entry.description.clone(),
    ]
}
