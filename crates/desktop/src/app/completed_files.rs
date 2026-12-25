use super::{App, DownloadId, Engine, Entry, HashMap, Message, Path, PathBuf, State};
use iced::Subscription;
use iced::futures::{StreamExt, channel::oneshot, stream};
use std::{fs, io::ErrorKind};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Availability {
    Present,
    Missing,
    NotRegular,
    Unavailable,
}

pub(crate) type CheckResults = Vec<(DownloadId, PathBuf, Availability)>;

pub(super) fn inspect(path: &Path) -> Availability {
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

#[derive(Clone, Debug, Hash)]
struct CompletedWatch {
    /// Opening a completed download also requests a fresh check.
    opened: Option<DownloadId>,
    paths: Vec<(DownloadId, PathBuf, Availability)>,
}

fn revised_availability(paths: &[(DownloadId, PathBuf, Availability)]) -> CheckResults {
    paths
        .iter()
        .filter_map(|(id, path, previous)| {
            let actual = inspect(path);
            (actual != *previous).then(|| (*id, path.clone(), actual))
        })
        .collect()
}

async fn scan(watch: CompletedWatch) -> Option<Message> {
    let (sender, receiver) = oneshot::channel();
    std::thread::Builder::new()
        .name("radiance-check-completed".into())
        .spawn(move || {
            let _ = sender.send(revised_availability(&watch.paths));
        })
        .ok()?;
    let changes = receiver.await.ok()?;
    (!changes.is_empty()).then_some(Message::CompletedFilesChecked(Some(changes)))
}

impl App {
    pub(super) fn completed_file_monitor(&self) -> Subscription<Message> {
        if self.engine != Engine::Real {
            return Subscription::none();
        }
        let paths = self
            .entries
            .iter()
            .filter_map(|entry| {
                let id = entry.transfer.id();
                let path = completed_path(entry)?;
                let previous = self
                    .completed_files
                    .get(&id)
                    .filter(|(previous, _)| previous == path)
                    .map_or(Availability::Present, |(_, status)| *status);
                Some((id, path.to_owned(), previous))
            })
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return Subscription::none();
        }

        let opened = self
            .showing_progress
            .filter(|id| paths.iter().any(|(item, _, _)| item == id));
        Subscription::run_with(CompletedWatch { opened, paths }, |watch| {
            let watch = watch.clone();
            stream::once(async {})
                .chain(super::message::clock_ticks(std::time::Duration::from_secs(5)).map(|_| ()))
                .filter_map(move |_| scan(watch.clone()))
        })
    }

    pub(super) fn completed_files_checked(&mut self, results: Option<CheckResults>) {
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

    pub(super) fn completed_file_availability(&self, entry: &Entry) -> Option<Availability> {
        let target = completed_path(entry)?;
        let (path, availability) = self.completed_files.get(&entry.transfer.id())?;
        if target != path {
            return None;
        }
        Some(*availability)
    }

    pub(crate) fn completed_file_warning(&self, entry: &Entry) -> Option<&str> {
        let catalog = self.language.catalog();
        match self.completed_file_availability(entry)? {
            Availability::Present => None,
            Availability::Missing => Some(catalog.completed_file_missing.as_ref()),
            Availability::NotRegular => Some(catalog.completed_file_not_regular.as_ref()),
            Availability::Unavailable => Some(catalog.completed_file_unavailable.as_ref()),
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
            single_attempt: false,
            category_override: None,
        });

        fs::write(&target, b"0123456789").unwrap();
        assert!(revised_availability(&[(id, target.clone(), Availability::Present)]).is_empty());
        app.completed_files_checked(Some(vec![(id, target.clone(), inspect(&target))]));
        assert_eq!(app.completed_file_warning(&app.entries[0]), None);
        assert_eq!(inspect(&target.join("child")), Availability::Unavailable);

        let moved = folder.join("moved.zip");
        fs::rename(&target, &moved).unwrap();
        assert_eq!(
            revised_availability(&[(id, target.clone(), Availability::Present)]),
            vec![(id, target.clone(), Availability::Missing)]
        );
        assert!(revised_availability(&[(id, target.clone(), Availability::Missing)]).is_empty());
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
