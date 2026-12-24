use super::*;
use crate::{ProfileColor, ProfileDraft};

fn draft(name: &str, mode: ProfileMode) -> ProfileDraft {
    ProfileDraft {
        name: name.into(),
        mode,
        color: ProfileColor::Blue,
    }
}

#[test]
fn profile_identity_survives_edits_and_deleted_ids_are_not_reused() {
    let mut catalog = ProfileCatalog::default();
    let first = catalog
        .upsert(None, draft("Games", ProfileMode::Persistent))
        .unwrap();
    let second = catalog
        .upsert(None, draft("Work", ProfileMode::Ephemeral))
        .unwrap();
    assert!(
        catalog
            .upsert(None, draft(" games ", ProfileMode::Ephemeral))
            .is_none()
    );
    assert!(
        catalog
            .upsert(Some(first), draft("Personal", ProfileMode::Ephemeral))
            .is_some()
    );
    assert_eq!(catalog.get(first).unwrap().name(), "Personal");
    assert!(catalog.set_default(Some(first)));
    assert!(catalog.remove(first));
    assert_eq!(catalog.default_id(), None);
    assert!(
        catalog
            .upsert(None, draft("New", ProfileMode::Persistent))
            .unwrap()
            > second
    );
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn persistent_storage_is_selected_only_for_the_chosen_mode() {
    crate::profiles::assert_isolated_keyring();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    native_fs::create_private_directories(&root).unwrap();
    let store = ProfileStore::new(&root);
    let mut catalog = ProfileCatalog::default();
    let first = catalog
        .upsert(None, draft("Games", ProfileMode::Persistent))
        .unwrap();
    let second = catalog
        .upsert(None, draft("Work", ProfileMode::Ephemeral))
        .unwrap();
    store.replace(&ProfileCatalog::default(), &catalog).unwrap();
    assert!(matches!(
        store.session(None).unwrap(),
        SessionProfile::Ephemeral
    ));
    assert!(matches!(
        store.session(Some(second)).unwrap(),
        SessionProfile::Ephemeral
    ));
    assert!(!root.join("browser-profiles").exists());
    let held = store.session(Some(first)).unwrap();
    assert!(matches!(held, SessionProfile::Persistent(_)));
    assert!(store.delete(&catalog, first).is_err());
    drop(held);
    store.delete(&catalog, first).unwrap();
    assert!(store.session(Some(first)).is_err());
    assert!(store.session(Some(999)).is_err());
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn opening_the_store_completes_a_committed_deletion_after_interruption() {
    crate::profiles::assert_isolated_keyring();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    native_fs::create_private_directories(&root).unwrap();
    let store = ProfileStore::new(&root);
    let mut catalog = ProfileCatalog::default();
    let id = catalog
        .upsert(None, draft("Games", ProfileMode::Persistent))
        .unwrap();
    store.replace(&ProfileCatalog::default(), &catalog).unwrap();
    let SessionProfile::Persistent(lease) = store.session(Some(id)).unwrap() else {
        unreachable!()
    };
    let data = lease.data.clone();
    fs::write(data.join("sample"), b"fixture").unwrap();
    drop(lease);
    catalog.remove(id);
    store.write(&catalog, Some(id)).unwrap();
    assert!(!data.exists());
    assert!(
        root.join("browser-profiles")
            .join(id.to_string())
            .join("ciphertext")
            .exists()
    );
    assert_eq!(store.load().unwrap(), catalog);
    assert!(!data.exists());
    assert!(store.read_record().unwrap().pending_delete.is_none());
    assert_eq!(store.load().unwrap(), catalog);
}

#[test]
#[ignore = "requires isolated Secret Service fixture"]
fn store_roundtrips_and_deletes_only_the_selected_profile_data() {
    crate::profiles::assert_isolated_keyring();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    native_fs::create_private_directories(&root).unwrap();
    let store = ProfileStore::new(&root);
    let empty = store.load().unwrap();
    let mut catalog = empty.clone();
    let first = catalog
        .upsert(None, draft("Games", ProfileMode::Persistent))
        .unwrap();
    let second = catalog
        .upsert(None, draft("Work", ProfileMode::Persistent))
        .unwrap();
    catalog.set_default(Some(first));
    store.replace(&empty, &catalog).unwrap();
    assert_eq!(store.load().unwrap(), catalog);
    let first_lease = ProfileStorage::new(&root, first).open().unwrap();
    let second_lease = ProfileStorage::new(&root, second).open().unwrap();
    fs::write(first_lease.data.join("sample"), b"first").unwrap();
    fs::write(second_lease.data.join("sample"), b"second").unwrap();
    assert!(store.delete(&catalog, first).is_err());
    assert_eq!(store.load().unwrap(), catalog);
    let first_data = first_lease.data.clone();
    drop(first_lease);
    let next = store.delete(&catalog, first).unwrap();
    assert_eq!(next.default_id(), None);
    assert!(!first_data.exists());
    assert_eq!(
        fs::read(second_lease.data.join("sample")).unwrap(),
        b"second"
    );
    assert_eq!(store.load().unwrap(), next);
    assert!(store.replace(&catalog, &catalog).is_err());
}

#[test]
fn profile_palette_preserves_colors_and_legacy_gray_catalogs() {
    let expected = [
        ("blue", [0x4f, 0xa0, 0xc4]),
        ("purple", [0x8f, 0x84, 0xc4]),
        ("turquoise", [0x7f, 0xc0, 0xa9]),
        ("green", [0x9f, 0xbe, 0x80]),
        ("yellow", [0xd6, 0xc1, 0x8a]),
        ("orange", [0xc9, 0x7f, 0x45]),
        ("pink", [0xc9, 0x9b, 0xbf]),
        ("red", [0xc9, 0x7f, 0x78]),
    ];
    assert_eq!(ProfileColor::ALL.len(), expected.len());
    for (color, (serialized, rgb)) in ProfileColor::ALL.into_iter().zip(expected) {
        assert_eq!(color.rgb(), rgb);
        let value = serde_json::to_value(color).unwrap();
        assert_eq!(value, serialized);
        assert_eq!(
            serde_json::from_value::<ProfileColor>(value).unwrap(),
            color
        );
    }
    // The retired gray option must not invalidate existing profile identities.
    let catalog: ProfileCatalog = serde_json::from_value(serde_json::json!({
        "version": 1, "next_id": 8, "default": 7,
        "profiles": [{"id": 7, "name": "Work", "mode": "persistent", "color": "gray"}]
    }))
    .unwrap();
    assert!(catalog.valid());
    assert_eq!(catalog.default_id(), Some(7));
    let profile = catalog.get(7).unwrap();
    assert_eq!(profile.mode(), ProfileMode::Persistent);
    assert_eq!(profile.color(), ProfileColor::Blue);
    assert_eq!(profile.name(), "Work");
}

#[test]
fn legacy_catalog_is_rejected_without_overwriting_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    native_fs::create_private_directories(&root).unwrap();
    let legacy = root.join(LEGACY);
    native_fs::create_new_private(&legacy)
        .unwrap()
        .write_all(b"legacy catalog")
        .unwrap();
    let store = ProfileStore::new(&root);
    assert_eq!(store.load().unwrap_err().kind(), io::ErrorKind::Unsupported);
    assert!(
        store
            .replace(&ProfileCatalog::default(), &ProfileCatalog::default())
            .is_err()
    );
    assert_eq!(fs::read(&legacy).unwrap(), b"legacy catalog");
    assert!(!root.join(RECORD).exists());
}

#[test]
fn missing_catalog_cannot_reassign_an_existing_browser_vault() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    let folder = root.join("browser-profiles/1");
    native_fs::create_private_directories(&folder).unwrap();
    let store = ProfileStore::new(&root);
    assert_eq!(store.load().unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert!(
        store
            .replace(&ProfileCatalog::default(), &ProfileCatalog::default())
            .is_err()
    );
    assert!(folder.is_dir());
    assert!(!root.join(RECORD).exists());
}

#[test]
fn missing_published_catalog_is_not_treated_as_a_new_install() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    native_fs::create_private_directories(&root).unwrap();
    super::super::publication::record(&root, READY).unwrap();
    assert!(ProfileStore::new(&root).load().is_err());
}
