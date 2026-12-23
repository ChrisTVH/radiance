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
    let rules = BlockingRules::compile(["/blocked.js$script\n##.advertisement"]).unwrap();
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
