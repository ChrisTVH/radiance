mod actions;
mod batch;
#[cfg(all(feature = "browser", target_os = "linux"))]
mod browser_download;
mod browser_profiles;
mod browser_security;
mod browser_upload;
pub(crate) mod completed_files;
mod destination;
mod history_projection;
mod message;
#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) mod native_download;
mod notification_sounds;
mod notifications;
mod presentation;
pub(crate) mod proxy;
mod restore;
pub(crate) use scheduled::time as schedule_time;
mod scheduled;
mod settings;
mod site_auth;
pub(crate) use scheduled::ScheduledIssue;
pub(crate) use site_auth::{SiteCredentialError, SiteCredentialPrompt, SiteCredentialStatus};
mod source_actions;
#[cfg(test)]
mod tests;
#[cfg(test)]
use radiance_desktop::theme::Appearance;
mod transfers;
mod tray;

pub use message::Message;

use crate::profile::formats::Category;
use crate::profile::preferences::Preferences;
use crate::runtime::{
    Diagnostic,
    worker::{Engine, Notice, NoticeBatcher, Request},
};
use crate::ui::appearance::AppearanceState;
use crate::ui::dialogs::settings::Editor;
use crate::ui::dialogs::settings::Page as SettingsPage;
use crate::ui::picker::{Action as PickerAction, Picker, Purpose, Scan};
use crate::ui::telemetry::Telemetry;
use iced::futures::{StreamExt, channel::mpsc, stream};
use iced::{Subscription, Task, keyboard};
use radiance_core::download::{
    AttemptId, Command, Download, DownloadId, Event, Failure, PauseReason, State,
};
use radiance_desktop::{
    ConnectionControl, ConnectionLimit, ConnectionLimits, Destination,
    i18n::{ByteUnits, Language, LanguageId},
    resolve_destination,
    resume::Profile,
    theme::ThemeId,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

#[cfg(all(feature = "browser", target_os = "linux"))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum BrowserPanelMode {
    #[default]
    Hidden,
    Split,
    Expanded,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StatusFilter {
    #[default]
    All,
    Unfinished,
    Finished,
}

impl StatusFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Unfinished, Self::Finished];

    pub fn matches(self, state: State) -> bool {
        match self {
            Self::All => true,
            Self::Unfinished => state != State::Completed,
            Self::Finished => state == State::Completed,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortColumn {
    Name,
    Type,
    Size,
    Status,
    #[default]
    LastAttempt,
    Description,
}

impl SortColumn {
    pub const BY_HEADER: [Option<Self>; 7] = [
        Some(Self::Name),
        Some(Self::Type),
        Some(Self::Size),
        Some(Self::Status),
        None,
        Some(Self::LastAttempt),
        Some(Self::Description),
    ];
}

fn status_rank(state: State) -> u8 {
    match state {
        State::Pending => 0,
        State::Downloading => 1,
        State::WaitingToRetry => 2,
        State::Paused(_) => 3,
        State::Failed(_) => 4,
        State::Completed => 5,
    }
}

pub struct Entry {
    pub transfer: Download,
    pub name: String,
    pub category: Category,
    pub description: String,
    pub path: Option<std::path::PathBuf>,
    pub retained: Option<std::path::PathBuf>,
    pub telemetry: Telemetry,
    pub category_override: Option<Category>,
    pub single_attempt: bool,
}

struct PendingSource {
    id: DownloadId,
    draft: Draft,
    remember_folder: bool,
}

#[derive(Default)]
pub struct Draft {
    pub url: String,
    pub(crate) batch: Option<String>,
    batch_input: batch::BatchInput,
    pub initial_issue: Option<(Failure, Option<Diagnostic>)>,
    pub(crate) schedule: Option<schedule_time::ScheduleForm>,
    pub(crate) schedule_available: bool,
    pub(crate) direct_available: bool,
    pub(crate) direct_locked: bool,
    pub(crate) single_attempt: bool,
    pub(crate) direct_busy: bool,
    pub(crate) schedule_issue: Option<ScheduledIssue>,
    pub destination: String,
    pub description: String,
    pub category: Option<Category>,
    pub destination_user_set: bool,
    pub remember_category_folder: bool,
    browser_context: Option<radiance_http::BrowserRequestContext>,
    pub(crate) browser_filename: Option<String>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) native_offer: Option<radiance_desktop::browser_bridge::NativeDownloadOffer>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    browser_origin: Option<radiance_desktop::browser_bridge::BrowserOrigin>,
    destination_probe: Option<destination::DestinationProbe>,
    clipboard_request: Option<u64>,
    configured_destination: bool,
}

impl Draft {
    pub(crate) fn native_size(&self) -> Option<u64> {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        {
            self.native_offer.as_ref().map(|offer| offer.total)
        }
        #[cfg(not(all(feature = "browser", target_os = "linux")))]
        {
            None
        }
    }

    pub(crate) fn is_browser_offer(&self) -> bool {
        self.browser_filename.is_some()
    }

    pub(crate) fn batch_available(&self) -> bool {
        self.schedule_available && !self.single_attempt && !self.is_browser_offer()
    }

    pub(crate) fn focus_field(&self) -> &'static str {
        if self.is_browser_offer() {
            crate::ui::dialogs::DESTINATION_FIELD
        } else if self.batch.is_some() {
            crate::ui::dialogs::BATCH_LINK_FIELD
        } else {
            crate::ui::dialogs::URL_FIELD
        }
    }

    pub fn destination(&self) -> Option<Destination> {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if let Some(offer) = self.native_offer.as_ref() {
            if self.configured_destination && !Path::new(&self.destination).is_dir() {
                return None;
            }
            return radiance_desktop::transfer::resolve_named_destination(
                &offer.suggested,
                &self.destination,
            );
        }
        // Paths taken from category/remembered-folder settings are always
        // directory choices, even if they vanish before the user clicks Start.
        if self.configured_destination && !self.destination.ends_with('/') {
            return resolve_destination(&self.url, &format!("{}/", self.destination));
        }
        resolve_destination(&self.url, &self.destination)
    }

    pub fn valid_url(&self) -> bool {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if let Some(offer) = self.native_offer.as_ref() {
            return offer.valid();
        }
        crate::profile::sources::valid_url(self.url.trim())
    }

    pub fn valid_description(&self) -> bool {
        self.description.len() <= crate::profile::history::MAX_DESCRIPTION_BYTES
    }

    pub fn can_submit(&self) -> bool {
        self.valid_description()
            && (!self.single_attempt
                || (self.direct_available && self.batch.is_none() && self.schedule.is_none()))
            && self
                .schedule
                .as_ref()
                .is_none_or(|form| form.valid_fields())
            && if self.batch.is_some() {
                self.batch_summary().valid > 0
            } else {
                self.valid_url()
                    && (self.destination.is_empty()
                        || self.configured_destination
                        || self.requires_queue_folder()
                        || self.destination().is_some())
            }
    }
}

pub struct DeletePrompt {
    id: DownloadId,
    pub name: String,
    pub path: Option<PathBuf>,
    pub error: bool,
    pub busy: bool,
    pub missing_file: bool,
    pub capture_failed: bool,
    final_file: Option<radiance_storage::ConfirmedFile>,
}

/// Why the current link cannot safely reuse the saved bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RestartReason {
    UnverifiedPartial,
    MissingVersionValidator,
}

pub struct ReplacementPrompt {
    id: DownloadId,
    pub name: String,
    pub url: String,
    pub invalid: bool,
    pub connection_problem: bool,
    pub(crate) restart_reason: Option<RestartReason>,
    pub(crate) browser_suggested: Option<String>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_catalog_unavailable: bool,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_catalog_loading: bool,
}

pub(crate) const MAX_AUTO_RETRIES: u8 = 3;

pub struct App {
    pub engine: Engine,
    pub(crate) graphics: crate::graphics::Backend,
    pub language: Language,
    pub appearance: AppearanceState,
    presentation: presentation::PresentationResources,
    presentation_generation: u64,
    presentation_refresh: presentation::RefreshState,
    pub filter: StatusFilter,
    pub category: Option<Category>,
    pub draft: Option<Draft>,
    // Bind delayed keyboard dismissals to the modal instance that received them.
    modal_serial: u64,
    pub(crate) schedule_editor: Option<schedule_time::ScheduleForm>,
    pub(crate) schedule_editor_invalid: bool,
    pub(crate) showing_scheduled: bool,
    pub(crate) schedule_queue: Vec<crate::profile::scheduled::Scheduled>,
    pub(crate) schedule_write_error: bool,
    pub(crate) schedule_labels: HashMap<u64, String>,
    schedule_label_generation: u64,
    schedule_owner: Option<crate::profile::scheduled::Owner>,
    pub(crate) schedule_running: HashSet<DownloadId>,
    schedule_name_in_flight: Option<u64>,
    schedule_name_attempted: HashSet<u64>,
    pub entries: Vec<Entry>,
    pub selected: Option<DownloadId>,
    selected_by_click: bool,
    pub showing_properties: bool,
    pub showing_progress: Option<DownloadId>,
    pub show_progress_details: bool,
    pub delete_prompt: Option<DeletePrompt>,
    pub replacement: Option<ReplacementPrompt>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) replacement_waiting: Option<ReplacementPrompt>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    replacement_waiting_origin: Option<radiance_desktop::browser_bridge::BrowserOrigin>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    browser_offer_pending: Option<radiance_desktop::browser_bridge::DownloadOffer>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    browser_offer_unmatched: Option<radiance_desktop::browser_bridge::DownloadOffer>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    replacement_context: Option<radiance_http::BrowserRequestContext>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    replacement_contexts: HashMap<DownloadId, radiance_http::BrowserRequestContext>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    browser_origins: HashMap<DownloadId, radiance_desktop::browser_bridge::BrowserOrigin>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    native_admission: Option<native_download::Admission>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    native_active: std::collections::HashSet<DownloadId>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    native_recovering: std::collections::HashSet<DownloadId>,
    pub settings: Option<Editor>,
    pub picker: Option<Picker>,
    browser_upload_result: Option<(u64, radiance_desktop::upload::UploadFiles)>,
    chosen_folders: Vec<PathBuf>,
    pub preferences: Preferences,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_panel: BrowserPanelMode,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_host_failed: bool,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_gpu_fallback: bool,
    browser_deletion: browser_profiles::Deletion,
    browser_access: browser_security::Access,
    pub(crate) browser_profiles: Option<radiance_browser::ProfileCatalog>,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_temporary_session: bool,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_has_protected_host: bool,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) browser_has_temporary_host: bool,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    browser_replacement_navigation: Option<radiance_desktop::browser_bridge::BrowserOrigin>,
    pub(crate) proxy_credentials: proxy::ProxySession,
    connection: ConnectionControl,
    notifications: notifications::State,
    notification_sounds: crate::profile::notification_sounds::NotificationSounds,
    sound_import: notification_sounds::ImportState,
    tray: tray::State,
    pub query: String,
    pub history_scroll_y: Cell<f32>,
    history_projection: RefCell<history_projection::HistoryProjection>,
    pub(crate) history_labels: RefCell<crate::ui::views::HistoryLabels>,
    pub sort: SortColumn,
    pub descending: bool,
    profile: Option<Profile>,
    recoverable: HashSet<DownloadId>,
    pub(super) unverified_checkpoints: HashSet<DownloadId>,
    // Memory-only authenticated URL snapshots for the specific credential flow.
    pub(super) authenticated_checkpoint_sources: HashMap<DownloadId, String>,
    retries: HashMap<DownloadId, u8>,
    pub(crate) shutdown_requested: bool,
    worker: HashMap<DownloadId, Arc<AtomicBool>>,
    transfer_hosts: HashMap<DownloadId, String>,
    faulted_workers: HashSet<DownloadId>,
    retry_request: HashMap<DownloadId, Request>,
    retry_at: HashMap<DownloadId, Instant>,
    pending_source: HashMap<DownloadId, PendingSource>,
    site_auth: site_auth::SiteAuth,
    pub(crate) site_prompt: Option<site_auth::SiteCredentialPrompt>,
    requested_stop: HashMap<DownloadId, PauseReason>,
    replacement_attempt: HashMap<DownloadId, String>,
    resuming_attempt: HashSet<DownloadId>,
    sources: HashMap<DownloadId, String>,
    browser_contexts: HashMap<DownloadId, radiance_http::BrowserRequestContext>,
    original_sources: HashMap<DownloadId, String>,
    source_actions: source_actions::State,
    completed_files: HashMap<DownloadId, (PathBuf, completed_files::Availability)>,
    next_id: u64,
}

impl App {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn browser_enabled(&self) -> bool {
        self.preferences.browser_enabled
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn browser_memory_saver(&self) -> Option<std::time::Duration> {
        (self.browser_enabled() && self.preferences.browser_memory_saver)
            .then(|| self.preferences.browser_memory_mode.inactivity())
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn browser_profile_root(&self) -> Option<PathBuf> {
        self.browser_access.root.clone().or_else(|| {
            self.profile.as_ref().and_then(|profile| {
                crate::profile::browser_recovery::active_root(profile.directory()).ok()
            })
        })
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn browser_generation_paths(&self) -> Option<(PathBuf, PathBuf)> {
        Some((
            self.profile.as_ref()?.directory().to_owned(),
            self.browser_profile_root()?,
        ))
    }

    pub fn history_is_local(&self) -> bool {
        self.profile.is_some()
    }

    pub(crate) fn accessibility_scope(&self) -> (u8, Option<DownloadId>, u64) {
        // Mirror the presentation's topmost layer, without copying its text
        // or any credentials into the accessibility coordinator.
        if self.shutdown_requested {
            (0, None, 0)
        } else if let Some(prompt) = &self.site_prompt {
            (1, Some(prompt.id), 0)
        } else if let Some(prompt) = &self.delete_prompt {
            (2, Some(prompt.id), 0)
        } else if let Some(prompt) = &self.replacement {
            (3, Some(prompt.id), 0)
        } else if let Some(picker) = &self.picker {
            (
                if picker.new_folder.is_some() { 12 } else { 4 },
                None,
                picker.listing_generation,
            )
        } else if self.dialog_draft().is_some() {
            (
                5,
                self.showing_progress,
                u64::from(self.schedule_editor.is_some()),
            )
        } else if self.showing_scheduled {
            (6, None, 0)
        } else if let Some(id) = self.showing_progress {
            (7, Some(id), 0)
        } else if self.showing_properties {
            (8, self.selected, 0)
        } else if let Some(settings) = &self.settings {
            if let Some((slot, _)) = &settings.proxy_draft.authentication {
                (11, None, *slot as u64)
            } else if settings.page == SettingsPage::BrowserProfiles && !settings.compact_index {
                let editor = &settings.browser_profiles;
                // Profile form actions address the current draft. A switch to
                // another opaque target must retire previous native controls
                // even when the visible action labels have not changed.
                if let Some(id) = editor.pending_delete {
                    (13, None, id)
                } else if let Some((id, _)) = &editor.draft {
                    match id {
                        Some(id) => (14, None, *id),
                        None => (15, None, 0),
                    }
                } else {
                    (
                        9,
                        None,
                        ((settings.page as u64) << 1) | u64::from(settings.compact_index),
                    )
                }
            } else {
                (
                    9,
                    None,
                    ((settings.page as u64) << 1) | u64::from(settings.compact_index),
                )
            }
        } else {
            (10, self.selected, 0)
        }
    }

    pub fn has_modal(&self) -> bool {
        self.showing_progress.is_some() || self.other_modal()
    }

    pub(crate) fn dialog_draft(&self) -> Option<(&Draft, bool)> {
        self.draft.as_ref().map(|d| (d, false)).or_else(|| {
            let id = self.showing_progress?;
            self.pending_source
                .get(&id)
                .map(|pending| (&pending.draft, true))
        })
    }

    fn other_modal(&self) -> bool {
        self.draft.is_some()
            || self.showing_scheduled
            || self.showing_properties
            || self.settings.is_some()
            || self.site_prompt.is_some()
            || self.picker.is_some()
            || self.delete_prompt.is_some()
            || self.replacement.is_some()
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        let id = self.selected?;
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.transfer.id() == id)?;
        (self.has_modal() || self.matches_history(entry, &self.query.trim().to_lowercase()))
            .then_some(entry)
    }

    pub fn progress_entry(&self) -> Option<&Entry> {
        let id = self.showing_progress?;
        self.entries.iter().find(|entry| entry.transfer.id() == id)
    }

    pub fn verifying_replacement(&self, id: DownloadId) -> bool {
        self.replacement_attempt.contains_key(&id)
            && self.entries.iter().any(|entry| {
                entry.transfer.id() == id && entry.transfer.state() == State::Downloading
            })
    }

    pub fn active(&self) -> bool {
        self.entries.iter().any(|entry| {
            matches!(
                entry.transfer.state(),
                State::Downloading | State::WaitingToRetry
            )
        })
    }

    fn matches_history(&self, entry: &Entry, query: &str) -> bool {
        (!self.awaiting_source(entry.transfer.id())
            || (self.site_credential_status(entry.transfer.id()).is_some()
                && !self
                    .schedule_queue
                    .iter()
                    .any(|job| job.id == entry.transfer.id().0)))
            && self.filter.matches(entry.transfer.state())
            && self
                .category
                .is_none_or(|category| category == entry.category)
            && (query.is_empty()
                || entry.name.to_lowercase().contains(query)
                || entry.description.to_lowercase().contains(query))
    }

    pub(crate) fn history_order(&self) -> Arc<[usize]> {
        self.history_projection.borrow_mut().order(self)
    }

    #[cfg(test)]
    pub fn visible_entries(&self) -> Vec<&Entry> {
        self.history_order()
            .iter()
            .map(|&index| &self.entries[index])
            .collect()
    }

    pub fn can_pause(&self) -> bool {
        !self.other_modal()
            && (self.showing_progress.is_none() || self.showing_progress == self.selected)
            && self
                .selected
                .is_none_or(|id| !self.requested_stop.contains_key(&id))
            && self.selected_entry().is_some_and(|entry| {
                matches!(
                    entry.transfer.state(),
                    State::Downloading | State::WaitingToRetry
                )
            })
    }

    pub fn can_delete(&self) -> bool {
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if self
            .selected
            .is_some_and(|id| self.native_recovering.contains(&id))
        {
            return false;
        }
        !self.other_modal()
            && (self.showing_progress.is_none() || self.showing_progress == self.selected)
            && self.selected_entry().is_some_and(|entry| {
                (!self.awaiting_source(entry.transfer.id())
                    || self.waiting_site_credentials(entry.transfer.id()))
                    && !self.completed_destination_is_superseded(entry)
            })
    }

    fn completed_destination_is_superseded(&self, entry: &Entry) -> bool {
        // Redownloading a missing file preserves its completed history row.
        // A later attempt claiming the same path must not be removed through it,
        // even if publication reached disk before the worker's final message.
        entry.transfer.state() == State::Completed
            && entry.path.as_ref().is_some_and(|path| {
                self.entries.iter().any(|other| {
                    other.transfer.id().0 > entry.transfer.id().0
                        && other.path.as_ref() == Some(path)
                        && matches!(
                            other.transfer.state(),
                            State::Downloading | State::WaitingToRetry | State::Completed
                        )
                })
            })
    }

    pub fn cancel_in_progress(&self, id: DownloadId) -> bool {
        self.requested_stop.get(&id) == Some(&PauseReason::Cancelled)
    }

    pub(crate) fn connection_notice(&self) -> Option<Diagnostic> {
        // This footer describes the shared budget, not one worker. All the
        // workers may already have paused when the quota has been reached.
        let limits = connection_limits(&self.preferences);
        let limit = limits.quota_bytes?;
        let used = self.connection.quota_snapshot()?.bytes;
        if used >= limit {
            Some(Diagnostic::QuotaReached)
        } else if limits.warn && used >= limit - limit / 10 {
            Some(Diagnostic::QuotaWarning)
        } else {
            None
        }
    }

    pub(crate) fn quota_warning_applies(&self) -> bool {
        let limits = connection_limits(&self.preferences);
        limits.warn
            && limits.quota_bytes.is_some_and(|limit| {
                self.connection
                    .quota_snapshot()
                    .is_some_and(|quota| quota.bytes >= limit - limit / 10)
            })
    }

    fn configure_connection(&mut self) {
        self.connection
            .configure(connection_limits(&self.preferences));
        if !self.quota_warning_applies() {
            for entry in &mut self.entries {
                if entry.telemetry.diagnostic == Some(Diagnostic::QuotaWarning) {
                    entry.telemetry.diagnostic = None;
                }
            }
        }
    }

    pub(crate) fn protected_checkpoint_unverified(&self, id: DownloadId) -> bool {
        self.unverified_checkpoints.contains(&id)
    }

    pub fn has_checkpoint(&self, id: DownloadId) -> bool {
        self.recoverable.contains(&id)
    }

    pub fn can_offer_replacement(&self) -> bool {
        self.engine == Engine::Real
            && !self.other_modal()
            && self.progress_entry().is_some_and(|entry| {
                !self.protected_checkpoint_unverified(entry.transfer.id())
                    && should_offer_replacement(entry)
            })
    }

    pub fn can_resume(&self) -> bool {
        !self.other_modal()
            && (self.showing_progress.is_none() || self.showing_progress == self.selected)
            && self.selected_entry().is_some_and(|entry| {
                if entry.single_attempt {
                    return false;
                }
                let id = entry.transfer.id();
                let protected = self.protected_checkpoint_unverified(id);
                let host = (!protected)
                    .then(|| self.sources.get(&id))
                    .flatten()
                    .and_then(|url| radiance_http::server_key(url));
                (is_manually_resumable(entry.transfer.state())
                    || (entry.transfer.state() == State::Failed(Failure::Storage)
                        && protected
                        && self.recoverable.contains(&id)))
                    && self.has_capacity_for(host.as_deref())
            })
    }
}

fn connection_limits(preferences: &Preferences) -> ConnectionLimits {
    ConnectionLimits {
        bytes_per_second: preferences
            .speed_limit_enabled
            .then(|| u64::from(preferences.speed_limit_kbps) * 1_000),
        quota_bytes: preferences
            .quota_enabled
            .then(|| u64::from(preferences.quota_mb) * 1_000_000),
        quota_period: Duration::from_secs(u64::from(preferences.quota_hours) * 3_600),
        warn: preferences.quota_warn,
    }
}

fn stop_command(reason: PauseReason) -> Command {
    match reason {
        PauseReason::User => Command::Pause,
        PauseReason::Shutdown => Command::Shutdown,
        PauseReason::Cancelled => Command::Cancel,
    }
}

fn should_offer_replacement(entry: &Entry) -> bool {
    if entry.single_attempt {
        return false;
    }
    match entry.transfer.state() {
        State::Failed(Failure::TransientNetwork) => true,
        State::Failed(Failure::SourceUnavailable) => match entry.telemetry.diagnostic {
            Some(Diagnostic::RequestFailed | Diagnostic::InvalidResponse) => true,
            Some(Diagnostic::HttpStatus(code)) => !matches!(code, 407 | 429 | 503),
            _ => false,
        },
        _ => false,
    }
}

fn is_manually_resumable(state: State) -> bool {
    matches!(
        state,
        State::Paused(_)
            | State::Failed(
                Failure::SourceUnavailable
                    | Failure::TransientNetwork
                    | Failure::SourceChanged
                    | Failure::InvalidResponse
            )
    )
}

fn persist_entry(profile: Option<&Profile>, entry: &Entry) {
    if let Some(profile) = profile {
        let _ = crate::profile::history::save(
            profile,
            &entry.transfer,
            &entry.name,
            &entry.description,
            entry.retained.as_deref(),
            entry.path.as_deref(),
            crate::profile::history::Details {
                category_override: entry.category_override,
                diagnostic: entry.telemetry.diagnostic,
                single_attempt: entry.single_attempt,
            },
        );
    }
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod shared_quota_tests {
    use super::*;

    #[test]
    fn footer_uses_the_shared_quota_without_a_selected_or_active_row() {
        let mut app = App::with_profile(Engine::Real, None);
        app.preferences.quota_enabled = true;
        app.preferences.quota_warn = true;
        app.preferences.quota_mb = 1;
        app.configure_connection();
        for (used, expected) in [
            (1, None),
            (900_000, Some(Diagnostic::QuotaWarning)),
            (1_000_000, Some(Diagnostic::QuotaReached)),
        ] {
            app.connection
                .restore_quota(Some(radiance_desktop::QuotaSnapshot {
                    started_at: SystemTime::now(),
                    bytes: used,
                    warned: false,
                }));
            assert_eq!(app.connection_notice(), expected);
        }
        app.preferences.quota_enabled = false;
        app.configure_connection();
        assert_eq!(app.connection_notice(), None);
    }
}
