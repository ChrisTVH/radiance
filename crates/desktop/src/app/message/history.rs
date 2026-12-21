//! Update the history list, selection, and progress details.

use super::super::{App, State, Task};
use super::Message;

impl App {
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

    pub(super) fn update_history(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::CompletedFilesChecked(results) => self.completed_files_checked(results),
            Message::Select(id) if !self.has_modal() => {
                if let Some(state) = self
                    .entries
                    .iter()
                    .find(|entry| entry.transfer.id() == id)
                    .map(|entry| entry.transfer.state())
                {
                    // Viewing a paused row does not require a checkpoint or
                    // start any transfer work. Do not deselect on reopening.
                    let always_show_progress = matches!(state, State::Completed | State::Paused(_));
                    if !always_show_progress && self.selected == Some(id) && self.selected_by_click
                    {
                        self.selected = None;
                        self.selected_by_click = false;
                    } else {
                        self.selected = Some(id);
                        self.selected_by_click = true;
                        if always_show_progress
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
            Message::Filter(filter) if !self.has_modal() => {
                self.filter = filter;
                return self.reset_history_scroll();
            }
            Message::Category(category) if !self.has_modal() => {
                self.category = category;
                return self.reset_history_scroll();
            }
            Message::Search(_)
            | Message::Sort(_)
            | Message::Select(_)
            | Message::ShowProperties
            | Message::Filter(_)
            | Message::Category(_) => {}
            _ => unreachable!("router only passes history messages"),
        }
        Task::none()
    }
}
