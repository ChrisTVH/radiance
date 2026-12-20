use super::*;

impl App {
    pub(super) fn open_picker(&mut self, purpose: Purpose) -> Task<Message> {
        let home = std::env::home_dir()
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| PathBuf::from("/"));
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
        let initial = if matches!(purpose, Purpose::Category) {
            None
        } else {
            self.draft
                .as_ref()
                .and_then(|draft| picker_destination_folder(&draft.destination))
                .or_else(|| self.preferences.remembered_folder())
        };
        let (picker, task) =
            Picker::open(purpose, initial.map(Path::to_owned).unwrap_or(home), known);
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
        let (mut path, folder) = match picker.result() {
            Ok(result) => result,
            Err(problem) => {
                picker.problem = Some(problem);
                return Task::none();
            }
        };
        if !matches!(purpose, Purpose::Category)
            && Path::new(&path) == folder
            && !path.ends_with('/')
        {
            // Preserve the folder intent if it disappears before the download starts.
            path.push('/');
        }
        self.note_folder(folder.clone());
        self.picker = None;
        match purpose {
            Purpose::Category => {
                self.edit_preferences(|prefs, active| {
                    prefs.rule_mut(active).folder.clone_from(&path)
                });
            }
            Purpose::Destination | Purpose::Save { .. } => {
                if let Some(draft) = &mut self.draft {
                    draft.destination = path;
                    draft.destination_user_set = true;
                    self.remember_destination(&folder, true, None);
                }
                if matches!(purpose, Purpose::Save { start_after: true }) {
                    return self.start();
                }
            }
        }
        Task::none()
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
        let inferred = draft.category.or_else(|| {
            radiance_http::suggested_filename(draft.url.trim())
                .ok()
                .map(|name| preferences.classify(Path::new(&name)))
        });
        draft.destination = preferences.target(inferred.or(fallback));
    }
}
