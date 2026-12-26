#![cfg(all(feature = "webkit", target_os = "linux"))]

use radiance_browser::{BlockingRules, gtk, open_ephemeral, webkit};
use std::{
    cell::{Cell, RefCell},
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use webkit::{LoadEvent, glib, prelude::*};

struct Fixture {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn new() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let requests = Arc::clone(&requests);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => Self::serve(stream, &requests),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("fixture accept: {error}"),
                    }
                }
            })
        };
        Self {
            address,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn serve(mut stream: TcpStream, requests: &Mutex<Vec<(String, String)>>) {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
        let mut headers = String::new();
        for _ in 0..128 {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        requests.lock().unwrap().push((path.clone(), headers));
        let (mime, extra, body) = match path.as_str() {
            "/" => (
                "text/html",
                "Set-Cookie: radiance_fixture=present; HttpOnly; Path=/\r\n",
                "<script src='/allowed.js'></script><script src='/blocked.js'></script><div class='advertisement'>ad</div><p>content</p>",
            ),
            "/profile/set" => (
                "text/html",
                "Set-Cookie: isolated_profile=present; HttpOnly; Max-Age=3600; Path=/\r\nCache-Control: no-store\r\n",
                "<script>localStorage.setItem('isolated-profile', 'present')</script><p>profile</p>",
            ),
            "/profile/probe" => ("text/html", "Cache-Control: no-store\r\n", "<p>probe</p>"),
            "/allowed.js" => ("application/javascript", "", "window.allowed = true;"),
            "/blocked.js" => ("application/javascript", "", "window.blocked = true;"),
            "/download" => (
                "application/octet-stream",
                "Content-Disposition: attachment; filename=fixture.zip\r\n",
                "synthetic download",
            ),
            _ => ("text/plain", "", ""),
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

fn run_loop(loop_: &glib::MainLoop) {
    let expired = Rc::new(Cell::new(false));
    let timeout = glib::timeout_add_local_once(Duration::from_secs(20), {
        let expired = Rc::clone(&expired);
        let loop_ = loop_.clone();
        move || {
            expired.set(true);
            loop_.quit();
        }
    });
    loop_.run();
    assert!(!expired.get(), "WebKit test timed out");
    timeout.remove();
}

/// Run in an isolated desktop session or with temporary XDG directories.
/// The window is not presented and no real download is written.
#[test]
#[ignore = "requires a GTK display and system WebKitGTK"]
fn webkit_blocks_requests_and_preserves_native_download_session() {
    gtk::init().unwrap();
    let fixture = Fixture::new();
    let rules = BlockingRules::compile([
        "/blocked.js$script\n##.advertisement\n127.0.0.1##+js(aeld, click, matchedFixture)",
    ])
    .unwrap();
    let context = glib::MainContext::default();
    let downloads = Rc::new(RefCell::new(Vec::new()));
    let download_loop = glib::MainLoop::new(None, false);
    let browser = context
        .block_on(open_ephemeral(&rules, {
            let downloads = Rc::clone(&downloads);
            let download_loop = download_loop.clone();
            move |download, suggested| {
                downloads.borrow_mut().push(suggested.to_owned());
                assert!(!download.allows_overwrite());
                download.cancel();
                download_loop.quit();
            }
        }))
        .unwrap();
    assert!(browser.is_ephemeral());
    // A failed replacement must not disable the existing network or cosmetic filters.
    assert!(
        context
            .block_on(browser.prepare_filters(b"not-json"))
            .is_err()
    );

    let window = gtk::Window::new();
    window.set_child(Some(browser.widget()));
    let page_loop = glib::MainLoop::new(None, false);
    let signal = browser.widget().connect_load_changed({
        let page_loop = page_loop.clone();
        move |_, event| {
            if event == LoadEvent::Finished {
                page_loop.quit();
            }
        }
    });
    browser.navigate(&fixture.url("/")).unwrap();
    run_loop(&page_loop);
    browser.widget().disconnect(signal);
    let result = context.block_on(browser.widget().evaluate_javascript_future(
        "JSON.stringify([window.allowed === true, window.blocked === true, getComputedStyle(document.querySelector('.advertisement')).display])",
        None, None,
    )).unwrap();
    assert_eq!(result.to_str().as_str(), "[true,false,\"none\"]");
    let registration = context
        .block_on(browser.widget().evaluate_javascript_future(
            r#"(() => {
            const node = document.createElement('div');
            let calls = 0, probes = 0;
            Object.defineProperty(node, 'tagName', { get() { probes++; throw Error('fixture'); } });
            node.addEventListener('click', function matchedFixture() { calls++; });
            node.dispatchEvent(new Event('click'));
            return JSON.stringify([calls, probes]);
        })()"#,
            None,
            None,
        ))
        .unwrap();
    assert_eq!(registration.to_str().as_str(), "[1,1]");
    {
        let requests = fixture.requests.lock().unwrap();
        assert!(requests.iter().any(|(path, _)| path == "/allowed.js"));
        assert!(!requests.iter().any(|(path, _)| path == "/blocked.js"));
    }

    browser.navigate(&fixture.url("/download")).unwrap();
    run_loop(&download_loop);
    assert_eq!(&*downloads.borrow(), &["fixture.zip"]);
    assert!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(path, headers)| path == "/download"
                && headers
                    .to_ascii_lowercase()
                    .contains("radiance_fixture=present"))
    );
    window.destroy();
}

fn load_profile_page(browser: &radiance_browser::Browser, address: &str) {
    let loop_ = glib::MainLoop::new(None, false);
    let signal = browser.widget().connect_load_changed({
        let loop_ = loop_.clone();
        move |_, event| {
            if event == LoadEvent::Finished {
                loop_.quit();
            }
        }
    });
    browser.navigate(address).unwrap();
    run_loop(&loop_);
    browser.widget().disconnect(signal);
}

#[test]
#[ignore = "requires a GTK display and system WebKitGTK"]
fn native_profile_worker() {
    use radiance_browser::{ProfileCatalog, ProfileDraft, ProfileMode, ProfileStore, open_profile};
    let Ok(root) = std::env::var("RADIANCE_TEST_PROFILE_ROOT") else {
        return;
    };
    assert_isolated_keyring();
    let origin = std::env::var("RADIANCE_TEST_PROFILE_ORIGIN").unwrap();
    let phase = std::env::var("RADIANCE_TEST_PROFILE_PHASE").unwrap();
    let root = std::path::Path::new(&root);
    let mut catalog = ProfileCatalog::default();
    let first = catalog
        .upsert(
            None,
            ProfileDraft {
                name: "persistent".into(),
                mode: ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    let second = catalog
        .upsert(
            None,
            ProfileDraft {
                name: "separate".into(),
                mode: ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    let temporary = phase.starts_with("ephemeral");
    if temporary {
        catalog
            .upsert(
                Some(first),
                ProfileDraft {
                    name: "persistent".into(),
                    mode: ProfileMode::Ephemeral,
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let id = if phase == "other" { second } else { first };
    let store = ProfileStore::new(root);
    store.replace(&store.load().unwrap(), &catalog).unwrap();
    gtk::init().unwrap();
    let context = glib::MainContext::default();
    let rules = BlockingRules::compile(["||ads.example^"]).unwrap();
    let browser = context
        .block_on(open_profile(
            &rules,
            store.session(Some(id)).unwrap(),
            |download, _| download.cancel(),
        ))
        .unwrap();
    assert_eq!(browser.is_ephemeral(), temporary);
    let window = gtk::Window::new();
    window.set_child(Some(browser.widget()));
    if phase.ends_with("-set") {
        load_profile_page(&browser, &format!("{origin}/profile/set"));
    }
    // Another tab in the same native session must observe the same storage.
    let tab = browser.new_tab();
    let tab_window = gtk::Window::new();
    tab_window.set_child(Some(tab.widget()));
    load_profile_page(&tab, &format!("{origin}/profile/probe"));
    let result = context
        .block_on(tab.widget().evaluate_javascript_future(
            "JSON.stringify(localStorage.getItem('isolated-profile'))",
            None,
            None,
        ))
        .unwrap()
        .to_str();
    let expected = if phase == "persistent-reopen" || phase.ends_with("-set") {
        "\"present\""
    } else {
        "null"
    };
    assert_eq!(result.as_str(), expected);
    drop(tab);
    drop(browser);
    if !temporary {
        // GTK still owns both views, even though all Rust tab handles are gone.
        assert!(store.delete(&catalog, id).is_err());
        assert_eq!(store.load().unwrap(), catalog);
    }
    tab_window.destroy();
    window.destroy();
    drop(tab_window);
    drop(window);
    if !temporary {
        // Give WebKit a main-loop turn to finalize the old session. Opening a
        // new lease in this process must not require restarting the application.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match store.session(Some(id)) {
                Ok(_) => break,
                Err(error) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "native lease still held: {error}"
                    );
                    context.block_on(glib::timeout_future(Duration::from_millis(25)));
                }
            }
        }
    }
}

/// Each phase is a new process, not just another WebView in the same GTK runtime.
#[test]
#[ignore = "requires a GTK display and system WebKitGTK"]
fn webkit_profiles_persist_and_isolate_across_processes() {
    assert_isolated_keyring();
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    radiance_platform::fs::create_private_directories(&root).unwrap();
    for phase in [
        "persistent-set",
        "persistent-reopen",
        "other",
        "ephemeral-set",
        "ephemeral-reopen",
        "persistent-reopen",
    ] {
        let start = fixture.requests.lock().unwrap().len();
        let executable = std::env::current_exe().unwrap();
        let mut child = if let Some(runner) = std::env::var_os("RADIANCE_TEST_EXEC_RUNNER") {
            let mut command = std::process::Command::new(runner);
            command.arg(&executable);
            command
        } else {
            std::process::Command::new(&executable)
        };
        let status = child
            .args([
                "--ignored",
                "--exact",
                "native_profile_worker",
                "--nocapture",
            ])
            .env("RADIANCE_TEST_PROFILE_ROOT", &root)
            .env("RADIANCE_TEST_PROFILE_ORIGIN", fixture.url(""))
            .env("RADIANCE_TEST_PROFILE_PHASE", phase)
            .status()
            .unwrap();
        assert!(status.success(), "profile phase failed: {phase}");
        let requests = fixture.requests.lock().unwrap();
        let expected_cookie = phase == "persistent-reopen" || phase.ends_with("-set");
        assert!(
            requests[start..].iter().any(|(path, headers)| {
                path == "/profile/probe"
                    && headers
                        .to_ascii_lowercase()
                        .contains("isolated_profile=present")
                        == expected_cookie
            }),
            "cookie isolation failed: {phase}"
        );
    }
}

#[test]
#[ignore = "requires a GTK display and system WebKitGTK"]
fn shared_protection_keeps_download_sessions_isolated_and_saves_only_to_the_chosen_path() {
    use radiance_browser::{Browser, SessionProfile, open_prepared_profile};
    gtk::init().unwrap();
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("chosen.zip");
    let rules = BlockingRules::compile(["/blocked.js$script"]).unwrap();
    let context = glib::MainContext::default();
    let filter = context
        .block_on(Browser::prepare_rule_parts(rules.native_parts()))
        .unwrap();
    let a = open_prepared_profile(filter.clone(), SessionProfile::Ephemeral, |d, _| d.cancel())
        .unwrap();
    let done = glib::MainLoop::new(None, false);
    let failed = Rc::new(Cell::new(false));
    let b = open_prepared_profile(filter, SessionProfile::Ephemeral, {
        let target = target.clone();
        let done = done.clone();
        let failed = Rc::clone(&failed);
        move |download, _| {
            let done = done.clone();
            let failed = Rc::clone(&failed);
            download.connect_failed(move |_, _| failed.set(true));
            download.connect_finished(move |_| done.quit());
            assert!(!download.allows_overwrite());
            download.set_destination(target.to_str().unwrap());
        }
    })
    .unwrap();
    let first = gtk::Window::new();
    first.set_child(Some(a.widget()));
    let second = gtk::Window::new();
    second.set_child(Some(b.widget()));
    load_profile_page(&a, &fixture.url("/"));
    b.navigate(&fixture.url("/download")).unwrap();
    run_loop(&done);
    assert!(!failed.get());
    assert_eq!(std::fs::read(&target).unwrap(), b"synthetic download");
    let received = fixture.requests.lock().unwrap();
    assert!(
        received
            .iter()
            .any(|(path, headers)| path == "/download" && !headers.contains("radiance_fixture"))
    );
    assert!(!received.iter().any(|(path, _)| path == "/blocked.js"));
    drop(received);
    first.destroy();
    second.destroy();
}

/// Closing the last tab must not cancel a transfer whose destination is pending.
/// A context is owned by its active tabs and any native downloads, not a global default.
#[test]
#[ignore = "requires a GTK display and system WebKitGTK"]
fn native_context_is_released_after_last_tab_and_download() {
    assert_isolated_keyring();
    use radiance_browser::{Browser, ProfileDraft, ProfileMode, ProfileStore, open_profile};
    use std::os::unix::fs::PermissionsExt;

    gtk::init().unwrap();
    assert!(!Browser::has_active_downloads());
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("chosen.zip");
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = ProfileStore::new(temp.path());
    let previous = store.load().unwrap();
    let mut catalog = previous.clone();
    let id = catalog
        .upsert(
            None,
            ProfileDraft {
                name: "Synthetic transfer".into(),
                mode: ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    store.replace(&previous, &catalog).unwrap();
    let rules = BlockingRules::compile(["/blocked.js$script"]).unwrap();
    let main = glib::MainContext::default();
    let pending = Rc::new(RefCell::new(None));
    let offered = glib::MainLoop::new(None, false);
    let browser = main
        .block_on(open_profile(&rules, store.session(Some(id)).unwrap(), {
            let pending = Rc::clone(&pending);
            let offered = offered.clone();
            move |download, _| {
                pending.replace(Some(download.clone()));
                offered.quit();
            }
        }))
        .unwrap();
    let context = browser.widget().context().unwrap();
    let tab = browser.new_tab();
    assert_eq!(tab.widget().context().unwrap(), context);
    drop(tab);
    let weak_context = context.downgrade();
    drop(context);
    let window = gtk::Window::new();
    window.set_child(Some(browser.widget()));
    browser.navigate(&fixture.url("/download")).unwrap();
    run_loop(&offered);
    let download = pending.take().unwrap();
    assert!(Browser::has_active_downloads(), "awaiting a destination");
    window.destroy();
    drop(window);
    drop(browser);
    assert!(weak_context.upgrade().is_some());
    assert!(Browser::has_active_downloads(), "survives the last tab");
    assert_eq!(
        store.session(Some(id)).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the draining host must not release the cookie store during a transfer"
    );

    let finished = glib::MainLoop::new(None, false);
    let failed = Rc::new(Cell::new(false));
    download.connect_failed({
        let failed = Rc::clone(&failed);
        move |_, _| failed.set(true)
    });
    download.connect_finished({
        let finished = finished.clone();
        move |_| finished.quit()
    });
    download.set_destination(target.to_str().unwrap());
    run_loop(&finished);
    assert!(!failed.get());
    assert!(
        !Browser::has_active_downloads(),
        "safe to retire the native host"
    );
    assert_eq!(std::fs::read(target).unwrap(), b"synthetic download");
    drop(download);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while weak_context.upgrade().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "WebContext retained after closing all tabs and finishing the download"
        );
        main.block_on(glib::timeout_future(Duration::from_millis(25)));
    }
    assert!(
        store.session(Some(id)).is_ok(),
        "the same profile is available after the download"
    );
}

#[test]
#[ignore = "requires a GTK display and system WebKitGTK"]
fn suspended_tab_releases_view_and_restores_ephemeral_session_and_history() {
    gtk::init().unwrap();
    let fixture = Fixture::new();
    let rules = BlockingRules::compile(["/blocked.js$script"]).unwrap();
    let main = glib::MainContext::default();
    let browser = main
        .block_on(open_ephemeral(&rules, |download, _| download.cancel()))
        .unwrap();
    let window = gtk::Window::new();
    window.set_child(Some(browser.widget()));
    load_profile_page(&browser, &fixture.url("/profile/set"));
    load_profile_page(&browser, &fixture.url("/profile/probe"));
    assert!(browser.widget().can_go_back());
    let context = browser.widget().context().unwrap();
    let view = browser.widget().downgrade();
    let suspended = browser.suspend().expect("idle tab can be suspended");
    window.destroy();
    drop(window);
    drop(browser);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while view.upgrade().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "suspended view retained"
        );
        main.block_on(glib::timeout_future(Duration::from_millis(20)));
    }

    let restored = suspended.restore().unwrap();
    drop(suspended);
    assert_eq!(restored.widget().context().unwrap(), context);
    assert!(restored.widget().can_go_back());
    let window = gtk::Window::new();
    window.set_child(Some(restored.widget()));
    let finished = glib::MainLoop::new(None, false);
    let signal = restored.widget().connect_load_changed({
        let finished = finished.clone();
        move |_, event| {
            if event == LoadEvent::Finished {
                finished.quit();
            }
        }
    });
    restored.load_restored_page();
    run_loop(&finished);
    restored.widget().disconnect(signal);
    assert_eq!(
        restored.widget().uri().unwrap(),
        fixture.url("/profile/probe")
    );
    let local_storage = main
        .block_on(restored.widget().evaluate_javascript_future(
            "localStorage.getItem('isolated-profile')",
            None,
            None,
        ))
        .unwrap()
        .to_str();
    assert_eq!(local_storage.as_str(), "present");
    assert!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(path, headers)| {
                path == "/profile/probe" && headers.contains("isolated_profile=present")
            })
    );
    window.destroy();
}
fn assert_isolated_keyring() {
    assert!(
        std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                "string:org.radiance.TestKeyring"
            ])
            .output()
            .is_ok_and(|output| output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
        "Use tools/bash/verification/test-browser-vault.sh"
    );
}
