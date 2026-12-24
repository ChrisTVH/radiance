use super::navigation::navigation_uri;

#[test]
fn chrome_navigation_accepts_http_and_keeps_signed_links_intact() {
    let address = "https://downloads.example/file?token=A%2FB%3D#part";
    assert_eq!(navigation_uri(address).unwrap().as_str(), address);
    assert!(navigation_uri("http://127.0.0.1:8080/").is_some());
    assert!(navigation_uri("about:blank").is_some());
    for address in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,x",
        "not a url",
    ] {
        assert!(navigation_uri(address).is_none(), "{address}");
    }
}

#[cfg(feature = "offscreen")]
const NATIVE_CACHE_FIXTURE: &str = "RADIANCE_NATIVE_CACHE_FIXTURE";

/// Exercise independent GTK processes over one private cache. There must not
/// be a dependency on a user's profile, network or desktop.
#[cfg(feature = "offscreen")]
#[test]
#[ignore = "private WebKitGTK display; run from an isolated D-Bus session"]
fn native_filter_cache_reuses_complete_groups_across_processes() {
    use crate::offscreen::{Compositor, DisplaySocket};
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let socket = DisplaySocket::new().unwrap();
    let _display = Compositor::start(socket.path(), [640, 480], |_| {}).unwrap();
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let cache = root.path().join("browser-filters");
    let run = |phase: &str| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "linux::browser::webview::tests::native_filter_cache_fixture",
            "--nocapture",
        ])
        .env(NATIVE_CACHE_FIXTURE, phase)
        .env("RADIANCE_NATIVE_CACHE_DIRECTORY", &cache)
        .env("WAYLAND_DISPLAY", socket.path())
        .env("GDK_BACKEND", "wayland")
        .env("GTK_A11Y", "none")
        .env("GDK_DEBUG", "no-portals")
        .env("GSK_RENDERER", "cairo")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_CACHE_HOME", root.path().join("cache"))
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY");
        assert!(cmd.status().unwrap().success());
    };

    run("cold");
    run("warm");
    let store = fs::read_dir(cache.join("native-v1"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .find(|path| fs::read_dir(path).unwrap().next().is_some())
        .expect("compiled native store");
    let victim = fs::read_dir(store).unwrap().next().unwrap().unwrap().path();
    fs::remove_file(victim).unwrap();
    run("repair");
    run("warm");
    run("changed");
    run("warm");
}

#[cfg(feature = "offscreen")]
#[test]
#[ignore = "private fixture launched by native_filter_cache_reuses_complete_groups_across_processes"]
fn native_filter_cache_fixture() {
    use super::{Browser, filters::FilterStore, gtk, webkit};
    use std::{path::PathBuf, time::Instant};
    let Some(phase) = std::env::var_os(NATIVE_CACHE_FIXTURE) else {
        return;
    };
    let cache = PathBuf::from(std::env::var_os("RADIANCE_NATIVE_CACHE_DIRECTORY").unwrap());
    gtk::init().unwrap();
    let parts = [0, 1].map(|partition| {
        let rules = (0..20_000).map(|id| format!(
            r#"{{"trigger":{{"url-filter":"native-cache-{partition}-{id}"}},"action":{{"type":"block"}}}}"#
        )).collect::<Vec<_>>().join(",");
        format!("[{rules}]").into_bytes()
    });
    let mut parts = parts.to_vec();
    if phase == "changed" {
        parts.push(br#"[{"trigger":{"url-filter":"changed"},"action":{"type":"block"}}]"#.to_vec());
    }
    let started = Instant::now();
    let prepared = webkit::glib::MainContext::default()
        .block_on(Browser::prepare_rule_parts_cached(&parts, &cache))
        .unwrap();
    assert_eq!(prepared.filters.len(), parts.len());
    let FilterStore::Cached(slot) = prepared.store.as_ref() else {
        panic!("expected a usable private cache slot");
    };
    assert_eq!(slot.hit(), phase == "warm");
    println!("Native filter cache {phase:?}: {:?}", started.elapsed());
    let original = slot.path().to_owned();
    // Move the prepared group into an actual session: its independent lease
    // must protect the compiled files even after the caller drops ownership.
    let browser = Browser::from_filter(prepared, None, |_, _| {}).unwrap();
    let concurrent = super::filter_cache::CacheSlot::acquire(&cache, &parts).unwrap();
    assert_ne!(concurrent.path(), original);
    drop(concurrent);
    drop(browser);
}
