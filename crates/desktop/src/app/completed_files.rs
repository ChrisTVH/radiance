use super::{App, DownloadId, Engine, Entry, HashMap, Message, Path, PathBuf, State, Task};
use iced::futures::channel::oneshot;
use std::{fs, io::ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    Present,
    Missing,
    NotRegular,
    Unavailable,
}

pub(crate) type CheckResults = Vec<(DownloadId, PathBuf, Availability)>;

fn inspect(path: &Path) -> Availability {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Availability::Present,
        Ok(_) => Availability::NotRegular,
        Err(error) if error.kind() == ErrorKind::NotFound => Availability::Missing,
        Err(_) => Availability::Unavailable,
    }
}

fn completed_path(entry: &Entry) -> Option<&Path> {
    (entry.transfer.state() == State::Completed)
        .then_some(entry.path.as_deref())
        .flatten()
        .filter(|path| path.is_absolute())
}

impl App {
    pub(super) fn has_completed_paths(&self) -> bool {
        self.engine == Engine::Real
            && self
                .entries
                .iter()
                .any(|entry| completed_path(entry).is_some())
    }

    pub(crate) fn check_completed_files(&mut self) -> Task<Message> {
        if self.checking_completed_files || !self.has_completed_paths() {
            return Task::none();
        }
        let paths: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| Some((entry.transfer.id(), completed_path(entry)?.to_owned())))
            .collect();
        let (sender, receiver) = oneshot::channel();
        self.checking_completed_files = std::thread::Builder::new()
            .name("radiance-check-completed".into())
            .spawn(move || {
                let results = paths
                    .into_iter()
                    .map(|(id, path)| {
                        let status = inspect(&path);
                        (id, path, status)
                    })
                    .collect();
                let _ = sender.send(results);
            })
            .is_ok();
        if !self.checking_completed_files {
            return Task::none();
        }
        Task::perform(
            async move { receiver.await.ok() },
            Message::CompletedFilesChecked,
        )
    }

    pub(super) fn completed_files_checked(&mut self, results: Option<CheckResults>) {
        self.checking_completed_files = false;
        let Some(results) = results else { return };
        let current: HashMap<_, _> = self
            .entries
            .iter()
            .filter_map(|entry| Some((entry.transfer.id(), completed_path(entry)?)))
            .collect();
        self.completed_files
            .retain(|id, (path, _)| current.get(id).is_some_and(|known| *known == path));
        for (id, path, availability) in results {
            if current.get(&id).is_some_and(|known| *known == path) {
                self.completed_files.insert(id, (path, availability));
            }
        }
    }

    pub(crate) fn completed_file_warning(&self, entry: &Entry) -> Option<&'static str> {
        let target = completed_path(entry)?;
        let (path, availability) = self.completed_files.get(&entry.transfer.id())?;
        if target != path {
            return None;
        }
        let catalog = self.language.catalog();
        match availability {
            Availability::Present => None,
            Availability::Missing => Some(catalog.completed_file_missing),
            Availability::NotRegular => Some(catalog.completed_file_not_regular),
            Availability::Unavailable => Some(catalog.completed_file_unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Category, Download, Telemetry};
    use radiance_desktop::i18n::Language;

    #[test]
    fn availability_distinguishes_missing_restored_unavailable_and_nonregular() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder = std::env::temp_dir().join(format!(
            "radiance-file-status-{}-{suffix}",
            std::process::id()
        ));
        fs::create_dir(&folder).unwrap();
        let target = folder.join("record.zip");
        let id = DownloadId(511);
        let mut app = App::with_profile(Engine::Real, None);
        app.language = Language::Spanish;
        app.entries.push(Entry {
            transfer: Download::restore_history(id, 10, Some(10), None, State::Completed).unwrap(),
            name: "record.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: Some(target.clone()),
            retained: None,
            telemetry: Telemetry::default(),
            category_override: None,
        });

        fs::write(&target, b"0123456789").unwrap();
        app.completed_files_checked(Some(vec![(id, target.clone(), inspect(&target))]));
        assert_eq!(app.completed_file_warning(&app.entries[0]), None);
        assert_eq!(inspect(&target.join("child")), Availability::Unavailable);

        let moved = folder.join("moved.zip");
        fs::rename(&target, &moved).unwrap();
        app.completed_files_checked(Some(vec![(id, target.clone(), inspect(&target))]));
        let missing = Some("Archivo no encontrado (movido o eliminado)");
        assert_eq!(app.completed_file_warning(&app.entries[0]), missing);
        assert_eq!(app.entries[0].transfer.state(), State::Completed);
        assert_eq!(app.entries[0].transfer.progress().received(), 10);

        fs::create_dir(&target).unwrap();
        assert_eq!(inspect(&target), Availability::NotRegular);
        fs::remove_dir(&target).unwrap();
        fs::rename(&moved, &target).unwrap();
        app.completed_files_checked(Some(vec![(id, target.clone(), inspect(&target))]));
        assert_eq!(app.completed_file_warning(&app.entries[0]), None);

        let new_target = folder.join("renamed.zip");
        app.entries[0].path = Some(new_target.clone());
        app.completed_files_checked(Some(vec![(id, target, Availability::Missing)]));
        assert_eq!(app.completed_file_warning(&app.entries[0]), None);
        assert!(!app.completed_files.contains_key(&id));
        app.completed_files_checked(Some(vec![(id, new_target, Availability::Missing)]));
        assert_eq!(app.completed_file_warning(&app.entries[0]), missing);
        fs::remove_dir_all(folder).unwrap();
    }
}
