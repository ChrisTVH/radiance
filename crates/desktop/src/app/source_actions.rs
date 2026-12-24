use super::{
    App, Destination, DownloadId, Draft, Engine, Entry, Message, PathBuf, Task,
    completed_files::{Availability, inspect},
};
use crate::profile::sources;
use iced::futures::channel::oneshot;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Copy,
    Download,
}

#[derive(Clone)]
pub enum Resolution {
    Copy(Option<String>),
    Download {
        target: PathBuf,
        availability: Availability,
        url: Option<String>,
        destination: Option<Destination>,
    },
    Cancelled,
}

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    pending: Option<(u64, DownloadId, Action)>,
    copied: Option<bool>,
}

impl App {
    pub(crate) fn source_action_pending(&self) -> bool {
        self.source_actions.pending.is_some()
    }

    pub(crate) fn original_link_feedback(&self) -> Option<&str> {
        let catalog = self.language.catalog();
        self.source_actions.copied.map(|copied| {
            if copied {
                catalog.original_link_copied.as_ref()
            } else {
                catalog.original_link_missing.as_ref()
            }
        })
    }

    pub(super) fn cancel_source_action(&mut self) {
        self.source_actions.pending = None;
        self.source_actions.copied = None;
    }

    pub(crate) fn is_missing_completed(&self, entry: &Entry) -> bool {
        self.completed_file_availability(entry) == Some(Availability::Missing)
    }

    pub(crate) fn can_redownload_completed(&self, entry: &Entry) -> bool {
        self.is_missing_completed(entry)
            && !self.shutdown_requested
            && (!self.active() || self.schedule_owner.is_some())
            && !self.source_action_pending()
            && self.delete_prompt.is_none()
            && self.replacement.is_none()
    }

    fn original_link_dialog_is_visible(&self) -> bool {
        self.showing_properties
            && self.showing_progress.is_none()
            && self.draft.is_none()
            && self.settings.is_none()
            && self.picker.is_none()
            && self.delete_prompt.is_none()
            && self.replacement.is_none()
    }

    pub(super) fn copy_original_link(&mut self) -> Task<Message> {
        if !self.original_link_dialog_is_visible() || self.source_action_pending() {
            return Task::none();
        }
        let Some(id) = self.selected_entry().map(|entry| entry.transfer.id()) else {
            return Task::none();
        };
        let in_memory = self.original_sources.get(&id).cloned();
        let profile = self.profile.clone();
        self.begin_source_action(id, Action::Copy, move || {
            Resolution::Copy(
                in_memory.or_else(|| sources::load_original(profile.as_ref()?, id).ok().flatten()),
            )
        })
    }

    pub(super) fn redownload_missing(&mut self) -> Task<Message> {
        let Some(entry) = self
            .progress_entry()
            .filter(|entry| self.can_redownload_completed(entry))
        else {
            return Task::none();
        };
        let Some(target) = entry.path.clone() else {
            return Task::none();
        };
        let id = entry.transfer.id();
        let profile = self.profile.clone();
        let current = self.sources.get(&id).cloned();
        self.begin_source_action(id, Action::Download, move || {
            let availability = inspect(&target);
            let url = current.or_else(|| sources::load(profile.as_ref()?, id).ok().flatten());
            let destination = (availability == Availability::Missing
                && target.parent().is_some_and(|parent| parent.is_dir()))
            .then(|| super::resolve_destination(url.as_deref()?, target.to_str()?))
            .flatten()
            .filter(|choice| choice.explicit_file() == Some(target.as_path()));
            Resolution::Download {
                target,
                availability,
                url,
                destination,
            }
        })
    }

    fn begin_source_action(
        &mut self,
        id: DownloadId,
        action: Action,
        lookup: impl FnOnce() -> Resolution + Send + 'static,
    ) -> Task<Message> {
        self.source_actions.serial = self.source_actions.serial.wrapping_add(1);
        let serial = self.source_actions.serial;
        self.source_actions.pending = Some((serial, id, action));
        self.source_actions.copied = None;
        let (sender, receiver) = oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("radiance-source-action".into())
            .spawn(move || {
                let _ = sender.send(lookup());
            });
        Task::perform(receiver, move |result| {
            Message::SourceActionResolved(serial, result.unwrap_or(Resolution::Cancelled))
        })
    }

    pub(super) fn finish_source_action(
        &mut self,
        serial: u64,
        result: Resolution,
    ) -> Task<Message> {
        let Some((current, id, action)) = self.source_actions.pending else {
            return Task::none();
        };
        if current != serial {
            return Task::none();
        }
        self.source_actions.pending = None;
        match result {
            Resolution::Copy(source)
                if action == Action::Copy
                    && self.original_link_dialog_is_visible()
                    && self.selected == Some(id) =>
            {
                self.source_actions.copied = Some(source.is_some());
                source.map_or_else(Task::none, iced::clipboard::write)
            }
            Resolution::Download {
                target,
                availability,
                url,
                destination,
            } if action == Action::Download
                && self.showing_progress == Some(id)
                && self.delete_prompt.is_none()
                && self.replacement.is_none() =>
            {
                let Some(entry) = self.progress_entry().filter(|entry| {
                    self.can_redownload_completed(entry) && entry.path.as_ref() == Some(&target)
                }) else {
                    return Task::none();
                };
                if availability != Availability::Missing {
                    // The original was restored, replaced, or is now inaccessible.
                    self.completed_files_checked(Some(vec![(id, target, availability)]));
                    return Task::none();
                }
                let draft = Draft {
                    url: url.unwrap_or_default(),
                    destination: target.to_str().unwrap_or_default().to_owned(),
                    description: entry.description.clone(),
                    category: entry.category_override,
                    destination_user_set: target.to_str().is_some(),
                    ..Draft::default()
                };
                self.showing_progress = None;
                self.show_progress_details = false;
                if let Some(destination) = destination.filter(|_| self.engine == Engine::Real) {
                    // A fresh transfer gets a new history ID and no partial or
                    // checkpoint from the old successful download. Publication
                    // retains the normal no-overwrite guarantee.
                    if !self.has_transfer_slot(&draft.url) || self.has_waiting_downloads() {
                        self.draft = Some(draft);
                        return self.queue_draft();
                    }
                    let task = self.start_with_destination(
                        Draft {
                            destination_user_set: false,
                            ..draft
                        },
                        destination,
                        false,
                    );
                    self.showing_progress = self.selected;
                    task
                } else {
                    self.draft = Some(draft);
                    Task::batch([
                        iced::widget::operation::focus(crate::ui::dialogs::URL_FIELD),
                        self.refresh_draft_destination_preview(),
                    ])
                }
            }
            _ => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Category, Download, State as TransferState};
    use crate::ui::telemetry::Telemetry;

    const ID: DownloadId = DownloadId(71);

    fn missing_completed() -> (App, PathBuf) {
        let mut app = App::with_profile(Engine::Real, None);
        let path = std::env::temp_dir().join("radiance-source-action-missing-fixture.zip");
        app.entries.push(Entry {
            transfer: Download::restore_history(ID, 10, Some(10), None, TransferState::Completed)
                .unwrap(),
            name: "fixture.zip".into(),
            description: "test".into(),
            category: Category::Archive,
            category_override: None,
            path: Some(path.clone()),
            retained: None,
            telemetry: Telemetry::default(),
        });
        app.selected = Some(ID);
        app.next_id = ID.0 + 1;
        app.showing_progress = Some(ID);
        app.completed_files_checked(Some(vec![(ID, path.clone(), Availability::Missing)]));
        (app, path)
    }

    #[test]
    fn returns_to_the_form_when_no_saved_link_is_available() {
        let (mut app, target) = missing_completed();
        assert!(app.can_redownload_completed(&app.entries[0]));
        app.source_actions.pending = Some((1, ID, Action::Download));
        let _ = app.finish_source_action(
            1,
            Resolution::Download {
                target: target.clone(),
                availability: Availability::Missing,
                url: None,
                destination: None,
            },
        );
        assert_eq!(app.entries[0].transfer.state(), TransferState::Completed);
        let draft = app.draft.as_ref().unwrap();
        assert_eq!(draft.destination, target.to_str().unwrap());
        assert!(draft.url.is_empty());
        assert!(draft.clipboard_request.is_none());
    }

    #[test]
    fn redownloading_a_missing_file_joins_the_queue_when_another_is_active() {
        use radiance_desktop::resume::Profile;
        use std::time::{SystemTime, UNIX_EPOCH};
        let root = std::env::temp_dir().join(format!(
            "radiance-redownload-queue-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile = Profile::open(&root).unwrap();
        let (mut app, target) = missing_completed();
        app.schedule_owner = Some(crate::profile::scheduled::acquire_owner(&profile).unwrap());
        app.profile = Some(profile.clone());
        app.preferences.max_active_downloads = 1;
        let mut active = Download::new(DownloadId(42));
        active
            .command(radiance_core::download::Command::Start, SystemTime::now())
            .unwrap();
        let active_entry = Entry {
            transfer: active,
            name: "other".into(),
            description: String::new(),
            category: Category::Archive,
            category_override: None,
            path: None,
            retained: None,
            telemetry: Telemetry::default(),
        };
        app.entries.push(active_entry);
        assert!(app.can_redownload_completed(&app.entries[0]));
        app.source_actions.pending = Some((1, ID, Action::Download));
        let url = "http://127.0.0.1:9/fixture.zip";
        let _ = app.finish_source_action(
            1,
            Resolution::Download {
                availability: Availability::Missing,
                destination: super::super::resolve_destination(url, target.to_str().unwrap()),
                url: Some(url.into()),
                target: target.clone(),
            },
        );
        let saved = crate::profile::scheduled::load(&profile).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].url, url);
        assert_eq!(saved[0].destination, target.to_str().unwrap());
        assert!(!saved[0].launched && !saved[0].configured_destination);
        assert!(app.showing_scheduled && app.entries.len() == 2);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn does_not_restart_when_the_original_reappears() {
        let (mut app, target) = missing_completed();
        app.source_actions.pending = Some((1, ID, Action::Download));
        let _ = app.finish_source_action(
            1,
            Resolution::Download {
                target,
                availability: Availability::Present,
                url: Some("https://example.test/fixture.zip".into()),
                destination: None,
            },
        );
        assert!(!app.is_missing_completed(&app.entries[0]));
        assert_eq!(app.showing_progress, Some(ID));
        assert!(app.draft.is_none() && !app.active());
    }

    #[test]
    fn downloading_again_publishes_a_fresh_file_and_keeps_the_old_history() {
        use std::{
            fs,
            io::{self, Read, Write},
            net::TcpListener,
            thread,
            time::{Duration, Instant, SystemTime},
        };
        let (mut app, old_path) = missing_completed();
        let scratch = std::env::temp_dir().join(format!(
            "radiance-redownload-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&scratch).unwrap();
        let target = scratch.join("fixture.zip");
        app.entries[0].path = Some(target.clone());
        app.completed_files_checked(Some(vec![(ID, target.clone(), Availability::Missing)]));
        assert_ne!(target, old_path);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!(
            "http://{}/fixture.zip?literal=a%2Bb",
            listener.local_addr().unwrap()
        );
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("redownload test listener: {e}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
                assert!(header.len() < 8192);
            }
            assert!(header.starts_with(b"GET /fixture.zip?literal=a%2Bb HTTP/1."));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nfresh",
                )
                .unwrap();
        });

        app.source_actions.pending = Some((1, ID, Action::Download));
        let result = Resolution::Download {
            availability: Availability::Missing,
            destination: super::super::resolve_destination(&url, target.to_str().unwrap()),
            url: Some(url),
            target: target.clone(),
        };
        let task = app.finish_source_action(1, result);
        assert_eq!(app.entries.len(), 2);
        assert!(app.preferences.last_folder.is_empty());
        assert_eq!(app.entries[0].transfer.state(), TransferState::Completed);
        assert_eq!(app.entries[0].transfer.progress().received(), 10);
        assert_eq!(app.showing_progress, Some(DownloadId(ID.0 + 1)));
        let fresh = DownloadId(ID.0 + 1);
        assert!(app.awaiting_source(fresh));
        assert_eq!(app.history_order().len(), 1);
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !target.is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fs::read(&target).unwrap(), b"fresh");
        let attempt = app.entries[1].transfer.active_attempt().unwrap();
        let _ = app.on_transfer(
            fresh,
            attempt,
            super::super::Notice::Event(super::super::Event::Progress {
                attempt,
                received: 5,
                total: Some(5),
            }),
        );
        assert_eq!(app.history_order().len(), 2);
        assert!(app.preferences.last_folder.is_empty());
        drop(task);
        fs::remove_dir_all(scratch).unwrap();
    }

    #[test]
    fn a_late_copy_does_not_touch_the_clipboard_after_closing_properties() {
        let (mut app, _) = missing_completed();
        app.showing_progress = None;
        app.showing_properties = true;
        app.source_actions.pending = Some((1, ID, Action::Copy));
        let _ = app.update(Message::CloseAdd);
        let result = Resolution::Copy(Some(
            "https://example.test/fixture.zip?secret=redacted".into(),
        ));
        assert_eq!(
            format!("{:?}", Message::SourceActionResolved(1, result.clone())),
            "SourceActionResolved"
        );
        assert_eq!(app.finish_source_action(1, result).units(), 0);
        assert_eq!(app.original_link_feedback(), None);
    }

    #[test]
    fn the_original_link_is_not_copied_behind_a_newer_dialog() {
        let (mut app, _) = missing_completed();
        app.showing_progress = None;
        app.showing_properties = true;
        app.source_actions.pending = Some((1, ID, Action::Copy));
        app.showing_progress = Some(ID);
        let result = Resolution::Copy(Some("https://example.test/fixture.zip".into()));
        assert_eq!(app.finish_source_action(1, result).units(), 0);
        assert_eq!(app.copy_original_link().units(), 0);
        assert_eq!(app.original_link_feedback(), None);
    }

    #[test]
    fn copy_action_is_available_on_existing_completed_entries() {
        let (mut app, _) = missing_completed();
        app.showing_progress = None;
        app.showing_properties = true;
        app.source_actions.pending = Some((1, ID, Action::Copy));
        let result = Resolution::Copy(Some("https://example.test/file.zip?token=a%2Bb".into()));
        assert_eq!(app.finish_source_action(1, result).units(), 1);
        assert_eq!(
            app.original_link_feedback(),
            Some(app.language.catalog().original_link_copied.as_ref())
        );
    }
}
