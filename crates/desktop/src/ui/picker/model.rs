use super::scan::{Entry, Navigation, Problem, Scan, problem, scan_directory};
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
use crate::{app::Message, profile::formats::Category, runtime::notifications::NotificationKind};
use iced::Task;
use std::{
    cell::Cell,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_SCAN: AtomicU64 = AtomicU64::new(1);
// A listing identity is process-unique, including across newly opened pickers.
static NEXT_LISTING: AtomicU64 = AtomicU64::new(1);
const PAGE_SIZE: usize = 168;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    Category,
    PartialDirectory,
    Destination,
    NotificationSound(NotificationKind),
    Save {
        start_after: bool,
    },
    #[cfg_attr(
        all(not(test), not(all(feature = "browser", target_os = "linux"))),
        expect(
            dead_code,
            reason = "only the native browser constructs upload requests"
        )
    )]
    Upload {
        id: u64,
        multiple: bool,
    },
}

impl Purpose {
    pub fn uploads(self) -> bool {
        matches!(self, Self::Upload { .. })
    }

    pub fn chooses_sound(self) -> bool {
        matches!(self, Self::NotificationSound(_))
    }

    pub fn shows_types(self) -> bool {
        matches!(self, Self::Save { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Layout {
    List,
    Small,
    #[default]
    Large,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Hint {
    Tool(String),
    Entry(PathBuf),
}

#[derive(Clone)]
pub enum Action {
    Hover(Hint, bool),
    Back,
    Forward,
    Up,
    Refresh,
    View(Layout),
    Hidden,
    Recent(PathBuf),
    Select(PathBuf),
    Enter(PathBuf),
    Name(String),
    Filter(Option<Category>),
    NewFolder,
    FolderName(String),
    CancelFolder,
    Create,
    Page(bool),
    Scrolled { generation: u64, offset: f32 },
    Confirm,
}

impl Entry {
    fn visible(&self, hidden: bool, purpose: Purpose, filter: Option<Category>) -> bool {
        (hidden || !self.hidden)
            && (self.directory
                || if purpose.chooses_sound() {
                    self.regular_file && wav_extension(&self.path)
                } else if purpose.uploads() {
                    self.regular_file
                } else {
                    purpose.shows_types() && filter.is_none_or(|kind| self.category == Some(kind))
                })
    }
}

fn wav_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
}

pub struct Picker {
    pub purpose: Purpose,
    pub layout: Layout,
    pub hidden: bool,
    pub current: PathBuf,
    pub known: Vec<PathBuf>,
    selected: Option<usize>,
    upload_selected: Vec<usize>,
    pub filename: String,
    pub filter: Option<Category>,
    pub new_folder: Option<String>,
    pub problem: Option<Problem>,
    pub hint: Option<Hint>,
    pub page: usize,
    pub scroll_y: Cell<f32>,
    pub listing_generation: u64,
    history: Vec<PathBuf>,
    position: usize,
    entries: Vec<Entry>,
    filtered: Vec<usize>,
    pending: Option<u64>,
    loaded: bool,
}

impl Picker {
    pub fn open(purpose: Purpose, initial: PathBuf, known: Vec<PathBuf>) -> (Self, Task<Message>) {
        let mut picker = Self::unscanned(purpose, initial.clone(), known);
        let task = picker.scan(initial, Navigation::Initial, false);
        (picker, task)
    }

    fn unscanned(purpose: Purpose, initial: PathBuf, known: Vec<PathBuf>) -> Self {
        Self {
            purpose,
            layout: Layout::default(),
            hidden: false,
            current: initial.clone(),
            known,
            selected: None,
            upload_selected: Vec::new(),
            filename: String::new(),
            filter: None,
            new_folder: None,
            problem: None,
            hint: None,
            page: 0,
            scroll_y: Cell::new(0.0),
            listing_generation: NEXT_LISTING.fetch_add(1, Ordering::Relaxed),
            history: vec![initial.clone()],
            position: 0,
            entries: Vec::new(),
            filtered: Vec::new(),
            pending: None,
            loaded: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_entries(count: usize) -> Self {
        let root = PathBuf::from("/fixture");
        let mut picker = Self::unscanned(Purpose::Destination, root.clone(), Vec::new());
        picker.entries = (0..count)
            .map(|index| Entry {
                path: root.join(format!("folder-{index:03}")),
                directory: true,
                hidden: false,
                regular_file: false,
                label: format!("folder-{index:03}"),
                category: None,
            })
            .collect();
        picker.loaded = true;
        picker.rebuild_filter();
        picker
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn can_back(&self) -> bool {
        !self.busy() && self.new_folder.is_none() && self.position > 0
    }

    pub fn can_forward(&self) -> bool {
        !self.busy() && self.new_folder.is_none() && self.position + 1 < self.history.len()
    }

    fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.filtered.iter().map(|&index| &self.entries[index])
    }

    pub fn page_len(&self) -> usize {
        self.filtered
            .len()
            .saturating_sub(self.page * PAGE_SIZE)
            .min(PAGE_SIZE)
    }

    #[cfg(test)]
    pub fn page_entries(&self) -> impl Iterator<Item = &Entry> {
        self.page_slice(0..self.page_len())
    }

    pub fn page_slice(&self, indexes: std::ops::Range<usize>) -> impl Iterator<Item = &Entry> {
        let start = (self.page * PAGE_SIZE).min(self.filtered.len());
        self.filtered[start + indexes.start..start + indexes.end]
            .iter()
            .map(|&index| &self.entries[index])
    }

    pub fn is_empty(&self) -> bool {
        self.filtered.is_empty()
    }

    pub fn pages(&self) -> usize {
        self.filtered.len().div_ceil(PAGE_SIZE).max(1)
    }

    pub fn selection(&self) -> Option<&Entry> {
        self.entries.get(self.selected?)
    }

    pub fn upload_count(&self) -> usize {
        self.upload_selected.len()
    }

    pub fn is_selected(&self, entry: &Entry) -> bool {
        if self.purpose.uploads() && !entry.directory {
            self.upload_selected
                .iter()
                .any(|&i| std::ptr::eq(&self.entries[i], entry))
        } else {
            self.selection()
                .is_some_and(|selected| std::ptr::eq(selected, entry))
        }
    }

    fn rebuild_filter(&mut self) {
        let hidden = self.hidden;
        let purpose = self.purpose;
        let filter = self.filter;
        self.filtered.clear();
        self.filtered.extend(
            self.entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    entry.visible(hidden, purpose, filter).then_some(index)
                }),
        );
    }

    pub fn apply(&mut self, action: Action) -> Task<Message> {
        if let Action::Scrolled { generation, .. } = action {
            if generation == self.listing_generation {
                self.clear_entry_hint();
            }
            return Task::none();
        }
        if let Action::Hover(hint, entered) = action {
            if entered {
                self.hint = Some(hint);
            } else if self.hint.as_ref() == Some(&hint) {
                // An adjacent target can enter before the previous target leaves.
                self.hint = None;
            }
            return Task::none();
        }
        if (self.busy() && (self.new_folder.is_some() || !matches!(action, Action::Name(_))))
            || (self.new_folder.is_some()
                && !matches!(
                    action,
                    Action::FolderName(_) | Action::CancelFolder | Action::Create
                ))
        {
            return Task::none();
        }
        match action {
            Action::Back if self.can_back() => {
                let index = self.position - 1;
                return self.scan(
                    self.history[index].clone(),
                    Navigation::History(index),
                    false,
                );
            }
            Action::Forward if self.can_forward() => {
                let index = self.position + 1;
                return self.scan(
                    self.history[index].clone(),
                    Navigation::History(index),
                    false,
                );
            }
            Action::Up => {
                if let Some(parent) = self.current.parent() {
                    return self.navigate(parent.to_owned());
                }
            }
            Action::Refresh => {
                return self.scan(self.current.clone(), Navigation::Refresh, false);
            }
            Action::View(layout) => {
                self.layout = layout;
                self.reset_viewport();
            }
            Action::Hidden => {
                self.hidden = !self.hidden;
                self.reset_filter();
            }
            Action::Recent(path) if self.known.contains(&path) => return self.navigate(path),
            Action::Select(path) => {
                if let Some(index) = self
                    .filtered
                    .iter()
                    .copied()
                    .find(|&index| self.entries[index].path == path)
                {
                    self.selected = Some(index);
                    self.problem = None;
                    let entry = &self.entries[index];
                    if let Purpose::Upload { multiple, .. } = self.purpose {
                        if entry.directory {
                            // Changing directory clears selections when the next scan succeeds.
                        } else if !multiple {
                            self.upload_selected.clear();
                            self.upload_selected.push(index);
                        } else if let Some(i) =
                            self.upload_selected.iter().position(|&i| i == index)
                        {
                            self.upload_selected.remove(i);
                        } else {
                            if self.upload_selected.len()
                                < radiance_desktop::upload::UploadFiles::MAX_FILES
                            {
                                self.upload_selected.push(index);
                            }
                        }
                    }
                    if self.purpose.shows_types()
                        && !entry.directory
                        && let Some(name) = entry.path.file_name().and_then(OsStr::to_str)
                    {
                        self.filename = name.to_owned();
                    }
                }
            }
            Action::Enter(path) => {
                if self
                    .visible()
                    .any(|entry| entry.directory && entry.path == path)
                {
                    return self.navigate(path);
                }
            }
            Action::Name(name) if self.purpose.shows_types() => {
                self.filename = name;
                self.problem = None;
            }
            Action::Filter(filter) if self.purpose.shows_types() => {
                self.filter = filter;
                self.reset_filter();
            }
            Action::NewFolder if self.can_create_folder() => {
                self.new_folder = Some(String::new());
                self.problem = None;
            }
            Action::FolderName(value) if self.new_folder.is_some() => {
                self.new_folder = Some(value);
                self.problem = None;
            }
            Action::CancelFolder => {
                self.new_folder = None;
                self.problem = None;
            }
            Action::Create if !self.purpose.chooses_sound() && !self.purpose.uploads() => {
                if let Some(name) = self.new_folder.as_deref() {
                    if valid_name(name) {
                        let child = self.current.join(name);
                        return self.scan(child, Navigation::New, true);
                    }
                    self.problem = Some(Problem::InvalidName);
                }
            }
            Action::Page(next) => {
                self.reset_viewport();
                self.page = if next {
                    (self.page + 1).min(self.pages() - 1)
                } else {
                    self.page.saturating_sub(1)
                };
            }
            _ => {}
        }
        Task::none()
    }

    fn clear_entry_hint(&mut self) {
        if matches!(self.hint, Some(Hint::Entry(_))) {
            self.hint = None;
        }
    }

    fn reset_viewport(&mut self) {
        self.scroll_y.set(0.0);
        self.listing_generation = NEXT_LISTING.fetch_add(1, Ordering::Relaxed);
        self.clear_entry_hint();
    }

    fn reset_filter(&mut self) {
        self.reset_viewport();
        self.page = 0;
        self.rebuild_filter();
        self.upload_selected
            .retain(|index| self.filtered.binary_search(index).is_ok());
        if self
            .selected
            .is_some_and(|index| self.filtered.binary_search(&index).is_err())
        {
            self.selected = None;
        }
    }

    fn navigate(&mut self, path: PathBuf) -> Task<Message> {
        if self.current == path && self.loaded {
            return Task::none();
        }
        self.scan(path, Navigation::New, false)
    }

    fn scan(&mut self, path: PathBuf, mode: Navigation, created: bool) -> Task<Message> {
        let id = NEXT_SCAN.fetch_add(1, Ordering::Relaxed);
        self.pending = Some(id);
        self.clear_entry_hint();
        self.problem = None;
        let (sender, receiver) = iced::futures::channel::oneshot::channel();
        // Directory reads can block on mounted filesystems; keep them off the UI executor.
        let spawn = std::thread::Builder::new()
            .name("radiance-picker".into())
            .spawn(move || {
                let _ = sender.send(scan_directory(id, path, mode, created));
            });
        if spawn.is_err() {
            self.pending = None;
            self.problem = Some(if created {
                Problem::Create
            } else {
                Problem::Read
            });
            return Task::none();
        }
        Task::perform(receiver, move |result| match result {
            Ok(scan) => Message::PickerScanned(scan),
            Err(_) => Message::PickerScanLost(id),
        })
    }

    pub fn fail_scan(&mut self, id: u64) {
        if self.pending == Some(id) {
            self.pending = None;
            self.problem = Some(Problem::Read);
        }
    }

    pub fn finish(&mut self, scan: Scan) -> bool {
        if self.pending != Some(scan.id) {
            return false;
        }
        self.pending = None;
        let entries = match scan.result {
            Ok(entries) => entries,
            Err(problem) => {
                self.problem = Some(problem);
                return false;
            }
        };
        match scan.mode {
            Navigation::New if self.current != scan.path => {
                self.history.truncate(self.position + 1);
                self.history.push(scan.path.clone());
                self.position += 1;
            }
            Navigation::History(index) => self.position = index,
            _ => {}
        }
        self.current = scan.path;
        self.entries = entries;
        self.reset_viewport();
        self.rebuild_filter();
        self.loaded = true;
        self.selected = None;
        self.upload_selected.clear();
        self.page = 0;
        if scan.created {
            self.new_folder = None;
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn finish_test_initial_scan(&mut self) {
        let scan = scan_directory(
            self.pending.expect("initial scan is in flight"),
            self.current.clone(),
            Navigation::Initial,
            false,
        );
        assert!(self.finish(scan));
    }

    pub fn result(&self) -> Result<(String, PathBuf), Problem> {
        let folder = self
            .selection()
            .filter(|entry| entry.directory)
            .map_or(&self.current, |entry| &entry.path);
        if !self.ready() || !folder.is_dir() {
            return Err(Problem::Missing);
        }
        let path = if self.purpose.shows_types() && !self.filename.is_empty() {
            if !valid_name(&self.filename) {
                return Err(Problem::InvalidName);
            }
            let path = folder.join(&self.filename);
            match path.symlink_metadata() {
                Ok(_) => return Err(Problem::Exists),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(problem(error, false)),
            }
            path
        } else {
            folder.clone()
        };
        let target = path
            .to_str()
            .filter(|value| !value.chars().any(char::is_control))
            .ok_or(Problem::UnsupportedPath)?;
        Ok((target.to_owned(), folder.clone()))
    }

    pub fn selected_sound(&self) -> Result<PathBuf, Problem> {
        let entry = self
            .selection()
            .filter(|entry| entry.regular_file && !entry.directory)
            .filter(|entry| entry.path.is_absolute() && wav_extension(&entry.path))
            .filter(|_| self.purpose.chooses_sound() && self.ready())
            .ok_or(Problem::SoundUnavailable)?;
        // The entry may have changed since the scan; the importer must also
        // validate the opened file before installing any content.
        if !entry
            .path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
        {
            return Err(Problem::SoundUnavailable);
        }
        Ok(entry.path.clone())
    }

    pub fn selected_upload(&self) -> Result<radiance_desktop::upload::UploadFiles, Problem> {
        use radiance_desktop::upload::UploadFiles;
        let Purpose::Upload { multiple, .. } = self.purpose else {
            return Err(Problem::UploadUnavailable);
        };
        if !self.ready() || self.upload_selected.is_empty() {
            return Err(Problem::UploadUnavailable);
        }
        let files = self
            .upload_selected
            .iter()
            .map(|&index| {
                let entry = self.entries.get(index).ok_or(Problem::UploadUnavailable)?;
                if !entry.path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    return Err(Problem::UploadUnavailable);
                }
                entry
                    .path
                    .to_str()
                    .map(str::to_owned)
                    .ok_or(Problem::UnsupportedPath)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let files = UploadFiles(files);
        if !files.valid(multiple) {
            return Err(Problem::UnsupportedPath);
        }
        Ok(files)
    }

    pub fn can_create_folder(&self) -> bool {
        self.ready() && !self.purpose.chooses_sound() && !self.purpose.uploads()
    }

    pub fn can_confirm(&self) -> bool {
        self.ready()
            && (!self.purpose.uploads() || !self.upload_selected.is_empty())
            && (!self.purpose.chooses_sound()
                || self
                    .selection()
                    .is_some_and(|entry| entry.regular_file && !entry.directory))
    }

    pub fn ready(&self) -> bool {
        self.loaded && !self.busy() && self.new_folder.is_none()
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|c| c == '/' || c.is_control())
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
}
