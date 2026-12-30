//! Native retirement must never claim a busy vault has been unmounted.
use super::*;
use radiance_platform::browser_storage::{
    ProfileStorage, begin_vault_operation, drain_pending_vaults, recover_stale_vaults,
};
use std::{fs, path::PathBuf};

const ROOT: &str = "RADIANCE_RETIREMENT_VAULT_FIXTURE_ROOT";

#[test]
#[ignore = "requires private GTK display, isolated keyring and FUSE"]
fn native_retirement_can_exit_without_false_drained() {
    keyring::assert_isolated();
    if let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) {
        assert!(root.starts_with(std::env::temp_dir()));
        assert_eq!(
            fs::read(root.join("retirement-fixture")).unwrap(),
            b"synthetic"
        );
        let storage = ProfileStorage::new(&root, 1);
        let lease = storage.open().unwrap();
        fs::write(lease.data.join("sample"), b"kept data").unwrap();
        let handle = fs::File::open(&lease.cookies).unwrap();
        drop(lease);

        let (sink, _) = EventSink::new();
        let size = [1000, 700];
        let compositor = private_compositor(&sink, size).unwrap();
        gtk::init().unwrap();
        let application = gtk::Application::new(
            Some("org.radiance.RetirementVaultSmoke"),
            gio::ApplicationFlags::NON_UNIQUE,
        );
        application.register(None::<&gio::Cancellable>).unwrap();
        let host = Host::new(
            &application,
            sink.clone(),
            Config {
                external_chrome: false,
                language: radiance_desktop::i18n::Language::English,
                filter_region: bridge::FilterRegion::English,
                search_engine: Default::default(),
                units: Default::default(),
                colors: *radiance_desktop::theme::Appearance::Dark.colors(),
                profile_root: None,
                catalog_available: true,
                profiles: Default::default(),
                enabled: true,
                memory_saver_secs: None,
                expanded: false,
                blocked: false,
                visible: true,
                text_scale: 1.,
                size,
            },
            compositor,
        );
        let opening = begin_vault_operation();
        host.owner_gone();
        // Simulate expiry without waiting wall-clock seconds. An open worker
        // must prevent fallback even after the nominal grace period.
        host.storage_idle_since
            .set(Some(Instant::now() - super::VAULT_RETIREMENT_GRACE));
        assert!(!host.finish_if_drained());
        assert!(host.storage_idle_since.get().is_none());
        drop(opening);
        assert!(!host.finish_if_drained(), "a new grace period is required");
        host.storage_idle_since
            .set(Some(Instant::now() - super::VAULT_RETIREMENT_GRACE));
        wait_for("retired native host may exit", || host.finish_if_drained());
        assert!(!sink.drained());
        assert!(
            storage.prepare_removal().is_err(),
            "busy lease still owns its lock"
        );
        // Exit the isolated child with the file intentionally open. OS
        // cleanup closes the handle and releases the lock, not the mount.
        std::hint::black_box(&handle);
        std::process::exit(0);
    }

    let root = glib::mkdtemp(std::env::temp_dir().join("radiance-retirement-test-XXXXXX")).unwrap();
    fs::write(root.join("retirement-fixture"), b"synthetic").unwrap();
    let socket = DisplaySocket::new().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    configure_test(&mut child, &socket);
    assert!(
        child
            .env(ROOT, &root)
            .args([
                "--exact",
                "host::window::smoke::retirement::native_retirement_can_exit_without_false_drained",
                "--ignored",
                "--nocapture",
            ])
            .status()
            .unwrap()
            .success()
    );
    let mount = root.join("browser-profiles/1/mount");
    recover_stale_vaults(&root).unwrap();
    assert!(
        !mount.join("data").exists(),
        "normal recovery unmounted the vault"
    );
    let storage = ProfileStorage::new(&root, 1);
    let reopened = storage.open().unwrap();
    assert_eq!(
        fs::read(reopened.data.join("sample")).unwrap(),
        b"kept data"
    );
    drop(reopened);
    drain_pending_vaults(Duration::from_secs(10)).unwrap();
    fs::remove_dir_all(root).unwrap();
}
