use super::super::scan::{display, read};
use super::*;
use std::fs;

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
    let (mut picker, _) = Picker::open(Purpose::Save { start_after: false }, root.clone(), vec![]);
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
    let first = Hint::Tool("Back".into());
    let next = Hint::Tool("Forward".into());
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
    let (mut picker, _) = Picker::open(Purpose::Save { start_after: false }, root.clone(), vec![]);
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

#[test]
fn browser_upload_requires_explicit_regular_file_selection_and_rechecks_paths() {
    let root = fixture();
    let a = root.join("a.png");
    let b = root.join("b.txt");
    let hidden = root.join(".private");
    let link = root.join("link.txt");
    for path in [&a, &b, &hidden] {
        fs::write(path, []).unwrap();
    }
    std::os::unix::fs::symlink(&b, &link).unwrap();
    let (mut picker, _) = Picker::open(
        Purpose::Upload {
            id: 7,
            multiple: true,
        },
        root.clone(),
        vec![],
    );
    picker.finish_test_initial_scan();
    assert!(!picker.can_confirm());
    assert!(!picker.can_create_folder());
    assert_eq!(picker.page_entries().count(), 2);
    let _ = picker.apply(Action::Select(link));
    assert!(!picker.can_confirm());
    let _ = picker.apply(Action::Select(a.clone()));
    let _ = picker.apply(Action::Select(b.clone()));
    assert_eq!(
        picker.selected_upload().unwrap().0,
        vec![a.to_str().unwrap(), b.to_str().unwrap()]
    );
    let _ = picker.apply(Action::Select(b.clone()));
    assert_eq!(
        picker.selected_upload().unwrap().0,
        vec![a.to_str().unwrap()]
    );
    fs::remove_file(&a).unwrap();
    assert_eq!(
        picker.selected_upload().unwrap_err(),
        Problem::UploadUnavailable
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn single_browser_upload_replaces_previous_selection() {
    let root = fixture();
    let a = root.join("a");
    let b = root.join("b");
    for path in [&a, &b] {
        fs::write(path, []).unwrap();
    }
    let (mut picker, _) = Picker::open(
        Purpose::Upload {
            id: 1,
            multiple: false,
        },
        root.clone(),
        vec![],
    );
    picker.finish_test_initial_scan();
    let _ = picker.apply(Action::Select(a));
    let _ = picker.apply(Action::Select(b.clone()));
    let _ = picker.apply(Action::Select(b.clone()));
    assert_eq!(
        picker.selected_upload().unwrap().0,
        vec![b.to_str().unwrap()]
    );
    fs::remove_dir_all(root).unwrap();
}
