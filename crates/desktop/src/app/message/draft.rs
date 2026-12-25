//! Handle the download draft, modal dismissal, and file picker.

use super::super::destination::refresh_draft_folder;
use super::super::{App, Draft, Ordering, Path, PickerAction, Purpose, Task};
use super::Message;
use std::sync::atomic::AtomicU64;

static NEXT_CLIPBOARD_REQUEST: AtomicU64 = AtomicU64::new(0);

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
    /// Open a new explicitly authorized direct-download form. No remote
    /// request is made by opening or editing this draft.
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn open_direct_download(&mut self, url: String) -> Task<Message> {
        if self.shutdown_requested
            || self.has_modal()
            || self.profile.is_none()
            || !self.browser_enabled()
            || !crate::profile::sources::valid_url(&url)
        {
            return Task::none();
        }
        let mut draft = Draft {
            url,
            single_attempt: true,
            direct_locked: true,
            direct_available: true,
            ..Draft::default()
        };
        refresh_draft_folder(&mut draft, &self.preferences, self.category);
        self.draft = Some(draft);
        Task::batch([
            self.refresh_draft_destination_preview(),
            iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD),
        ])
    }

    fn set_draft_url(&mut self, value: String) -> Task<Message> {
        let Some(draft) = &mut self.draft else {
            return Task::none();
        };
        if draft.is_browser_offer() {
            return Task::none();
        }
        draft.clipboard_request = None;
        if draft
            .browser_context
            .as_ref()
            .is_some_and(|context| !context.matches(&value))
        {
            draft.browser_context = None;
        }
        draft.url = value;
        draft.initial_issue = None;
        draft.direct_busy = false;
        refresh_draft_folder(draft, &self.preferences, self.category);
        self.refresh_draft_destination_preview()
    }

    pub(super) fn update_draft(&mut self, message: Message) -> Task<Message> {
        match message {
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
                    direct_available: self.profile.is_some(),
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
                #[cfg(all(feature = "browser", target_os = "linux"))]
                self.discard_replacement_context();
                if self.delete_prompt.take().is_some() || self.replacement.take().is_some() {
                    return Task::none();
                }
                if let Some(picker) = &mut self.picker
                    && picker.new_folder.is_some()
                {
                    return picker.apply(PickerAction::CancelFolder);
                }
                if self.dismiss_browser_upload() {
                    return Task::none();
                }
                if self.picker.take().is_some() {
                    return if let Some(draft) = &self.draft {
                        iced::widget::operation::focus(draft.focus_field())
                    } else {
                        Task::none()
                    };
                }
                if let Some(task) = self.cancel_pending_source_form() {
                    return task;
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
            Message::ToggleSingleAttempt => {
                if self.picker.is_none()
                    && self.schedule_editor.is_none()
                    && let Some(draft) = &mut self.draft
                    && draft.direct_available
                    && !draft.direct_locked
                    && !draft.is_browser_offer()
                    && draft.batch.is_none()
                    && draft.schedule.is_none()
                {
                    draft.single_attempt = !draft.single_attempt;
                    draft.direct_busy = false;
                }
            }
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
                    } else if draft.destination.is_empty() || draft.is_browser_offer() {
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
            Message::Start
            | Message::BrowseCategory
            | Message::BrowseDestination
            | Message::BrowsePartialDirectory
            | Message::DestinationChanged(_)
            | Message::DescriptionChanged(_) => {}
            _ => unreachable!("router only passes draft messages"),
        }
        Task::none()
    }
}
