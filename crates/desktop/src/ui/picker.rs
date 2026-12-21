use crate::{app::Message, profile::formats::Category, runtime::notifications::NotificationKind};
use iced::Task;
use std::{
    cell::Cell,
    ffi::OsStr,
    fs, io,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_SCAN: AtomicU64 = AtomicU64::new(1);
const PAGE_SIZE: usize = 168;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    Category,
    PartialDirectory,
    Destination,
    NotificationSound(NotificationKind),
    Save { start_after: bool },
}

impl Purpose {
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
    Tool(&'static str),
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

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub directory: bool,
    hidden: bool,
    regular_file: bool,
    label: String,
    category: Option<Category>,
}

impl Entry {
    pub fn label(&self) -> &str {
        &self.label
    }

    fn visible(&self, hidden: bool, purpose: Purpose, filter: Option<Category>) -> bool {
        (hidden || !self.hidden)
            && (self.directory
                || if purpose.chooses_sound() {
                    self.regular_file && wav_extension(&self.path)
                } else {
                    purpose.shows_types() && filter.is_none_or(|kind| self.category == Some(kind))
                })
    }
}

fn wav_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Missing,
    Permission,
    Exists,
    InvalidName,
    UnsupportedPath,
    SoundUnavailable,
    Read,
    Create,
}

#[derive(Clone, Copy)]
enum Navigation {
    Initial,
    New,
    History(usize),
    Refresh,
}

#[derive(Clone)]
pub struct Scan {
    id: u64,
    path: PathBuf,
    mode: Navigation,
    result: Result<Vec<Entry>, Problem>,
    created: bool,
}

pub struct Picker {
    pub purpose: Purpose,
    pub layout: Layout,
    pub hidden: bool,
    pub current: PathBuf,
    pub known: Vec<PathBuf>,
    selected: Option<usize>,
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
            filename: String::new(),
            filter: None,
            new_folder: None,
            problem: None,
            hint: None,
            page: 0,
            scroll_y: Cell::new(0.0),
            listing_generation: 0,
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
            Action::Create if !self.purpose.chooses_sound() => {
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
        self.listing_generation = self.listing_generation.wrapping_add(1);
        self.clear_entry_hint();
    }

    fn reset_filter(&mut self) {
        self.reset_viewport();
        self.page = 0;
        self.rebuild_filter();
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

    pub fn can_create_folder(&self) -> bool {
        self.ready() && !self.purpose.chooses_sound()
    }

    pub fn can_confirm(&self) -> bool {
        self.ready()
            && (!self.purpose.chooses_sound()
                || self
                    .selection()
                    .is_some_and(|entry| entry.regular_file && !entry.directory))
    }

    pub fn ready(&self) -> bool {
        self.loaded && !self.busy() && self.new_folder.is_none()
    }
}

fn scan_directory(id: u64, path: PathBuf, mode: Navigation, created: bool) -> Scan {
    let result = (|| {
        if created {
            fs::create_dir(&path).map_err(|e| problem(e, true))?;
        }
        read(&path).map_err(|e| problem(e, false))
    })();
    Scan {
        id,
        path,
        mode,
        result,
        created,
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

pub fn display(value: &OsStr) -> String {
    value
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
            {
                '�'
            } else {
                c
            }
        })
        .collect()
}

fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let path = entry.path();
        let directory = if kind.is_symlink() {
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_dir() => true,
                Ok(metadata) if metadata.is_file() => false,
                _ => continue,
            }
        } else if kind.is_dir() || kind.is_file() {
            kind.is_dir()
        } else {
            continue;
        };
        let filename = entry.file_name();
        entries.push(Entry {
            label: display(&filename),
            category: (!directory).then(|| crate::profile::formats::category(&path)),
            path,
            directory,
            regular_file: kind.is_file(),
            hidden: radiance_platform::dirs::is_hidden_name(&filename),
        });
    }
    entries.sort_by_cached_key(|entry| {
        (
            !entry.directory,
            entry.label().to_lowercase(),
            entry.path.clone(),
        )
    });
    Ok(entries)
}

fn problem(error: io::Error, create: bool) -> Problem {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Problem::Missing,
        io::ErrorKind::PermissionDenied => Problem::Permission,
        io::ErrorKind::AlreadyExists => Problem::Exists,
        _ if create => Problem::Create,
        _ => Problem::Read,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "radiance-picker-{}-{}",
            std::process::id(),
            NEXT_SCAN.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    fn finish(picker: &mut Picker, path: &Path, mode: Navigation, id: u64) -> bool {
        picker.finish(Scan {
            id,
            path: path.to_owned(),
            mode,
            result: read(path).map_err(|e| problem(e, false)),
            created: false,
        })
    }

    #[test]
    fn notification_sound_picker_only_selects_existing_regular_wavs() {
        let root = fixture();
        let folder = root.join("folder.wav");
        let wav = root.join("chime.WAV");
        let wav_hidden = root.join(".hidden.wav");
        let other = root.join("other.mp3");
        let link = root.join("link.wav");
        fs::create_dir(&folder).unwrap();
        for path in [&wav, &wav_hidden, &other] {
            fs::write(path, []).unwrap();
        }
        std::os::unix::fs::symlink(&wav, &link).unwrap();

        let (mut picker, _) = Picker::open(
            Purpose::NotificationSound(NotificationKind::Completed),
            root.clone(),
            vec![],
        );
        picker.finish_test_initial_scan();
        assert_eq!(picker.page_entries().count(), 2);
        assert!(!picker.can_confirm());
        assert!(!picker.can_create_folder());
        let _ = picker.apply(Action::NewFolder);
        assert!(picker.new_folder.is_none());
        let _ = picker.apply(Action::Select(link));
        assert!(picker.selection().is_none());
        let _ = picker.apply(Action::Select(other));
        assert!(picker.selection().is_none());
        let _ = picker.apply(Action::Select(folder));
        assert!(!picker.can_confirm());
        let _ = picker.apply(Action::Select(wav.clone()));
        assert!(picker.can_confirm());
        assert_eq!(picker.selected_sound(), Ok(wav.clone()));
        assert!(picker.filename.is_empty());
        let _ = picker.apply(Action::Hidden);
        assert_eq!(picker.page_entries().count(), 3);
        let _ = picker.apply(Action::Select(wav_hidden.clone()));
        assert_eq!(picker.selected_sound(), Ok(wav_hidden));
        let _ = picker.apply(Action::Hidden);
        assert!(!picker.can_confirm());

        let _ = picker.apply(Action::Select(wav.clone()));
        fs::remove_file(&wav).unwrap();
        assert_eq!(picker.selected_sound(), Err(Problem::SoundUnavailable));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn labels_preserve_natural_scripts_without_directional_controls() {
        let name = OsStr::new("café · العربية\u{200e}\n");
        assert_eq!(display(name), "café · العربية��");
        assert!(name.as_encoded_bytes().ends_with("\u{200e}\n".as_bytes()));
    }

    #[test]
    fn large_directory_pages_update_after_filter_changes_without_losing_selection() {
        let root = fixture();
        let (mut picker, _) =
            Picker::open(Purpose::Save { start_after: false }, root.clone(), vec![]);
        let entries = (0..1200)
            .map(|i| {
                let directory = i % 4 == 0;
                let hidden = i % 4 == 2;
                let label = format!("{i:04}");
                Entry {
                    path: root.join(&label),
                    directory,
                    hidden,
                    regular_file: !directory,
                    label,
                    category: (!directory).then_some(Category::Archive),
                }
            })
            .collect();
        assert!(picker.finish(Scan {
            id: picker.pending.unwrap(),
            path: root.clone(),
            mode: Navigation::Initial,
            result: Ok(entries),
            created: false,
        }));
        assert_eq!(picker.visible().count(), 900);
        assert_eq!(picker.pages(), 6);
        assert_eq!(picker.page_entries().count(), PAGE_SIZE);
        let _ = picker.apply(Action::Page(true));
        assert_eq!(picker.page_entries().next().unwrap().label(), "0224");
        let _ = picker.apply(Action::Select(root.join("0224")));
        assert_eq!(picker.selection().unwrap().label(), "0224");

        let _ = picker.apply(Action::Hidden);
        assert_eq!(picker.visible().count(), 1200);
        assert_eq!(picker.pages(), 8);
        assert_eq!(picker.page, 0);
        assert_eq!(picker.selection().unwrap().label(), "0224");

        let _ = picker.apply(Action::Filter(Some(Category::Document)));
        assert_eq!(picker.visible().count(), 300);
        assert!(picker.page_entries().all(|entry| entry.directory));
        assert_eq!(picker.selection().unwrap().label(), "0224");
        let _ = picker.apply(Action::Filter(None));
        let _ = picker.apply(Action::Select(root.join("0002")));
        assert_eq!(picker.selection().unwrap().label(), "0002");
        let _ = picker.apply(Action::Hidden);
        assert!(picker.selection().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_hover_exit_cannot_clear_the_current_hint() {
        let root = fixture();
        let (mut picker, _) = Picker::open(Purpose::Destination, root.clone(), vec![]);
        let first = Hint::Tool("Back");
        let next = Hint::Tool("Forward");
        let _ = picker.apply(Action::Hover(first.clone(), true));
        let _ = picker.apply(Action::Hover(next.clone(), true));
        let _ = picker.apply(Action::Hover(first, false));
        assert_eq!(picker.hint, Some(next.clone()));
        let _ = picker.apply(Action::Hover(next, false));
        assert_eq!(picker.hint, None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_moves_only_after_success_and_discards_forward_on_a_new_branch() {
        let root = fixture();
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let (mut picker, _) = Picker::open(Purpose::Destination, root.clone(), vec![root.clone()]);
        let first = picker.pending.unwrap();
        assert!(!finish(&mut picker, &a, Navigation::New, first + 1000));
        assert!(finish(&mut picker, &root, Navigation::Initial, first));
        picker.pending = Some(2);
        assert!(finish(&mut picker, &a, Navigation::New, 2));
        assert!(picker.can_back());
        picker.pending = Some(3);
        assert!(!finish(&mut picker, &b.join("missing"), Navigation::New, 3));
        assert_eq!(picker.current, a);
        picker.pending = Some(4);
        assert!(finish(&mut picker, &root, Navigation::History(0), 4));
        assert!(picker.can_forward());
        picker.pending = Some(5);
        assert!(finish(&mut picker, &b, Navigation::New, 5));
        assert!(!picker.can_forward());
        assert_eq!(picker.history, vec![root.clone(), b]);
        let _ = picker.apply(Action::Recent(a));
        assert!(!picker.busy());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filters_files_without_hiding_folders_and_toggles_dot_entries() {
        let root = fixture();
        fs::create_dir(root.join("Folder")).unwrap();
        fs::create_dir(root.join(".Hidden")).unwrap();
        fs::write(root.join("report.ODT"), "").unwrap();
        fs::write(root.join("source.tar.zst"), "").unwrap();
        let entries = read(&root).unwrap();
        let names = |hidden, purpose, filter| {
            entries
                .iter()
                .filter(|entry| entry.visible(hidden, purpose, filter))
                .map(Entry::label)
                .collect::<Vec<_>>()
        };
        let save = Purpose::Save { start_after: false };
        assert_eq!(names(false, Purpose::Destination, None), ["Folder"]);
        assert_eq!(
            names(false, save, Some(Category::Document)),
            ["Folder", "report.ODT"]
        );
        assert_eq!(
            names(true, save, Some(Category::Archive)),
            [".Hidden", "Folder", "source.tar.zst"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creating_a_folder_enters_it_without_replacing_an_existing_entry() {
        let root = fixture();
        let (mut picker, _) = Picker::open(Purpose::Category, root.clone(), vec![]);
        let id = picker.pending.unwrap();
        assert!(finish(&mut picker, &root, Navigation::Initial, id));
        let _ = picker.apply(Action::NewFolder);
        let _ = picker.apply(Action::FolderName("../sibling".into()));
        let _ = picker.apply(Action::Create);
        assert_eq!(picker.problem, Some(Problem::InvalidName));
        let _ = picker.apply(Action::Up);
        assert_eq!(picker.current, root);
        assert!(!picker.busy());
        let child = root.join("Made here");
        picker.pending = Some(30);
        assert!(picker.finish(scan_directory(30, child.clone(), Navigation::New, true)));
        assert_eq!(picker.current, child);
        assert!(picker.can_back());
        assert!(picker.new_folder.is_none());
        picker.pending = Some(31);
        assert!(!picker.finish(scan_directory(31, child.clone(), Navigation::New, true)));
        assert_eq!(picker.problem, Some(Problem::Exists));
        assert!(child.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn save_protects_existing_paths_and_accepts_only_single_names() {
        let root = fixture();
        let (mut picker, _) =
            Picker::open(Purpose::Save { start_after: false }, root.clone(), vec![]);
        let id = picker.pending.unwrap();
        assert!(finish(&mut picker, &root, Navigation::Initial, id));
        assert_eq!(picker.result().unwrap().0, root.to_str().unwrap());
        for bad in ["..", ".", "/tmp", "other/file", "abc/", "a\n", "   "] {
            picker.filename = bad.into();
            assert_eq!(picker.result(), Err(Problem::InvalidName), "{bad:?}");
        }
        picker.filename = "report.ods".into();
        assert_eq!(
            picker.result().unwrap().0,
            root.join("report.ods").to_str().unwrap()
        );
        fs::write(root.join("report.ods"), "keep").unwrap();
        assert_eq!(picker.result(), Err(Problem::Exists));
        fs::remove_dir_all(root).unwrap();
    }
}
