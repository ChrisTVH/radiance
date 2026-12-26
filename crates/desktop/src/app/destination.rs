use super::*;
use std::sync::atomic::AtomicU64;

static NEXT_DESTINATION_PROBE: AtomicU64 = AtomicU64::new(1);

pub(super) struct DestinationProbe {
    epoch: u64,
    path: PathBuf,
    is_dir: Option<bool>,
}

pub(crate) struct DraftPreview<'a> {
    pub category: Category,
    pub destination: Option<DraftDestination<'a>>,
    pub can_submit: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DraftDestination<'a> {
    Folder,
    File(&'a Path),
}

impl<'a> DraftDestination<'a> {
    pub(crate) fn is_folder(self) -> bool {
        matches!(self, Self::Folder)
    }

    pub(crate) fn explicit_file(self) -> Option<&'a Path> {
        match self {
            Self::File(path) => Some(path),
            Self::Folder => None,
        }
    }
}

fn absolute_destination(text: &str) -> Option<&Path> {
    let path = Path::new(text);
    (path.is_absolute() && !text.contains('\0')).then_some(path)
}

impl Draft {
    pub(crate) fn preview(
        &self,
        preferences: &Preferences,
        fallback: Option<Category>,
    ) -> DraftPreview<'_> {
        let name = if self.native_size().is_some() {
            self.browser_filename.clone()
        } else {
            crate::profile::sources::source_name(self.preview_url())
        };
        let destination = name.as_ref().and_then(|_| {
            let path = absolute_destination(&self.destination)?;
            let is_dir = self.destination_probe.as_ref().and_then(|probe| {
                // Compare spelling, not Path equality (which ignores a trailing slash).
                (probe.path.as_os_str() == path.as_os_str())
                    .then_some(probe.is_dir)
                    .flatten()
            });
            if self.configured_destination || is_dir == Some(true) {
                Some(DraftDestination::Folder)
            } else {
                let last = self.destination.rsplit('/').next()?;
                (!matches!(last, "" | "." | "..") && path.file_name().is_some())
                    .then_some(DraftDestination::File(path))
            }
        });
        let category = self
            .category
            .or_else(|| {
                let path = match destination {
                    Some(DraftDestination::File(path)) => Some(path),
                    _ => name.as_deref().map(Path::new),
                }?;
                Some(preferences.classify(path))
            })
            .or(fallback)
            .unwrap_or(preferences.default);
        DraftPreview {
            category,
            destination,
            can_submit: name.is_some()
                && self.valid_description()
                && (self.destination.is_empty() || destination.is_some()),
        }
    }
}

impl App {
    pub(super) fn refresh_draft_destination_preview(&mut self) -> Task<Message> {
        let Some(draft) = &mut self.draft else {
            return Task::none();
        };
        let Some(path) = absolute_destination(&draft.destination).filter(|_| {
            draft.native_size().is_some() || crate::profile::sources::valid_url(draft.preview_url())
        }) else {
            return Task::none();
        };
        // At most one in-flight stat per draft. While it runs, edits collapse to
        // the latest path instead of scheduling work for every keystroke.
        if draft.destination_probe.as_ref().is_some_and(|probe| {
            probe.is_dir.is_none() || probe.path.as_os_str() == path.as_os_str()
        }) {
            return Task::none();
        }
        let path = path.to_owned();
        let epoch = NEXT_DESTINATION_PROBE.fetch_add(1, Ordering::Relaxed);
        draft.destination_probe = Some(DestinationProbe {
            epoch,
            path: path.clone(),
            is_dir: None,
        });
        let (sender, receiver) = iced::futures::channel::oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("radiance-destination-preview".into())
            .spawn(move || {
                let _ = sender.send(path.is_dir());
            });
        Task::perform(receiver, move |result| {
            Message::DraftDestinationProbed(epoch, result.unwrap_or(false))
        })
    }

    pub(super) fn finish_draft_destination_probe(
        &mut self,
        epoch: u64,
        is_dir: bool,
    ) -> Task<Message> {
        let Some(probe) = self
            .draft
            .as_mut()
            .and_then(|draft| draft.destination_probe.as_mut())
            .filter(|probe| probe.epoch == epoch && probe.is_dir.is_none())
        else {
            return Task::none();
        };
        probe.is_dir = Some(is_dir);
        self.refresh_draft_destination_preview()
    }

    pub(super) fn open_picker(&mut self, purpose: Purpose) -> Task<Message> {
        if purpose.chooses_sound()
            && (self.picker.is_some()
                || self
                    .settings
                    .as_ref()
                    .is_none_or(|editor| editor.page != SettingsPage::Notifications))
        {
            return Task::none();
        }
        if let Some(draft) = &mut self.draft {
            draft.clipboard_request = None;
            draft.cancel_batch_paste();
        }
        let home =
            radiance_platform::dirs::home_dir().unwrap_or_else(radiance_platform::dirs::root_dir);
        let mut known = vec![home.clone()];
        let values = self
            .settings
            .as_ref()
            .map_or(&self.preferences, |editor| &editor.values);
        for path in self.chosen_folders.iter().cloned().chain(
            Category::ALL
                .into_iter()
                .map(|category| PathBuf::from(&values.rule(category).folder))
                .chain(values.remember.then(|| PathBuf::from(&values.last_folder))),
        ) {
            if path.is_absolute() && !known.contains(&path) {
                known.push(path);
            }
        }
        let initial = match purpose {
            Purpose::Category | Purpose::NotificationSound(_) | Purpose::Upload { .. } => None,
            Purpose::PartialDirectory => values.partial_directory.as_deref(),
            Purpose::Destination | Purpose::Save { .. } => self
                .draft
                .as_ref()
                .and_then(|draft| {
                    if draft.configured_destination {
                        let folder = Path::new(&draft.destination);
                        return folder.is_dir().then_some(folder);
                    }
                    picker_destination_folder(&draft.destination)
                })
                .or_else(|| self.preferences.remembered_folder()),
        };
        let (mut picker, task) =
            Picker::open(purpose, initial.map(Path::to_owned).unwrap_or(home), known);
        if purpose.shows_types()
            && let Some(draft) = self.draft.as_ref().filter(|d| d.is_browser_offer())
            && let Some(name) = draft
                .destination()
                .as_ref()
                .and_then(|d| d.explicit_file())
                .and_then(Path::file_name)
                .and_then(std::ffi::OsStr::to_str)
                .or(draft.browser_filename.as_deref())
        {
            picker.filename = name.to_owned();
        }
        self.picker = Some(picker);
        if purpose.shows_types() {
            Task::batch([
                task,
                iced::widget::operation::focus(crate::ui::dialogs::picker::NAME_FIELD),
            ])
        } else {
            task
        }
    }

    pub(super) fn confirm_picker(&mut self) -> Task<Message> {
        let Some(picker) = &mut self.picker else {
            return Task::none();
        };
        if !picker.ready() {
            return Task::none();
        }
        let purpose = picker.purpose;
        if let Purpose::Upload { id, .. } = purpose {
            return self.confirm_browser_upload(id);
        }
        if let Purpose::NotificationSound(kind) = purpose {
            if self
                .settings
                .as_ref()
                .is_none_or(|editor| editor.page != SettingsPage::Notifications)
            {
                self.picker = None;
                return Task::none();
            }
            match picker.selected_sound() {
                Ok(path) => {
                    self.picker = None;
                    return self.apply_notification_sound_file(kind, path);
                }
                Err(problem) => {
                    picker.problem = Some(problem);
                    return Task::none();
                }
            }
        }
        let (mut path, folder) = match picker.result() {
            Ok(result) => result,
            Err(problem) => {
                picker.problem = Some(problem);
                return Task::none();
            }
        };
        if matches!(purpose, Purpose::Destination | Purpose::Save { .. })
            && Path::new(&path) == folder
            && !path.ends_with('/')
        {
            // Preserve the folder intent if it disappears before the download starts.
            path.push('/');
        }
        self.note_folder(folder.clone());
        self.picker = None;
        match purpose {
            Purpose::Upload { .. } => unreachable!("upload handled before destination resolution"),
            Purpose::NotificationSound(_) => {
                unreachable!("sound handled before destination resolution")
            }
            Purpose::PartialDirectory => {
                if self.download_settings_open() {
                    self.edit_preferences(|prefs, _| {
                        prefs.partial_directory = Some(folder.clone())
                    });
                }
                return Task::none();
            }
            Purpose::Category => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).folder.clone_from(&path)
                });
            }
            Purpose::Destination | Purpose::Save { .. } => {
                if let Some(draft) = &mut self.draft {
                    draft.configured_destination = draft.requires_queue_folder();
                    draft.destination = path;
                    draft.destination_user_set = true;
                    self.remember_destination(&folder, true, None);
                }
                if matches!(purpose, Purpose::Save { start_after: true }) {
                    return self.start();
                }
            }
        }
        self.refresh_draft_destination_preview()
    }

    pub(super) fn note_folder(&mut self, folder: PathBuf) {
        if let Some(index) = self
            .chosen_folders
            .iter()
            .position(|known| *known == folder)
        {
            self.chosen_folders.remove(index);
        }
        self.chosen_folders.insert(0, folder);
        self.chosen_folders.truncate(16);
    }

    pub(super) fn remember_destination(
        &mut self,
        folder: &Path,
        free_choice: bool,
        category: Option<Category>,
    ) {
        let Some(value) = folder.to_str() else {
            return;
        };
        let mut updated = self.preferences.clone();
        let remember = free_choice && updated.remember && updated.last_folder != value;
        if remember {
            updated.last_folder = value.to_owned();
        }
        let category = category.filter(|category| updated.rule(*category).folder != value);
        if let Some(category) = category {
            updated.rule_mut(category).folder = value.to_owned();
        }
        if (remember || category.is_some())
            && updated.valid()
            && self
                .profile
                .as_ref()
                .is_none_or(|profile| updated.save(profile).is_ok())
        {
            self.preferences = updated;
        }
    }
}

fn picker_destination_folder(destination: &str) -> Option<&Path> {
    let path = Path::new(destination);
    if !path.is_absolute() {
        return None;
    }
    if path.is_dir() {
        Some(path)
    } else if destination.ends_with('/') {
        None
    } else {
        path.parent().filter(|folder| folder.is_dir())
    }
}

pub(super) fn refresh_draft_folder(
    draft: &mut Draft,
    preferences: &Preferences,
    fallback: Option<Category>,
) {
    if !draft.destination_user_set {
        if let Some(name) = draft.browser_filename.as_deref() {
            let category = draft
                .category
                .unwrap_or_else(|| preferences.classify(Path::new(name)));
            let target = PathBuf::from(preferences.target(Some(category)));
            let folder = if target.is_absolute() && target.is_dir() {
                target
            } else {
                radiance_platform::dirs::home_dir()
                    .unwrap_or_else(radiance_platform::dirs::root_dir)
            };
            draft.configured_destination = draft.requires_queue_folder();
            let path = if draft.configured_destination {
                folder
            } else {
                folder.join(name)
            };
            draft.destination = path.to_str().unwrap_or_default().to_owned();
            return;
        }
        let inferred = draft.category.or_else(|| {
            radiance_http::suggested_filename(draft.preview_url())
                .ok()
                .map(|name| preferences.classify(Path::new(&name)))
        });
        draft.destination = preferences.target(inferred.or(fallback));
        draft.configured_destination = !draft.destination.is_empty();
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn cancelling_a_sound_picker_preserves_the_editor_and_saved_choice() {
        use crate::{
            profile::notification_sounds::Choice, runtime::notifications::NotificationKind,
        };

        let root = std::env::temp_dir().join(format!(
            "radiance-sound-editor-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile = Profile::open(&root).unwrap();
        let kind = NotificationKind::Completed;
        let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsPage(SettingsPage::Notifications));
        let _ = app.update(Message::ToggleNotificationSoundEditor(kind));
        let _ = app.update(Message::ToggleNotificationSoundChoices(kind));
        // Start the file picker in our fixture, never scan the user's home in a test.
        let (picker, _scan) = Picker::open(Purpose::NotificationSound(kind), root.clone(), vec![]);
        app.picker = Some(picker);

        let _ = app.update(Message::CloseAdd);
        assert!(app.picker.is_none());
        let editor = app.settings.as_ref().unwrap();
        assert_eq!(editor.page, SettingsPage::Notifications);
        assert!(editor.sound_editor.choices_visible(kind));
        let _ = app.update(Message::SettingsNotificationSound(kind, Choice::Silent));
        drop(app);

        let mut restored = App::with_profile(Engine::Real, Some(profile));
        let _ = restored.update(Message::Preferences);
        let editor = restored.settings.as_ref().unwrap();
        assert_eq!(editor.notification_sounds.get(kind.index()), Choice::Silent);
        drop(restored);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preview_uses_the_matching_probe_and_keeps_submit_authoritative() {
        let mut draft = Draft {
            url: "https://example.test/object.zip".into(),
            destination: "/tmp/".into(),
            ..Draft::default()
        };
        let preferences = Preferences::default();
        // No metadata lookup in the view: unknown directory syntax stays pending.
        assert!(!draft.preview(&preferences, None).can_submit);
        assert!(draft.can_submit());
        draft.destination_probe = Some(DestinationProbe {
            epoch: 1,
            path: draft.destination.clone().into(),
            is_dir: Some(true),
        });
        let preview = draft.preview(&preferences, None);
        assert!(preview.can_submit);
        assert_eq!(preview.destination, Some(DraftDestination::Folder));
        draft.description = String::from("A description does not invalidate the destination");
        assert_eq!(
            draft.preview(&preferences, None).destination,
            Some(DraftDestination::Folder)
        );
        draft.destination = "/tmp".into();
        assert_eq!(
            draft.preview(&preferences, None).destination,
            Some(DraftDestination::File(Path::new("/tmp")))
        );
        draft.destination = "/tmp/saved.mp3".into();
        assert_eq!(
            draft.preview(&preferences, None).destination,
            Some(DraftDestination::File(Path::new("/tmp/saved.mp3")))
        );
        draft.url = "ftp://example.test/file.zip".into();
        assert!(!draft.preview(&preferences, None).can_submit);
    }
}
