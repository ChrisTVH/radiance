use super::*;
use crate::profile::notification_sounds::{Choice, NotificationSounds};
use crate::runtime::notifications::NotificationKind;
use crate::ui::dialogs::settings::{Concurrency, ConnectionField, ProxyAction};

mod credentials;
mod draft;
mod history;
mod queue;
mod settings;
mod transfers;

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
    #[cfg(all(feature = "browser", target_os = "linux"))]
    ToggleBrowser,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    HideBrowser,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    ExpandBrowser,
    ToggleSingleAttempt,
    ToggleSchedule,
    ToggleBatch,
    BatchChanged(String),
    BatchPaste,
    BatchPasteFromMenu(String),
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
    DismissModal(u64, (u8, Option<DownloadId>, u64)),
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
    #[cfg(all(feature = "browser", target_os = "linux"))]
    NativeReceiptRecovered(DownloadId, Option<radiance_storage::NativePublication>),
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
    #[cfg(all(feature = "browser", target_os = "linux"))]
    BrowseReplacement,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    CancelBrowserReplacement,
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
    PreferencesPage(SettingsPage),
    SettingsPage(SettingsPage),
    SettingsIndex,
    SettingsLanguage(Option<LanguageId>),
    SettingsTheme(Option<ThemeId>),
    RefreshPresentation,
    PresentationLoaded(u64, super::presentation::PresentationResources),
    BrowserProfileWritten(u64, Box<super::browser_profiles::WriteResult>),
    BrowserUploadHistoryRead(u64, u64, Box<super::browser_profiles::UploadResult>),
    SettingsBrowserProfile(crate::ui::dialogs::settings::ProfileAction),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    SettingsBrowserSecurity(crate::ui::dialogs::settings::BrowserSecurityAction),
    BrowserSecurityFinished(u64, Box<super::browser_security::CatalogResult>),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    BrowserReplacementOriginLoaded(
        u64,
        Box<Result<Option<radiance_desktop::browser_bridge::BrowserOrigin>, ()>>,
    ),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    BrowserReplacementOfferChecked(
        u64,
        Box<Result<Option<radiance_desktop::browser_bridge::BrowserOrigin>, ()>>,
    ),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    SettingsBrowserEnabled(bool),
    #[cfg(all(feature = "browser", feature = "browser-gpu", target_os = "linux"))]
    SettingsBrowserGpu(bool),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    SettingsBrowserMemorySaver(bool),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    SettingsBrowserSearchEngine(radiance_browser::SearchEngine),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    SettingsBrowserMemoryMode(crate::profile::preferences::BrowserMemoryMode),
    #[cfg(all(feature = "browser", target_os = "linux"))]
    SettingsBrowserShortcut(crate::ui::dialogs::settings::ShortcutEdit),
    SettingsClockFormat(super::schedule_time::ClockFormat),
    SettingsAutostart(bool),
    SettingsConnections(ConnectionLimit),
    SettingsProxy(ProxyAction),
    SettingsConcurrency(Concurrency, u8),
    SettingsConnectionNumber(ConnectionField, String),
    SettingsSpeedLimitEnabled(bool),
    SettingsQuotaEnabled(bool),
    SettingsQuotaWarning(bool),
    SettingsUnits(ByteUnits),
    SettingsUserAgent(String),
    SettingsClipboardAutofill(bool),
    SettingsStorageMode(radiance_storage::StorageMode),
    SettingsPreserveRemoteModified(bool),
    SettingsResetPartialDirectory,
    SettingsNotification(NotificationKind, bool),
    SettingsNotificationSound(NotificationKind, Choice),
    ToggleNotificationSoundEditor(NotificationKind),
    ToggleNotificationSoundChoices(NotificationKind),
    BrowseNotificationSound(NotificationKind),
    NotificationSoundImported(u64, Option<Box<NotificationSounds>>),
    SettingsMinimizeToTray(bool),
    Quit,
    TrayEvent(crate::runtime::tray::Event),
    TrayStartupTimeout,
    TrayWindow(iced::window::Id, iced::window::Event),
    TrayProbe,
    TrayFrame,
    TraySummaryTick,
    TrayMinimized(iced::window::Id, Option<bool>),
    TrayWindowReady(iced::window::Id),
    TestNotification,
    TestNotificationSound(NotificationKind),
    #[cfg(test)]
    NotificationFocus(bool),
    TestNotificationFinished(u64, crate::runtime::notifications::PreviewResult),
    SettingsGraphics(crate::graphics::Backend),
    SettingsTextSize(crate::graphics::TextSize),
    SettingsHistoryColumn(usize, bool),
    SettingsToolbarAction(usize, bool),
    GraphicsNoticeExpired(Instant),
    EditCategory(Category),
    CategoryExtensions(String),
    CategoryFolder(String),
    CategoryDefault,
    RememberFolder,
    RestartChanged,
    CopyOriginalLink,
    OpenDownloadLocation,
    RedownloadMissing,
    SourceActionResolved(u64, super::source_actions::Resolution),
    SourceCopyDelivered(std::sync::Arc<std::fs::File>),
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
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::ToggleBrowser => "ToggleBrowser",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::HideBrowser => "HideBrowser",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::ExpandBrowser => "ExpandBrowser",
            Self::ToggleSingleAttempt => "ToggleSingleAttempt",
            Self::ToggleSchedule => "ToggleSchedule",
            Self::ToggleBatch => "ToggleBatch",
            Self::BatchChanged(_) => "BatchChanged",
            Self::BatchPaste => "BatchPaste",
            Self::BatchPasteFromMenu(..) => "BatchPasteFromMenu",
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
            Self::DismissModal(..) => "DismissModal",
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
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::NativeReceiptRecovered(..) => "NativeReceiptRecovered",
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
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::BrowseReplacement => "BrowseReplacement",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::CancelBrowserReplacement => "CancelBrowserReplacement",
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
            Self::PreferencesPage(_) => "PreferencesPage",
            Self::SettingsPage(_) => "SettingsPage",
            Self::SettingsIndex => "SettingsIndex",
            Self::SettingsLanguage(_) => "SettingsLanguage",
            Self::SettingsTheme(_) => "SettingsTheme",
            Self::RefreshPresentation => "RefreshPresentation",
            Self::PresentationLoaded(..) => "PresentationLoaded",
            Self::BrowserProfileWritten(..) => "BrowserProfileWritten",
            Self::BrowserUploadHistoryRead(..) => "BrowserUploadHistoryRead",
            Self::SettingsBrowserProfile(_) => "SettingsBrowserProfile",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::SettingsBrowserSecurity(_) => "SettingsBrowserSecurity",
            Self::BrowserSecurityFinished(..) => "BrowserSecurityFinished",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::BrowserReplacementOriginLoaded(..) => "BrowserReplacementOriginLoaded",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::BrowserReplacementOfferChecked(..) => "BrowserReplacementOfferChecked",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::SettingsBrowserEnabled(_) => "SettingsBrowserEnabled",
            #[cfg(all(feature = "browser", feature = "browser-gpu", target_os = "linux"))]
            Self::SettingsBrowserGpu(_) => "SettingsBrowserGpu",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::SettingsBrowserMemorySaver(_) => "SettingsBrowserMemorySaver",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::SettingsBrowserSearchEngine(_) => "SettingsBrowserSearchEngine",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::SettingsBrowserMemoryMode(_) => "SettingsBrowserMemoryMode",
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::SettingsBrowserShortcut(_) => "SettingsBrowserShortcut",
            Self::SettingsClockFormat(_) => "SettingsClockFormat",
            Self::SettingsAutostart(_) => "SettingsAutostart",
            Self::SettingsConnections(_) => "SettingsConnections",
            Self::SettingsProxy(_) => "SettingsProxy",
            Self::SettingsConcurrency(..) => "SettingsConcurrency",
            Self::SettingsConnectionNumber(..) => "SettingsConnectionNumber",
            Self::SettingsSpeedLimitEnabled(_) => "SettingsSpeedLimitEnabled",
            Self::SettingsQuotaEnabled(_) => "SettingsQuotaEnabled",
            Self::SettingsQuotaWarning(_) => "SettingsQuotaWarning",
            Self::SettingsUnits(_) => "SettingsUnits",
            Self::SettingsUserAgent(_) => "SettingsUserAgent",
            Self::SettingsClipboardAutofill(_) => "SettingsClipboardAutofill",
            Self::SettingsStorageMode(_) => "SettingsStorageMode",
            Self::SettingsPreserveRemoteModified(_) => "SettingsPreserveRemoteModified",
            Self::SettingsResetPartialDirectory => "SettingsResetPartialDirectory",
            Self::SettingsNotification(..) => "SettingsNotification",
            Self::SettingsNotificationSound(..) => "SettingsNotificationSound",
            Self::ToggleNotificationSoundEditor(..) => "ToggleNotificationSoundEditor",
            Self::ToggleNotificationSoundChoices(..) => "ToggleNotificationSoundChoices",
            Self::BrowseNotificationSound(..) => "BrowseNotificationSound",
            Self::NotificationSoundImported(..) => "NotificationSoundImported",
            Self::SettingsMinimizeToTray(_) => "SettingsMinimizeToTray",
            Self::Quit => "Quit",
            Self::TrayEvent(_) => "TrayEvent",
            Self::TrayStartupTimeout => "TrayStartupTimeout",
            Self::TrayWindow(..) => "TrayWindow",
            Self::TrayProbe => "TrayProbe",
            Self::TrayFrame => "TrayFrame",
            Self::TraySummaryTick => "TraySummaryTick",
            Self::TrayMinimized(..) => "TrayMinimized",
            Self::TrayWindowReady(_) => "TrayWindowReady",
            Self::TestNotification => "TestNotification",
            Self::TestNotificationSound(..) => "TestNotificationSound",
            #[cfg(test)]
            Self::NotificationFocus(_) => "NotificationFocus",
            Self::TestNotificationFinished(..) => "TestNotificationFinished",
            Self::SettingsGraphics(_) => "SettingsGraphics",
            Self::SettingsTextSize(_) => "SettingsTextSize",
            Self::SettingsHistoryColumn(..) => "SettingsHistoryColumn",
            Self::SettingsToolbarAction(..) => "SettingsToolbarAction",
            Self::GraphicsNoticeExpired(_) => "GraphicsNoticeExpired",
            Self::EditCategory(_) => "EditCategory",
            Self::CategoryExtensions(_) => "CategoryExtensions",
            Self::CategoryFolder(_) => "CategoryFolder",
            Self::CategoryDefault => "CategoryDefault",
            Self::RememberFolder => "RememberFolder",
            Self::RestartChanged => "RestartChanged",
            Self::CopyOriginalLink => "CopyOriginalLink",
            Self::OpenDownloadLocation => "OpenDownloadLocation",
            Self::RedownloadMissing => "RedownloadMissing",
            Self::SourceCopyDelivered(_) => "SourceCopyDelivered",
            Self::SourceActionResolved(..) => "SourceActionResolved",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusShortcut {
    Dismiss,
    Move(bool),
}

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        // A subscription event may arrive after its modal has closed. Never
        // reinterpret that keyboard dismissal as an action on the new view.
        let message = match message {
            Message::DismissModal(serial, scope)
                if self.has_modal()
                    && serial == self.modal_serial
                    && scope == self.accessibility_scope() =>
            {
                Message::CloseAdd
            }
            Message::DismissModal(..) => return Task::none(),
            message => message,
        };
        #[cfg(all(feature = "browser", target_os = "linux"))]
        if self.cancel_browser_read_for_message(&message) {
            return Task::none();
        }
        let previous = self.has_modal().then(|| self.accessibility_scope());
        let task = self.dispatch(message);
        let current = self.has_modal().then(|| self.accessibility_scope());
        if previous != current {
            self.modal_serial = self.modal_serial.wrapping_add(1);
        }
        #[cfg(all(feature = "browser", target_os = "linux"))]
        self.validate_browser_read_intent();
        self.update_tray_activity();
        task
    }

    fn dispatch(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SourceCopyDelivered(guard) => {
                drop(guard);
                return Task::none();
            }
            Message::DismissModal(..) => return Task::none(),
            Message::RefreshPresentation => return self.refresh_presentation(),
            Message::PresentationLoaded(generation, resources) => {
                return self.apply_presentation(generation, resources);
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::CloseAdd if self.browser_offer_checking() && !self.has_modal() => {
                // Escape during offer authentication has the same semantics
                // as closing the waiting banner: keep the manual replacement
                // form, revoke the capture, and let the candidate drain.
                return self.cancel_browser_replacement();
            }
            Message::CloseAdd
                if self
                    .settings
                    .as_ref()
                    .is_some_and(|editor| editor.proxy_draft.authentication.is_some()) =>
            {
                return self
                    .update_settings(Message::SettingsProxy(ProxyAction::CredentialsCancel));
            }
            message @ (Message::OpenSiteCredentials(..)
            | Message::SiteUsernameChanged(..)
            | Message::SitePasswordChanged(..)
            | Message::SiteRememberChanged(..)
            | Message::SiteRememberSessionChanged(..)
            | Message::ToggleSitePassword
            | Message::SiteFocusPassword
            | Message::SiteFieldPressed { .. }
            | Message::SubmitSiteCredentials
            | Message::CloseSiteCredentials
            | Message::ForgetSiteCredentials(..)
            | Message::UseSavedSiteCredentials
            | Message::SitePasswordLoaded(..)
            | Message::SitePasswordStored(..)
            | Message::SitePasswordErased(..)
            | Message::SiteForgetFinished(..)) => return self.update_credentials(message),
            message @ (Message::ToggleSchedule
            | Message::ToggleBatch
            | Message::BatchChanged(..)
            | Message::BatchPaste
            | Message::BatchPasteFromMenu(..)
            | Message::BatchPasted(..)
            | Message::BatchAddLink
            | Message::RemoveBatchLink(..)
            | Message::ScheduleRecurrence(..)
            | Message::EditScheduleTime
            | Message::ApplyScheduleTime
            | Message::CancelScheduleTime
            | Message::ScheduleMonth(..)
            | Message::ScheduleDay(..)
            | Message::ScheduleClock(..)
            | Message::ScheduleMeridiem(..)
            | Message::ShowScheduled
            | Message::ScheduleLabels(..)
            | Message::ScheduleNameChecked(..)
            | Message::CloseScheduled
            | Message::CancelScheduled(..)
            | Message::RetryScheduled(..)
            | Message::ScheduleTick) => return self.update_queue(message),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::NativeReceiptRecovered(id, publication) => {
                return self.finish_native_recovery(id, publication);
            }
            message @ (Message::ShowAdd
            | Message::CloseAdd
            | Message::MoveFormFocus(..)
            | Message::UrlChanged(..)
            | Message::ToggleSingleAttempt
            | Message::ClipboardUrlRead(..)
            | Message::DestinationChanged(..)
            | Message::DraftDestinationProbed(..)
            | Message::DescriptionChanged(..)
            | Message::DraftCategory(..)
            | Message::RememberDraftCategoryFolder
            | Message::Start
            | Message::BrowseDestination
            | Message::BrowseCategory
            | Message::BrowsePartialDirectory
            | Message::Picker(..)
            | Message::PickerScanned(..)
            | Message::PickerScanLost(..)) => return self.update_draft(message),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            message @ (Message::SettingsBrowserEnabled(_)
            | Message::SettingsBrowserMemorySaver(_)
            | Message::SettingsBrowserSearchEngine(_)
            | Message::SettingsBrowserMemoryMode(_)
            | Message::SettingsBrowserShortcut(_)
            | Message::SettingsBrowserSecurity(_)) => return self.update_settings(message),
            #[cfg(all(feature = "browser", feature = "browser-gpu", target_os = "linux"))]
            message @ Message::SettingsBrowserGpu(_) => return self.update_settings(message),
            message @ (Message::SettingsMinimizeToTray(..)
            | Message::Preferences
            | Message::PreferencesPage(..)
            | Message::SettingsPage(..)
            | Message::SettingsIndex
            | Message::SettingsClockFormat(..)
            | Message::SettingsAutostart(..)
            | Message::SettingsLanguage(..)
            | Message::SettingsTheme(..)
            | Message::BrowserProfileWritten(..)
            | Message::BrowserUploadHistoryRead(..)
            | Message::BrowserSecurityFinished(..)
            | Message::SettingsBrowserProfile(..)
            | Message::SettingsTextSize(..)
            | Message::SettingsHistoryColumn(..)
            | Message::SettingsToolbarAction(..)
            | Message::SettingsConcurrency(..)
            | Message::SettingsConnections(..)
            | Message::SettingsProxy(..)
            | Message::SettingsConnectionNumber(..)
            | Message::SettingsSpeedLimitEnabled(..)
            | Message::SettingsQuotaEnabled(..)
            | Message::SettingsQuotaWarning(..)
            | Message::SettingsUnits(..)
            | Message::SettingsClipboardAutofill(..)
            | Message::SettingsStorageMode(..)
            | Message::SettingsPreserveRemoteModified(..)
            | Message::SettingsResetPartialDirectory
            | Message::SettingsNotification(..)
            | Message::SettingsUserAgent(..)
            | Message::SettingsGraphics(..)
            | Message::GraphicsNoticeExpired(..)
            | Message::EditCategory(..)
            | Message::CategoryExtensions(..)
            | Message::CategoryFolder(..)
            | Message::CategoryDefault
            | Message::RememberFolder) => return self.update_settings(message),
            message @ (Message::CopyOriginalLink
            | Message::OpenDownloadLocation
            | Message::RedownloadMissing
            | Message::SourceActionResolved(..)
            | Message::RestartChanged
            | Message::Transfer(..)
            | Message::TransferBatch(..)
            | Message::ShowDelete
            | Message::DeleteConfirmed
            | Message::ReplacementChanged(..)
            | Message::OfferReplacement
            | Message::SubmitReplacement
            | Message::Pause
            | Message::Resume
            | Message::Retry(..)) => return self.update_transfers(message),
            message @ (Message::CompletedFilesChecked(..)
            | Message::Select(..)
            | Message::ShowProgress
            | Message::ToggleProgressDetails
            | Message::ShowProperties
            | Message::HistoryScrolled(..)
            | Message::Search(..)
            | Message::Sort(..)
            | Message::Filter(..)
            | Message::Category(..)
            | Message::ProgressRefresh) => return self.update_history(message),
            #[cfg(test)]
            Message::NotificationFocus(focused) => self.notification_focus(focused),
            Message::Quit => return self.request_shutdown(),
            Message::TrayEvent(event) => return self.tray_event(event),
            Message::TrayStartupTimeout => return self.tray_startup_timeout(),
            Message::TrayWindow(id, event) => return self.tray_window_event(id, event),
            Message::TrayProbe => return self.tray_probe(),
            Message::TrayFrame | Message::TraySummaryTick => {}
            Message::TrayMinimized(id, minimized) => return self.tray_minimized(id, minimized),
            Message::TrayWindowReady(id) => {
                return Task::batch([self.tray_window_ready(id), self.probe_next_schedule_name()]);
            }
            Message::SettingsNotificationSound(kind, choice) => {
                self.set_notification_sound(kind, choice);
            }
            Message::ToggleNotificationSoundEditor(kind) => {
                return self.toggle_notification_sound_editor(kind);
            }
            Message::ToggleNotificationSoundChoices(kind) => {
                return self.toggle_notification_sound_choices(kind);
            }
            Message::BrowseNotificationSound(kind) => return self.browse_notification_sound(kind),
            Message::NotificationSoundImported(serial, imported) => {
                self.finish_notification_sound_import(serial, imported);
            }
            Message::TestNotification => return self.test_notification(None),
            Message::TestNotificationSound(kind) => return self.test_notification(Some(kind)),
            Message::TestNotificationFinished(serial, sent) => {
                self.finish_notification_test(serial, sent);
            }
            Message::ThemeFrame(now) => self.appearance.advance(now),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::BrowseReplacement => {
                return self.begin_browser_replacement();
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::BrowserReplacementOriginLoaded(serial, result) => {
                return self.finish_browser_origin_read(serial, *result);
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::BrowserReplacementOfferChecked(serial, result) => {
                return self.finish_browser_offer_read(serial, *result);
            }
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Message::CancelBrowserReplacement => return self.cancel_browser_replacement(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            message @ (Message::ToggleBrowser | Message::HideBrowser | Message::ExpandBrowser) => {
                if !self.browser_enabled() {
                    self.browser_panel = BrowserPanelMode::Hidden;
                } else if !self.has_modal() {
                    if matches!(message, Message::ToggleBrowser)
                        && self.browser_panel == BrowserPanelMode::Hidden
                    {
                        return self.open_browser_catalog();
                    }
                    self.browser_panel = match (message, self.browser_panel) {
                        (Message::ToggleBrowser, BrowserPanelMode::Hidden)
                        | (Message::ExpandBrowser, BrowserPanelMode::Expanded) => {
                            BrowserPanelMode::Split
                        }
                        (Message::ExpandBrowser, BrowserPanelMode::Split) => {
                            BrowserPanelMode::Expanded
                        }
                        _ => BrowserPanelMode::Hidden,
                    };
                }
            }
        }
        Task::none()
    }

    fn focus_shortcut(
        event: iced::Event,
        state: iced::event::Status,
        modal_open: bool,
    ) -> Option<FocusShortcut> {
        if state != iced::event::Status::Ignored {
            return None;
        }
        match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                modifiers,
                repeat: false,
                ..
            }) if modal_open && modifiers.is_empty() => Some(FocusShortcut::Dismiss),
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Tab),
                modifiers,
                repeat: false,
                ..
            }) if modifiers.is_empty() || modifiers == keyboard::Modifiers::SHIFT => {
                Some(FocusShortcut::Move(modifiers.shift()))
            }
            _ => None,
        }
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
        let focus = if self.shutdown_requested {
            Subscription::none()
        } else if self.has_modal() {
            iced::event::listen_with(|event, state, _| Self::focus_shortcut(event, state, true))
                .with((self.modal_serial, self.accessibility_scope()))
                .map(|((serial, scope), shortcut)| match shortcut {
                    FocusShortcut::Dismiss => Message::DismissModal(serial, scope),
                    FocusShortcut::Move(previous) => Message::MoveFormFocus(previous),
                })
        } else {
            iced::event::listen_with(|event, state, _| {
                match Self::focus_shortcut(event, state, false) {
                    Some(FocusShortcut::Move(previous)) => Some(Message::MoveFormFocus(previous)),
                    _ => None,
                }
            })
        };
        if !self.has_modal() {
            return Subscription::batch([
                animation,
                progress,
                completed_files,
                tray,
                schedule,
                focus,
            ]);
        }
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
            focus,
            progress,
            completed_files,
            graphics_notice,
            tray,
            schedule,
        ])
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    use iced::{Event, event::Status};
    use keyboard::{
        Key, Modifiers,
        key::{Code, Named, Physical},
    };

    fn press(key: Named, code: Code, modifiers: Modifiers, repeat: bool) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: Physical::Code(code),
            modifiers,
            location: keyboard::Location::Standard,
            text: None,
            repeat,
            wayland_keyboard: None,
        })
    }

    #[test]
    fn traversal_requires_an_unconsumed_tab_with_only_optional_shift() {
        for modal in [false, true] {
            for (modifiers, previous) in [(Modifiers::empty(), false), (Modifiers::SHIFT, true)] {
                let event = press(Named::Tab, Code::Tab, modifiers, false);
                assert!(matches!(
                    App::focus_shortcut(event.clone(), Status::Ignored, modal),
                    Some(FocusShortcut::Move(actual)) if previous == actual
                ));
                assert!(App::focus_shortcut(event, Status::Captured, modal).is_none());
            }
            for modifiers in [
                Modifiers::CTRL,
                Modifiers::ALT,
                Modifiers::LOGO,
                Modifiers::CTRL | Modifiers::SHIFT,
            ] {
                assert!(
                    App::focus_shortcut(
                        press(Named::Tab, Code::Tab, modifiers, false),
                        Status::Ignored,
                        modal
                    )
                    .is_none()
                );
            }
            assert!(
                App::focus_shortcut(
                    press(Named::Tab, Code::Tab, Modifiers::empty(), true),
                    Status::Ignored,
                    modal
                )
                .is_none()
            );
        }
    }

    #[test]
    fn stale_escape_does_not_close_a_reopened_add_form() {
        use crate::runtime::worker::{Demo, Engine};
        let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
        let _ = app.update(Message::ShowAdd);
        let serial = app.modal_serial;
        let scope = app.accessibility_scope();
        let _ = app.update(Message::CloseAdd);
        let _ = app.update(Message::ShowAdd);
        assert_eq!(scope, app.accessibility_scope());
        assert_ne!(serial, app.modal_serial);
        let _ = app.update(Message::DismissModal(serial, scope));
        assert!(app.draft.is_some());
        let _ = app.update(Message::DismissModal(
            app.modal_serial,
            app.accessibility_scope(),
        ));
        assert!(app.draft.is_none());
    }

    #[test]
    fn escape_dismisses_only_an_open_modal_when_unconsumed() {
        let escape = press(Named::Escape, Code::Escape, Modifiers::empty(), false);
        assert!(matches!(
            App::focus_shortcut(escape.clone(), Status::Ignored, true),
            Some(FocusShortcut::Dismiss)
        ));
        assert!(App::focus_shortcut(escape.clone(), Status::Ignored, false).is_none());
        assert!(App::focus_shortcut(escape, Status::Captured, true).is_none());
        assert!(
            App::focus_shortcut(
                press(Named::Escape, Code::Escape, Modifiers::SHIFT, false),
                Status::Ignored,
                true,
            )
            .is_none()
        );
    }
}
