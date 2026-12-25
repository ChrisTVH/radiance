//! Edit a scheduled occurrence without changing the active draft.
use super::*;
impl App {
    pub(in crate::app) fn toggle_schedule(&mut self) -> Task<Message> {
        if self.picker.is_some() || self.schedule_editor.is_some() {
            return Task::none();
        }
        let Some(draft) = self
            .draft
            .as_mut()
            .filter(|draft| draft.schedule_available && !draft.single_attempt)
        else {
            return Task::none();
        };
        if draft.schedule.take().is_some() {
            draft.schedule_issue = None;
            Task::none()
        } else {
            self.open_schedule_editor()
        }
    }

    pub(in crate::app) fn open_schedule_editor(&mut self) -> Task<Message> {
        if self.picker.is_some() || self.schedule_editor.is_some() {
            return Task::none();
        }
        let Some(draft) = self
            .draft
            .as_mut()
            .filter(|draft| draft.schedule_available && !draft.single_attempt)
        else {
            return Task::none();
        };
        draft.clipboard_request = None;
        draft.cancel_batch_paste();
        let format = self.preferences.clock_format;
        self.schedule_editor = Some(if let Some(mut form) = draft.schedule.clone() {
            form.reformat(format);
            form
        } else {
            schedule_time::ScheduleForm::new(format)
        });
        self.schedule_editor_invalid = false;
        if let Some(form) = &mut self.schedule_editor {
            form.normalize_clock();
        }
        let field = crate::ui::dialogs::schedule::HOURS_FIELD;
        iced::widget::operation::focus(field)
            .chain(iced::widget::operation::select_range(field, 3, 5))
    }

    pub(in crate::app) fn edit_schedule(
        &mut self,
        change: impl FnOnce(&mut schedule_time::ScheduleForm),
    ) {
        if let Some(form) = &mut self.schedule_editor {
            change(form);
            self.schedule_editor_invalid = false;
        }
    }

    pub(in crate::app) fn apply_schedule_editor(&mut self) -> Task<Message> {
        let Some(form) = &self.schedule_editor else {
            return Task::none();
        };
        if form.unix_seconds().is_none() {
            self.schedule_editor_invalid = true;
            return Task::none();
        }
        if let Some(draft) = &mut self.draft {
            let mut accepted = self.schedule_editor.take();
            if let Some(form) = &mut accepted {
                form.normalize_clock();
            }
            draft.schedule = accepted;
            draft.schedule_issue = None;
        }
        self.close_schedule_editor()
    }

    pub(in crate::app) fn close_schedule_editor(&mut self) -> Task<Message> {
        self.schedule_editor = None;
        self.schedule_editor_invalid = false;
        if let Some(draft) = &self.draft {
            let field = draft.focus_field();
            iced::widget::operation::focus(field)
        } else {
            Task::none()
        }
    }
}
