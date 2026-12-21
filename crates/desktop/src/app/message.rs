use super::destination::refresh_draft_folder;
use super::*;
use crate::runtime::notifications::NotificationKind;
use crate::ui::dialogs::settings::{Concurrency, ConnectionField};
use std::sync::atomic::AtomicU64;

#[path = "visual_clock.rs"]
mod visual_clock;

pub(super) fn clock_ticks(
    duration: Duration,
) -> iced::futures::stream::BoxStream<'static, Instant> {
    use iced::advanced::subscription::into_recipes;

    into_recipes(iced::time::every(duration))
        .pop()
        .expect("Iced time::every always supplies one timer")
        .stream(stream::empty().boxed())
}

const GRAPHICS_NOTICE_TIME: Duration = Duration::from_secs(5);
static NEXT_CLIPBOARD_REQUEST: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub enum Message {
    OpenSiteCredentials(DownloadId),
    SiteUsernameChanged(String),
    SitePasswordChanged(String),
    SiteRememberChanged(bool),
    SiteRememberSessionChanged(bool),
    ToggleSitePassword,
    SiteFocusPassword,
    SiteFieldPressed {
        password: bool,
    },
    SubmitSiteCredentials,
    CloseSiteCredentials,
    ForgetSiteCredentials(String),
    UseSavedSiteCredentials,
    SitePasswordLoaded(u64, Option<String>),
    SitePasswordStored(crate::profile::site_rules::SiteRule, bool),
    SitePasswordErased(bool),
    SiteForgetFinished(String, bool),
    ShowAdd,
    ToggleSchedule,
    ToggleBatch,
    BatchChanged(String),
    BatchPaste,
    BatchPasted(u64, Option<String>),
    BatchAddLink,
    RemoveBatchLink(u64),
    ScheduleRecurrence(super::schedule_time::Recurrence),
    EditScheduleTime,
    ApplyScheduleTime,
    CancelScheduleTime,
    ScheduleMonth(i32),
    ScheduleDay(u32),
    ScheduleClock(String),
    ScheduleMeridiem(bool),
    ShowScheduled,
    CloseScheduled,
    CancelScheduled(u64),
    RetryScheduled(u64),
    ScheduleTick,
    ScheduleLabels(u64, Vec<(u64, String)>),
    ScheduleNameChecked(u64, Option<String>),
    CloseAdd,
    BrowseDestination,
    BrowseCategory,
    BrowsePartialDirectory,
    Picker(PickerAction),
    PickerScanned(Scan),
    PickerScanLost(u64),
    MoveFormFocus(bool),
    UrlChanged(String),
    ClipboardUrlRead(u64, Option<String>),
    DestinationChanged(String),
    DescriptionChanged(String),
    DraftDestinationProbed(u64, bool),
    DraftCategory(Option<Category>),
    RememberDraftCategoryFolder,
    Start,
    Transfer(DownloadId, AttemptId, Notice),
    TransferBatch(DownloadId, AttemptId, Vec<Notice>),
    Filter(StatusFilter),
    Category(Option<Category>),
    ThemeFrame(Instant),
    Select(DownloadId),
    Pause,
    ShowDelete,
    DeleteConfirmed,
    ReplacementChanged(String),
    OfferReplacement,
    SubmitReplacement,
    Resume,
    Retry(DownloadId, AttemptId),
    Search(String),
    Sort(SortColumn),
    ShowProperties,
    ShowProgress,
    ToggleProgressDetails,
    ProgressRefresh,
    HistoryScrolled(f32),
    CompletedFilesChecked(Option<super::completed_files::CheckResults>),
    Preferences,
    SettingsPage(SettingsPage),
    SettingsLanguage(Option<Language>),
    SettingsClockFormat(super::schedule_time::ClockFormat),
    SettingsAppearance(Appearance),
    SettingsConnections(ConnectionLimit),
    SettingsConcurrency(Concurrency, u8),
    SettingsConnectionNumber(ConnectionField, String),
    SettingsSpeedLimitEnabled(bool),
    SettingsQuotaEnabled(bool),
    SettingsQuotaWarning(bool),
    SettingsUnits(ByteUnits),
    SettingsUserAgent(String),
    SettingsClipboardAutofill(bool),
    SettingsPreserveRemoteModified(bool),
    SettingsResetPartialDirectory,
    SettingsNotification(NotificationKind, bool),
    SettingsMinimizeToTray(bool),
    Quit,
    TrayEvent(crate::runtime::tray::Event),
    TrayWindow(iced::window::Id, iced::window::Event),
    TrayProbe,
    TrayMinimized(iced::window::Id, Option<bool>),
    TrayWindowReady(iced::window::Id),
    TestNotification,
    #[cfg(test)]
    NotificationFocus(bool),
    TestNotificationFinished(u64, bool),
    SettingsGraphics(crate::graphics::Backend),
    SettingsTextSize(crate::graphics::TextSize),
    SettingsHistoryColumn(usize, bool),
    SettingsToolbarAction(usize, bool),
    GraphicsNoticeExpired(Instant),
    EditCategory(Category),
    CategoryName(String),
    CategoryExtensions(String),
    CategoryFolder(String),
    CategoryDefault,
    RememberFolder,
    RestartChanged,
    CopyOriginalLink,
    RedownloadMissing,
    SourceActionResolved(u64, super::source_actions::Resolution),
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never include form values, which may contain signed download URLs.
        f.write_str(match self {
            Self::OpenSiteCredentials(_) => "OpenSiteCredentials",
            Self::SiteUsernameChanged(_) => "SiteUsernameChanged",
            Self::SitePasswordChanged(_) => "SitePasswordChanged",
            Self::SiteRememberChanged(_) => "SiteRememberChanged",
            Self::SiteRememberSessionChanged(_) => "SiteRememberSessionChanged",
            Self::ToggleSitePassword => "ToggleSitePassword",
            Self::SiteFocusPassword => "SiteFocusPassword",
            Self::SiteFieldPressed { .. } => "SiteFieldPressed",
            Self::SubmitSiteCredentials => "SubmitSiteCredentials",
            Self::CloseSiteCredentials => "CloseSiteCredentials",
            Self::ForgetSiteCredentials(_) => "ForgetSiteCredentials",
            Self::UseSavedSiteCredentials => "UseSavedSiteCredentials",
            Self::SitePasswordLoaded(..) => "SitePasswordLoaded",
            Self::SitePasswordStored(..) => "SitePasswordStored",
            Self::SitePasswordErased(_) => "SitePasswordErased",
            Self::SiteForgetFinished(..) => "SiteForgetFinished",
            Self::ShowAdd => "ShowAdd",
            Self::ToggleSchedule => "ToggleSchedule",
            Self::ToggleBatch => "ToggleBatch",
            Self::BatchChanged(_) => "BatchChanged",
            Self::BatchPaste => "BatchPaste",
            Self::BatchPasted(..) => "BatchPasted",
            Self::BatchAddLink => "BatchAddLink",
            Self::RemoveBatchLink(_) => "RemoveBatchLink",
            Self::ScheduleRecurrence(_) => "ScheduleRecurrence",
            Self::EditScheduleTime => "EditScheduleTime",
            Self::ApplyScheduleTime => "ApplyScheduleTime",
            Self::CancelScheduleTime => "CancelScheduleTime",
            Self::ScheduleMonth(_) => "ScheduleMonth",
            Self::ScheduleDay(_) => "ScheduleDay",
            Self::ScheduleClock(_) => "ScheduleClock",
            Self::ScheduleMeridiem(_) => "ScheduleMeridiem",
            Self::ShowScheduled => "ShowScheduled",
            Self::CloseScheduled => "CloseScheduled",
            Self::CancelScheduled(_) => "CancelScheduled",
            Self::RetryScheduled(_) => "RetryScheduled",
            Self::ScheduleTick => "ScheduleTick",
            Self::ScheduleLabels(..) => "ScheduleLabels",
            Self::ScheduleNameChecked(..) => "ScheduleNameChecked",
            Self::CloseAdd => "CloseAdd",
            Self::BrowseDestination => "BrowseDestination",
            Self::BrowseCategory => "BrowseCategory",
            Self::BrowsePartialDirectory => "BrowsePartialDirectory",
            Self::Picker(_) => "Picker",
            Self::PickerScanned(_) => "PickerScanned",
            Self::PickerScanLost(_) => "PickerScanLost",
            Self::MoveFormFocus(_) => "MoveFormFocus",
            Self::UrlChanged(_) => "UrlChanged",
            Self::ClipboardUrlRead(..) => "ClipboardUrlRead",
            Self::DestinationChanged(_) => "DestinationChanged",
            Self::DescriptionChanged(_) => "DescriptionChanged",
            Self::DraftDestinationProbed(..) => "DraftDestinationProbed",
            Self::DraftCategory(_) => "DraftCategory",
            Self::RememberDraftCategoryFolder => "RememberDraftCategoryFolder",
            Self::Start => "Start",
            Self::Transfer(..) => "Transfer",
            Self::TransferBatch(..) => "TransferBatch",
            Self::Filter(_) => "Filter",
            Self::Category(_) => "Category",
            Self::ThemeFrame(_) => "ThemeFrame",
            Self::Select(_) => "Select",
            Self::Pause => "Pause",
            Self::ShowDelete => "ShowDelete",
            Self::DeleteConfirmed => "DeleteConfirmed",
            Self::ReplacementChanged(_) => "ReplacementChanged",
            Self::OfferReplacement => "OfferReplacement",
            Self::SubmitReplacement => "SubmitReplacement",
            Self::Resume => "Resume",
            Self::Retry(..) => "Retry",
            Self::Search(_) => "Search",
            Self::Sort(_) => "Sort",
            Self::ShowProperties => "ShowProperties",
            Self::ShowProgress => "ShowProgress",
            Self::ToggleProgressDetails => "ToggleProgressDetails",
            Self::ProgressRefresh => "ProgressRefresh",
            Self::HistoryScrolled(_) => "HistoryScrolled",
            Self::CompletedFilesChecked(_) => "CompletedFilesChecked",
            Self::Preferences => "Preferences",
            Self::SettingsPage(_) => "SettingsPage",
            Self::SettingsLanguage(_) => "SettingsLanguage",
            Self::SettingsClockFormat(_) => "SettingsClockFormat",
            Self::SettingsAppearance(_) => "SettingsAppearance",
            Self::SettingsConnections(_) => "SettingsConnections",
            Self::SettingsConcurrency(..) => "SettingsConcurrency",
            Self::SettingsConnectionNumber(..) => "SettingsConnectionNumber",
            Self::SettingsSpeedLimitEnabled(_) => "SettingsSpeedLimitEnabled",
            Self::SettingsQuotaEnabled(_) => "SettingsQuotaEnabled",
            Self::SettingsQuotaWarning(_) => "SettingsQuotaWarning",
            Self::SettingsUnits(_) => "SettingsUnits",
            Self::SettingsUserAgent(_) => "SettingsUserAgent",
            Self::SettingsClipboardAutofill(_) => "SettingsClipboardAutofill",
            Self::SettingsPreserveRemoteModified(_) => "SettingsPreserveRemoteModified",
            Self::SettingsResetPartialDirectory => "SettingsResetPartialDirectory",
            Self::SettingsNotification(..) => "SettingsNotification",
            Self::SettingsMinimizeToTray(_) => "SettingsMinimizeToTray",
            Self::Quit => "Quit",
            Self::TrayEvent(_) => "TrayEvent",
            Self::TrayWindow(..) => "TrayWindow",
            Self::TrayProbe => "TrayProbe",
            Self::TrayMinimized(..) => "TrayMinimized",
            Self::TrayWindowReady(_) => "TrayWindowReady",
            Self::TestNotification => "TestNotification",
            #[cfg(test)]
            Self::NotificationFocus(_) => "NotificationFocus",
            Self::TestNotificationFinished(..) => "TestNotificationFinished",
            Self::SettingsGraphics(_) => "SettingsGraphics",
            Self::SettingsTextSize(_) => "SettingsTextSize",
            Self::SettingsHistoryColumn(..) => "SettingsHistoryColumn",
            Self::SettingsToolbarAction(..) => "SettingsToolbarAction",
            Self::GraphicsNoticeExpired(_) => "GraphicsNoticeExpired",
            Self::EditCategory(_) => "EditCategory",
            Self::CategoryName(_) => "CategoryName",
            Self::CategoryExtensions(_) => "CategoryExtensions",
            Self::CategoryFolder(_) => "CategoryFolder",
            Self::CategoryDefault => "CategoryDefault",
            Self::RememberFolder => "RememberFolder",
            Self::RestartChanged => "RestartChanged",
            Self::CopyOriginalLink => "CopyOriginalLink",
            Self::RedownloadMissing => "RedownloadMissing",
            Self::SourceActionResolved(..) => "SourceActionResolved",
        })
    }
}

fn clipboard_url(value: &str) -> Option<&str> {
    let url = value.trim();
    let (scheme, _) = url.split_once("://")?;
    // Treat the entire clipboard as one URL, not a selection of URLs or
    // a sentence. Do not normalize the spelling of signed download URLs.
    ((scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !url.chars().any(char::is_whitespace)
        && crate::profile::sources::valid_url(url))
    .then_some(url)
}

impl App {
    fn set_draft_url(&mut self, value: String) -> Task<Message> {
        let Some(draft) = &mut self.draft else {
            return Task::none();
        };
        draft.clipboard_request = None;
        draft.url = value;
        draft.initial_issue = None;
        refresh_draft_folder(draft, &self.preferences, self.category);
        self.refresh_draft_destination_preview()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenSiteCredentials(id) => return self.open_site_credentials(id),
            Message::SiteUsernameChanged(username) => {
                if username.len() <= 512 {
                    self.edit_site_credentials(|prompt| prompt.username = username);
                }
            }
            Message::SitePasswordChanged(password) => {
                if password.len() <= 4096 {
                    self.edit_site_credentials(|prompt| prompt.password = password);
                }
            }
            Message::SiteRememberChanged(remember) => {
                self.edit_site_credentials(|prompt| prompt.remember = remember);
            }
            Message::SiteRememberSessionChanged(remember) => {
                self.edit_site_credentials(|prompt| prompt.remember_session = remember);
            }
            Message::ToggleSitePassword => self.toggle_site_password(),
            Message::SiteFocusPassword => {
                return iced::widget::operation::focus(
                    crate::ui::dialogs::credentials::PASSWORD_FIELD,
                );
            }
            Message::SiteFieldPressed { password } => {
                if self.site_prompt.is_some() {
                    return iced::advanced::widget::operate(
                        crate::ui::dialogs::credentials::clear_other_field(password),
                    )
                    .discard();
                }
            }
            Message::SubmitSiteCredentials => return self.submit_site_credentials(),
            Message::CloseSiteCredentials => {
                self.close_site_credentials();
            }
            Message::ForgetSiteCredentials(id) => return self.forget_site_credentials(id),
            Message::UseSavedSiteCredentials => return self.use_saved_site_credentials(),
            Message::SitePasswordLoaded(token, password) => {
                return self.site_password_loaded(token, password);
            }
            Message::SitePasswordStored(rule, saved) => {
                return self.site_password_stored(rule, saved);
            }
            Message::SitePasswordErased(erased) => self.site_auth.settings_error |= !erased,
            Message::SiteForgetFinished(id, erased) => self.site_forget_finished(id, erased),
            Message::ToggleSchedule => return self.toggle_schedule(),
            Message::ToggleBatch => return self.toggle_batch(),
            Message::BatchChanged(value) => self.change_batch_input(value),
            Message::BatchPaste => return self.request_batch_paste(),
            Message::BatchPasted(token, text) => return self.finish_batch_paste(token, text),
            Message::BatchAddLink => return self.add_batch_input(),
            Message::RemoveBatchLink(id) => return self.remove_batch_link(id),
            Message::ScheduleRecurrence(value) => {
                self.edit_schedule(|form| form.set_recurrence(value))
            }
            Message::EditScheduleTime => return self.open_schedule_editor(),
            Message::ApplyScheduleTime => return self.apply_schedule_editor(),
            Message::CancelScheduleTime => return self.close_schedule_editor(),
            Message::ScheduleMonth(value) => self.edit_schedule(|form| form.move_month(value)),
            Message::ScheduleDay(value) => self.edit_schedule(|form| form.select_day(value)),
            Message::ScheduleClock(value) => self.edit_schedule(|form| form.set_clock(value)),
            Message::ScheduleMeridiem(value) => self.edit_schedule(|form| form.set_pm(value)),
            Message::ShowScheduled => {
                if !self.has_modal() && !self.schedule_queue.is_empty() {
                    return self.open_scheduled();
                }
            }
            Message::ScheduleLabels(generation, labels) => {
                if self.showing_scheduled && generation == self.schedule_label_generation {
                    self.schedule_labels = labels.into_iter().collect();
                }
            }
            Message::ScheduleNameChecked(id, name) => {
                return self.finish_schedule_name_probe(id, name);
            }
            Message::CloseScheduled => {
                self.showing_scheduled = false;
                self.schedule_write_error = false;
            }
            Message::CancelScheduled(id) => {
                let task = self.change_scheduled(id, false);
                let id = DownloadId(id);
                if !self.schedule_queue.iter().any(|job| job.id == id.0) {
                    return Task::batch([task, self.remove_parked_site_download(id)]);
                }
                return task;
            }
            Message::RetryScheduled(id) => {
                if self.waiting_site_credentials(DownloadId(id)) {
                    return self.open_site_credentials(DownloadId(id));
                }
                return self.change_scheduled(id, true);
            }
            Message::ScheduleTick => {
                return Task::batch([
                    self.try_ready_site_credentials(),
                    self.run_scheduled_due_at(super::scheduled::now_seconds()),
                ]);
            }
            Message::CopyOriginalLink => return self.copy_original_link(),
            Message::RedownloadMissing => return self.redownload_missing(),
            Message::SourceActionResolved(serial, result) => {
                return self.finish_source_action(serial, result);
            }
            #[cfg(test)]
            Message::NotificationFocus(focused) => self.notification_focus(focused),
            Message::SettingsMinimizeToTray(value) => {
                self.edit_preferences(|prefs, _| prefs.minimize_to_tray = value);
            }
            Message::Quit => return self.request_shutdown(),
            Message::TrayEvent(event) => return self.tray_event(event),
            Message::TrayWindow(id, event) => return self.tray_window_event(id, event),
            Message::TrayProbe => return self.tray_probe(),
            Message::TrayMinimized(id, minimized) => return self.tray_minimized(id, minimized),
            Message::TrayWindowReady(id) => {
                return Task::batch([self.tray_window_ready(id), self.probe_next_schedule_name()]);
            }
            Message::TestNotification => return self.test_notification(),
            Message::TestNotificationFinished(serial, sent) => {
                self.finish_notification_test(serial, sent);
            }
            Message::ShowAdd if !self.has_modal() && !self.shutdown_requested => {
                let clipboard_request = self
                    .preferences
                    .clipboard_autofill
                    .then(|| NEXT_CLIPBOARD_REQUEST.fetch_add(1, Ordering::Relaxed));
                let destination = self.preferences.target(self.category);
                self.draft = Some(Draft {
                    configured_destination: !destination.is_empty(),
                    destination,
                    clipboard_request,
                    schedule_available: self.schedule_owner.is_some(),
                    ..Draft::default()
                });
                let focus = iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD);
                return match clipboard_request {
                    Some(request) => Task::batch([
                        focus,
                        iced::clipboard::read()
                            .map(move |value| Message::ClipboardUrlRead(request, value)),
                    ]),
                    None => focus,
                };
            }
            Message::ShowAdd => {}
            Message::CloseAdd => {
                if self.close_site_credentials() {
                    return Task::none();
                }
                if self.schedule_editor.is_some() {
                    return self.close_schedule_editor();
                }
                if self.showing_scheduled {
                    self.showing_scheduled = false;
                    self.schedule_write_error = false;
                    return Task::none();
                }
                self.cancel_source_action();
                if self
                    .delete_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.busy)
                {
                    return Task::none();
                }
                if self.delete_prompt.take().is_some() || self.replacement.take().is_some() {
                    return Task::none();
                }
                if let Some(picker) = &mut self.picker
                    && picker.new_folder.is_some()
                {
                    return picker.apply(PickerAction::CancelFolder);
                }
                if self.picker.take().is_some() {
                    return if let Some(draft) = &self.draft {
                        iced::widget::operation::focus(if draft.batch.is_some() {
                            crate::ui::dialogs::BATCH_LINK_FIELD
                        } else {
                            crate::ui::dialogs::URL_FIELD
                        })
                    } else {
                        Task::none()
                    };
                }
                self.draft = None;
                self.showing_properties = false;
                self.showing_progress = None;
                self.settings = None;
                self.reset_notification_test();
            }
            Message::MoveFormFocus(previous)
                if self.draft.is_some()
                    || self.showing_scheduled
                    || self.settings.is_some()
                    || self.replacement.is_some()
                    || self.site_prompt.is_some() =>
            {
                return if previous {
                    iced::widget::operation::focus_previous()
                } else {
                    iced::widget::operation::focus_next()
                };
            }
            Message::MoveFormFocus(_) => {}
            Message::UrlChanged(value) if self.schedule_editor.is_none() => {
                return self.set_draft_url(value);
            }
            Message::UrlChanged(_) => {}
            Message::ClipboardUrlRead(request, value) => {
                if let Some(draft) = self.draft.as_mut()
                    && draft.clipboard_request == Some(request)
                {
                    draft.clipboard_request = None;
                    if self.picker.is_none()
                        && draft.batch.is_none()
                        && draft.url.is_empty()
                        && let Some(url) = value.as_deref().and_then(clipboard_url)
                    {
                        return self.set_draft_url(url.to_owned());
                    }
                }
            }
            Message::DestinationChanged(value) if self.schedule_editor.is_none() => {
                if let Some(draft) = &mut self.draft {
                    draft.clipboard_request = None;
                    draft.configured_destination = false;
                    draft.destination = value;
                    draft.destination_user_set = !draft.destination.is_empty();
                    return self.refresh_draft_destination_preview();
                }
            }
            Message::DraftDestinationProbed(epoch, is_dir) => {
                return self.finish_draft_destination_probe(epoch, is_dir);
            }
            Message::DescriptionChanged(value) if self.schedule_editor.is_none() => {
                if let Some(draft) = &mut self.draft {
                    draft.description = value;
                }
            }
            Message::DraftCategory(category)
                if self.picker.is_none() && self.schedule_editor.is_none() =>
            {
                if let Some(draft) = &mut self.draft {
                    draft.category = category;
                    refresh_draft_folder(draft, &self.preferences, self.category);
                    return self.refresh_draft_destination_preview();
                }
            }
            Message::RememberDraftCategoryFolder
                if self.picker.is_none() && self.schedule_editor.is_none() =>
            {
                if let Some(draft) = &mut self.draft {
                    draft.remember_category_folder = !draft.remember_category_folder;
                }
            }
            Message::DraftCategory(_) | Message::RememberDraftCategoryFolder => {}
            Message::Start
                if self.picker.is_none()
                    && self.schedule_editor.is_none()
                    && self.draft.as_ref().is_some_and(Draft::can_submit) =>
            {
                if self
                    .draft
                    .as_ref()
                    .is_some_and(Draft::requires_queue_folder)
                {
                    if self
                        .draft
                        .as_ref()
                        .is_none_or(|draft| !Path::new(&draft.destination).is_dir())
                    {
                        return self.open_picker(Purpose::Destination);
                    }
                    return self.queue_draft();
                }
                if self.draft.as_ref().is_some_and(|draft| {
                    draft.destination.is_empty()
                        || (draft.configured_destination && draft.destination().is_none())
                }) {
                    return self.open_picker(Purpose::Save { start_after: true });
                }
                return self.start();
            }
            Message::BrowseDestination
                if self.picker.is_none() && self.schedule_editor.is_none() =>
            {
                if let Some(draft) = &self.draft {
                    let purpose = if draft.requires_queue_folder() {
                        Purpose::Destination
                    } else if draft.destination.is_empty() {
                        Purpose::Save { start_after: false }
                    } else {
                        Purpose::Destination
                    };
                    return self.open_picker(purpose);
                }
            }
            Message::BrowseCategory if self.picker.is_none() && self.settings.is_some() => {
                return self.open_picker(Purpose::Category);
            }
            Message::BrowsePartialDirectory
                if self.picker.is_none() && self.download_settings_open() =>
            {
                return self.open_picker(Purpose::PartialDirectory);
            }
            Message::Picker(PickerAction::Confirm) => return self.confirm_picker(),
            Message::Picker(action) => {
                if let Some(picker) = &mut self.picker {
                    let new_folder = matches!(action, PickerAction::NewFolder);
                    let reset_scroll = matches!(
                        action,
                        PickerAction::Page(_)
                            | PickerAction::Hidden
                            | PickerAction::Filter(_)
                            | PickerAction::View(_)
                    );
                    let task = picker.apply(action);
                    if new_folder && picker.new_folder.is_some() {
                        return task.chain(iced::widget::operation::focus(
                            crate::ui::dialogs::picker::NEW_FOLDER_FIELD,
                        ));
                    }
                    if reset_scroll {
                        return task.chain(iced::widget::operation::snap_to(
                            crate::ui::dialogs::picker::SCROLL,
                            iced::widget::scrollable::RelativeOffset::START,
                        ));
                    }
                    return task;
                }
            }
            Message::PickerScanned(scan) => {
                if let Some(picker) = &mut self.picker
                    && picker.finish(scan)
                {
                    return iced::widget::operation::snap_to(
                        crate::ui::dialogs::picker::SCROLL,
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                }
            }
            Message::PickerScanLost(id) => {
                if let Some(picker) = &mut self.picker {
                    picker.fail_scan(id);
                }
            }
            Message::Preferences if !self.has_modal() => {
                self.history_scroll_y.set(0.0);
                self.settings = Some(Editor::new(
                    self.preferences.clone(),
                    self.graphics,
                    self.category.unwrap_or(self.preferences.default),
                ));
            }
            Message::SettingsPage(page) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                {
                    editor.page = page;
                    return iced::widget::operation::snap_to(
                        crate::ui::dialogs::settings::OPTIONS_SCROLL,
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                }
            }
            Message::SettingsClockFormat(format) => {
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.page == SettingsPage::General)
                {
                    self.edit_preferences(|prefs, _| prefs.clock_format = format);
                }
            }
            Message::SettingsLanguage(value) => {
                self.edit_preferences(|prefs, _| prefs.language = value);
            }
            Message::SettingsTextSize(value) => {
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.page == SettingsPage::Graphics)
                {
                    self.edit_preferences(|prefs, _| prefs.text_size = value);
                }
            }
            Message::SettingsHistoryColumn(index, shown) => {
                self.edit_preferences(|prefs, _| prefs.history_layout.set_column(index, shown));
            }
            Message::SettingsToolbarAction(index, shown) => {
                self.edit_preferences(|prefs, _| prefs.history_layout.set_action(index, shown));
            }
            Message::SettingsAppearance(value) => {
                self.edit_preferences(|prefs, _| prefs.theme = value);
            }
            Message::SettingsConcurrency(limit, value) => {
                if (1..=crate::profile::preferences::MAX_ACTIVE_DOWNLOADS).contains(&value)
                    && self
                        .settings
                        .as_ref()
                        .is_some_and(|editor| editor.page == SettingsPage::Connection)
                {
                    self.edit_preferences(|prefs, _| match limit {
                        Concurrency::Global => prefs.max_active_downloads = value,
                        Concurrency::Host => prefs.max_active_per_host = value,
                        Concurrency::Queue => prefs.max_active_queued = value,
                    });
                }
            }
            Message::SettingsConnections(value) => {
                self.edit_preferences(|prefs, _| prefs.max_connections = value);
            }
            Message::SettingsConnectionNumber(field, draft) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                    && let Some(value) = editor.edit_connection_number(field, draft)
                {
                    self.edit_preferences(|prefs, _| field.apply(prefs, value));
                }
            }
            Message::SettingsSpeedLimitEnabled(enabled) => {
                self.edit_preferences(|prefs, _| prefs.speed_limit_enabled = enabled);
            }
            Message::SettingsQuotaEnabled(enabled) => {
                self.edit_preferences(|prefs, _| prefs.quota_enabled = enabled);
            }
            Message::SettingsQuotaWarning(enabled) => {
                self.edit_preferences(|prefs, _| prefs.quota_warn = enabled);
            }
            Message::SettingsUnits(value) => {
                self.edit_preferences(|prefs, _| prefs.units = value);
            }
            Message::SettingsClipboardAutofill(value) => {
                self.edit_preferences(|prefs, _| prefs.clipboard_autofill = value);
            }
            Message::SettingsPreserveRemoteModified(enabled) if self.download_settings_open() => {
                self.edit_preferences(|prefs, _| prefs.preserve_remote_modified = enabled);
            }
            Message::SettingsResetPartialDirectory if self.download_settings_open() => {
                self.edit_preferences(|prefs, _| prefs.partial_directory = None);
            }
            Message::SettingsNotification(kind, enabled) => {
                self.edit_preferences(|prefs, _| {
                    if kind == NotificationKind::Started {
                        prefs.notification_started = enabled;
                    } else {
                        prefs.notifications[kind.index()] = enabled;
                    }
                });
            }
            Message::SettingsUserAgent(value) => {
                self.edit_preferences(|prefs, _| prefs.user_agent.clone_from(&value));
            }
            Message::SettingsGraphics(value) => {
                let previous = self.preferences.graphics;
                self.edit_preferences(|prefs, _| prefs.graphics = value);
                if let Some(editor) = &mut self.settings {
                    if value == self.graphics || self.preferences.graphics != value {
                        editor.graphics_notice = None;
                    } else if previous != self.preferences.graphics {
                        editor.graphics_notice = Some(Instant::now());
                    }
                }
            }
            Message::GraphicsNoticeExpired(token) => {
                if let Some(editor) = &mut self.settings
                    && editor.graphics_notice == Some(token)
                {
                    editor.graphics_notice = None;
                }
            }
            Message::EditCategory(category) => {
                if self.picker.is_none()
                    && let Some(editor) = &mut self.settings
                {
                    editor.active = category;
                    return iced::widget::operation::snap_to(
                        crate::ui::dialogs::settings::OPTIONS_SCROLL,
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                }
            }
            Message::CategoryName(value) => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).name.clone_from(&value)
                });
            }
            Message::CategoryExtensions(value) => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).extensions.clone_from(&value);
                });
            }
            Message::CategoryFolder(value) => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).folder.clone_from(&value)
                });
            }
            Message::CategoryDefault => {
                self.edit_preferences(|prefs, active| prefs.default = active);
            }
            Message::RememberFolder => {
                let remember = !self.preferences.remember;
                self.edit_preferences(|prefs, _| prefs.set_remember(remember));
            }
            Message::Preferences => {}
            Message::RestartChanged if self.showing_properties && !self.active() => {
                if let Some(entry) = self
                    .selected_entry()
                    .filter(|entry| entry.transfer.state() == State::Failed(Failure::SourceChanged))
                {
                    let id = entry.transfer.id();
                    self.retries.remove(&id);
                    self.showing_properties = false;
                    self.showing_progress = Some(id);
                    return match self.source_for(id) {
                        Some(url) => self.confirm_restart_from_zero(id, url),
                        None => self.open_replacement(id),
                    };
                }
            }
            Message::RestartChanged => {}
            Message::Transfer(id, attempt, notice) => {
                let old_next_id = self.next_id;
                let transfer = self.on_transfer(id, attempt, notice);
                return Task::batch([
                    transfer,
                    self.after_transfer_batch(old_next_id),
                    self.try_ready_site_credentials(),
                ]);
            }
            Message::TransferBatch(id, attempt, notices) => {
                let old_next_id = self.next_id;
                let mut tasks: Vec<_> = notices
                    .into_iter()
                    .map(|notice| self.on_transfer(id, attempt, notice))
                    .collect();
                tasks.push(self.after_transfer_batch(old_next_id));
                tasks.push(self.try_ready_site_credentials());
                return Task::batch(tasks);
            }

            Message::CompletedFilesChecked(results) => self.completed_files_checked(results),
            Message::Select(id) if !self.has_modal() => {
                if let Some(state) = self
                    .entries
                    .iter()
                    .find(|entry| entry.transfer.id() == id)
                    .map(|entry| entry.transfer.state())
                {
                    let completed = state == State::Completed;
                    if !completed && self.selected == Some(id) && self.selected_by_click {
                        self.selected = None;
                        self.selected_by_click = false;
                    } else {
                        self.selected = Some(id);
                        self.selected_by_click = true;
                        if completed
                            || (matches!(state, State::Paused(_)) && self.has_checkpoint(id))
                            || matches!(state, State::Downloading | State::WaitingToRetry)
                        {
                            self.showing_progress = Some(id);
                        }
                    }
                }
            }
            Message::ShowProgress if self.showing_properties && self.selected_entry().is_some() => {
                self.cancel_source_action();
                self.showing_progress = self.selected;
                self.showing_properties = false;
            }
            Message::ToggleProgressDetails if self.showing_progress.is_some() => {
                self.show_progress_details = !self.show_progress_details;
            }
            Message::ShowProgress | Message::ToggleProgressDetails | Message::ProgressRefresh => {}
            Message::ShowProperties if !self.has_modal() && self.selected_entry().is_some() => {
                self.showing_properties = true
            }
            Message::ShowDelete if self.can_delete() => {
                if let Some(entry) = self.selected_entry() {
                    self.delete_prompt = Some(DeletePrompt {
                        id: entry.transfer.id(),
                        name: entry.name.clone(),
                        path: entry.path.clone(),
                        error: false,
                        busy: false,
                        final_file: if self.engine == Engine::Real
                            && entry.transfer.state() == State::Completed
                        {
                            entry.path.as_deref().and_then(|path| {
                                radiance_storage::ConfirmedFile::capture(path)
                                    .ok()
                                    .flatten()
                            })
                        } else {
                            None
                        },
                    });
                }
            }
            Message::DeleteConfirmed => {
                if let Some(prompt) = &mut self.delete_prompt
                    && !prompt.busy
                {
                    prompt.busy = true;
                    prompt.error = false;
                    if let Some(entry) = self
                        .entries
                        .iter()
                        .find(|entry| entry.transfer.id() == prompt.id)
                        && matches!(
                            entry.transfer.state(),
                            State::Downloading | State::WaitingToRetry
                        )
                    {
                        let _ = self.request_stop(PauseReason::Cancelled);
                    }
                    return self.finish_delete_if_ready();
                }
            }
            Message::ReplacementChanged(url) => {
                if let Some(prompt) = &mut self.replacement {
                    prompt.url = url;
                    prompt.invalid = false;
                    prompt.restart_required = false;
                }
            }
            Message::OfferReplacement if self.can_offer_replacement() => {
                if let Some(id) = self.showing_progress {
                    return self.offer_replacement_after_failure(id);
                }
            }
            Message::OfferReplacement => {}
            Message::SubmitReplacement => return self.submit_replacement(),
            Message::Pause if self.can_pause() => return self.request_stop(PauseReason::User),
            Message::Resume
                if self
                    .selected
                    .is_some_and(|id| self.waiting_site_credentials(id)) =>
            {
                return self.open_site_credentials(self.selected.unwrap());
            }
            Message::Resume if self.can_resume() => {
                if let Some(id) = self.selected {
                    self.retries.remove(&id);
                    if self.recoverable.contains(&id)
                        && !self.selected_entry().is_some_and(|entry| {
                            matches!(
                                entry.transfer.state(),
                                State::Failed(Failure::SourceChanged | Failure::InvalidResponse)
                            )
                        })
                    {
                        return self.resume(id);
                    }
                    return match self.source_for(id) {
                        Some(url) => self.confirm_restart_from_zero(id, url),
                        None => self.open_replacement(id),
                    };
                }
            }
            Message::Retry(id, attempt) => return self.retry(id, attempt),
            Message::HistoryScrolled(offset) => self.history_scroll_y.set(offset.max(0.0)),
            Message::Search(value) if !self.has_modal() => {
                self.query = value;
                return self.reset_history_scroll();
            }
            Message::Sort(column) if !self.has_modal() => {
                self.descending = if self.sort == column {
                    !self.descending
                } else {
                    false
                };
                self.sort = column;
                return self.reset_history_scroll();
            }
            Message::Search(_)
            | Message::Sort(_)
            | Message::Select(_)
            | Message::Pause
            | Message::ShowDelete
            | Message::Resume
            | Message::ShowProperties => {}
            Message::Filter(filter) if !self.has_modal() => {
                self.filter = filter;
                return self.reset_history_scroll();
            }
            Message::Category(category) if !self.has_modal() => {
                self.category = category;
                return self.reset_history_scroll();
            }
            Message::ThemeFrame(now) => self.appearance.advance(now),
            Message::Start | Message::BrowseCategory | Message::BrowseDestination => {}
            Message::Filter(_)
            | Message::Category(_)
            | Message::BrowsePartialDirectory
            | Message::SettingsPreserveRemoteModified(_)
            | Message::SettingsResetPartialDirectory
            | Message::DestinationChanged(_)
            | Message::DescriptionChanged(_) => {}
        }
        Task::none()
    }

    fn reset_history_scroll(&mut self) -> Task<Message> {
        self.history_scroll_y.set(0.0);
        if self.selected.is_some() && self.selected_entry().is_none() {
            self.selected = None;
            self.selected_by_click = false;
        }
        iced::widget::operation::snap_to(
            crate::ui::views::HISTORY_SCROLL,
            iced::widget::scrollable::RelativeOffset::START,
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let animation = if self.appearance.animating() {
            iced::window::frames().map(Message::ThemeFrame)
        } else {
            Subscription::none()
        };
        let progress = self.visual_clock(Instant::now());
        let completed_files = self.completed_file_monitor();
        let tray = self.tray_subscription();
        let schedule = self.schedule_timer();
        if !self.has_modal() {
            return Subscription::batch([animation, progress, completed_files, tray, schedule]);
        }
        let modal = iced::event::listen_with(|event, state, _window| match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Message::CloseAdd),
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Tab),
                modifiers,
                ..
            }) if state == iced::event::Status::Ignored => {
                Some(Message::MoveFormFocus(modifiers.shift()))
            }
            _ => None,
        });
        let graphics_notice = self
            .settings
            .as_ref()
            .and_then(|editor| editor.graphics_notice)
            .map_or_else(Subscription::none, |token| {
                iced::time::every(GRAPHICS_NOTICE_TIME)
                    .with(token)
                    .map(|(token, _)| Message::GraphicsNoticeExpired(token))
            });
        Subscription::batch([
            animation,
            modal,
            progress,
            completed_files,
            graphics_notice,
            tray,
            schedule,
        ])
    }
}
