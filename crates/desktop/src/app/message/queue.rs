//! Handle batching, schedule editing, and queue events.

use super::super::{App, DownloadId, Task};
use super::Message;

impl App {
    pub(super) fn update_queue(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ToggleSchedule => return self.toggle_schedule(),
            Message::ToggleBatch => return self.toggle_batch(),
            Message::BatchChanged(value) => self.change_batch_input(value),
            Message::BatchPaste => return self.request_batch_paste(),
            Message::BatchPasteFromMenu(text) => return self.paste_batch_from_menu(&text),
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
                    self.run_scheduled_due_at(super::super::scheduled::now_seconds()),
                ]);
            }
            _ => unreachable!("router only passes queue messages"),
        }
        Task::none()
    }
}
