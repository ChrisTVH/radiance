use super::{App, Draft, Message};
use iced::Task;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_BATCH_BYTES: usize = 256 * 1024;
static NEXT_BATCH_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct BatchSummary {
    pub valid: usize,
    pub invalid: usize,
    pub duplicates: usize,
    pub limited: usize,
}

#[derive(Default)]
pub(super) struct BatchInput {
    entries: Vec<(u64, String)>,
    summary: BatchSummary,
    bytes: usize,
    clipboard_request: Option<u64>,
}

impl BatchInput {
    fn add(&mut self, text: &str) {
        self.summary = BatchSummary::default();
        if text.len() > MAX_BATCH_BYTES {
            self.summary.valid = self.entries.len();
            self.summary.limited = 1;
            return;
        }
        let key = |url: &str| url.find('#').unwrap_or(url.len());
        let mut seen: HashSet<_> = self
            .entries
            .iter()
            .map(|(_, url)| url[..key(url)].to_owned())
            .collect();
        for url in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if !crate::profile::sources::valid_url(url) {
                self.summary.invalid += 1;
            // Fragments never reach the server; query strings stay intact.
            } else if seen.contains(&url[..key(url)]) {
                self.summary.duplicates += 1;
            } else if self.entries.len() == crate::profile::scheduled::MAX_SCHEDULED
                || self.bytes + url.len() > MAX_BATCH_BYTES
            {
                self.summary.limited += 1;
            } else {
                seen.insert(url[..key(url)].to_owned());
                self.entries.push((
                    NEXT_BATCH_TOKEN.fetch_add(1, Ordering::Relaxed),
                    url.to_owned(),
                ));
                self.bytes += url.len();
            }
        }
        self.summary.valid = self.entries.len();
    }

    fn remove(&mut self, id: u64) -> bool {
        let Some(index) = self.entries.iter().position(|(key, _)| *key == id) else {
            return false;
        };
        let (_, url) = self.entries.remove(index);
        self.bytes -= url.len();
        self.summary.valid = self.entries.len();
        true
    }
}

impl Draft {
    pub(crate) fn enable_batch(&mut self) {
        self.batch_input = BatchInput::default();
        self.batch_input.add(self.url.trim());
        self.batch = Some(String::new());
    }

    pub(crate) fn batch_summary(&self) -> BatchSummary {
        self.batch_input.summary
    }

    pub(crate) fn batch_links(&self) -> impl Iterator<Item = (u64, &str)> {
        self.batch_input
            .entries
            .iter()
            .map(|(id, url)| (*id, url.as_str()))
    }

    pub(super) fn cancel_batch_paste(&mut self) {
        self.batch_input.clipboard_request = None;
    }

    pub(super) fn requires_queue_folder(&self) -> bool {
        self.batch.is_some()
            || self
                .schedule
                .as_ref()
                .is_some_and(|form| form.recurrence() != super::schedule_time::Recurrence::Once)
    }

    pub(super) fn preview_url(&self) -> &str {
        if self.batch.is_some() {
            self.batch_links().next().map_or("", |(_, url)| url)
        } else {
            self.url.trim()
        }
    }
}

impl App {
    fn refresh_batch_destination(&mut self) -> Task<Message> {
        if let Some(draft) = &mut self.draft {
            super::destination::refresh_draft_folder(draft, &self.preferences, self.category);
        }
        self.refresh_draft_destination_preview()
    }

    fn editable_batch(&mut self) -> Option<&mut Draft> {
        if self.picker.is_some() || self.schedule_editor.is_some() {
            return None;
        }
        self.draft.as_mut().filter(|draft| draft.batch.is_some())
    }

    pub(super) fn toggle_batch(&mut self) -> Task<Message> {
        if self.picker.is_some() || self.schedule_editor.is_some() {
            return Task::none();
        }
        let Some(draft) = self.draft.as_mut().filter(|draft| draft.schedule_available) else {
            return Task::none();
        };
        draft.clipboard_request = None;
        draft.schedule_issue = None;
        let field = if draft.batch.take().is_some() {
            draft.batch_input = BatchInput::default();
            crate::ui::dialogs::URL_FIELD
        } else {
            draft.enable_batch();
            crate::ui::dialogs::BATCH_LINK_FIELD
        };
        Task::batch([
            self.refresh_batch_destination(),
            iced::widget::operation::focus(field),
        ])
    }

    pub(super) fn change_batch_input(&mut self, value: String) {
        if value.len() <= MAX_BATCH_BYTES
            && !value.chars().any(char::is_control)
            && let Some(draft) = self.editable_batch()
        {
            draft.batch = Some(value);
        }
    }

    pub(super) fn add_batch_input(&mut self) -> Task<Message> {
        let Some(draft) = self.editable_batch() else {
            return Task::none();
        };
        let field = draft.batch.as_mut().expect("editable batch");
        let first = draft.batch_input.entries.first().map(|row| row.0);
        draft.batch_input.add(field);
        if draft.batch_input.summary.invalid == 0 && draft.batch_input.summary.limited == 0 {
            field.clear();
        }
        draft.schedule_issue = None;
        if draft.batch_input.entries.first().map(|row| row.0) != first {
            self.refresh_batch_destination()
        } else {
            Task::none()
        }
    }

    pub(super) fn request_batch_paste(&mut self) -> Task<Message> {
        let Some(draft) = self.editable_batch() else {
            return Task::none();
        };
        let token = NEXT_BATCH_TOKEN.fetch_add(1, Ordering::Relaxed);
        draft.batch_input.clipboard_request = Some(token);
        // TextInput removes newlines before its paste hook; read the untouched
        // clipboard to preserve one URL per line.
        iced::clipboard::read().map(move |text| Message::BatchPasted(token, text))
    }

    pub(super) fn finish_batch_paste(&mut self, token: u64, text: Option<String>) -> Task<Message> {
        let can_edit = self.picker.is_none() && self.schedule_editor.is_none();
        let Some(draft) = self.draft.as_mut().filter(|draft| draft.batch.is_some()) else {
            return Task::none();
        };
        if draft.batch_input.clipboard_request != Some(token) {
            return Task::none();
        }
        draft.batch_input.clipboard_request = None;
        if can_edit && let Some(text) = text {
            return self.add_batch_clipboard_text(&text);
        }
        Task::none()
    }

    pub(super) fn paste_batch_from_menu(&mut self, text: &str) -> Task<Message> {
        let Some(draft) = self.editable_batch() else {
            return Task::none();
        };
        // A newer, direct paste supersedes a pending paste read.
        draft.batch_input.clipboard_request = None;
        self.add_batch_clipboard_text(text)
    }

    fn add_batch_clipboard_text(&mut self, text: &str) -> Task<Message> {
        let Some(draft) = self.editable_batch() else {
            return Task::none();
        };
        let first = draft.batch_input.entries.first().map(|row| row.0);
        draft.batch_input.add(text);
        draft.schedule_issue = None;
        if draft.batch_input.entries.first().map(|row| row.0) != first {
            self.refresh_batch_destination()
        } else {
            Task::none()
        }
    }

    pub(super) fn remove_batch_link(&mut self, id: u64) -> Task<Message> {
        if let Some(draft) = self.editable_batch() {
            let was_first = draft
                .batch_input
                .entries
                .first()
                .is_some_and(|row| row.0 == id);
            if draft.batch_input.remove(id) {
                draft.schedule_issue = None;
                if was_first {
                    return self.refresh_batch_destination();
                }
            }
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_paste_preserves_lines_and_supersedes_a_pending_clipboard_read() {
        use crate::runtime::worker::Engine;
        let mut app = App::with_profile(Engine::Real, None);
        let mut draft = Draft::default();
        draft.enable_batch();
        app.draft = Some(draft);
        let _ = app.update(Message::BatchPaste);
        let token = app
            .draft
            .as_ref()
            .unwrap()
            .batch_input
            .clipboard_request
            .unwrap();
        let _ = app.update(Message::BatchPasteFromMenu(
            "https://example.test/one.zip\nhttps://example.test/two.zip".into(),
        ));
        let _ = app.update(Message::BatchPasted(
            token,
            Some("https://example.test/late.zip".into()),
        ));
        let urls = app
            .draft
            .as_ref()
            .unwrap()
            .batch_links()
            .map(|(_, url)| url)
            .collect::<Vec<_>>();
        assert_eq!(
            urls,
            [
                "https://example.test/one.zip",
                "https://example.test/two.zip"
            ]
        );
    }

    #[test]
    fn paste_keeps_first_valid_url_and_removes_by_stable_id() {
        let mut batch = BatchInput::default();
        batch.add("\n https://example.com/a?x=1#one\r\n\nhttps://example.com/a?x=1#two\nhttps://example.com/a?x=2\nfile:///tmp/x\nnot-a-url\n");
        assert_eq!(
            batch.summary,
            BatchSummary {
                valid: 2,
                invalid: 2,
                duplicates: 1,
                limited: 0
            },
        );
        assert_eq!(batch.entries[0].1, "https://example.com/a?x=1#one");
        let id = batch.entries[0].0;
        assert!(batch.remove(id));
        assert!(!batch.remove(id));
        assert_eq!(batch.entries[0].1, "https://example.com/a?x=2");
        batch.add("https://example.com/a?x=1");
        assert_ne!(batch.entries[1].0, id);
        assert_eq!(batch.summary.valid, 2);
    }

    #[test]
    fn batch_folder_follows_the_first_row_unless_chosen_manually() {
        use crate::{profile::formats::Category, runtime::worker::Engine};
        let mut app = App::with_profile(Engine::Real, None);
        app.preferences.rule_mut(Category::Document).folder = "/tmp".into();
        app.preferences.rule_mut(Category::Music).folder = "/".into();
        app.draft = Some(Draft {
            schedule_available: true,
            ..Draft::default()
        });
        let _ = app.update(Message::ToggleBatch);
        let _ = app.update(Message::BatchPaste);
        let token = app
            .draft
            .as_ref()
            .unwrap()
            .batch_input
            .clipboard_request
            .unwrap();
        let _ = app.update(Message::BatchPasted(
            token,
            Some("https://example.test/manual.pdf\nhttps://example.test/song.mp3".into()),
        ));
        let draft = app.draft.as_ref().unwrap();
        assert_eq!(draft.destination, "/tmp");
        let first = draft.batch_links().next().unwrap().0;
        let _ = app.update(Message::RemoveBatchLink(first));
        assert_eq!(app.draft.as_ref().unwrap().destination, "/");
        let _ = app.update(Message::DestinationChanged("/my/folder".into()));
        let first = app.draft.as_ref().unwrap().batch_links().next().unwrap().0;
        let _ = app.update(Message::RemoveBatchLink(first));
        let _ = app.update(Message::BatchChanged("https://example.test/two.pdf".into()));
        let _ = app.update(Message::BatchAddLink);
        assert_eq!(app.draft.as_ref().unwrap().destination, "/my/folder");
    }

    #[test]
    fn rejects_input_beyond_the_budget_without_removing_prior_rows() {
        let mut batch = BatchInput::default();
        batch.add("https://example.com/example");
        batch.add(&"x".repeat(MAX_BATCH_BYTES + 1));
        assert_eq!(batch.summary.valid, 1);
        assert_eq!(batch.summary.limited, 1);
    }
    #[test]
    fn clipboard_result_preserves_lines_and_cannot_affect_a_new_draft() {
        use crate::runtime::worker::Engine;
        let mut app = App::with_profile(Engine::Real, None);
        let mut draft = Draft::default();
        draft.enable_batch();
        app.draft = Some(draft);
        let _ = app.update(Message::BatchPaste);
        let token = app
            .draft
            .as_ref()
            .unwrap()
            .batch_input
            .clipboard_request
            .unwrap();
        let _ = app.update(Message::BatchPasted(
            token,
            Some("https://example.com/one.zip\r\nhttps://example.com/two.zip?secret=kept".into()),
        ));
        assert_eq!(
            app.draft
                .as_ref()
                .unwrap()
                .batch_links()
                .map(|(_, url)| url)
                .collect::<Vec<_>>(),
            [
                "https://example.com/one.zip",
                "https://example.com/two.zip?secret=kept",
            ]
        );
        assert!(!app.active() && app.schedule_queue.is_empty());
        let mut draft = Draft::default();
        draft.enable_batch();
        app.draft = Some(draft);
        let _ = app.update(Message::BatchPasted(
            token,
            Some("https://example.com/late.zip".into()),
        ));
        assert_eq!(app.draft.as_ref().unwrap().batch_summary().valid, 0);
    }
}
