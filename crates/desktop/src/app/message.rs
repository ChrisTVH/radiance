use super::destination::refresh_draft_folder;
use super::*;

const GRAPHICS_NOTICE_TIME: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub enum Message {
    ShowAdd,
    CloseAdd,
    BrowseDestination,
    BrowseCategory,
    Picker(PickerAction),
    PickerScanned(Scan),
    PickerScanLost(u64),
    MoveFormFocus(bool),
    UrlChanged(String),
    DestinationChanged(String),
    DescriptionChanged(String),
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
    CheckCompletedFiles,
    CompletedFilesChecked(Option<super::completed_files::CheckResults>),
    Preferences,
    SettingsPage(SettingsPage),
    SettingsLanguage(Option<Language>),
    SettingsAppearance(Appearance),
    SettingsConnections(ConnectionLimit),
    SettingsUnits(ByteUnits),
    SettingsUserAgent(String),
    SettingsGraphics(crate::graphics::Backend),
    GraphicsNoticeExpired(Instant),
    EditCategory(Category),
    CategoryName(String),
    CategoryExtensions(String),
    CategoryFolder(String),
    CategoryDefault,
    RememberFolder,
    RestartChanged,
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never include form values, which may contain signed download URLs.
        f.write_str(match self {
            Self::ShowAdd => "ShowAdd",
            Self::CloseAdd => "CloseAdd",
            Self::BrowseDestination => "BrowseDestination",
            Self::BrowseCategory => "BrowseCategory",
            Self::Picker(_) => "Picker",
            Self::PickerScanned(_) => "PickerScanned",
            Self::PickerScanLost(_) => "PickerScanLost",
            Self::MoveFormFocus(_) => "MoveFormFocus",
            Self::UrlChanged(_) => "UrlChanged",
            Self::DestinationChanged(_) => "DestinationChanged",
            Self::DescriptionChanged(_) => "DescriptionChanged",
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
            Self::CheckCompletedFiles => "CheckCompletedFiles",
            Self::CompletedFilesChecked(_) => "CompletedFilesChecked",
            Self::Preferences => "Preferences",
            Self::SettingsPage(_) => "SettingsPage",
            Self::SettingsLanguage(_) => "SettingsLanguage",
            Self::SettingsAppearance(_) => "SettingsAppearance",
            Self::SettingsConnections(_) => "SettingsConnections",
            Self::SettingsUnits(_) => "SettingsUnits",
            Self::SettingsUserAgent(_) => "SettingsUserAgent",
            Self::SettingsGraphics(_) => "SettingsGraphics",
            Self::GraphicsNoticeExpired(_) => "GraphicsNoticeExpired",
            Self::EditCategory(_) => "EditCategory",
            Self::CategoryName(_) => "CategoryName",
            Self::CategoryExtensions(_) => "CategoryExtensions",
            Self::CategoryFolder(_) => "CategoryFolder",
            Self::CategoryDefault => "CategoryDefault",
            Self::RememberFolder => "RememberFolder",
            Self::RestartChanged => "RestartChanged",
        })
    }
}

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ShowAdd if !self.has_modal() && !self.active() => {
                self.draft = Some(Draft {
                    destination: self.preferences.target(self.category),
                    ..Draft::default()
                });
                return iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD);
            }
            Message::ShowAdd => {}
            Message::CloseAdd => {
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
                    return if self.draft.is_some() {
                        iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD)
                    } else {
                        Task::none()
                    };
                }
                self.draft = None;
                self.showing_properties = false;
                self.showing_progress = None;
                self.settings = None;
            }
            Message::MoveFormFocus(previous)
                if self.draft.is_some()
                    || self.settings.is_some()
                    || self.replacement.is_some() =>
            {
                return if previous {
                    iced::widget::operation::focus_previous()
                } else {
                    iced::widget::operation::focus_next()
                };
            }
            Message::MoveFormFocus(_) => {}
            Message::UrlChanged(value) => {
                if let Some(draft) = &mut self.draft {
                    draft.url = value;
                    refresh_draft_folder(draft, &self.preferences, self.category);
                }
            }
            Message::DestinationChanged(value) => {
                if let Some(draft) = &mut self.draft {
                    draft.destination = value;
                    draft.destination_user_set = !draft.destination.is_empty();
                }
            }
            Message::DescriptionChanged(value) => {
                if let Some(draft) = &mut self.draft {
                    draft.description = value;
                }
            }
            Message::DraftCategory(category) if self.picker.is_none() => {
                if let Some(draft) = &mut self.draft {
                    draft.category = category;
                    refresh_draft_folder(draft, &self.preferences, self.category);
                }
            }
            Message::RememberDraftCategoryFolder if self.picker.is_none() => {
                if let Some(draft) = &mut self.draft {
                    draft.remember_category_folder = !draft.remember_category_folder;
                }
            }
            Message::DraftCategory(_) | Message::RememberDraftCategoryFolder => {}
            Message::Start
                if self.picker.is_none() && self.draft.as_ref().is_some_and(Draft::can_submit) =>
            {
                if self
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.destination.is_empty() && draft.valid_url())
                {
                    return self.open_picker(Purpose::Save { start_after: true });
                }
                return self.start();
            }
            Message::BrowseDestination if self.picker.is_none() => {
                if let Some(draft) = &self.draft {
                    let purpose = if draft.destination.is_empty() {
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
                self.history_scroll_y = 0.0;
                self.settings = Some(Editor {
                    values: self.preferences.clone(),
                    graphics: self.graphics,
                    graphics_notice: None,
                    page: SettingsPage::General,
                    active: self.category.unwrap_or(self.preferences.default),
                    write_error: false,
                });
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
            Message::SettingsLanguage(value) => {
                self.edit_preferences(|prefs, _| prefs.language = value);
            }
            Message::SettingsAppearance(value) => {
                self.edit_preferences(|prefs, _| prefs.theme = value);
            }
            Message::SettingsConnections(value) => {
                self.edit_preferences(|prefs, _| prefs.max_connections = value);
            }
            Message::SettingsUnits(value) => {
                self.edit_preferences(|prefs, _| prefs.units = value);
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
            Message::Transfer(id, attempt, notice) => return self.on_transfer(id, attempt, notice),
            Message::TransferBatch(id, attempt, notices) => {
                let tasks: Vec<_> = notices
                    .into_iter()
                    .map(|notice| self.on_transfer(id, attempt, notice))
                    .collect();
                return Task::batch(tasks);
            }

            Message::CheckCompletedFiles => return self.check_completed_files(),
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
                        if completed {
                            return self.check_completed_files();
                        }
                    }
                }
            }
            Message::ShowProgress if self.showing_properties && self.selected_entry().is_some() => {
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
                        self.request_stop(PauseReason::Cancelled);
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
            Message::Pause if self.can_pause() => self.request_stop(PauseReason::User),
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
            Message::HistoryScrolled(offset) => self.history_scroll_y = offset.max(0.0),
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
            Message::Filter(_) | Message::Category(_) => {}
        }
        Task::none()
    }

    fn reset_history_scroll(&mut self) -> Task<Message> {
        self.history_scroll_y = 0.0;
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
        let progress = if self.entries.iter().any(|entry| {
            matches!(
                entry.transfer.state(),
                State::Downloading | State::WaitingToRetry
            )
        }) {
            iced::time::every(Duration::from_millis(450)).map(|_| Message::ProgressRefresh)
        } else {
            Subscription::none()
        };
        let completed_files = if self.has_completed_paths() {
            iced::time::every(Duration::from_secs(5)).map(|_| Message::CheckCompletedFiles)
        } else {
            Subscription::none()
        };
        if !self.has_modal() {
            return Subscription::batch([animation, progress, completed_files]);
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
        Subscription::batch([animation, modal, progress, completed_files, graphics_notice])
    }
}
