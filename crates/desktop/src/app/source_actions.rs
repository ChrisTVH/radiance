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
    Location,
}

#[derive(Clone)]
pub enum Resolution {
    Copy(Option<sources::OriginalLink>),
    Location(Option<radiance_platform::file_manager::Delivery>),
    Download {
        target: PathBuf,
        availability: Availability,
        source: Option<sources::RedownloadSource>,
        destination: Option<Destination>,
    },
    Cancelled,
}

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    pending: Option<(u64, DownloadId, Action)>,
    copied: Option<bool>,
    location: Option<Option<radiance_platform::file_manager::Delivery>>,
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

    pub(crate) fn location_feedback(&self) -> Option<&str> {
        use radiance_platform::file_manager::Delivery;
        let catalog = self.language.catalog();
        self.source_actions.location.map(|result| match result {
            Some(Delivery::SelectionRequested) => catalog.download_location_selected.as_ref(),
            Some(Delivery::FolderRequested) => catalog.download_location_folder.as_ref(),
            None => catalog.download_location_failed.as_ref(),
        })
    }

    pub(crate) fn can_open_download_location(&self, entry: &Entry) -> bool {
        self.engine == Engine::Real
            && self.location_dialog_is_visible(entry.transfer.id())
            && entry.transfer.state() == super::State::Completed
            && entry.path.as_ref().is_some_and(|path| {
                path.is_absolute() && radiance_platform::fs::output_file_name(path).is_some()
            })
            && !self.shutdown_requested
            && !self.source_action_pending()
    }

    fn location_dialog_is_visible(&self, id: DownloadId) -> bool {
        self.site_prompt.is_none()
            && self.selected == Some(id)
            && (self.original_link_dialog_is_visible()
                || self.showing_progress == Some(id) && !self.other_modal())
    }

    pub(super) fn open_download_location(&mut self) -> Task<Message> {
        let Some(entry) = self
            .selected_entry()
            .filter(|entry| self.can_open_download_location(entry))
        else {
            return Task::none();
        };
        let Some(path) = entry.path.clone() else {
            return Task::none();
        };
        self.begin_source_action(entry.transfer.id(), Action::Location, move || {
            Resolution::Location(radiance_platform::file_manager::reveal(&path).ok())
        })
    }

    pub(super) fn cancel_source_action(&mut self) {
        self.source_actions.pending = None;
        self.source_actions.copied = None;
        self.source_actions.location = None;
    }

    pub(crate) fn is_missing_completed(&self, entry: &Entry) -> bool {
        self.completed_file_availability(entry) == Some(Availability::Missing)
    }

    pub(crate) fn can_redownload_completed(&self, entry: &Entry) -> bool {
        !entry.single_attempt
            && self.is_missing_completed(entry)
            && !self.shutdown_requested
            && (!self.active() || self.schedule_owner.is_some())
            && !self.source_action_pending()
            && self.delete_prompt.is_none()
            && self.replacement.is_none()
    }

    fn original_link_dialog_is_visible(&self) -> bool {
        self.showing_properties
            && self.site_prompt.is_none()
            && !self.showing_scheduled
            && self.showing_progress.is_none()
            && self.draft.is_none()
            && self.settings.is_none()
            && self.picker.is_none()
            && self.delete_prompt.is_none()
            && self.replacement.is_none()
    }

    pub(crate) fn can_copy_original_link(&self, entry: &Entry) -> bool {
        !entry.single_attempt
            && !self.shutdown_requested
            && !self.source_action_pending()
            && self.selected == Some(entry.transfer.id())
            && self.original_link_dialog_is_visible()
    }

    pub(super) fn copy_original_link(&mut self) -> Task<Message> {
        let Some(id) = self
            .selected_entry()
            .filter(|entry| self.can_copy_original_link(entry))
            .map(|entry| entry.transfer.id())
        else {
            return Task::none();
        };
        let known_sensitive = self.known_sensitive_source(id);
        let in_memory = self.original_sources.get(&id).cloned();
        let profile = self.profile.clone();
        self.begin_source_action(id, Action::Copy, move || {
            // A cache hit cannot outrank an active generation or a single-use claim.
            Resolution::Copy(match profile {
                Some(profile) => {
                    sources::load_original_with_cache(&profile, id, in_memory, known_sensitive)
                        .ok()
                        .flatten()
                }
                None if !known_sensitive => in_memory.map(|url| sources::OriginalLink {
                    url,
                    generation: None,
                }),
                None => None,
            })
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
        let known_sensitive = self.known_sensitive_source(id);
        self.begin_source_action(id, Action::Download, move || {
            resolve_redownload(profile.as_ref(), id, target, current, known_sensitive)
        })
    }

    fn known_sensitive_source(&self, id: DownloadId) -> bool {
        let sensitive =
            self.browser_contexts.contains_key(&id) || self.protected_checkpoint_unverified(id);
        #[cfg(all(feature = "browser", target_os = "linux"))]
        let sensitive = sensitive || self.browser_origins.contains_key(&id);
        sensitive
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
        self.source_actions.location = None;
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
            Resolution::Location(delivery)
                if action == Action::Location && self.location_dialog_is_visible(id) =>
            {
                self.source_actions.location = Some(delivery);
                Task::none()
            }
            Resolution::Copy(source)
                if action == Action::Copy
                    && self.original_link_dialog_is_visible()
                    && self.selected == Some(id) =>
            {
                self.source_actions.copied = Some(source.is_some());
                source.map_or_else(Task::none, |link| {
                    let write = iced::clipboard::write(link.url);
                    if let Some(guard) = link.generation {
                        // Iced delivers these actions in order. Keep the generation
                        // leased through the clipboard write, not just the lookup.
                        write.chain(Task::done(Message::SourceCopyDelivered(guard)))
                    } else {
                        write
                    }
                })
            }
            Resolution::Download {
                target,
                availability,
                source,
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
                let browser_filename =
                    source
                        .as_ref()
                        .filter(|source| source.protected)
                        .map(|source| {
                            sources::source_name(&source.url).unwrap_or_else(|| "download".into())
                        });
                let draft = Draft {
                    #[cfg(all(feature = "browser", target_os = "linux"))]
                    browser_origin: source.as_ref().and_then(|source| source.origin.clone()),
                    browser_filename,
                    url: source.map_or_else(String::new, |source| source.url),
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
                    let field = draft.focus_field();
                    self.draft = Some(draft);
                    Task::batch([
                        iced::widget::operation::focus(field),
                        self.refresh_draft_destination_preview(),
                    ])
                }
            }
            _ => Task::none(),
        }
    }
}

fn resolve_redownload(
    profile: Option<&radiance_desktop::resume::Profile>,
    id: DownloadId,
    target: PathBuf,
    cached: Option<String>,
    known_sensitive: bool,
) -> Resolution {
    let availability = inspect(&target);
    let source = match profile {
        Some(profile) => sources::load_for_redownload(profile, id, cached, known_sensitive)
            .ok()
            .flatten(),
        None if !known_sensitive => cached.map(sources::RedownloadSource::ordinary),
        None => None,
    };
    let destination = (availability == Availability::Missing
        && target.parent().is_some_and(|parent| parent.is_dir()))
    .then(|| super::resolve_destination(&source.as_ref()?.url, target.to_str()?))
    .flatten()
    .filter(|choice| choice.explicit_file() == Some(target.as_path()));
    Resolution::Download {
        target,
        availability,
        source,
        destination,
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
            single_attempt: false,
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
    fn single_use_downloads_can_be_located_but_not_copied_as_links() {
        let (mut app, _) = missing_completed();
        app.entries[0].single_attempt = true;
        assert!(app.can_open_download_location(&app.entries[0]));
        assert!(!app.can_copy_original_link(&app.entries[0]));
        assert_eq!(app.copy_original_link().units(), 0);
        assert!(!app.source_action_pending());
    }

    #[test]
    fn location_feedback_is_scoped_to_the_current_completed_dialog() {
        use radiance_platform::file_manager::Delivery;
        let (mut app, _) = missing_completed();
        assert!(app.can_open_download_location(&app.entries[0]));
        app.source_actions.pending = Some((1, ID, Action::Location));
        assert!(!app.can_open_download_location(&app.entries[0]));
        let _ = app.finish_source_action(1, Resolution::Location(Some(Delivery::FolderRequested)));
        assert_eq!(
            app.location_feedback(),
            Some(app.language.catalog().download_location_folder.as_ref())
        );
        app.source_actions.pending = Some((2, ID, Action::Location));
        let _ = app.update(Message::CloseAdd);
        let _ = app.finish_source_action(2, Resolution::Location(None));
        assert!(app.location_feedback().is_none());
        assert!(!app.can_open_download_location(&app.entries[0]));
        assert_eq!(app.open_download_location().units(), 0);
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
                source: None,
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
        redownload_queue(false);
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn protected_redownload_joins_the_encrypted_queue() {
        crate::test_keyring::assert_isolated();
        redownload_queue(true);
    }

    fn redownload_queue(protected: bool) {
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
            single_attempt: false,
            category_override: None,
            path: None,
            retained: None,
            telemetry: Telemetry::default(),
        };
        app.entries.push(active_entry);
        assert!(app.can_redownload_completed(&app.entries[0]));
        app.source_actions.pending = Some((1, ID, Action::Download));
        let url = "http://127.0.0.1:9/fixture.zip?token=synthetic-redownload";
        if protected {
            sources::prepare_protection(&profile, ID, true).unwrap();
        }
        sources::save(&profile, ID, url).unwrap();
        let result = resolve_redownload(Some(&profile), ID, target.clone(), None, false);
        let _ = app.finish_source_action(1, result);
        let saved = crate::profile::scheduled::load(&profile).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].url, url);
        assert_eq!(saved[0].browser.is_some(), protected);
        if protected {
            let sealed = std::fs::read(root.join("scheduled-downloads")).unwrap();
            assert!(sealed.starts_with(b"4\n"));
            assert!(
                !sealed
                    .windows(url.len())
                    .any(|bytes| bytes == url.as_bytes())
            );
        }
        assert_eq!(saved[0].destination, target.to_str().unwrap());
        assert!(!saved[0].launched && !saved[0].configured_destination);
        assert!(app.showing_scheduled && app.entries.len() == 2);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn protected_redownload_does_not_fall_back_to_a_cached_link() {
        use radiance_desktop::resume::Profile;
        use std::{
            io::Write,
            time::{SystemTime, UNIX_EPOCH},
        };
        let root = std::env::temp_dir().join(format!(
            "radiance-redownload-locked-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let profile = Profile::open(&root).unwrap();
        let (mut app, _) = missing_completed();
        let target = root.join("missing.zip");
        app.entries[0].path = Some(target.clone());
        app.completed_files_checked(Some(vec![(ID, target.clone(), Availability::Missing)]));
        app.profile = Some(profile.clone());
        // Malformed provenance must deny access before any keyring call.
        let marker = root.join(format!("{}.browser-source", ID.0));
        let mut file = radiance_platform::fs::create_new_private(&marker).unwrap();
        file.write_all(b"invalid").unwrap();
        drop(file);
        let url = "https://example.test/fixture.zip?token=synthetic-secret";
        let result = resolve_redownload(Some(&profile), ID, target, Some(url.into()), false);
        app.source_actions.pending = Some((1, ID, Action::Download));
        let _ = app.finish_source_action(1, result);
        assert!(!app.active());
        assert!(app.schedule_queue.is_empty());
        assert!(app.draft.as_ref().unwrap().url.is_empty());
        assert!(!app.draft.as_ref().unwrap().can_submit());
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
                source: Some(sources::RedownloadSource::ordinary(
                    "https://example.test/fixture.zip".into(),
                )),
                destination: None,
            },
        );
        assert!(!app.is_missing_completed(&app.entries[0]));
        assert_eq!(app.showing_progress, Some(ID));
        assert!(app.draft.is_none() && !app.active());
    }

    #[test]
    fn downloading_again_publishes_a_fresh_file_and_keeps_the_old_history() {
        redownload_direct(false);
    }

    #[test]
    #[ignore = "requires isolated Secret Service fixture"]
    fn protected_redownload_direct_keeps_the_new_source_encrypted() {
        crate::test_keyring::assert_isolated();
        redownload_direct(true);
    }

    fn redownload_direct(protected: bool) {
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

        let profile = protected.then(|| {
            let profile =
                radiance_desktop::resume::Profile::open(&scratch.join("profile")).unwrap();
            sources::prepare_protection(&profile, ID, true).unwrap();
            sources::save(&profile, ID, &url).unwrap();
            profile
        });
        app.profile = profile.clone();
        app.source_actions.pending = Some((1, ID, Action::Download));
        let result = resolve_redownload(
            profile.as_ref(),
            ID,
            target.clone(),
            Some(url.clone()),
            false,
        );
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
        if let Some(profile) = profile.as_ref() {
            assert!(
                !profile
                    .directory()
                    .join(format!("{}.source", fresh.0))
                    .exists()
            );
            assert!(
                !profile
                    .directory()
                    .join(format!("{}.original-source", fresh.0))
                    .exists()
            );
            assert!(
                profile
                    .directory()
                    .join(format!("{}.browser-source", fresh.0))
                    .exists()
            );
            assert_eq!(
                sources::load(profile, fresh).unwrap().as_deref(),
                Some(url.as_str())
            );
            let sealed =
                fs::read(profile.directory().join("browser-download-sources.sealed")).unwrap();
            assert!(
                !sealed
                    .windows(url.len())
                    .any(|bytes| bytes == url.as_bytes())
            );
        }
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
        let result = copy_result("https://example.test/fixture.zip?secret=redacted");
        assert_eq!(
            format!("{:?}", Message::SourceActionResolved(1, result.clone())),
            "SourceActionResolved"
        );
        assert_eq!(app.finish_source_action(1, result).units(), 0);
        assert_eq!(app.original_link_feedback(), None);
    }

    fn copy_result(url: &str) -> Resolution {
        Resolution::Copy(Some(sources::OriginalLink {
            url: url.into(),
            generation: None,
        }))
    }

    #[test]
    fn the_original_link_is_not_copied_behind_a_newer_dialog() {
        let (mut app, _) = missing_completed();
        app.showing_progress = None;
        app.showing_properties = true;
        app.source_actions.pending = Some((1, ID, Action::Copy));
        app.showing_progress = Some(ID);
        let result = copy_result("https://example.test/fixture.zip");
        assert_eq!(app.finish_source_action(1, result).units(), 0);
        assert_eq!(app.copy_original_link().units(), 0);
        assert_eq!(app.original_link_feedback(), None);
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    #[test]
    fn protected_copy_holds_generation_until_clipboard_delivery() {
        use iced::futures::StreamExt;
        let (mut app, _) = missing_completed();
        app.showing_progress = None;
        app.showing_properties = true;
        app.source_actions.pending = Some((1, ID, Action::Copy));
        let base = std::env::temp_dir().join(format!(
            "radiance-copy-lease-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        radiance_platform::fs::create_private_directories(&base).unwrap();
        let guard = crate::profile::browser_recovery::lease(&base, &base).unwrap();
        let lock = std::fs::File::open(base.join(".browser-generation-v1.lock")).unwrap();
        let result = Resolution::Copy(Some(sources::OriginalLink {
            url: "https://example.test/file.zip".into(),
            generation: Some(std::sync::Arc::new(guard)),
        }));
        let task = app.finish_source_action(1, result);
        let mut actions = iced_runtime::task::into_stream(task).unwrap();
        assert!(matches!(
            crate::host::block_on(actions.next()),
            Some(iced_runtime::Action::Clipboard(_))
        ));
        assert!(lock.try_lock().is_err());
        let Some(iced_runtime::Action::Output(release)) = crate::host::block_on(actions.next())
        else {
            panic!("generation release must follow the write");
        };
        assert!(lock.try_lock().is_err());
        let _ = app.update(release);
        lock.try_lock().unwrap();
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn copy_action_is_available_on_existing_completed_entries() {
        let (mut app, _) = missing_completed();
        app.showing_progress = None;
        app.showing_properties = true;
        app.source_actions.pending = Some((1, ID, Action::Copy));
        let result = copy_result("https://example.test/file.zip?token=a%2Bb");
        assert_eq!(app.finish_source_action(1, result).units(), 1);
        assert_eq!(
            app.original_link_feedback(),
            Some(app.language.catalog().original_link_copied.as_ref())
        );
    }
}
