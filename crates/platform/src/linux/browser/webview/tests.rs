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
    run("shrink");
    run("cache-preservation");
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
    if phase == "cache-preservation" {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::Duration,
        };
        use webkit::{
            CookiePersistentStorage, LoadEvent, NetworkSession, WebView, gio, prelude::*,
        };
        let root = cache.join("http-cache-fixture");
        std::fs::create_dir_all(&root).unwrap();
        let data = root.join("data");
        let disk = root.join("cache");
        let cookies = root.join("cookies.sqlite");
        let session = NetworkSession::new(data.to_str(), disk.to_str());
        let cookies_manager = session.cookie_manager().unwrap();
        cookies_manager
            .set_persistent_storage(cookies.to_str().unwrap(), CookiePersistentStorage::Sqlite);
        let context = webkit::glib::MainContext::default();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let uri = format!("http://{}/", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(25);
            let html = b"<!doctype html><title>state fixture</title>";
            let mut response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: public, max-age=3600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                html.len()
            ).into_bytes();
            response.extend_from_slice(html);
            while std::time::Instant::now() < deadline {
                let (mut conn, _) = match listener.accept() {
                    Ok(conn) => conn,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(error) => panic!("fixture accept: {error}"),
                };
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_millis(800)))
                    .unwrap();
                conn.set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0; 4096];
                // WebKit may preconnect more than once or close an unused
                // socket. Only serve a real navigation request.
                if let Ok(count) = conn.read(&mut request)
                    && request[..count].starts_with(b"GET / ")
                    && conn.write_all(&response).is_ok()
                {
                    return;
                }
            }
            panic!("fixture navigation was not served");
        });
        context
            .block_on(
                cookies_manager.add_cookie_future(&webkit::soup::Cookie::new(
                    "radiance-fixture",
                    "preserve",
                    "127.0.0.1",
                    "/",
                    3600,
                )),
            )
            .unwrap();
        let view = WebView::builder().network_session(&session).build();
        let window = gtk::Window::new();
        window.set_child(Some(&view));
        let loaded = webkit::glib::MainLoop::new(Some(&context), false);
        let ready = loaded.clone();
        view.connect_load_changed(move |_, event| {
            if event == LoadEvent::Finished {
                ready.quit();
            }
        });
        let timeout = loaded.clone();
        webkit::glib::timeout_add_local_once(Duration::from_secs(25), move || timeout.quit());
        window.present();
        view.load_uri(&uri);
        loaded.run();
        server.join().unwrap();
        let stored = context
            .block_on(view.evaluate_javascript_future(
                "localStorage.setItem('fixture','preserve'); localStorage.getItem('fixture')",
                None,
                None,
            ))
            .unwrap();
        assert_eq!(stored.to_str().as_str(), "preserve");
        let mut before = context
            .block_on(cookies_manager.cookies_future(&uri))
            .unwrap();
        assert!(before.iter_mut().any(|cookie| {
            cookie
                .name()
                .is_some_and(|name| name.as_str() == "radiance-fixture")
        }));
        let cancel = gio::Cancellable::new();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        super::session::clear_http_cache(
            &session.website_data_manager().unwrap(),
            &cancel,
            move |result| {
                let _ = sender.send(result);
            },
        );
        context.block_on(receiver).unwrap().unwrap();
        let mut after = context
            .block_on(cookies_manager.cookies_future(&uri))
            .unwrap();
        assert!(after.iter_mut().any(|cookie| {
            cookie
                .name()
                .is_some_and(|name| name.as_str() == "radiance-fixture")
        }));
        let stored = context
            .block_on(view.evaluate_javascript_future(
                "localStorage.getItem('fixture')",
                None,
                None,
            ))
            .unwrap();
        assert_eq!(stored.to_str().as_str(), "preserve");
        window.close();
        return;
    }
    if phase == "shrink" {
        use super::{filter_cache::CacheSlot, filters::prepare_cached_slot};
        let cache = cache.join("shrink-fixture");
        let parts = (0..3)
            .map(|id| {
                format!(
                    r#"[{{"trigger":{{"url-filter":"shrink-{id}"}},"action":{{"type":"block"}}}}]"#
                )
                .into_bytes()
            })
            .collect::<Vec<_>>();
        let context = webkit::glib::MainContext::default();
        let first = CacheSlot::acquire(&cache, &parts).unwrap();
        let path = first.path().to_owned();
        let original = context
            .block_on(prepare_cached_slot(first, &parts))
            .unwrap();
        assert_eq!(original.filters.len(), 3);
        // Occupy all other slots so the shrink must reuse the released first
        // generation instead of writing into an empty cache directory.
        let other: Vec<_> = (0..3)
            .map(|_| CacheSlot::acquire(&cache, &parts).unwrap())
            .collect();
        assert!(CacheSlot::acquire(&cache, &parts).is_none());
        drop(original);
        let next = CacheSlot::acquire(&cache, &parts[..1]).unwrap();
        assert_eq!(next.path(), path);
        assert_eq!(next.obsolete_parts(1).unwrap(), vec![1, 2]);
        let reduced = context
            .block_on(prepare_cached_slot(next, &parts[..1]))
            .unwrap();
        let FilterStore::Cached(slot) = reduced.store.as_ref() else {
            panic!("shrink must keep the verified native slot");
        };
        assert_eq!(reduced.filters.len(), 1);
        assert!(slot.obsolete_parts(1).unwrap().is_empty());
        assert!(other.iter().all(|lease| lease.path() != slot.path()));
        drop(reduced);
        let hit = CacheSlot::acquire(&cache, &parts[..1]).unwrap();
        assert!(hit.hit());
        assert!(hit.obsolete_parts(1).unwrap().is_empty());
        return;
    }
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
